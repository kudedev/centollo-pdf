// Modified for Centollo PDF. See vendor/README.md for the changes to Hayro 0.10.0.
//! Reading the pages of a PDF document.

use crate::content::{TypedIter, UntypedIter};
use crate::object::Array;
use crate::object::Dict;
use crate::object::Name;
use crate::object::Rect;
use crate::object::Stream;
use crate::object::array::ArrayIter;
use crate::object::dict::keys::*;
use crate::object::{MaybeRef, Object};
use crate::reader::ReaderContext;
use crate::sync::{Arc, FxHashSet, OnceLock};
use crate::transform::Transform;
use crate::util::FloatExt;
use crate::xref::XRef;
#[cfg(feature = "unsafe")]
use crate::xref::hints::{Hint, Hints};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Deref;

#[derive(Debug, Clone)]
struct PagesContext<'a> {
    media_box: Option<Rect>,
    crop_box: Option<Rect>,
    rotate: Option<i32>,
    resources: Arc<Resources<'a>>,
}

impl PagesContext<'_> {
    fn new() -> Self {
        Self {
            media_box: None,
            crop_box: None,
            rotate: None,
            resources: Arc::new(Resources::new(Dict::empty())),
        }
    }
}

/// A structure holding the pages of a PDF document.
pub struct Pages<'a> {
    pages: Vec<Page<'a>>,
    xref: &'a XRef,
}

impl<'a> Pages<'a> {
    pub(crate) fn new(
        pages_dict: &Dict<'a>,
        ctx: &ReaderContext<'a>,
        xref: &'a XRef,
        limit: usize,
        first: &mut dyn FnMut(&Page<'_>),
    ) -> Option<Self> {
        let mut pages = vec![];
        let pages_ctx = PagesContext::new();
        resolve_pages(pages_dict, &mut pages, pages_ctx, ctx, limit, first)?;

        Some(Self { pages, xref })
    }

    pub(crate) fn new_brute_force(
        ctx: &ReaderContext<'a>,
        xref: &'a XRef,
        limit: usize,
    ) -> Option<Self> {
        let mut pages = vec![];

        for object in xref.objects() {
            if let Some(dict) = object.into_dict()
                && let Some(page) = Page::new(&dict, &PagesContext::new(), ctx, true, None)
            {
                pages.push(page);
                if pages.len() > limit {
                    break;
                }
            }
        }

        if pages.is_empty() {
            return None;
        }

        Some(Self { pages, xref })
    }

    /// Return the xref table (of the document the pages belong to).
    pub fn xref(&self) -> &'a XRef {
        self.xref
    }
}

impl<'a> Deref for Pages<'a> {
    type Target = [Page<'a>];

    fn deref(&self) -> &Self::Target {
        &self.pages
    }
}

struct PageTreeFrame<'a> {
    kids: Kids<'a>,
    ctx: PagesContext<'a>,
}

enum Kids<'a> {
    Parsed(ArrayIter<'a>),
    #[cfg(feature = "unsafe")]
    Linked(core::ops::Range<u32>),
    #[cfg(feature = "unsafe")]
    Pair(core::array::IntoIter<u32, 2>),
}
impl Kids<'_> {
    fn exhausted(&mut self) -> bool {
        match self {
            Self::Parsed(it) => it.exhausted(),
            #[cfg(feature = "unsafe")]
            Self::Linked(range) => range.start >= range.end,
            #[cfg(feature = "unsafe")]
            Self::Pair(it) => it.len() == 0,
        }
    }
}

impl<'a> PageTreeFrame<'a> {
    fn new(dict: &Dict<'a>, mut ctx: PagesContext<'a>) -> Option<Self> {
        ctx.media_box = dict.get::<Rect>(MEDIA_BOX).or(ctx.media_box);
        ctx.crop_box = dict.get::<Rect>(CROP_BOX).or(ctx.crop_box);
        ctx.rotate = dict.get::<i32>(ROTATE).or(ctx.rotate);
        if let Some(resources) = dict.get::<Dict<'a>>(RESOURCES) {
            ctx.resources = Arc::new(Resources::new(resources));
        }

        Some(Self {
            kids: Kids::Parsed(dict.get::<Array<'a>>(KIDS)?.raw_iter()),
            ctx,
        })
    }
}

