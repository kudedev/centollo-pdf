// Modified for Centollo PDF. See vendor/README.md.
use crate::context::Context;
use crate::device::Device;
use crate::font::{Glyph, GlyphRun, PositionedGlyph, UNITS_PER_EM, get_glyph};
use crate::interpret::state::TextStateFont;
use crate::{DrawMode, FillRule};
use hayro_cmap::WritingMode;
use hayro_syntax::object;
use hayro_syntax::page::Resources;
use kurbo::{Affine, BezPath};

pub(crate) fn show_text_string<'a>(
    ctx: &mut Context<'a>,
    device: &mut impl Device<'a>,
    tiny: &mut EmptyGlyphs<'a>,
    resources: &Resources<'a>,
    text: &object::String<'_>,
) {
    begin_glyph_run(ctx);
    append_text_string(ctx, device, tiny, resources, text);
    show_glyph_run(ctx, device);
}

pub(crate) fn begin_glyph_run(ctx: &mut Context<'_>) {
    ctx.glyph_scratch.clear();
}

// The text matrix advances even when no sample of an outline reaches
// the framebuffer. Only reuse this result for the same resolved font,
// single-byte code and exact linear transform in this interpreter.
#[derive(Default)]
pub(crate) struct EmptyGlyphs<'a> {
    font: Option<std::rc::Rc<crate::font::Font<'a>>>,
    linear: [f64; 4],
    codes: [u64; 4],
    tested: [u64; 4],
}

impl<'a> EmptyGlyphs<'a> {
    fn select(&mut self, ctx: &Context<'a>, font: &TextStateFont<'a>) -> bool {
        let TextStateFont::Font(font) = font else {
            return false;
        };
        let state = ctx.text_state();
        if !matches!(state.render_mode, TextRenderingMode::Fill)
            || !font.is_horizontal()
            || ctx.shape_paints.is_some()
            || ctx.fill_paint().pattern.is_some()
        {
            return false;
        }
        let [a, b, c, d, _, _] = (ctx.ctm() * state.full_transform()).as_coeffs();
        let linear = [a, b, c, d];
        if !linear.iter().all(|n| n.abs() < 0.5) {
            return false;
        }
        if self.linear != linear
            || !self
                .font
                .as_ref()
                .is_some_and(|f| std::rc::Rc::ptr_eq(f, font))
        {
            self.codes = [0; 4];
            self.tested = [0; 4];
            self.font = Some(font.clone());
            self.linear = linear;
        }
        true
    }
}

pub(crate) fn append_text_string<'a>(
    ctx: &mut Context<'a>,
    device: &impl Device<'a>,
    tiny: &mut EmptyGlyphs<'a>,
    resources: &Resources<'a>,
    text: &object::String<'_>,
) {
    let Some(font) = ctx.text_state().font.clone() else {
        return;
    };

    let bytes = text.as_bytes();

    let show_glyphs = matches!(font, TextStateFont::Font(_))
        || (matches!(font, TextStateFont::Fallback(_)) && bytes.is_ascii());

    let small = tiny.select(ctx, &font);
    let mut cur_idx = 0;
    while cur_idx < bytes.len() {
        let code = font.read_code(bytes, cur_idx);
        cur_idx += code.len as usize;

        let check = small && code.len == 1 && code.value < 256;
        let slot = code.value as usize / 64;
        let bit = 1u64 << (code.value % 64);
        if show_glyphs && ctx.ocg_state.is_visible() && !(check && tiny.codes[slot] & bit != 0) {
            let origin_displacement = font.origin_displacement(code);
            let glyph_id = font.map_code(code);
            let transform = ctx.text_state().full_transform()
                * Affine::scale(1.0 / UNITS_PER_EM as f64)
                * Affine::translate(origin_displacement)
                * Affine::scale_non_uniform(font.glyph_stretch(glyph_id, code), 1.0);
            let glyph = get_glyph(&font, glyph_id, code, ctx, resources);

            if check && tiny.tested[slot] & bit == 0 {
                tiny.tested[slot] |= bit;
                if let Glyph::Outline(outline) = &glyph
                    && device.empty_fill_glyph(outline, ctx.ctm() * transform)
                {
                    tiny.codes[slot] |= bit;
                }
            }
            if !check || tiny.codes[slot] & bit == 0 {
                ctx.glyph_scratch.push(PositionedGlyph { glyph, transform });
            }
        }

        ctx.text_state_mut().apply_code_advance(code);
    }
}

