// Added for Centollo PDF. See vendor/README.md.
//! Read compact page links from independent object streams for long walks.
//! The normal walker still follows every link and checks cycles and inheritance.
//! Unsupported dictionaries, generations and filters take the ordinary path.
use super::{EntryType, Inner, ObjectStream, XRef};
use crate::object::{
    Array, Name, ObjRef, ObjectIdentifier, Rect, Stream,
    dict::{keys::*, parse_dict_with},
    indirect::IndirectObject,
};
use crate::reader::{Reader, ReaderContext, ReaderExt};
use crate::sync::{Arc, OnceLock, RwLockExt};
use core::ops::Range;

#[derive(Default, Clone)]
pub(crate) enum Hint {
    #[default]
    Unknown,
    Leaf,
    Pair(u32, u32),
    Sized(u32),
    Branch(Range<u32>, Option<core::num::NonZeroU32>),
}

#[derive(Default)]
pub(crate) struct Hints {
    repaired: Arc<OnceLock<()>>,
    nodes: Vec<Hint>,
    pub(crate) kids: Vec<ObjRef>,
    pub(crate) boxes: Vec<Rect>,
    pub(crate) overrides: Vec<(Option<Rect>, Option<i32>)>,
}

#[derive(Default)]
struct Batch {
    nodes: Vec<(u32, Hint)>,
    kids: Vec<ObjRef>,
    boxes: Vec<Rect>,
    overrides: Vec<(Option<Rect>, Option<i32>)>,
}

impl Batch {
    fn parse(&mut self, data: &[u8]) -> Option<Hint> {
        // Use the ordinary dictionary tokenizer. Never dereference another
        // object on a speculative path. Keep direct sizes and rotations.
        // Leave inherited resources, crop boxes and other keys to the reader.
        let mut kind = None;
        let mut kids = None;
        let mut media = None;
        let mut angle = None;
        parse_dict_with(
            &mut Reader::new(data),
            &ReaderContext::dummy(),
            Some(b"<<"),
            b">>",
            |key, _, value| {
                let mut r = value.clone();
                match key.as_ref() {
                    TYPE if kind.is_none() => {
                        let name = r.read_without_context::<Name<'_>>()?;
                        kind = Some(match name.as_ref() {
                            PAGES => true,
                            PAGE => false,
                            _ => return None,
                        });
                    }
                    KIDS if kids.is_none() => kids = Some(r.read_without_context::<Array<'_>>()?),
                    MEDIA_BOX if media.is_none() => {
                        // Rect::read resolves indirect coordinates. Require four
                        // direct numbers before using the dummy reader.
                        let mut a = r.clone();
                        let array = a.read_without_context::<Array<'_>>()?;
                        let mut values = array.raw_iter();
                        for _ in 0..4 {
                            if !matches!(
                                values.next()?,
                                crate::object::MaybeRef::NotRef(crate::object::Object::Number(_))
                            ) {
                                return None;
                            }
                        }
                        if !values.exhausted() {
                            return None;
                        }
                        media = Some(r.read_without_context::<Rect>()?);
                    }
                    ROTATE if angle.is_none() => {
                        if r.clone().read_without_context::<ObjRef>().is_some() {
                            return None;
                        }
                        angle = Some(r.read_without_context::<i32>()?);
                    }
                    TYPE | KIDS | MEDIA_BOX | CROP_BOX | ROTATE | RESOURCES => return None,
                    PARENT | CONTENTS | b"Count" | b"UserUnit" => {}
                    _ => return None,
                }
                Some(())
            },
        )?;
        match (kind?, kids, media) {
            (true, Some(arr), _) => {
                let start = self.kids.len();
                let mut it = arr.raw_iter();
                while !it.exhausted() {
                    if self.kids.len() >= 4096 || self.kids.len() - start >= 256 {
                        return None;
                    }
                    self.kids.push(it.next()?.as_obj_ref()?);
                }
                if media.is_none()
                    && angle.is_none()
                    && let [a, b] = &self.kids[start..]
                    && a.gen_number == 0
                    && b.gen_number == 0
                {
                    let hint = Hint::Pair(a.obj_number, b.obj_number);
                    self.kids.truncate(start);
                    return Some(hint);
                }
                let override_index = if media.is_some() || angle.is_some() {
                    self.overrides.push((media, angle));
                    core::num::NonZeroU32::new(self.overrides.len() as u32)
                } else {
                    None
                };
                Some(Hint::Branch(
                    start as u32..self.kids.len() as u32,
                    override_index,
                ))
            }
            (false, None, None) if angle.is_none() => Some(Hint::Leaf),
            (false, None, Some(rect)) if angle.is_none() => {
                self.boxes.push(rect);
                Some(Hint::Sized((self.boxes.len() - 1) as u32))
            }
            _ => None,
        }
    }

    fn decode(
        &mut self,
        bytes: &[u8],
        id: u32,
        dense: &[Option<EntryType>],
        buf: &mut [u8],
    ) -> Option<()> {
        use zlib_rs::{ReturnCode, decompress_slice};
        let object = Reader::new(bytes).read_without_context::<IndirectObject<Stream<'_>>>()?;
        if *object.id() != ObjectIdentifier::new(id, 0) {
            return None;
        }
        let stream = object.get();
        let dict = stream.dict();
        if dict.get::<Name<'_>>(TYPE).as_deref() != Some(b"ObjStm")
            || dict.get::<Name<'_>>(FILTER).as_deref() != Some(b"FlateDecode")
            || dict.get::<usize>(N)? > 8192
            || dict.get::<usize>(LENGTH)? != stream.raw_data().len()
            || [F, DP, DECODE_PARMS].iter().any(|k| dict.contains_key(k))
        {
            return None;
        }
        let (data, code) = decompress_slice(buf, &stream.raw_data(), Default::default());
        if code != ReturnCode::Ok {
            return None;
        }
        for (index, (num, range)) in ObjectStream::read_members(&stream, data)?
            .into_iter()
            .enumerate()
        {
            // Reject stale members from an older revision, including entries
            // that moved to another slot of this same stream.
            if let Some(range) = range
                && matches!(dense.get(num as usize),Some(Some(EntryType::ObjStream(s,i))) if *s==id && *i as usize==index)
                && let Some(hint) = self.parse(&data[range])
            {
                self.nodes.push((num, hint));
            }
        }
        Some(())
    }
}
impl Hints {
    pub(crate) fn lookup(&self, id: ObjRef) -> Option<&Hint> {
        // Child lists already on the stack stay valid, just like ordinary
        // arrays. Never fetch a new link from an obsolete xref table.
        if id.gen_number != 0 || self.repaired.get().is_some() {
            return None;
        }
        self.nodes.get(id.obj_number as usize)
    }