fn resolve_pages<'a>(
    pages_dict: &Dict<'a>,
    entries: &mut Vec<Page<'a>>,
    ctx: PagesContext<'a>,
    reader_ctx: &ReaderContext<'a>,
    limit: usize,
    first: &mut dyn FnMut(&Page<'_>),
) -> Option<()> {
    let progressive = pages_dict.get::<u32>(b"Count").is_some_and(|n| n >= 4096);
    let mut walk = Walk::new(pages_dict, ctx, reader_ctx.clone())?;
    if let Some(page) = walk.next() {
        if entries.is_empty() && progressive && limit > 0 {
            first(&page);
        }
        entries.push(page);
    }
    if !entries.is_empty() && limit > 0 {
        if pages_dict.get::<u32>(b"Count").is_some_and(|n| n >= 65536) && limit >= 65536 {
            walk.accelerate();
        }
        entries.extend(walk.take(limit));
    }
    Some(())
}

struct Visited {
    bits: Vec<u64>,
    sparse: FxHashSet<crate::object::ObjectIdentifier>,
}
impl Visited {
    fn visit(&mut self, id: crate::object::ObjectIdentifier) -> bool {
        if id.gen_number == 0
            && let Some(word) = self.bits.get_mut(id.obj_number as usize / 64)
        {
            let bit = 1u64 << (id.obj_number % 64);
            let fresh = *word & bit == 0;
            *word |= bit;
            fresh
        } else {
            self.sparse.insert(id)
        }
    }
}

// A long jump still walks every real link. Leaves with fully validated
// hints need only their reference and optional MediaBox until requested.
// One inherited context covers a contiguous run of such leaves.
#[cfg(feature = "unsafe")]
struct PendingRun<'a> {
    start: usize,
    ctx: PagesContext<'a>,
    leaves: Vec<(crate::object::ObjRef, Option<u32>)>,
}

#[cfg(feature = "unsafe")]
impl<'a> PendingRun<'a> {
    fn accepts(&self, index: usize, ctx: &PagesContext<'a>) -> bool {
        let bits = |r: Rect| [r.x0, r.y0, r.x1, r.y1].map(f64::to_bits);
        self.start + self.leaves.len() == index
            && self.ctx.rotate == ctx.rotate
            && Arc::ptr_eq(&self.ctx.resources, &ctx.resources)
            && self.ctx.media_box.map(bits) == ctx.media_box.map(bits)
            && self.ctx.crop_box.map(bits) == ctx.crop_box.map(bits)
    }
}

// Both the editing traversal and the on-demand cursor share inheritance,
// duplicate handling and the iterative stack for deeply nested page trees.
struct Walk<'a> {
    stack: Vec<PageTreeFrame<'a>>,
    seen: Visited,
    reader: ReaderContext<'a>,
    defer: bool,
    #[cfg(feature = "unsafe")]
    hints: Option<Hints>,
    #[cfg(feature = "unsafe")]
    pending: Vec<PendingRun<'a>>,
    index: usize,
}
impl<'a> Walk<'a> {
    fn accelerate(&mut self) {
        #[cfg(feature = "unsafe")]
        if self.hints.is_none() && self.defer {
            self.hints = Some(Hints::build(self.reader.xref()).unwrap_or_default());
        }
    }

    fn new(root: &Dict<'a>, ctx: PagesContext<'a>, reader: ReaderContext<'a>) -> Option<Self> {
        let count = reader.xref().len();
        let words = if count >= 4096 {
            count.min(16 * 1024 * 1024).div_ceil(64)
        } else {
            0
        };
        let mut seen = Visited {
            bits: vec![0; words],
            sparse: FxHashSet::default(),
        };
        if let Some(id) = root.obj_id() {
            seen.visit(id);
        }
        Some(Self {
            stack: vec![PageTreeFrame::new(root, ctx)?],
            seen,
            reader,
            defer: count >= 32768,
            #[cfg(feature = "unsafe")]
            hints: None,
            #[cfg(feature = "unsafe")]
            pending: Vec::new(),
            index: 0,
        })
    }
}
impl<'a> Iterator for Walk<'a> {
    type Item = Page<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        self.advance(0)
    }
}

