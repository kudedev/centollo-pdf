//! Entrega progresiva en una cuadrícula estable al desplazar la ventana.
use super::{Error, Ordering, Region, Renderer, Result, RgbImage, Session};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub page: usize,
    pub scale: f64,
    pub visible: Region,
    /// Coordenadas absolutas del punto de interés en píxeles de la página.
    pub focus: [u64; 2],
    pub tile_side: u32,
}
#[derive(Debug)]
pub struct Tile {
    pub region: Region,
    pub scale: f64,
    pub preview: bool,
    pub image: RgbImage,
}
#[derive(Clone)]
pub struct Request {
    session: Session,
    generation: u64,
    view: Viewport,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

impl Session {
    /// Una vista idéntica conserva la generación en curso. Una vista
    /// distinta sustituye a la anterior incluso si la primera sigue dibujándose.
    pub fn request(&self, view: Viewport) -> Result<Request> {
        let Region {
            x,
            y,
            width,
            height,
        } = view.visible;
        if !view.scale.is_finite()
            || view.scale <= 0.
            || view.scale > 65536.
            || !matches!(view.tile_side, 256 | 512 | 1024)
            || !(1..=16384).contains(&width)
            || !(1..=16384).contains(&height)
            || x.checked_add(width as u64).is_none()
            || y.checked_add(height as u64).is_none()
        {
            return Err(Error::Size);
        }
        if view.page == 0 || view.page > self.document.page_count() {
            return Err(Error::Page(view.page));
        }
        let mut current = self.current.lock().map_err(|_| Error::Render)?;
        let generation = match *current {
            Some((prior, epoch))
                if prior == view && epoch == self.epoch.load(Ordering::Acquire) =>
            {
                epoch
            }
            _ => {
                let epoch = self.epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                *current = Some((view, epoch));
                epoch
            }
        };
        Ok(Request {
            session: self.clone(),
            generation,
            view,
        })
    }
}
impl Request {
    pub fn is_current(&self) -> bool {
        self.session.epoch.load(Ordering::Acquire) == self.generation
    }
    fn check(&self) -> Result<()> {
        if self.is_current() {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }
}
impl Renderer {
    /// Entrega una vista anterior de menor resolución si cubre toda la ventana
    /// y, a continuación, las teselas definitivas desde el punto de interés.
    /// El receptor recorta los márgenes de las teselas al componer la ventana.
    pub fn viewport(&mut self, request: &Request, mut accept: impl FnMut(Tile)) -> Result<()> {
        if !Arc::ptr_eq(&self.session.epoch, &request.session.epoch) {
            return Err(Error::Pdf("petición de otra sesión"));
        }
        request.check()?;
        let Viewport {
            page,
            scale,
            visible,
            focus,
            tile_side,
        } = request.view;
        let [w, h] = self.session.document.page(page)?.size;
        let [w, h] = [(w * scale).ceil() as u64, (h * scale).ceil() as u64];
        let Region {
            x,
            y,
            width,
            height,
        } = visible;
        if x >= w || y >= h {
            return Err(Error::Size);
        }
        let right = w.min(x + width as u64);
        let bottom = h.min(y + height as u64);
        let side = tile_side as u64;
        let mut parts = vec![];
        for row in y / side..bottom.div_ceil(side) {
            for column in x / side..right.div_ceil(side) {
                let (x, y) = (column * side, row * side);
                let region = Region {
                    x,
                    y,
                    width: side.min(w - x) as u32,
                    height: side.min(h - y) as u32,
                };
                let dx = focus[0]
                    .clamp(x, x + region.width as u64 - 1)
                    .abs_diff(focus[0]);
                let dy = focus[1]
                    .clamp(y, y + region.height as u64 - 1)
                    .abs_diff(focus[1]);
                let dist = (dx as u128).pow(2).saturating_add((dy as u128).pow(2));
                parts.push((dist, region))
            }
        }
        parts.sort_by_key(|(dist, _)| *dist);
        let cold = parts.iter().any(|(_, part)| {
            !self.cache.iter().any(|(key, _)| {
                key.page == page && key.scale == scale.to_bits() && key.region == *part
            })
        });
        if cold
            && let Some((key, image)) = self
                .cache
                .iter()
                .filter(|(k, _)| {
                    let ratio = f64::from_bits(k.scale) / scale;
                    let r = k.region;
                    k.page == page
                        && ratio < 1.
                        && r.x as f64 <= x as f64 * ratio
                        && r.y as f64 <= y as f64 * ratio
                        && (r.x + r.width as u64) as f64 >= right as f64 * ratio
                        && (r.y + r.height as u64) as f64 >= bottom as f64 * ratio
                })
                .max_by_key(|(k, _)| k.scale)
        {
            request.check()?;
            accept(Tile {
                region: key.region,
                scale: f64::from_bits(key.scale),
                preview: true,
                image: image.clone(),
            })
        }
        let view = crate::workers::ActiveView::enter();
        let limit = self.session.document.0.options.threads;
        for (_, region) in parts {
            request.check()?;
            let image =
                self.at_generation(page, scale, region, request.generation, view.share(limit))?;
            request.check()?;
            accept(Tile {
                region,
                scale,
                preview: false,
                image,
            })
        }
        request.check()
    }
    /// Durante una pausa, anticipar una tesela a unos 120 ms de la
    /// ventana. La velocidad se expresa en píxeles por segundo, positiva
    /// hacia abajo. Se limita la distancia a tres filas y se conserva la vista.
    pub fn prefetch_motion(&mut self, request: &Request, velocity: f64) -> Result<bool> {
        if !Arc::ptr_eq(&self.session.epoch, &request.session.epoch) {
            return Err(Error::Pdf("petición de otra sesión"));
        }
        request.check()?;
        if !velocity.is_finite() {
            return Err(Error::Size);
        }
        if velocity.abs() < 1. {
            return Ok(false);
        }
        let view = request.view;
        let side = u64::from(view.tile_side);
        let distance = (velocity.abs() * 0.12 / side as f64).ceil().clamp(1., 3.) as u64;
        let [w, h] = self.session.document.page(view.page)?.size;
        let width = (w * view.scale).ceil() as u64;
        let height = (h * view.scale).ceil() as u64;
        if width == 0 || height == 0 || view.visible.x >= width || view.visible.y >= height {
            return Ok(false);
        }
        let x = view.focus[0].clamp(
            view.visible.x,
            (view.visible.x + u64::from(view.visible.width) - 1).min(width - 1),
        ) / side
            * side;
        let y = if velocity < 0. {
            let Some(y) = (view.visible.y / side).checked_sub(distance) else {
                return self.prefetch_neighbor(request, Direction::Backward);
            };
            y * side
        } else {
            let last = (view.visible.y + u64::from(view.visible.height) - 1) / side * side;
            let y = last.saturating_add(distance * side);
            if y >= height {
                return self.prefetch_neighbor(request, Direction::Forward);
            }
            y
        };
        let part = Region {
            x,
            y,
            width: side.min(width - x) as u32,
            height: side.min(height - y) as u32,
        };
        self.prefetch_tile(request, view.page, part)
    }
    /// En tiempo ocioso, anticipar como máximo una tesela vecina sin
    /// expulsar píxeles visibles. No crea hilos ni altera la generación.
    pub fn prefetch_neighbor(&mut self, request: &Request, direction: Direction) -> Result<bool> {
        if !Arc::ptr_eq(&self.session.epoch, &request.session.epoch) {
            return Err(Error::Pdf("petición de otra sesión"));
        }
        request.check()?;
        let doc = &self.session.document;
        let view = request.view;
        let page = match direction {
            Direction::Forward if view.page < doc.page_count() => view.page + 1,
            Direction::Backward if view.page > 1 => view.page - 1,
            _ => return Ok(false),
        };
        let [w, h] = doc.page(page)?.size;
        let side = u64::from(view.tile_side);
        let width = (w * view.scale).ceil() as u64;
        let height = (h * view.scale).ceil() as u64;
        if width == 0 || height == 0 {
            return Ok(false);
        }
        let y = if direction == Direction::Backward {
            (height - 1) / side * side
        } else {
            0
        };
        let x = view.visible.x.min(width - 1) / side * side;
        let part = Region {
            x,
            y,
            width: side.min(width - x) as u32,
            height: side.min(height - y) as u32,
        };
        self.prefetch_tile(request, page, part)
    }
    fn prefetch_tile(&mut self, request: &Request, page: usize, part: Region) -> Result<bool> {
        let doc = &self.session.document;
        let view = request.view;
        let capacity = doc.0.options.pixel_capacity();
        let cost = 3 * part.width as usize * part.height as usize;
        if self.used + cost > capacity
            || self.cache.len() >= 1024
            || self
                .cache
                .iter()
                .any(|(k, _)| k.page == page && k.region == part && k.scale == view.scale.to_bits())
        {
            return Ok(false);
        }
        let share = crate::workers::ActiveView::enter();
        self.at_generation(
            page,
            view.scale,
            part,
            request.generation,
            share.share(doc.0.options.threads),
        )?;
        request.check()?;
        Ok(true)
    }
    /// Descarta primero las teselas menos recientes. El límite se aplica a
    /// los datos internos y excluye las copias retenidas por el consumidor.
    pub fn trim_cache(&mut self, limit: usize) {
        let reserved = self.cached_list_bytes().saturating_add(self.images.bytes);
        let cap = limit.saturating_sub(reserved);
        while self.used > cap {
            if let Some((_, last)) = self.cache.pop_back() {
                self.used -= last.data.len() * 3
            } else {
                break;
            }
        }
        if self.cached_list_bytes() > limit {
            self.list = None;
            self.forms = Default::default();
        }
        self.images
            .trim(limit.saturating_sub(self.cached_list_bytes() + self.used));
        if limit == 0 {
            self.cache_funds = None;
        }
    }
    pub fn cached_image_bytes(&self) -> usize {
        self.images.bytes
    }
    pub fn cached_pixel_bytes(&self) -> usize {
        self.used
    }
}
