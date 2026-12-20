// Added for Centollo PDF. See vendor/README.md.
//! Rasterize a stack of shrinking clips and opaque covering fills.
//!
//! Once a sample leaves the intersection, no later fill can change it.
//! Store only the surviving interval on each subrow, committing samples
//! exactly once. Discard the whole speculative surface if a clip is restored
//! before drawing finishes, a row has multiple runs, or paint needs blending.
use crate::{RenderCache, Renderer};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterSettings, Paint, SoftMask,
    font::GlyphRun,
    hayro_syntax::{content::ops::TypedInstruction as Op, page::Page},
    parallel,
};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, QuadBez, Rect};
use vello_cpu::{Pixmap, peniko::ImageQuality};

const SAMPLES: usize = 4;
const EMPTY: usize = usize::MAX;
type Run = [usize; 2];

struct Fills {
    width: usize,
    height: usize,
    bounds: Rect,
    bands: Vec<Band>,
    paths: Vec<PathEl>,
    clips: Vec<(usize, [u8; 4])>,
    color: [u8; 4],
    valid: bool,
    restoring: bool,
}

struct Band {
    width: usize,
    origin: usize,
    active: Vec<Run>,
    crossings: Vec<Run>,
    pixels: Vec<[u16; 4]>,
    color: [u8; 4],
    valid: bool,
}

impl Fills {
    fn new(width: usize, height: usize, bounds: Rect) -> Self {
        Self::with_bands(width, height, bounds, parallel::threads())
    }

    fn with_bands(width: usize, height: usize, bounds: Rect, threads: usize) -> Self {
        let rows = height.div_ceil(threads).max(64);
        let bands = (0..height)
            .step_by(rows)
            .map(|origin| {
                let n = rows.min(height - origin);
                Band {
                    width,
                    origin: origin * SAMPLES,
                    active: vec![[0, SAMPLES * width]; SAMPLES * n],
                    crossings: vec![[EMPTY; 2]; SAMPLES * n],
                    pixels: vec![[0; 4]; width * n],
                    color: [0; 4],
                    valid: true,
                }
            })
            .collect();
        Self {
            width,
            height,
            bounds,
            bands,
            clips: Vec::new(),
            paths: Vec::new(),
            color: [0; 4],
            valid: true,
            restoring: false,
        }
    }

    // Keep a bounded batch of clips with the colour visible immediately
    // before each intersection. Within a band the original order is strict.
    fn flush(&mut self) {
        if self.clips.is_empty() || !self.valid {
            return;
        }
        parallel::for_chunks(&mut self.bands, 1, |_, part| {
            let band = &mut part[0];
            let mut start = 0;
            for &(end, color) in &self.clips {
                band.color = color;
                band.clip(&self.paths[start..end]);
                if !band.valid {
                    break;
                }
                start = end;
            }
        });
        self.valid = self.bands.iter().all(|band| band.valid);
        self.clips.clear();
        self.paths.clear();
    }

    fn finish(mut self) -> Option<Pixmap> {
        self.flush();
        if !self.valid {
            return None;
        }
        let mut image = Pixmap::new(self.width as u16, self.height as u16);
        let count = (SAMPLES * SAMPLES) as u16;
        let dest = image.data_as_u8_slice_mut();
        for band in &mut self.bands {
            band.crossings.fill([EMPTY; 2]);
            band.color = self.color;
            band.intersect();
            let start = band.origin / SAMPLES * self.width * 4;
            for (v, s) in dest[start..].iter_mut().zip(band.pixels.iter().flatten()) {
                *v = ((s + count / 2) / count) as u8;
            }
        }
        image.recompute_may_have_transparency();
        Some(image)
    }
}