impl<'a> Walk<'a> {
    #[cfg(feature = "unsafe")]
    fn materialize(&self, number: usize) -> Option<Page<'a>> {
        let end = self.pending.partition_point(|run| run.start <= number);
        let run = self.pending.get(end.checked_sub(1)?)?;
        let &(id, size) = run.leaves.get(number - run.start)?;
        let mut ctx = run.ctx.clone();
        if let Some(i) = size {
            ctx.media_box = Some(self.hints.as_ref()?.boxes[i as usize]);
        }
        Page::new(&Dict::empty(), &ctx, &self.reader, false, Some(id.into()))
    }

    fn advance(&mut self, _until: usize) -> Option<Page<'a>> {
        let stack = &mut self.stack;
        let reader_ctx = &self.reader;
        while let Some(frame) = stack.last_mut() {
            let kid = match &mut frame.kids {
                Kids::Parsed(it) => it.next(),
                #[cfg(feature = "unsafe")]
                Kids::Pair(it) => it
                    .next()
                    .map(|n| MaybeRef::Ref(crate::object::ObjRef::new(n, 0))),
                #[cfg(feature = "unsafe")]
                Kids::Linked(range) => range
                    .next()
                    .map(|n| MaybeRef::Ref(self.hints.as_ref().unwrap().kids[n as usize])),
            };
            let Some(kid) = kid else {
                stack.pop();

                continue;
            };

            let mut deferred = None;
            let dict = match kid {
                MaybeRef::Ref(id) => {
                    if !self.seen.visit(id.into()) {
                        continue;
                    }

                    #[cfg(feature = "unsafe")]
                    if let Some(hints) = &self.hints
                        && let Some(hint) = hints.lookup(id)
                    {
                        match hint {
                            Hint::Unknown => {}
                            Hint::Pair(a, b) => {
                                let kids = Kids::Pair([*a, *b].into_iter());
                                if frame.kids.exhausted() {
                                    frame.kids = kids;
                                } else {
                                    let ctx = frame.ctx.clone();
                                    stack.push(PageTreeFrame { kids, ctx });
                                }
                                continue;
                            }
                            Hint::Branch(range, attr) => {
                                let kids = Kids::Linked(range.clone());
                                let apply = |ctx: &mut PagesContext<'_>| {
                                    if let Some(i) = attr {
                                        let (media, rotate) = hints.overrides[i.get() as usize - 1];
                                        ctx.media_box = media.or(ctx.media_box);
                                        ctx.rotate = rotate.or(ctx.rotate);
                                    }
                                };
                                if frame.kids.exhausted() {
                                    frame.kids = kids;
                                    apply(&mut frame.ctx);
                                } else {
                                    let mut ctx = frame.ctx.clone();
                                    apply(&mut ctx);
                                    stack.push(PageTreeFrame { kids, ctx });
                                }
                                continue;
                            }
                            Hint::Leaf | Hint::Sized(_) => {
                                // Limit run overhead on documents that change
                                // resources at every branch. The regular page
                                // storage remains available after the limit.
                                if self.index < _until && self.pending.len() < 4096 {
                                    if !self
                                        .pending
                                        .last()
                                        .is_some_and(|run| run.accepts(self.index, &frame.ctx))
                                    {
                                        self.pending.push(PendingRun {
                                            start: self.index,
                                            ctx: frame.ctx.clone(),
                                            leaves: Vec::new(),
                                        });
                                    }
                                    let size = if let Hint::Sized(i) = hint {
                                        Some(*i)
                                    } else {
                                        None
                                    };
                                    self.pending.last_mut()?.leaves.push((id, size));
                                    self.index += 1;
                                    continue;
                                }
                                let previous = frame.ctx.media_box;
                                if let Hint::Sized(i) = hint {
                                    frame.ctx.media_box = Some(hints.boxes[*i as usize]);
                                }
                                self.index += 1;
                                let page = Page::new(
                                    &Dict::empty(),
                                    &frame.ctx,
                                    reader_ctx,
                                    false,
                                    Some(id.into()),
                                );
                                frame.ctx.media_box = previous;
                                return page;
                            }
                        }
                    }
                    // For large trees keep geometry and inherited resources, but
                    // materialize the full leaf dictionary on demand.
                    if self.defer && self.index > 0 {
                        deferred = Some(id.into());
                    }
                    reader_ctx
                        .xref()
                        .get_with::<Dict<'a>>(id.into(), reader_ctx)
                }
                MaybeRef::NotRef(object) => object.into_dict(),
            };

            let Some(dict) = dict else {
                continue;
            };

            match dict.get::<Name<'_>>(TYPE).as_deref() {
                Some(PAGES) => {
                    if let Some(child) = PageTreeFrame::new(&dict, frame.ctx.clone()) {
                        // A chain of last children can be arbitrarily deep. Its
                        // ancestors have no more siblings to visit.
                        if frame.kids.exhausted() {
                            *frame = child;
                        } else {
                            stack.push(child);
                        }
                    }
                }
                // Lenient: treat a missing or unknown `Type` as a page (corpus 0083781).
                _ => {
                    if let Some(page) = Page::new(&dict, &frame.ctx, reader_ctx, false, deferred) {
                        self.index += 1;
                        return Some(page);
                    }
                }
            }
        }
        None
    }
}