pub(crate) fn apply_glyph_run_adjustment(ctx: &mut Context<'_>, adjustment: f32) {
    ctx.text_state_mut().apply_adjustment(adjustment);
}

pub(crate) fn next_line(ctx: &mut Context<'_>, tx: f64, ty: f64) {
    let new_matrix = ctx.text_state_mut().text_line_matrix * Affine::translate((tx, ty));
    ctx.text_state_mut().text_line_matrix = new_matrix;
    ctx.text_state_mut().text_matrix = new_matrix;
}

pub(crate) fn show_glyph_run<'a>(ctx: &mut Context<'a>, device: &mut impl Device<'a>) {
    if ctx.glyph_scratch.is_empty() {
        return;
    }

    let render_mode = ctx.text_state().render_mode;
    let stroke_props = ctx.stroke_props().clone();
    let fill_props = ctx.draw_props(false);
    let stroke_draw_props = ctx.draw_props(true);

    let writing_mode = if ctx.text_state().font_horizontal() {
        WritingMode::Horizontal
    } else {
        WritingMode::Vertical
    };

    let clip_path = {
        let run = GlyphRun {
            glyphs: &ctx.glyph_scratch,
            writing_mode,
        };

        let clip_path = if matches!(
            render_mode,
            TextRenderingMode::Clip
                | TextRenderingMode::FillAndClip
                | TextRenderingMode::StrokeAndClip
                | TextRenderingMode::FillAndStrokeAndClip
        ) {
            let mut clip_path = BezPath::new();
            for glyph in run.glyphs() {
                clip_glyph(&mut clip_path, glyph);
            }
            Some(clip_path)
        } else {
            None
        };

        match render_mode {
            TextRenderingMode::Invisible => {
                // Invisible text still reaches the device, e.g. for text extraction.
                device.draw_glyph_run(&run, fill_props, &DrawMode::Invisible);
            }
            TextRenderingMode::Clip => {
                // TODO: Pass clipping-only text with its own draw mode, so that devices
                // can tell it apart from invisible text.
                device.draw_glyph_run(&run, fill_props, &DrawMode::Invisible);
            }
            _ if matches!(&*run.glyphs[0], Glyph::Type3(_)) => {
                device.draw_glyph_run(&run, fill_props, &DrawMode::Fill(FillRule::NonZero));
            }
            TextRenderingMode::Fill | TextRenderingMode::FillAndClip => {
                device.draw_glyph_run(&run, fill_props, &DrawMode::Fill(FillRule::NonZero));
            }
            TextRenderingMode::Stroke | TextRenderingMode::StrokeAndClip => {
                device.draw_glyph_run(&run, stroke_draw_props, &DrawMode::Stroke(stroke_props));
            }
            TextRenderingMode::FillStroke | TextRenderingMode::FillAndStrokeAndClip => {
                device.draw_glyph_run(&run, fill_props, &DrawMode::Fill(FillRule::NonZero));
                device.draw_glyph_run(&run, stroke_draw_props, &DrawMode::Stroke(stroke_props));
            }
        }

        clip_path
    };

    if let Some(clip_path) = clip_path {
        ctx.text_state_mut().clip_paths.extend(clip_path);
    }

    ctx.glyph_scratch.clear();
}

