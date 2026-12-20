// Added for Centollo PDF. See vendor/README.md.
//! A small display list of independent ranges of a flat content stream.
//! Keep PDF order even for overlapping primitives. The original interpreter
//! executes visible ranges and all commands with state or clipping effects.
use super::{Context, TypedInstruction};
use kurbo::{Rect, Shape};
use std::ops::Range;

const GROUP: usize = 32;
const MAX_SPANS: usize = 65536;
const STROKE_CHUNK: usize = 16384;

struct Span {
    bytes: Range<usize>,
    bounds: Rect,
}

/// Bounded, ordered two-level bounding-box tree for one large page.
#[derive(Default)]
pub struct DisplayList<'a> {
    stream: &'a [u8],
    leaves: Vec<Span>,
    groups: Vec<Rect>,
}

impl<'a> DisplayList<'a> {
    pub(super) fn plan(
        &mut self,
        data: &'a [u8],
        ctx: &Context<'_>,
    ) -> (Option<Recorder>, Vec<Range<usize>>) {
        if data.len() < 1024 * 1024 {
            return (None, Vec::new());
        }
        if !std::ptr::eq(data, self.stream) {
            self.stream = data;
            self.leaves.clear();
            self.groups.clear();
            return (Some(Recorder::default()), Vec::new());
        }
        let transform = ctx.ctm();
        if transform.determinant().abs() < 1e-14 {
            return (None, Vec::new());
        }
        let visible = transform
            .inverse()
            .transform_rect_bbox(ctx.bbox().inflate(16., 16.));
        if !visible.is_finite() {
            return (None, Vec::new());
        }
        let mut skip: Vec<Range<usize>> = Vec::new();
        for (bounds, group) in self.groups.iter().zip(self.leaves.chunks(GROUP)) {
            let test = bounds.overlaps(visible);
            for span in group {
                if test && span.bounds.overlaps(visible) {
                    continue;
                }
                if let Some(last) = skip.last_mut()
                    && last.end == span.bytes.start
                {
                    last.end = span.bytes.end;
                } else {
                    skip.push(span.bytes.clone());
                }
            }
        }
        (None, skip)
    }

    pub(super) fn finish(&mut self, record: Recorder) {
        self.leaves = record.saved;
        self.groups.extend(
            self.leaves
                .chunks(GROUP)
                .map(|g| g.iter().fold(g[0].bounds, |b, s| b.union(s.bounds))),
        );
    }
}

#[derive(Default)]
pub(super) struct Recorder {
    saved: Vec<Span>,
    pending: Vec<Span>,
    path: Option<(usize, usize)>,
    fills: Option<(usize, Rect, usize)>,
    color: Option<usize>,
    stopped: bool,
    label: Option<(usize, Label)>,
    labels: Option<(usize, Rect, usize)>,
}

#[derive(Clone, Copy)]
enum Label {
    Begin,
    Font,
    Positioned,
    Painted(Rect),
}

impl Recorder {
    pub(super) fn label_ready(&self) -> bool {
        matches!(self.label, Some((_, Label::Positioned))) && !self.stopped
    }
    pub(super) fn label_bounds(&mut self, bounds: Rect) {
        if let Some((_, stage)) = &mut self.label {
            *stage = Label::Painted(bounds);
        }
    }
    pub(super) fn reset_labels(&mut self) {
        self.label = None;
        self.labels = None;
    }

    // Only skip complete runs of self-contained labels. The following
    // BT and Tf must overwrite the two pieces of state changed by the run.
    fn track_labels(&mut self, at: usize, op: &TypedInstruction<'_, '_>) {
        use TypedInstruction::*;
        match (self.label, op) {
            (None, BeginText(_)) => self.label = Some((at, Label::Begin)),
            (Some((start, Label::Begin)), TextFont(_)) => {
                if let Some((first, bounds, count)) = self.labels
                    && count >= 64
                {
                    self.saved.push(Span {
                        bytes: first..start,
                        bounds,
                    });
                    self.labels = None;
                }
                self.label = Some((start, Label::Font));
            }
            (Some((start, Label::Font)), SetTextMatrix(_) | NextLine(_)) => {
                self.label = Some((start, Label::Positioned))
            }
            (Some((_, Label::Positioned)), ShowText(_) | ShowTexts(_)) => {}
            (Some((start, Label::Painted(bounds))), EndText(_)) => {
                let entry = self.labels.get_or_insert((start, bounds, 0));
                entry.1 = entry.1.union(bounds);
                entry.2 += 1;
                self.label = None;
            }
            _ => self.reset_labels(),
        }
    }