const CHUNK: usize = 256;
type PageChunk<'a> = core::cell::OnceCell<Box<[core::cell::OnceCell<Page<'a>>]>>;
/// Read-only, forward cursor with stable storage for resolved pages.
/// Later leaves remain unresolved. Long walks may prefetch compact links.
pub struct PageIndex<'a> {
    chunks: Vec<PageChunk<'a>>,
    walk: core::cell::RefCell<Walk<'a>>,
    count: usize,
    invalid: core::cell::Cell<bool>,
}

impl<'a> PageIndex<'a> {
    pub(crate) fn new(xref: &'a XRef, root: &Dict<'a>, count: usize) -> Option<Self> {
        let walk = Walk::new(root, PagesContext::new(), ReaderContext::new(xref, false))?;
        let chunks = (0..count.div_ceil(CHUNK))
            .map(|_| PageChunk::new())
            .collect();
        Some(Self {
            chunks,
            walk: core::cell::RefCell::new(walk),
            count,
            invalid: false.into(),
        })
    }
    /// Provisional size declared at the root. The actual leaves are checked
    /// as they are reached, never skipping a branch based on a child Count.
    pub fn declared_count(&self) -> usize {
        self.count
    }
    /// Number of actual leaves reached by this cursor.
    pub fn resolved(&self) -> usize {
        self.walk.borrow().index
    }

    fn slot(&self, number: usize) -> &core::cell::OnceCell<Page<'a>> {
        let chunk = self.chunks[number / CHUNK]
            .get_or_init(|| (0..CHUNK).map(|_| core::cell::OnceCell::new()).collect());
        &chunk[number % CHUNK]
    }

    /// Resolve a page and its predecessors once. Refuse a missing or surplus
    /// leaf at the boundary rather than exposing it with a wrong ordinal.
    pub fn get(&self, number: usize) -> Option<&Page<'a>> {
        if number >= self.count || self.invalid.get() {
            return None;
        }
        let mut walk = self.walk.borrow_mut();
        if number >= 65536 {
            walk.accelerate();
        }
        while walk.index <= number {
            let Some(page) = walk.advance(number) else {
                self.invalid.set(true);
                return None;
            };
            self.slot(walk.index - 1).set(page).ok()?;
            if walk.index == self.count && walk.next().is_some() {
                self.invalid.set(true);
                return None;
            }
        }
        let slot = self.slot(number);
        #[cfg(feature = "unsafe")]
        if slot.get().is_none() {
            slot.set(walk.materialize(number)?).ok()?;
        }
        slot.get()
    }
}

/// The rotation of the page.
#[derive(Debug, Copy, Clone)]
pub enum Rotation {
    /// No rotation.
    None,
    /// A rotation of 90 degrees.
    Horizontal,
    /// A rotation of 180 degrees.
    Flipped,
    /// A rotation of 270 degrees.
    FlippedHorizontal,
}

/// A PDF page.
pub struct Page<'a> {
    inner: Option<Dict<'a>>,
    id: Option<crate::object::ObjectIdentifier>,
    media_box: Rect,
    crop_box: Rect,
    rotation: Rotation,
    page_streams: OnceLock<Option<Box<[u8]>>>,
    resources: Arc<Resources<'a>>,
    ctx: ReaderContext<'a>,
}