fn clip_glyph(clip_path: &mut BezPath, glyph: &PositionedGlyph<'_>) {
    match &**glyph {
        Glyph::Outline(outline_glyph) => {
            let outline = glyph.transform() * outline_glyph.outline();
            let has_outline = outline.segments().next().is_some();

            if has_outline {
                clip_path.extend(outline);
            }
        }
        Glyph::Type3(_) => {}
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum TextRenderingMode {
    #[default]
    Fill,
    Stroke,
    FillStroke,
    Invisible,
    FillAndClip,
    StrokeAndClip,
    FillAndStrokeAndClip,
    Clip,
}

// Repeated labels in plans often differ only by their origin and digits.
// Cache the exact horizontal advance, shape and ink box per resolved code.
// Only the raster display-list builder uses this path. Missing fonts, Type3,
// clipping, compound character codes and unusual transforms keep full replay.
#[derive(Default)]
pub(super) struct Labels<'a> {
    font: Option<std::rc::Rc<crate::font::Font<'a>>>,
    scale: [f64; 4],
    slots: Vec<Option<LabelGlyph>>,
}
struct LabelGlyph {
    advance: kurbo::Vec2,
    linear: Affine,
    bounds: kurbo::Rect,
    ink: Option<crate::font::OutlineGlyph>,
}
impl<'a> Labels<'a> {
    pub(super) fn draw(
        &mut self,
        ctx: &mut Context<'a>,
        device: &mut impl Device<'a>,
        op: &super::TypedInstruction<'_, '_>,
    ) -> Option<kurbo::Rect> {
        use super::TypedInstruction::{ShowText, ShowTexts};
        use crate::font::FontGlyph;
        use kurbo::{Rect, Vec2};
        let mut glyphs = std::mem::take(&mut ctx.glyph_scratch);
        let state = ctx.text_state();
        let TextStateFont::Font(font) = state.font.as_ref()? else {
            return None;
        };
        let [a, b, c, d, _, _] = state.text_matrix.as_coeffs();
        if b != 0.
            || c != 0.
            || !font.is_horizontal()
            || state.rise != 0.
            || state.char_space != 0.
            || state.word_space != 0.
            || state.horizontal_scaling != 100.
            || !matches!(state.render_mode, TextRenderingMode::Fill)
            || !ctx.ocg_state.is_visible()
            || ctx.shape_paints.is_some()
            || ctx.fill_paint().pattern.is_some()
        {
            return None;
        }
        let scale = [
            a,
            d,
            f64::from(state.font_size),
            f64::from(state.horizontal_scaling),
        ];
        if self.scale != scale
            || !self
                .font
                .as_ref()
                .is_some_and(|f| std::rc::Rc::ptr_eq(f, font))
        {
            self.font = Some(font.clone());
            self.scale = scale;
            self.slots.clear();
            self.slots.resize_with(256, || None);
        }
        let mut matrix = state.text_matrix;
        let mut bounds: Option<Rect> = None;
        glyphs.clear();
        let result = (|| {
            let mut append = |text: &object::String<'_>, matrix: &mut Affine| -> Option<()> {
                let bytes = text.as_bytes();
                for i in 0..bytes.len() {
                    let code = font.read_code(bytes, i);
                    if code.len != 1 || code.value >= 256 {
                        return None;
                    }
                    let slot = &mut self.slots[code.value as usize];
                    let cached = if let Some(g) = slot.as_ref() {
                        g
                    } else {
                        if font.origin_displacement(code) != Vec2::ZERO {
                            return None;
                        }
                        let id = font.map_code(code);
                        let FontGlyph::Outline(outline) = font.glyph(id, code) else {
                            return None;
                        };
                        let linear = state.full_transform().with_translation(Vec2::ZERO)
                            * Affine::scale(1. / UNITS_PER_EM as f64)
                            * Affine::scale_non_uniform(font.glyph_stretch(id, code), 1.);
                        let small = (ctx.ctm() * state.full_transform()).as_coeffs()[..4]
                            .iter()
                            .all(|n| n.abs() < 0.5);
                        let empty = small && device.empty_fill_glyph(&outline, ctx.ctm() * linear);
                        slot.insert(LabelGlyph {
                            advance: state.code_translation(code),
                            linear,
                            bounds: linear.transform_rect_bbox(outline.outline().control_box()),
                            ink: (!empty).then_some(outline),
                        })
                    };
                    let pos = matrix.translation();
                    let bbox = cached.bounds + pos;
                    if !bbox.is_finite() {
                        return None;
                    }
                    bounds = Some(bounds.map_or(bbox, |b| b.union(bbox)));
                    if let Some(ink) = &cached.ink {
                        glyphs.push(PositionedGlyph {
                            glyph: Glyph::Outline(ink.clone()),
                            transform: cached.linear.with_translation(pos),
                        });
                    }
                    *matrix *= Affine::translate(cached.advance);
                }
                Some(())
            };
            match op {
                ShowText(t) => append(t.0, &mut matrix)?,
                ShowTexts(t) => {
                    for item in t.0.iter::<object::Object<'_>>() {
                        match item {
                            object::Object::String(s) => append(&s, &mut matrix)?,
                            object::Object::Number(n) => {
                                matrix *= Affine::translate((
                                    f64::from(-n.as_f32() / UNITS_PER_EM * state.font_size),
                                    0.,
                                ))
                            }
                            _ => return None,
                        }
                    }
                }
                _ => return None,
            }
            bounds
        })();
        ctx.glyph_scratch = glyphs;
        let bounds = result?;
        ctx.text_state_mut().text_matrix = matrix;
        show_glyph_run(ctx, device);
        Some(bounds)
    }
}