impl Band {
    fn clip(&mut self, path: &[PathEl]) {
        let PathEl::MoveTo(start) = path[0] else {
            unreachable!()
        };
        self.crossings.fill([EMPTY; 2]);
        let mut previous = start;
        for el in path.iter().copied().skip(1) {
            previous = match el {
                PathEl::LineTo(p) => {
                    self.edge(previous, p);
                    p
                }
                PathEl::QuadTo(a, p) => {
                    self.cubic(QuadBez::new(previous, a, p).raise(), 14);
                    p
                }
                PathEl::CurveTo(a, b, p) => {
                    self.cubic(CubicBez::new(previous, a, b, p), 14);
                    p
                }
                PathEl::ClosePath => {
                    self.edge(previous, start);
                    start
                }
                PathEl::MoveTo(_) => {
                    self.valid = false;
                    return;
                }
            };
        }
        self.edge(previous, start);
        self.intersect();
    }

    fn edge(&mut self, mut a: Point, mut b: Point) {
        if a.y > b.y {
            std::mem::swap(&mut a, &mut b);
        }
        let first = |y: f64| {
            ((y * SAMPLES as f64 - 0.5).ceil() as usize)
                .saturating_sub(self.origin)
                .min(self.crossings.len())
        };
        let start = first(a.y);
        let end = first(b.y);
        if start >= end {
            return;
        }
        let slope = (b.x - a.x) / (b.y - a.y);
        let origin = a.x * SAMPLES as f64 - 0.5;
        let y0 = 0.5 - a.y * SAMPLES as f64;
        for (i, pair) in self.crossings[start..end].iter_mut().enumerate() {
            let x = (origin + ((self.origin + start + i) as f64 + y0) * slope).ceil() as usize;
            if pair[0] == EMPTY {
                pair[0] = x;
            } else if pair[1] == EMPTY {
                pair[1] = x;
            } else {
                self.valid = false;
                return;
            }
        }
    }

    // Subdivision keeps the exact endpoints and monotonicity of the
    // control polygon. Even a tiny reversal at a subpixel boundary could
    // otherwise introduce two spurious crossings of the same scanline.
    fn cubic(&mut self, curve: CubicBez, depth: u8) {
        // A Bézier stays inside the convex hull of its controls. Cull
        // before subdividing, keeping endpoint arithmetic in page space.
        let top = self.origin as f64 / SAMPLES as f64;
        let bottom = (self.origin + self.active.len()) as f64 / SAMPLES as f64;
        let ys = [curve.p0.y, curve.p1.y, curve.p2.y, curve.p3.y];
        if ys.iter().all(|&y| y <= top) || ys.iter().all(|&y| y >= bottom) {
            return;
        }
        let a = curve.p1 - curve.p0;
        let b = curve.p2 - curve.p1;
        let c = curve.p3 - curve.p2;
        if (b - a).hypot2().max((c - b).hypot2()) <= 0.0004 {
            self.edge(curve.p0, curve.p3);
        } else if depth == 0 {
            self.valid = false;
        } else {
            let (left, right) = curve.subdivide();
            self.cubic(left, depth - 1);
            self.cubic(right, depth - 1);
        }
    }

    fn intersect(&mut self) {
        for (y, (run, &[x0, x1])) in self.active.iter_mut().zip(&self.crossings).enumerate() {
            let [left, right] = *run;
            if left == right {
                continue;
            }
            if x0 != EMPTY && x1 == EMPTY {
                self.valid = false;
                return;
            }
            let a = x0.min(x1).clamp(left, right);
            let b = x0.max(x1).clamp(a, right);
            *run = [a, b];
            if a == left && b == right {
                continue;
            }
            let row = y / SAMPLES * self.width;
            for x in (left..a).chain(b..right) {
                let pixel = &mut self.pixels[row + x / SAMPLES];
                for (sum, c) in pixel.iter_mut().zip(self.color) {
                    *sum += u16::from(c);
                }
            }
        }
    }
}