impl<'a> Page<'a> {
    fn new(
        dict: &Dict<'a>,
        ctx: &PagesContext<'a>,
        reader_ctx: &ReaderContext<'a>,
        brute_force: bool,
        id: Option<crate::object::ObjectIdentifier>,
    ) -> Option<Self> {
        if brute_force && !dict.contains_key(CONTENTS) {
            return None;
        }

        let media_box = dict.get::<Rect>(MEDIA_BOX).or(ctx.media_box).unwrap_or(A4);

        let crop_box = dict
            .get::<Rect>(CROP_BOX)
            .or(ctx.crop_box)
            .unwrap_or(media_box);

        let rotation = match dict
            .get::<i32>(ROTATE)
            .or(ctx.rotate)
            .unwrap_or(0)
            .rem_euclid(360)
        {
            0 => Rotation::None,
            90 => Rotation::Horizontal,
            180 => Rotation::Flipped,
            270 => Rotation::FlippedHorizontal,
            _ => Rotation::None,
        };

        // Parse inherited resource dictionaries once per branch, not per leaf.
        let resources = dict
            .get::<Dict<'a>>(RESOURCES)
            .map(|r| Arc::new(Resources::new(r)))
            .unwrap_or_else(|| ctx.resources.clone());

        let inner = id.is_none().then(|| dict.clone());
        Some(Self {
            inner,
            id,
            media_box,
            crop_box,
            rotation,
            page_streams: OnceLock::new(),
            resources,
            ctx: reader_ctx.clone(),
        })
    }

    fn operations_impl(&self) -> Option<UntypedIter<'_>> {
        let stream = self.page_stream()?;
        let iter = UntypedIter::new(stream);

        Some(iter)
    }

    /// Return the decoded content stream of the page.
    pub fn page_stream(&self) -> Option<&[u8]> {
        self.page_streams
            .get_or_init(|| {
                let dict = self.raw();
                let mut collected = vec![];
                if let Some(stream) = dict.get::<Stream<'_>>(CONTENTS) {
                    stream.append_data_to(&mut collected).ok()?;
                    Some(collected)
                } else if let Some(array) = dict.get::<Array<'_>>(CONTENTS) {
                    for stream in array.filter_iter::<Stream<'_>>() {
                        if stream.append_data_to(&mut collected).is_ok() {
                            // Streams must have at least one whitespace in-between.
                            collected.push(b' ');
                        }
                    }
                    Some(collected)
                } else {
                    None
                }
                .map(Vec::into_boxed_slice)
            })
            .as_deref()
    }

    /// Get the resources of the page.
    pub fn resources(&self) -> &Resources<'a> {
        &self.resources
    }

    /// Get the media box of the page.
    pub fn media_box(&self) -> Rect {
        self.media_box
    }

    /// Get the rotation of the page.
    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// Get the crop box of the page.
    pub fn crop_box(&self) -> Rect {
        self.crop_box
    }

    /// Return the intersection of crop box and media box.
    pub fn intersected_crop_box(&self) -> Rect {
        self.crop_box().intersect(self.media_box())
    }

    /// Return the dimensions of the intersected crop box, or A4 for zero-area pages.
    pub fn base_dimensions(&self) -> (f32, f32) {
        let crop_box = self.intersected_crop_box();

        if (crop_box.width() as f32).is_nearly_zero() || (crop_box.height() as f32).is_nearly_zero()
        {
            (A4.width() as f32, A4.height() as f32)
        } else {
            (
                crop_box.width().max(1.0) as f32,
                crop_box.height().max(1.0) as f32,
            )
        }
    }

    /// Return the rotated width and height of the page.
    pub fn render_dimensions(&self) -> (f32, f32) {
        let (mut base_width, mut base_height) = self.base_dimensions();

        if matches!(
            self.rotation(),
            Rotation::Horizontal | Rotation::FlippedHorizontal
        ) {
            core::mem::swap(&mut base_width, &mut base_height);
        }

        (base_width, base_height)
    }

    /// Return an untyped iterator over the operators of the page's content stream.
    pub fn operations(&self) -> UntypedIter<'_> {
        self.operations_impl().unwrap_or(UntypedIter::empty())
    }

    /// Return an owned handle. Resolve indirect leaves of large trees on
    /// demand without retaining a dictionary per page in memory.
    pub fn raw(&self) -> Dict<'a> {
        self.inner
            .clone()
            .or_else(|| self.ctx.xref().get_with(self.id?, &self.ctx))
            .unwrap_or_default()
    }

    /// Get the xref table (of the document the page belongs to).
    pub fn xref(&self) -> &'a XRef {
        self.ctx.xref()
    }

    /// Return a typed iterator over the operators of the page's content stream.
    pub fn typed_operations(&self) -> TypedIter<'_> {
        TypedIter::from_untyped(self.operations())
    }

    /// Return the initial transform for rendering the page.
    pub fn initial_transform(&self, invert_y: bool) -> Transform {
        let crop_box = self.intersected_crop_box();
        let (_, base_height) = self.base_dimensions();
        let (width, height) = self.render_dimensions();

        let horizontal_t = Transform::ROTATE_CW_90 * Transform::translate((0.0, -width as f64));
        let flipped_horizontal_t =
            Transform::translate((0.0, height as f64)) * Transform::ROTATE_CCW_90;

        let rotation_transform = match self.rotation() {
            Rotation::None => Transform::IDENTITY,
            Rotation::Horizontal => {
                if invert_y {
                    horizontal_t
                } else {
                    flipped_horizontal_t
                }
            }
            Rotation::Flipped => {
                Transform::scale(-1.0) * Transform::translate((-width as f64, -height as f64))
            }
            Rotation::FlippedHorizontal => {
                if invert_y {
                    flipped_horizontal_t
                } else {
                    horizontal_t
                }
            }
        };

        let inversion_transform = if invert_y {
            Transform::new([1.0, 0.0, 0.0, -1.0, 0.0, base_height as f64])
        } else {
            Transform::IDENTITY
        };

        rotation_transform
            * inversion_transform
            * Transform::translate((-crop_box.x0, -crop_box.y0))
    }
}