    pub(super) fn observe(&mut self, at: usize, op: &TypedInstruction<'_, '_>, ctx: &Context<'_>) {
        use TypedInstruction::*;
        if self.stopped {
            return;
        }
        if self.saved.len() + self.pending.len() >= MAX_SPANS {
            self.stopped = true;
            return;
        }
        let path = ctx.path();
        if self.label.is_some() || self.labels.is_some() || matches!(op, BeginText(_)) {
            self.track_labels(at, op);
        }
        match op {
            NonStrokeColorDeviceRgb(_) | NonStrokeColorDeviceGray(_) | ColorSpaceNonStroke(_)
                if path.is_empty() =>
            {
                // Only omit a fill colour when the following command supplies
                // another absolute colour, even across a skipped group.
                if let Some((start, bounds, count)) = self.fills
                    && count >= GROUP
                {
                    self.saved.push(Span {
                        bytes: start..at,
                        bounds,
                    });
                    self.fills = None;
                }
                self.color = Some(at);
            }
            NonStrokeColor(_) | NonStrokeColorNamed(_)
                if path.is_empty() && self.color.is_some() => {}
            MoveTo(_) | RectPath(_) => {
                let n = path.elements().len();
                if n == 0 {
                    self.path = Some((at, 0));
                } else if let Some((start, base)) = self.path
                    && n - base >= STROKE_CHUNK
                {
                    // Same split as the rasterizer. Preserve the first and
                    // last chunks so draw order and join boundaries survive.
                    if base >= 2 * STROKE_CHUNK {
                        let part = &path.elements()[base..];
                        let bounds = part.bounding_box();
                        let pen = ctx.stroke_props();
                        let pad = f64::from(pen.line_width.abs() * pen.miter_limit.abs().max(2.));
                        if bounds.is_finite()
                            && pad.is_finite()
                            && pen.miter_limit <= 16.
                            && pen.dash_array.is_empty()
                        {
                            self.pending.push(Span {
                                bytes: start..at,
                                bounds: bounds.inflate(pad, pad),
                            });
                        }
                    }
                    self.path = Some((at, n));
                }
            }
            LineTo(_) | CubicTo(_) | CubicStartTo(_) | CubicEndTo(_) | ClosePath(_)
                if self.path.is_some() => {}
            FillPathNonZero(_) | FillPathEvenOdd(_) | FillPathNonZeroCompatibility(_) => {
                let bbox = path.control_box();
                if let Some(start) = self.color.take()
                    && self.path.is_some()
                    && bbox.is_finite()
                    && ctx.fill_paint().pattern.is_none()
                {
                    let item = self.fills.get_or_insert((start, bbox, 0));
                    item.1 = item.1.union(bbox);
                    item.2 += 1;
                } else {
                    self.fills = None;
                }
                self.path = None;
                self.pending.clear();
            }
            StrokePath(_) => {
                if ctx.stroke_paint().pattern.is_none() {
                    self.saved.append(&mut self.pending);
                } else {
                    self.pending.clear();
                }
                self.path = None;
                self.color = None;
                self.fills = None;
            }
            // Restrict indexing to flat drawing. Nested graphics states,
            // clipping, external objects and transformations use normal replay.
            LineWidth(_)
            | LineCap(_)
            | LineJoin(_)
            | MiterLimit(_)
            | StrokeColorDeviceRgb(_)
            | StrokeColorDeviceGray(_)
            | ColorSpaceStroke(_)
            | StrokeColor(_)
            | StrokeColorNamed(_)
            | BeginText(_)
            | EndText(_)
            | TextFont(_)
            | NextLine(_)
            | SetTextMatrix(_)
            | ShowText(_)
            | ShowTexts(_) => {
                self.pending.clear();
                self.path = None;
                self.fills = None;
                self.color = None;
            }
            _ => self.stopped = true,
        }
    }
}
