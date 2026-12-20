use crate::{Document, Error, RgbImage};
use hayro::vello_cpu::{
    Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit, color::palette::css::WHITE,
};
use hayro::{
    RenderCache, hayro_interpret::util::TransformExt, hayro_syntax::page::Page, kurbo::Affine,
};
use image::{ImageBuffer, Rgb, Rgba, imageops::interpolate_bilinear};

/// Dimensión máxima en píxeles de una imagen o región de salida.
pub const MAX_SIDE: u32 = 4096;
const TILE: u32 = 512;
const PREVIEW: f32 = 1152.;

/// Caché de fuentes, formas, imágenes y trazados para un único documento.
pub struct Renderer<'a> {
    document: &'a Document,
    cache: RenderCache<'a>,
    pixels: Pixmap,
    monitor: crate::memory::Monitor,
}

impl<'a> Renderer<'a> {
    pub(crate) fn new(document: &'a Document) -> Self {
        Self {
            document,
            cache: RenderCache::for_tiles(),
            pixels: Pixmap::new(0, 0),
            monitor: Default::default(),
        }
    }

    /// Dibuja la página completa en RGB sobre fondo blanco, manteniendo su proporción.
    /// El lado mayor tendrá exactamente `side` píxeles, entre 1 y [MAX_SIDE].
    pub fn render(&mut self, number: usize, side: u32) -> Result<RgbImage, Error> {
        if !(1..=MAX_SIDE).contains(&side) {
            return Err(Error::Size);
        }
        let size = self.document.page_size(number)?;
        let longest = size[0].max(size[1]);
        let zoom = side as f32 / longest;
        if !zoom.is_finite() || zoom > 65536. {
            return Err(Error::Size);
        }
        let [w, h] = size.map(|n| ((n * zoom).round() as u32).clamp(1, side));
        let preview = (((PREVIEW / longest).log2() * 4.).floor().min(0.) / 4.).exp2();
        // Si cabe en una superficie, ampliar directamente hasta el tamaño
        // solicitado evita repetir la interpretación y filtrar entre teselas.
        if zoom >= preview && side <= PREVIEW as u32 {
            return self.render_region(number, zoom, [0, 0, w, h]);
        }
        let page = self.document.page(number)?;
        self.monitor.refresh(&self.cache);
        let mut image = RgbImage::from_pixel(w, h, Rgb([255; 3]));
        // Cuatro niveles por octava. Para las reducciones basta una textura
        // de página completa. Al ampliar, se usa una tesela cada vez.
        if zoom <= preview {
            let dims = size.map(|v| (v * preview).ceil().clamp(1., PREVIEW) as u16);
            self.draw(page, preview, [0, 0], dims)?;
            compose(&mut image, &self.pixels, [0, 0], preview, zoom)?;
        } else {
            let scale = ((zoom.log2() * 4.).ceil() / 4.).exp2();
            if !scale.is_finite() || scale <= 0. {
                return Err(Error::Size);
            }
            let [cols, rows] = size.map(|v| (v * scale / TILE as f32).ceil() as u32);
            for row in 0..rows {
                for col in 0..cols {
                    let origin = [col * TILE, row * TILE];
                    self.draw(page, scale, origin, [TILE as u16; 2])?;
                    compose(&mut image, &self.pixels, origin, scale, zoom)?;
                }
            }
        }
        Ok(image)
    }