/// A structure keeping track of the resources of a page.
#[derive(Clone, Debug)]
pub struct Resources<'a> {
    /// The raw dictionary of external graphics states.
    pub ext_g_states: Dict<'a>,
    /// The raw dictionary of fonts.
    pub fonts: Dict<'a>,
    /// The raw dictionary of properties.
    pub properties: Dict<'a>,
    /// The raw dictionary of color spaces.
    pub color_spaces: Dict<'a>,
    /// The raw dictionary of x objects.
    pub x_objects: Dict<'a>,
    /// The raw dictionary of patterns.
    pub patterns: Dict<'a>,
    /// The raw dictionary of shadings.
    pub shadings: Dict<'a>,
}

impl<'a> Resources<'a> {
    /// Create a new `Resources` object.
    pub fn new(resources: Dict<'a>) -> Self {
        let ext_g_states = resources.get::<Dict<'_>>(EXT_G_STATE).unwrap_or_default();
        let fonts = resources.get::<Dict<'_>>(FONT).unwrap_or_default();
        let color_spaces = resources.get::<Dict<'_>>(COLORSPACE).unwrap_or_default();
        let x_objects = resources.get::<Dict<'_>>(XOBJECT).unwrap_or_default();
        let patterns = resources.get::<Dict<'_>>(PATTERN).unwrap_or_default();
        let shadings = resources.get::<Dict<'_>>(SHADING).unwrap_or_default();
        let properties = resources.get::<Dict<'_>>(PROPERTIES).unwrap_or_default();

        Self {
            ext_g_states,
            fonts,
            color_spaces,
            properties,
            x_objects,
            patterns,
            shadings,
        }
    }

