// Modified for Centollo PDF. See vendor/README.md for the changes to Hayro 0.10.0.
use crate::font::GlyphRun;
use crate::x_object::soft_mask::SoftMask;
use crate::{BlendMode, ClipPath, FillRule, Image};
use crate::{DrawMode, DrawProps, ImageDrawProps};
use hayro_syntax::object::Dict;
use kurbo::{BezPath, Rect, Shape};

/// An isolated transparency group after the caller has established its
/// blend mode, soft mask and opacity. The contents have no backdrop.
pub struct IsolatedForm<'a, 'b> {
    pub(crate) context: &'b crate::Context<'a>,
    pub(crate) resources: &'b hayro_syntax::page::Resources<'a>,
    pub(crate) stream: &'b [u8],
    pub(crate) id: hayro_syntax::object::ObjectIdentifier,
    /// Untransformed extent.
    pub bounds: Rect,
}

impl<'a> IsolatedForm<'a, '_> {
    /// Transform from form space to the target.
    pub fn transform(&self) -> kurbo::Affine {
        self.context.ctm()
    }

    /// Cache only groups with self-contained resources and simple inherited
    /// graphics state. Include the inherited colour, stroke and text settings.
    pub fn key(&self) -> Option<u128> {
        let c = self.context;
        let t = c.text_state();
        let s = c.stroke_props();
        let fill = c.fill_paint();
        let stroke = c.stroke_paint();
        if c.shape_paints.is_some()
            || c.compositing().transfer_function.is_some()
            || t.font.is_some()
            || !t.clip_paths.is_empty()
            || t.text_matrix != kurbo::Affine::IDENTITY
            || t.text_line_matrix != kurbo::Affine::IDENTITY
            || fill.pattern.is_some()
            || stroke.pattern.is_some()
            || !fill.color_space.is_device_gray_or_rgb()
            || !stroke.color_space.is_device_gray_or_rgb()
            || !s.dash_array.is_empty()
        {
            return None;
        }
        let color = |p: &crate::interpret::state::PaintState<'_>| {
            let mut out = [0; 4];
            out[0] = u32::from(p.color_space.num_components());
            for (dst, v) in out[1..].iter_mut().zip(p.color.iter()) {
                *dst = v.to_bits();
            }
            out
        };
        Some(crate::util::hash128(&(
            self.id,
            c.nesting_depth(),
            color(fill),
            color(stroke),
            (
                s.line_width.to_bits(),
                s.miter_limit.to_bits(),
                std::mem::discriminant(&s.line_cap),
                std::mem::discriminant(&s.line_join),
            ),
            (
                t.char_space.to_bits(),
                t.word_space.to_bits(),
                t.leading.to_bits(),
                t.horizontal_scaling.to_bits(),
                t.font_size.to_bits(),
                t.rise.to_bits(),
                std::mem::discriminant(&t.render_mode),
            ),
        )))
    }

    /// Render just the group's contents. Keep the recursion limit even when
    /// switching between the page and offscreen surfaces.
    pub fn interpret(&self, device: &mut impl Device<'a>, transform: kurbo::Affine) {
        let mut state = self.context.snapshot();
        state.ctm = transform;
        let mut child = crate::Context::new_with(
            transform,
            transform.transform_rect_bbox(self.bounds),
            &self.context.interpreter_cache,
            self.context.xref,
            self.context.settings.clone(),
            state,
            self.context.nesting_depth(),
        );
        crate::interpret(
            hayro_syntax::content::TypedIter::new(self.stream),
            self.resources,
            &mut child,
            device,
        );
    }
}

/// A trait for a device that can be used to process PDF drawing instructions.
pub trait Device<'a> {
    /// Whether a clipped form may affect this device. Non-rendering
    /// consumers, including text extraction, need the entire stream.
    fn form_visible(&self, _bounds: Rect) -> bool {
        true
    }

    /// Return true if the device has painted the isolated group.
    fn draw_isolated(&mut self, _form: &IsolatedForm<'a, '_>) -> bool {
        false
    }

    /// Draw a path.
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, draw_mode: &DrawMode);
    /// Push a new clip path to the clip stack.
    fn push_clip_path(&mut self, clip_path: &ClipPath);
    /// Push a rectangular clip to the clip stack.
    fn push_clip_rect(&mut self, rect: &Rect) {
        self.push_clip_path(&ClipPath {
            path: rect.to_path(0.1),
            fill: FillRule::NonZero,
        });
    }
    /// Push a new transparency group to the blend stack.
    fn push_transparency_group(
        &mut self,
        opacity: f32,
        mask: Option<SoftMask<'a>>,
        blend_mode: BlendMode,
        isolated: bool,
        knockout: bool,
    );
    /// True only when the glyph's coverage mask is empty at every subpixel
    /// position for this linear transform. Text devices retain every glyph.
    fn empty_fill_glyph(
        &self,
        _glyph: &crate::font::OutlineGlyph,
        _transform: kurbo::Affine,
    ) -> bool {
        false
    }
    /// Draw a run of positioned glyphs.
    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        draw_mode: &DrawMode,
    );
    /// Draw an image.
    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>);
    /// Pop the last clip path or clip rectangle from the clip stack.
    fn pop_clip(&mut self);
    /// Pop the last transparency group from the blend stack.
    fn pop_transparency_group(&mut self);
    /// Draw a rectangle directly, without going through the general path pipeline.
    fn draw_rect(&mut self, rect: &Rect, props: DrawProps<'a>, draw_mode: &DrawMode) {
        self.draw_path(&rect.to_path(0.1), props, draw_mode);
    }
    /// Called at the start of a marked-content sequence with its tag and property list.
    fn begin_marked_content(&mut self, _tag: &[u8], _properties: Option<&Dict<'_>>) {}
    /// Called at the end of a marked content sequence (EMC).
    fn end_marked_content(&mut self) {}
}

/// A device that discards all drawing operations.
pub struct DummyDevice;

impl Device<'_> for DummyDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_glyph_run(&mut self, _: &GlyphRun<'_, '_>, _: DrawProps<'_>, _: &DrawMode) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}