    pub(crate) fn build(xref: &XRef) -> Option<Self> {
        if crate::parallel::threads() < 2 || xref.is_encrypted() {
            return None;
        }
        let Inner::Some(inner) = &xref.0 else {
            return None;
        };
        let locked = inner.map.get();
        let dense = &locked.xref_map.dense;
        if locked.repaired.get().is_some() || dense.len() < 65536 {
            return None;
        }
        let data = inner.data.get().as_ref();
        // Leave room under the worker's address space limit for the
        // temporary batches, dense hints and the final page vector.
        if data.len() > 1536 * 1024 * 1024 {
            return None;
        }
        let mut seen = vec![false; dense.len()];
        let mut jobs = Vec::new();
        for entry in dense {
            if let Some(EntryType::ObjStream(s, _)) = *entry
                && let Some(fresh) = seen.get_mut(s as usize)
                && !*fresh
            {
                *fresh = true;
                if let Some(EntryType::Normal(pos)) = dense[s as usize] {
                    jobs.push((s, pos, Batch::default()));
                    if jobs.len() > 4096 {
                        return None;
                    }
                }
            }
        }
        if jobs.len() < 8 {
            return None;
        }
        jobs.sort_unstable_by_key(|j| j.1);
        crate::parallel::for_chunks(&mut jobs, 8, |_, part| {
            let mut buf = vec![0; 1024 * 1024];
            for (id, pos, batch) in part {
                if let Some(bytes) = data.get(*pos..) {
                    // Limit the fallback search for a damaged stream delimiter.
                    batch.decode(&bytes[..bytes.len().min(1024 * 1024)], *id, dense, &mut buf);
                }
            }
        });
        let mut hints = Self {
            repaired: locked.repaired.clone(),
            nodes: vec![Hint::Unknown; dense.len()],
            ..Self::default()
        };
        for (_, _, batch) in jobs {
            let base = hints.kids.len() as u32;
            for (id, hint) in batch.nodes {
                hints.nodes[id as usize] = match hint {
                    Hint::Branch(range, idx) => Hint::Branch(
                        range.start + base..range.end + base,
                        idx.and_then(|n| n.checked_add(hints.overrides.len() as u32)),
                    ),
                    Hint::Sized(i) => Hint::Sized(i + hints.boxes.len() as u32),
                    h => h,
                };
            }
            hints.kids.extend(batch.kids);
            hints.boxes.extend(batch.boxes);
            hints.overrides.extend(batch.overrides);
        }
        Some(hints)
    }
}