    /// Get an external graphics state by name.
    pub fn get_ext_g_state(&self, name: &Name<'_>) -> Option<Dict<'a>> {
        self.ext_g_states.get(name)
    }

    /// Get a color space by name.
    pub fn get_color_space(&self, name: &Name<'_>) -> Option<Object<'a>> {
        self.color_spaces.get(name)
    }

    /// Get a font by name.
    pub fn get_font(&self, name: &Name<'_>) -> Option<Dict<'a>> {
        self.fonts.get(name)
    }

    /// Get a pattern by name.
    pub fn get_pattern(&self, name: &Name<'_>) -> Option<Object<'a>> {
        self.patterns.get(name)
    }

    /// Get an x object by name.
    pub fn get_x_object(&self, name: &Name<'_>) -> Option<Stream<'a>> {
        self.x_objects.get(name)
    }

    /// Get a shading by name.
    pub fn get_shading(&self, name: &Name<'_>) -> Option<Object<'a>> {
        self.shadings.get(name)
    }
}

const POINTS_PER_INCH: f64 = 72.0;
const POINTS_PER_MM: f64 = 1.0 / (10.0 * 2.54) * POINTS_PER_INCH;

/// The dimension of an A4 page.
pub const A4: Rect = Rect {
    x0: 0.0,
    y0: 0.0,
    x1: 210.0 * POINTS_PER_MM,
    y1: 297.0 * POINTS_PER_MM,
};

pub(crate) mod cached {
    use crate::page::Pages;
    use crate::reader::ReaderContext;
    use crate::xref::XRef;
    use core::ops::Deref;

    // Keep in sync with the `sync` module.
    #[cfg(feature = "std")]
    pub(crate) use std::sync::Arc;

    #[cfg(not(feature = "std"))]
    pub(crate) use alloc::rc::Rc as Arc;

    pub(crate) struct CachedPages {
        pages: Pages<'static>,
        // Must come after `pages`, which borrows from it.
        _xref: Arc<XRef>,
    }

    impl CachedPages {
        pub(crate) fn new(
            xref: Arc<XRef>,
            limit: usize,
            first: &mut dyn FnMut(&super::Page<'_>),
        ) -> Result<Self, crate::LoadPdfError> {
            use crate::{LoadPdfError, object::Dict};
            // SAFETY:
            // - The XRef's location is stable in memory:
            //   - We wrapped it in a `Arc` (or `Rc` in `no_std`), which implements `StableDeref`.
            //   - The struct owns the `Arc`, ensuring that the inner value is not dropped during the whole
            //     duration.
            // - The internal 'static lifetime is not leaked because its rewritten
            //   to the self-lifetime in `pages()`.
            let xref_reference: &'static XRef = unsafe { core::mem::transmute(xref.deref()) };

            let ctx = ReaderContext::new(xref_reference, false);
            let root = xref_reference.get_with::<Dict<'_>>(xref.trailer_data().pages_ref, &ctx);
            if limit != usize::MAX
                && root
                    .as_ref()
                    .and_then(|p| p.get::<u32>(b"Count"))
                    .is_some_and(|count| count as usize > limit)
            {
                return Err(LoadPdfError::PageLimit);
            }
            // Never rely on Count alone. A repaired or malformed tree can omit it
            // or under-report it. Keep at most one entry beyond the limit.
            let pages = root
                .and_then(|p| Pages::new(&p, &ctx, xref_reference, limit, first))
                .or_else(|| Pages::new_brute_force(&ctx, xref_reference, limit))
                .ok_or(LoadPdfError::Invalid)?;
            if pages.len() > limit {
                return Err(LoadPdfError::PageLimit);
            }
            Ok(Self { pages, _xref: xref })
        }

        pub(crate) fn get(&self) -> &Pages<'_> {
            &self.pages
        }
    }
}

#[cfg(all(test, feature = "unsafe"))]
mod pending_tests {
    use super::*;

    #[test]
    fn delayed_pages_keep_rotation_resources_and_local_media() {
        let ctx = PagesContext {
            rotate: Some(90),
            media_box: Some(Rect::new(0., 0., 300., 200.)),
            ..PagesContext::new()
        };
        let mut hints = Hints::default();
        hints.boxes.push(Rect::new(0., 0., 50., 100.));
        let run = PendingRun {
            start: 17,
            ctx: ctx.clone(),
            leaves: vec![
                (crate::object::ObjRef::new(9, 0), None),
                (crate::object::ObjRef::new(42, 0), Some(0)),
            ],
        };
        assert!(run.accepts(19, &ctx));
        assert!(!run.accepts(20, &ctx));
        assert!(!run.accepts(
            19,
            &PagesContext {
                rotate: None,
                ..ctx.clone()
            }
        ));
        let walk = Walk {
            stack: Vec::new(),
            seen: Visited {
                bits: Vec::new(),
                sparse: FxHashSet::default(),
            },
            reader: ReaderContext::new(XRef::dummy(), false),
            defer: true,
            hints: Some(hints),
            pending: vec![run],
            index: 19,
        };
        assert!(walk.materialize(16).is_none());
        assert!(walk.materialize(19).is_none());
        let local = walk.materialize(18).unwrap();
        assert_eq!(local.render_dimensions(), (100., 50.));
        let inherited = walk.materialize(17).unwrap();
        assert_eq!(inherited.render_dimensions(), (200., 300.));
        assert!(core::ptr::eq(inherited.resources(), local.resources()));
    }
}
