//! Grupos de transparencia que solo colocan otros grupos, girados.
//!
//! Dibujar cada nivel a la resolución de la página y volver a muestrearlo lo
//! desenfoca, y mezclar colores ya promediados no da el promedio de la mezcla.
//! Aquí el grupo exterior se monta sobre la propia cuadrícula de la página con
//! varias muestras por píxel, y los interiores en texturas de una muestra por
//! celda que se reutilizan. Cualquier otro contenido sigue el camino general.
use super::layers::{Layer, ladder};
use super::*;
use centollo_raster::{Blend, Composite, Texture, Veil, Window, byte, mosaic};
use std::sync::Arc;

/// Muestras por píxel de la página en cada eje.
const DENSITY: usize = 3;
/// Celdas de las texturas que se ven en ella por cada muestra. Una textura más
/// fina cuesta menos que más muestras y conserva mejor los contornos.
const CELLS: f64 = 4. / 3.;
/// Lado máximo de una textura.
const SIDE: f64 = 2048.;
/// Lado mínimo. Con menos celdas, la figura de la que parte la cadena pierde su
/// contorno, y los modos de mezcla arrastran el error a todos los niveles.
const LEAST: usize = 64;
/// Muestras que puede componer un grupo exterior.
const SAMPLES: usize = 64 << 20;
/// Contenido que puede ser una lista de grupos, comprimido y descomprimido.
const CONTENT: usize = 64 << 10;

/// Un `Do` de otro grupo con los parámetros que tenía el estado.
pub(super) struct Placement {
    id: Id,
    /// Del formulario colocado al que lo coloca.
    matrix: Matrix,
    opacity: f32,
    blend: Blend,
    mask: Option<Mask>,
}
#[derive(Clone)]
struct Mask {
    id: Id,
    matrix: Matrix,
    luminosity: bool,
}
pub(super) type Placements = Option<Arc<Vec<Placement>>>;

/// Un formulario con sus propios recursos y un grupo aislado sin calado.
fn isolated(doc: &Document, d: &Dict) -> bool {
    let read = || -> Result<bool> {
        let group = doc.resolve(d.req("Group")?)?;
        let g = group.dict()?;
        let space = g.opt("CS").map(|v| doc.resolve(v)).transpose()?;
        Ok(d.req("Subtype")?.name()? == b"Form"
            && d.opt("Resources").is_some()
            && d.opt("OC").is_none()
            && g.req("S")?.name()? == b"Transparency"
            && g.opt("I") == Some(&Value::Bool(true))
            && !matches!(g.opt("K"), Some(k) if *k != Value::Bool(false))
            && space.is_none_or(|v| v.name().ok() == Some(b"DeviceRGB")))
    };
    read().unwrap_or(false)
}
fn matrix_of(d: &Dict) -> Result<Matrix> {
    Ok(match d.opt("Matrix") {
        Some(m) => Matrix(m.numbers()?),
        None => Matrix::default(),
    })
}
/// De las unidades de la caja a las celdas de una textura.
fn local([x, y, a, b]: [f64; 4], [w, h]: [usize; 2]) -> Matrix {
    let (sx, sy) = (w as f64 / (a - x), h as f64 / (b - y));
    Matrix([sx, 0., 0., -sy, -x * sx, b * sy])
}
/// Lado de la imagen de la caja, en las unidades de llegada.
fn sides(m: Matrix, [x, y, a, b]: [f64; 4]) -> [f64; 2] {
    let [u, v, i, j, ..] = m.0;
    [u.hypot(v) * (a - x), i.hypot(j) * (b - y)]
}