impl<'a> Device<'a> for Fills {
    fn push_clip_path(&mut self, clip: &ClipPath) {
        if !self.valid {
            return;
        }
        let Some(PathEl::MoveTo(_)) = clip.path.elements().first() else {
            self.valid = false;
            return;
        };
        if self.restoring
            || clip.path.elements().len() > 256
            || !clip.path.is_finite()
            || !Rect::new(-1e6, -1e6, 1e6, 1e6).contains_rect(clip.path.control_box())
        {
            self.valid = false;
            return;
        }
        self.paths.extend_from_slice(clip.path.elements());
        self.clips.push((self.paths.len(), self.color));
        if self.paths.len() >= 8192 {
            self.flush();
        }
    }

    fn draw_rect(&mut self, rect: &Rect, props: DrawProps<'a>, mode: &DrawMode) {
        let Paint::Color(c) = props.paint else {
            self.valid = false;
            return;
        };
        let rgba = c.to_rgba().to_rgba8();
        let [a, b, c, d, _, _] = props.transform.as_coeffs();
        let covers = if (b == 0. && c == 0.) || (a == 0. && d == 0.) {
            // Compare coincident page edges in the same coordinate system.
            props
                .transform
                .transform_rect_bbox(*rect)
                .contains_rect(self.bounds)
        } else {
            rect.contains_rect(props.transform.inverse().transform_rect_bbox(self.bounds))
        };
        if self.restoring
            || !matches!(mode, DrawMode::Fill(_))
            || !matches!(props.blend_mode, BlendMode::Normal)
            || props.soft_mask.is_some()
            || rgba[3] != 255
            || !props.transform.inverse().is_finite()
            || !covers
        {
            self.valid = false;
        }
        self.color = rgba;
    }

    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        // PDF fills implicitly close the last line of an open rectangle.
        if let [
            PathEl::MoveTo(a),
            PathEl::LineTo(b),
            PathEl::LineTo(c),
            PathEl::LineTo(d),
        ] = path.elements()
            && ((a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y)
                || (a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x))
        {
            self.draw_rect(&Rect::from_points(*a, *c), props, mode);
        } else {
            self.valid = false;
        }
    }

    fn pop_clip(&mut self) {
        self.restoring = true;
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {
        self.valid = false;
    }
    fn draw_glyph_run(&mut self, _: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {
        self.valid = false;
    }
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
        self.valid = false;
    }
    fn pop_transparency_group(&mut self) {
        self.valid = false;
    }
}

