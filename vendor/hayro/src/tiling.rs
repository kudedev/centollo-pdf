// Modified for Centollo PDF. See vendor/README.md for the changes to Hayro 0.10.0.
use crate::Renderer;
use hayro_interpret::CacheKey;
use hayro_interpret::pattern::TilingPattern;
use hayro_interpret::util::x_y_advances;
use kurbo::{Affine, Rect};
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;
use vello_cpu::peniko::{ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, Pixmap, peniko};

impl Renderer<'_> {
    pub(crate) fn tiling_paint(&self, t: &TilingPattern<'_>, area: Rect) -> (Image, Affine) {
        // Deeply nested rotations must not multiply the size of the
        // intermediate texture at each level. If only one cell contributes,
        // render it directly in device coordinates.
        let bounds = area.expand();
        let visible = t.matrix.inverse().transform_rect_bbox(bounds);
        let cell = t.bbox;
        if cell.width() <= f64::from(t.x_step.abs())
            && cell.height() <= f64::from(t.y_step.abs())
            && cell.contains_rect(visible)
            && visible.width() > 0.0
            && visible.height() > 0.0
            && (visible.width() * 2.0 < cell.width() || visible.height() * 2.0 < cell.height())
        {
            let origin = Affine::translate((bounds.x0, bounds.y0));
            let (w, h) = (bounds.width() as u16, bounds.height() as u16);
            let mut ctx = self.child_context(w, h);
            let mut renderer = Renderer::new(&mut ctx, self.global);
            renderer.inside_pattern = true;
            t.interpret(&mut renderer, origin.inverse() * t.matrix);
            let mut pixels = Pixmap::new(w, h);
            ctx.flush();
            ctx.render(&mut pixels, &mut vello_cpu::Resources::default());
            return (
                Image {
                    image: ImageSource::Pixmap(Arc::new(pixels)),
                    sampler: ImageSampler {
                        alpha: t.opacity,
                        ..Default::default()
                    },
                },
                origin,
            );
        }
        let area = visible;
        let (x_advance, y_advance) = x_y_advances(&t.matrix);
        let x = TileAxis::new(
            x_advance.length(),
            t.bbox.x0..t.bbox.x1,
            t.x_step,
            area.x0..area.x1,
        );
        let y = TileAxis::new(
            y_advance.length(),
            t.bbox.y0..t.bbox.y1,
            t.y_step,
            area.y0..area.y1,
        );

        let image = Image {
            image: ImageSource::Pixmap(self.pattern_texture(t, &x, &y)),
            sampler: ImageSampler {
                x_extend: x.extend,
                y_extend: y.extend,
                quality: if self.global.aliasing_threshold.is_some() {
                    ImageQuality::Low
                } else {
                    ImageQuality::Medium
                },
                alpha: t.opacity,
            },
        };
        let transform = t.matrix
            * Affine::translate((x.start, y.start))
            * Affine::scale_non_uniform(1.0 / x.scale, 1.0 / y.scale);

        (image, transform)
    }

    // Only whole repeating cells are independent of the visible origin.
    // The texture depends on the stream, stencil colour and sampling grid.
    // The placement matrix is applied later by the image sampler.
    fn pattern_texture(&self, t: &TilingPattern<'_>, x: &TileAxis, y: &TileAxis) -> Arc<Pixmap> {
        if x.extend != peniko::Extend::Repeat
            || y.extend != peniko::Extend::Repeat
            || x.size > 64
            || y.size > 64
        {
            return Arc::new(self.render_tiling(t, x, y));
        }
        let mut cell = t.clone();
        cell.matrix = Affine::IDENTITY;
        let key = (cell.cache_key(), x.size, y.size);
        if let Some(texture) = self.global.patterns.borrow().get(&key) {
            return texture.clone();
        }
        let texture = if x.size == 1 && y.size == 1 {
            // Integrate over the cell in premultiplied space instead of
            // sampling an arbitrarily positioned feature at its centre.
            let sampled = self.render_tiling(t, &x.enlarged(16), &y.enlarged(16));
            let mut average = Pixmap::new(1, 1);
            for (i, dst) in average.data_as_u8_slice_mut().iter_mut().enumerate() {
                let sum: u32 = sampled
                    .data_as_u8_slice()
                    .iter()
                    .skip(i)
                    .step_by(4)
                    .map(|&v| u32::from(v))
                    .sum();
                *dst = ((sum + 128) / 256) as u8;
            }
            average
        } else {
            self.render_tiling(t, x, y)
        };
        let texture = Arc::new(texture);
        let mut cache = self.global.patterns.borrow_mut();
        if cache.len() < 512 {
            cache.insert(key, texture.clone());
        }
        texture
    }

    fn render_tiling(&self, t: &TilingPattern<'_>, x: &TileAxis, y: &TileAxis) -> Pixmap {
        let to_texture =
            Affine::scale_non_uniform(x.scale, y.scale) * Affine::translate((-x.start, -y.start));
        let mut ctx = self.child_context(x.size, y.size);
        let mut renderer = Renderer::new(&mut ctx, self.global);
        renderer.inside_pattern = true;

        for j in y.copies.clone() {
            for i in x.copies.clone() {
                let offset = Affine::translate((f64::from(i) * x.step, f64::from(j) * y.step));
                t.interpret(&mut renderer, to_texture * offset);
            }
        }

        let mut pixmap = Pixmap::new(x.size, y.size);
        ctx.flush();
        ctx.render(&mut pixmap, &mut vello_cpu::Resources::default());

        pixmap
    }
}

#[derive(Clone)]
struct TileAxis {
    start: f64,
    scale: f64,
    size: u16,
    step: f64,
    copies: RangeInclusive<i32>,
    extend: peniko::Extend,
}

impl TileAxis {
    fn enlarged(&self, factor: u16) -> Self {
        Self {
            scale: self.scale * f64::from(factor),
            size: self.size * factor,
            ..self.clone()
        }
    }

    fn new(scale: f64, cell: Range<f64>, step: f32, area: Range<f64>) -> Self {
        let step = f64::from(step.abs());
        let width = cell.end - cell.start;
        let visible = (area.end - area.start).max(0.0);
        let repeat = visible >= step;

        // A nearly singular transform can stretch a tiny screen area into
        // a huge intermediate texture. Bound its resolution, keeping its span.
        const MAX_AXIS: f64 = 4096.0;
        let period = (step * scale).round().max(1.0);
        let scale = if repeat {
            period.min(MAX_AXIS) / step
        } else {
            (period / step).min((MAX_AXIS - 1.0) / visible)
        };

        if repeat {
            Self {
                start: cell.start,
                scale,
                size: (step * scale).round() as u16,
                step,
                copies: (-width / step).floor() as i32 + 1..=0,
                extend: peniko::Extend::Repeat,
            }
        } else {
            // Anchor at the visible area for very large transforms. Subtracting
            // and adding a distant cell origin loses the entire visible span.
            let start = if (cell.start * scale).abs() > 1e10 {
                (area.start * scale).floor() / scale
            } else {
                cell.start + ((area.start - cell.start) * scale).floor() / scale
            };

            Self {
                start,
                scale,
                size: ((area.end - start) * scale).ceil().clamp(1.0, MAX_AXIS) as u16,
                step,
                copies: ((area.start - cell.end) / step).ceil() as i32
                    ..=((area.end - cell.start) / step).floor() as i32,
                extend: peniko::Extend::Pad,
            }
        }
    }
}