impl Draw<'_> {
    /// Grupos que coloca un formulario, o nada si contiene otra cosa.
    fn placements(&mut self, id: Id) -> Placements {
        if let Some(known) = self.layers.placements.get(&id) {
            return known.clone();
        }
        let list = self.read_placements(id).ok().flatten().map(Arc::new);
        if self.layers.placements.len() < 1024 {
            self.layers.placements.insert(id, list.clone());
        }
        list
    }
    fn read_placements(&self, id: Id) -> Result<Option<Vec<Placement>>> {
        let object = self.doc.object(id)?;
        let d = object.value.dict()?;
        let Some(range) = object.stream.filter(|r| r.len() <= CONTENT) else {
            return Ok(None);
        };
        if !isolated(self.doc, d) {
            return Ok(None);
        }
        let resources = self.doc.resolve(d.req("Resources")?)?;
        let resources = resources.dict()?;
        let doc = &self.doc.0;
        let source = doc
            .index
            .stream_data(&doc.bytes, id, d, range, 2 * CONTENT)?;
        let content = filters::decode(d, &source, 4 * CONTENT)?;
        let mut cur = centollo_syntax::Cursor::new(&content);
        let mut args = Vec::new();
        let mut list = Vec::new();
        let mut stack = Vec::new();
        let mut now = Placement {
            id,
            matrix: Matrix::default(),
            opacity: 1.,
            blend: Blend::Normal,
            mask: None,
        };
        loop {
            cur.skip();
            let Some(&byte) = cur.rest().first() else {
                break;
            };
            if matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'/') {
                args.push(cur.value()?);
                if args.len() > 6 {
                    return Ok(None);
                }
                continue;
            }
            match cur.word()? {
                b"q" if stack.len() < 64 => {
                    stack.push((now.matrix, now.opacity, now.blend, now.mask.clone()))
                }
                b"Q" => {
                    let Some(saved) = stack.pop() else {
                        return Ok(None);
                    };
                    (now.matrix, now.opacity, now.blend, now.mask) = saved;
                }
                b"cm" => now.matrix = now.matrix.concat(Matrix(nums(&args)?)),
                b"gs" => {
                    if !self.placement_state(&mut now, resources, only(&args)?.name()?)? {
                        return Ok(None);
                    }
                }
                b"Do" if list.len() < 256 => {
                    let table = self.doc.resolve(resources.req("XObject")?)?;
                    let name = only(&args)?.name()?;
                    let id = table.dict()?.get(name).ok_or(Error::Pdf("XObject"))?.id()?;
                    let object = self.doc.object(id)?;
                    let d = object.value.dict()?;
                    if !isolated(self.doc, d) {
                        return Ok(None);
                    }
                    list.push(Placement {
                        id,
                        matrix: now.matrix.concat(matrix_of(d)?),
                        opacity: now.opacity,
                        blend: now.blend,
                        mask: now.mask.clone(),
                    });
                }
                _ => return Ok(None),
            }
            args.clear();
        }
        Ok((!list.is_empty() && args.is_empty()).then_some(list))
    }
    /// Aplica un ExtGState, si solo cambia la opacidad, la mezcla y la máscara.
    fn placement_state(&self, now: &mut Placement, res: &Dict, name: &[u8]) -> Result<bool> {
        let states = self.doc.resolve(res.req("ExtGState")?)?;
        let state = states.dict()?.get(name).ok_or(Error::Pdf("ExtGState"))?;
        let state = self.doc.resolve(state)?;
        for (key, value) in state.dict()? {
            let value = self.doc.resolve(value)?;
            match key.as_slice() {
                b"CA" => {}
                b"ca" => now.opacity = value.number()?.clamp(0., 1.) as f32,
                b"BM" => match value.name() {
                    Ok(name) => now.blend = layers::blend(name)?,
                    Err(_) => return Ok(false),
                },
                b"SMask" if value.name().ok() == Some(b"None") => now.mask = None,
                b"SMask" => {
                    let mask = value.dict()?;
                    let id = mask.req("G")?.id()?;
                    let object = self.doc.object(id)?;
                    let d = object.value.dict()?;
                    let group = self.doc.resolve(d.req("Group")?)?;
                    let plain = mask.opt("BC").is_none()
                        && matches!(mask.opt("TR"), None | Some(Value::Name(_)))
                        && mask
                            .opt("TR")
                            .is_none_or(|v| v.name().ok() == Some(b"Identity"))
                        && d.opt("Resources").is_some()
                        && group.dict()?.req("S")?.name()? == b"Transparency";
                    let luminosity = match mask.req("S")?.name()? {
                        b"Luminosity" => true,
                        b"Alpha" => false,
                        _ => return Ok(false),
                    };
                    if !plain {
                        return Ok(false);
                    }
                    now.mask = Some(Mask {
                        id,
                        matrix: now.matrix.concat(matrix_of(d)?),
                        luminosity,
                    });
                }
                key if layers::inert(key) => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Dibuja el grupo en `bounds` si solo coloca otros con algún giro.
    pub(super) fn assembled(
        &mut self,
        id: Id,
        d: &Dict,
        matrix: Matrix,
        [left, top, right, bottom]: [usize; 4],
    ) -> Result<Option<Vec<[u8; 4]>>> {
        let state = &self.state;
        if self.plate.is_some()
            || self.recorded.is_some()
            || self.pattern_depth > 0
            || state.pattern.is_some()
            || state.stroke_pattern.is_some()
            || state.composite.gray
            || state.composite.alpha_is_shape
            || state.composite.transfer.is_some()
            || left >= right
            || top >= bottom
        {
            return Ok(None);
        }
        let Some(list) = self.placements(id) else {
            return Ok(None);
        };
        let oblique = |m: Matrix| m.0[1] * m.0[0] != 0. || m.0[2] * m.0[3] != 0.;
        if !list.iter().any(|p| oblique(p.matrix)) {
            return Ok(None);
        }
        // La densidad cede antes que la textura de un grupo interior, que de
        // otro modo se vería ampliada.
        let mut largest = 1f64;
        for piece in list.iter() {
            let object = self.doc.object(piece.id)?;
            let bbox = object.value.dict()?.req("BBox")?.rectangle()?;
            let [w, h] = sides(matrix.concat(piece.matrix), bbox);
            largest = largest.max(w).max(h);
        }
        let (width, height) = (right - left, bottom - top);
        let density = (1..=DENSITY).rev().find(|&n| {
            largest * n as f64 * CELLS <= SIDE && width * height * n * n * list.len() <= 2 * SAMPLES
        });
        let Some(density) = density else {
            return Ok(None);
        };
        let scale = density as f64;
        let samples = Matrix([
            scale,
            0.,
            0.,
            scale,
            -(left as f64) * scale,
            -(top as f64) * scale,
        ])
        .concat(matrix);
        let Some(inverse) = samples.inverse() else {
            return Ok(None);
        };
        let [x, y, a, b] = d.req("BBox")?.rectangle()?;
        let window = Window {
            size: [a - x, b - y],
            inverse: Matrix([1., 0., 0., 1., -x, -y]).concat(inverse),
        };
        if self.active.len() >= 64 || !self.active.insert(id) {
            return Err(Error::Limit("recursión de capas"));
        }
        let output = self.mount(
            &list,
            samples,
            ([width, height], density),
            scale,
            Some(&window),
        );
        self.active.remove(&id);
        output.map(Some)
    }
    /// Monta los grupos de una lista. `matrix` va del formulario a las muestras
    /// y `scale` son las muestras por píxel de la página.
    fn mount(
        &mut self,
        list: &[Placement],
        matrix: Matrix,
        (size, density): ([usize; 2], usize),
        scale: f64,
        window: Option<&Window>,
    ) -> Result<Vec<[u8; 4]>> {
        let cells = if window.is_some() { CELLS } else { 1. };
        // Las copias de un grupo suelen compartir la textura.
        let mut textures: Vec<(Id, [usize; 2], Arc<Layer>)> = Vec::new();
        let mut parts = Vec::with_capacity(list.len());
        let mut total = 0;
        for piece in list {
            let to = matrix.concat(piece.matrix);
            let object = self.doc.object(piece.id)?;
            let bbox = object.value.dict()?.req("BBox")?.rectangle()?;
            let size = sides(to, bbox).map(|n| ladder(n * cells, SIDE).max(LEAST));
            // Sin área, no deja marca.
            let Some(inverse) = to
                .inverse()
                .filter(|_| bbox[0] < bbox[2] && bbox[1] < bbox[3])
            else {
                continue;
            };
            let known = textures.iter().find(|t| t.0 == piece.id && t.1 == size);
            let texture = match known {
                Some((_, _, layer)) => layer.clone(),
                None => {
                    let inner = scale * cells;
                    let layer = self.texture(piece.id, object.value.dict()?, bbox, size, inner)?;
                    total += layer.size[0] * layer.size[1] * 4;
                    if total > self.doc.0.options.surface_bytes {
                        return Err(Error::Limit("capas"));
                    }
                    textures.push((piece.id, size, layer.clone()));
                    layer
                }
            };
            let veil = match &piece.mask {
                Some(mask) => match self.veil(mask, matrix, scale)? {
                    Some(veil) => Some(veil),
                    None => continue,
                },
                None => None,
            };
            parts.push((texture, local(bbox, size).concat(inverse), piece, veil));
        }
        let pieces: Vec<_> = parts
            .iter_mut()
            .map(|(texture, inverse, piece, veil)| centollo_raster::Piece {
                texture: Texture {
                    data: &texture.data,
                    size: texture.size,
                },
                inverse: *inverse,
                opacity: piece.opacity,
                blend: piece.blend,
                veil: veil.take(),
            })
            .collect();
        let cost = size[0] * size[1] * density * density * pieces.len();
        colors::charge(cost as u64, self.stats, self.doc.0.options.calculations)?;
        let _stage = stage(Stage::Compose);
        let workers = self.stats.max_workers;
        let stop = || (self.cancelled)();
        let output = mosaic(size, density, &pieces, window, workers, &stop);
        if stop() {
            return Err(Error::Cancelled);
        }
        Ok(output)
    }
    fn texture(
        &mut self,
        id: Id,
        d: &Dict,
        bbox: [f64; 4],
        size: [usize; 2],
        scale: f64,
    ) -> Result<Arc<Layer>> {
        let Some(list) = self.placements(id) else {
            return Ok(self.layer(id, d, (bbox, size), None, None)?.0);
        };
        // El contenido final puede heredar el color y otros parámetros.
        let matrix = local(bbox, size);
        let mut state = self.state.clone();
        state.composite = Composite::default();
        state.stroke_opacity = 1.;
        state.matrix = matrix;
        if let Some(layer) = self.layers.find(id, &state, size) {
            self.stats.layer_hits += 1;
            return Ok(layer);
        }
        let cost = size[0] * size[1] * 4;
        if self.layers.live + cost > self.doc.0.options.surface_bytes {
            return Err(Error::Limit("capas"));
        }
        if self.active.len() >= 64 || !self.active.insert(id) {
            return Err(Error::Limit("recursión de capas"));
        }
        let charge = self.doc.reserve(cost)?;
        self.layers.live += cost;
        let data = self.mount(&list, matrix, (size, 1), scale, None);
        self.layers.live -= cost;
        self.active.remove(&id);
        let layer = Arc::new(Layer {
            size,
            data: Arc::new(data?),
        });
        self.layers.keep(
            id,
            state,
            layer.clone(),
            charge,
            self.doc.0.options.cache_bytes,
        );
        Ok(layer)
    }
    /// Máscara de un grupo, a la resolución de la página. Nada si no tiene área.
    fn veil(&mut self, mask: &Mask, matrix: Matrix, scale: f64) -> Result<Option<Veil>> {
        let object = self.doc.object(mask.id)?;
        let d = object.value.dict()?;
        let bbox = d.req("BBox")?.rectangle()?;
        let to = matrix.concat(mask.matrix);
        let Some(inverse) = to
            .inverse()
            .filter(|_| bbox[0] < bbox[2] && bbox[1] < bbox[3])
        else {
            return Ok(None);
        };
        let size = sides(to, bbox).map(|n| ladder(n / scale, SIDE));
        let (layer, _) = self.layer(mask.id, d, (bbox, size), None, None)?;
        let level = |[r, g, b, a]: [u8; 4]| {
            let [r, g, b] = [r, g, b].map(f32::from);
            byte((0.3 * r + 0.59 * g + 0.11 * b) * f32::from(a) / 255.)
        };
        let mut data = vec![0; layer.data.len()];
        let workers = self.stats.max_workers;
        centollo_raster::bands(workers, size[0], &mut data, |first, band| {
            for (to, &from) in band.iter_mut().zip(&layer.data[first * size[0]..]) {
                *to = if mask.luminosity {
                    level(from)
                } else {
                    from[3]
                };
            }
        });
        Ok(Some(Veil {
            data,
            size,
            inverse: local(bbox, size).concat(inverse),
        }))
    }
}
