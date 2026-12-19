// Added for Centollo PDF. See vendor/README.md.
//! Bounded reuse of isolated form XObjects in local coordinates.
use crate::Renderer;
use hayro_interpret::IsolatedForm;
use kurbo::Affine;
use rustc_hash::FxHashMap;
use std::sync::Arc;
use vello_cpu::{Pixmap, peniko::ImageQuality};

pub(super) struct FormCache {
    images: FxHashMap<(u128, u16, u16), Arc<Pixmap>>,
    pixels: usize,
    max_pixels: usize,
}

impl Default for FormCache {
    fn default() -> Self {
        Self {
            images: FxHashMap::default(),
            pixels: 0,
            max_pixels: 4 * 1024 * 1024,
        }
    }
}

impl FormCache {
    pub(super) fn resize(&mut self, mib: usize) {
        self.max_pixels = mib.clamp(1, 16) * 1024 * 1024 / 4;
        if self.pixels > self.max_pixels {
            self.images.clear();
            self.pixels = 0;
        }
    }
}

impl Renderer<'_> {
    pub(super) fn paint_isolated(&mut self, form: &IsolatedForm<'_, '_>) -> bool {
        let bounds = form.bounds;
        let matrix = form.transform();
        let [a, b, c, d, _, _] = matrix.as_coeffs();
        let w = a.hypot(b) * bounds.width();
        let h = c.hypot(d) * bounds.height();
        if !(w > 0. && w <= 256. && h > 0. && h <= 256.) || self.in_type3_glyph {
            return false;
        }
        let Some(id) = form.key() else {
            return false;
        };
        // Round up to share the same sampling grid across rotations. Keep
        // small shapes supersampled to preserve fine lines on reduction.
        let extent = |n: f64| (n.ceil() as u16).max(8).next_power_of_two();
        let (width, height) = (extent(w), extent(h));
        let key = (id, width, height);
        let local = Affine::scale_non_uniform(
            f64::from(width) / bounds.width(),
            f64::from(height) / bounds.height(),
        ) * Affine::translate((-bounds.x0, -bounds.y0));
        let cached = self.global.forms.borrow().images.get(&key).cloned();
        let image = match cached {
            Some(im) => im,
            None => {
                let mut ctx = self.child_context(width, height);
                let mut renderer = Renderer::new(&mut ctx, self.global);
                form.interpret(&mut renderer, local);
                ctx.flush();
                let mut pixmap = Pixmap::new(width, height);
                ctx.render(&mut pixmap, &mut vello_cpu::Resources::default());
                let img = Arc::new(pixmap);
                let mut cache = self.global.forms.borrow_mut();
                let size = usize::from(width) * usize::from(height);
                if cache.pixels + size <= cache.max_pixels && cache.images.len() < 1024 {
                    cache.pixels += size;
                    cache.images.insert(key, img.clone());
                }
                img
            }
        };
        // The enclosing layer performs the blend with the destination.
        self.ctx.reset_mask();
        self.ctx.set_blend_mode(Default::default());
        self.ctx.reset_paint_transform();
        self.draw_pixmap(image, ImageQuality::Medium, matrix * local.inverse());
        true
    }
}