impl Renderer<'_> {
    pub(super) fn nested_fills<'a>(
        &mut self,
        page: &Page<'a>,
        cache: &RenderCache<'a>,
        settings: &InterpreterSettings,
        transform: Affine,
        target: Rect,
        crop: Rect,
    ) -> bool {
        let (w, h) = (
            usize::from(self.ctx.width()),
            usize::from(self.ctx.height()),
        );
        // Avoid allocating a second surface for ordinary pages. The probe
        // does not decide eligibility: the interpreter checks every operation.
        if w == 0
            || h == 0
            || w * h > 4 * 1024 * 1024
            || self.global.aliasing_threshold.is_some()
            || page.page_stream().is_none_or(|s| s.len() < 1024 * 1024)
        {
            return false;
        }
        let mut ops = page.typed_operations();
        let mut clips = 0;
        for _ in 0..256 {
            match ops.next() {
                Some(Op::ClipNonZero(_) | Op::ClipEvenOdd(_)) => clips += 1,
                Some(Op::RestoreState(_)) => return false,
                Some(_) => (),
                None => break,
            }
        }
        if clips < 8 {
            return false;
        }
        let mut device = Fills::new(w, h, transform.transform_rect_bbox(crop).intersect(target));
        let mut state = Context::new(
            transform,
            target,
            &cache.interpreter_cache,
            page.xref(),
            settings.clone(),
        );
        hayro_interpret::interpret(
            page.typed_operations(),
            page.resources(),
            &mut state,
            &mut device,
        );
        let Some(image) = device.finish() else {
            return false;
        };
        self.ctx.reset_mask();
        self.ctx
            .set_blend_mode(vello_cpu::peniko::BlendMode::default());
        self.ctx.reset_paint_transform();
        self.draw_pixmap(image.into(), ImageQuality::Low, Affine::IDENTITY);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hayro_interpret::{
        FillRule,
        color::{AlphaColor, Color},
    };
    use kurbo::Shape;

    fn fill(device: &mut Fills, rgba: [u8; 4]) {
        let props = DrawProps {
            transform: Affine::IDENTITY,
            paint: Paint::Color(Color::from_rgba(AlphaColor::from_rgba8(
                rgba[0], rgba[1], rgba[2], rgba[3],
            ))),
            soft_mask: None,
            blend_mode: BlendMode::Normal,
        };
        let bounds = device.bounds;
        device.draw_rect(&bounds, props, &DrawMode::Fill(FillRule::NonZero));
    }

    #[test]
    fn shrink_only_commits_samples_leaving_the_intersection() {
        let mut d = Fills::new(4, 1, Rect::new(0., 0., 4., 1.));
        d.push_clip_rect(&Rect::new(0., 0., 3.5, 1.));
        fill(&mut d, [255, 0, 0, 255]);
        d.push_clip_rect(&Rect::new(1.5, 0., 4., 1.));
        fill(&mut d, [0, 0, 255, 255]);
        d.push_clip_rect(&Rect::new(0., 0., 1., 1.));
        fill(&mut d, [0, 255, 0, 255]);
        d.pop_clip();
        let image = d.finish().unwrap();
        assert_eq!(
            image.data_as_u8_slice(),
            &[
                255, 0, 0, 255, 128, 0, 128, 255, 0, 0, 255, 255, 0, 0, 128, 128
            ]
        );
    }

    #[test]
    fn curve_intersections_keep_tangent_endpoints() {
        let mut d = Fills::new(4, 4, Rect::new(0., 0., 4., 4.));
        let path = kurbo::Circle::new((2., 2.125), 1.).to_path(0.001);
        d.push_clip_path(&ClipPath {
            path,
            fill: FillRule::EvenOdd,
        });
        fill(&mut d, [255; 4]);
        let image = d.finish().unwrap();
        let alpha: usize = image
            .data_as_u8_slice()
            .chunks_exact(4)
            .map(|p| usize::from(p[3]))
            .sum();
        assert!((700..900).contains(&alpha));
    }

    #[test]
    fn splitting_curves_across_bands_preserves_global_sample_positions() {
        let draw = |threads| {
            let mut d = Fills::with_bands(112, 213, Rect::new(0., 0., 112., 213.), threads);
            fill(&mut d, [12, 88, 55, 255]);
            for i in 0..203 {
                let center = (55.5 + (i % 5) as f64, 106.125);
                d.push_clip_path(&ClipPath {
                    path: kurbo::Circle::new(center, 125. - f64::from(i) * 0.43).to_path(0.01),
                    fill: FillRule::NonZero,
                });
                fill(&mut d, [i as u8, 201, 60, 255]);
                if i % 53 == 0 {
                    d.flush();
                }
            }
            d.finish().unwrap()
        };
        let single = draw(1);
        assert!(single.data_as_u8_slice() == draw(4).data_as_u8_slice());
    }

    #[test]
    fn unsupported_paint_and_restore_reject_the_whole_surface() {
        let bounds = Rect::new(0., 0., 1., 1.);
        let mut d = Fills::new(1, 1, bounds);
        d.push_clip_rect(&bounds);
        fill(&mut d, [255, 0, 0, 128]);
        assert!(d.finish().is_none());
        let mut d = Fills::new(1, 1, bounds);
        d.push_clip_rect(&bounds);
        d.pop_clip();
        fill(&mut d, [255; 4]);
        assert!(d.finish().is_none());
    }
}