    /// Dibuja una región de la página sin reservar la superficie completa.
    /// Escala en píxeles por punto y rectángulo `[x, y, ancho, alto]` en
    /// píxeles desde la esquina superior izquierda. El exterior se deja blanco.
    pub fn render_region(
        &mut self,
        number: usize,
        scale: f32,
        rect: [u32; 4],
    ) -> Result<RgbImage, Error> {
        let [x, y, w, h] = rect;
        let [pw, ph] = self.document.page_size(number)?;
        if !scale.is_finite()
            || scale <= 0.
            || scale > 65536.
            || !(1..=MAX_SIDE).contains(&w)
            || !(1..=MAX_SIDE).contains(&h)
            || x as f32 >= pw * scale
            || y as f32 >= ph * scale
        {
            return Err(Error::Size);
        }
        self.monitor.refresh(&self.cache);
        self.draw(
            self.document.page(number)?,
            scale,
            [x, y],
            [w as u16, h as u16],
        )?;
        let stride = self.pixels.width() as usize;
        let data = self.pixels.data_as_u8_slice();
        Ok(RgbImage::from_fn(w, h, |i, j| {
            let k = ((j as usize + 1) * stride + i as usize + 1) * 4;
            Rgb([data[k], data[k + 1], data[k + 2]])
        }))
    }

    fn draw(
        &mut self,
        page: &'a Page<'a>,
        scale: f32,
        [x, y]: [u32; 2],
        [w, h]: [u16; 2],
    ) -> Result<(), Error> {
        // Un píxel adicional por lado para el filtro en las uniones.
        let transform = Affine::translate((1. - f64::from(x), 1. - f64::from(y)))
            * Affine::scale(f64::from(scale))
            * page.initial_transform(true).to_kurbo();
        let mut ctx = RenderContext::new(w + 2, h + 2);
        hayro::render_into(
            page,
            &self.cache,
            &Default::default(),
            &Default::default(),
            &mut ctx,
            transform,
        );
        ctx.flush();
        self.pixels.resize(ctx.width(), ctx.height());
        ctx.render_with(
            &mut self.pixels,
            &mut Resources::default(),
            RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..Default::default()
            },
        );
        if self.cache.take_scan_error() {
            return Err(Error::Render);
        }
        Ok(())
    }
}

fn compose(
    dest: &mut RgbImage,
    pixels: &Pixmap,
    [x0, y0]: [u32; 2],
    scale: f32,
    zoom: f32,
) -> Result<(), Error> {
    let (w, h) = (u32::from(pixels.width()), u32::from(pixels.height()));
    let src = ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, pixels.data_as_u8_slice())
        .ok_or(Error::Render)?;
    let ratio = zoom / scale;
    let (left, top) = (x0 as f32 * ratio, y0 as f32 * ratio);
    let bounds = |start: f32, end: f32, max: u32| {
        (start - 0.5).ceil() as u32..((end - 0.5).ceil() as u32).min(max)
    };
    let xs = bounds(left, (x0 + w - 2) as f32 * ratio, dest.width());
    let ys = bounds(top, (y0 + h - 2) as f32 * ratio, dest.height());
    if xs.is_empty() || ys.is_empty() {
        return Ok(());
    }
    // Cada franja usa las coordenadas globales originales. No se redondean
    // los bordes de las teselas de forma independiente.
    use std::sync::atomic::{AtomicBool, Ordering};
    let invalid = AtomicBool::new(false);
    let stride = dest.width() as usize * 3;
    let rows = &mut dest.as_mut()[ys.start as usize * stride..ys.end as usize * stride];
    let band = if xs.len() * ys.len() >= 65536 {
        16
    } else {
        ys.len()
    };
    hayro::hayro_interpret::parallel::for_chunks(rows, stride * band, |i, block| {
        for (j, row) in block.chunks_exact_mut(stride).enumerate() {
            let y = ys.start as usize + i * band + j;
            let v = (y as f32 + 0.5 - top) * (scale / zoom) + 0.5;
            for x in xs.clone() {
                let u = (x as f32 + 0.5 - left) * (scale / zoom) + 0.5;
                let Some(Rgba([r, g, b, _])) = interpolate_bilinear(&src, u, v) else {
                    invalid.store(true, Ordering::Relaxed);
                    return;
                };
                let k = x as usize * 3;
                row[k..k + 3].copy_from_slice(&[r, g, b]);
            }
        }
    });
    if invalid.into_inner() {
        return Err(Error::Render);
    }
    Ok(())
}
