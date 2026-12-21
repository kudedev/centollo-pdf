use super::*;
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex};

/// El proveedor debe respetar el máximo de bytes antes de reservar.
pub type Decode = fn(&Dict, &[u8], usize) -> Result<Vec<u8>>;

#[derive(Debug, Clone)]
pub struct Object {
    pub value: Value,
    pub stream: Option<Range<usize>>,
    pub source: Option<Range<usize>>,
}

#[derive(Clone, Copy, Debug, Default)]
enum Entry {
    #[default]
    Missing,
    Free,
    Plain(usize, u16),
    Packed(u32, u32),
}

// Los dos bits superiores distinguen las variantes. Una dirección admite
// 46 bits y el ordinal dentro de ObjStm, 30 (el lector admite 10^6).
#[derive(Clone, Copy, Default)]
struct Slot(u64);
impl Slot {
    fn new(entry: Entry) -> Result<Self> {
        Ok(Self(match entry {
            Entry::Missing => 0,
            Entry::Free => 1,
            Entry::Plain(offset, g) if (offset as u64) < 1 << 46 => {
                (1 << 62) | ((offset as u64) << 16) | u64::from(g)
            }
            Entry::Packed(id, i) if i < 1 << 30 => (2 << 62) | (u64::from(i) << 32) | u64::from(id),
            _ => return Err(Limit("dirección de referencia")),
        }))
    }
    fn entry(self) -> Entry {
        let v = self.0;
        match v >> 62 {
            1 => Entry::Plain(((v & ((1 << 62) - 1)) >> 16) as usize, v as u16),
            2 => Entry::Packed(v as u32, ((v >> 32) as u32) & ((1 << 30) - 1)),
            _ if v == 0 => Entry::Missing,
            _ => Entry::Free,
        }
    }
}

struct Block {
    bytes: Vec<u8>,
    offsets: Vec<(u32, usize)>,
}
impl Block {
    fn cost(&self) -> usize {
        self.bytes.len() + self.offsets.len() * std::mem::size_of::<(u32, usize)>()
    }
}

#[derive(Default)]
struct Cache {
    loads: u64,
    size: usize,
    blocks: VecDeque<(u32, Arc<Block>)>,
}
impl Cache {
    fn find(&mut self, n: u32) -> Option<Arc<Block>> {
        let at = self.blocks.iter().position(|(id, _)| *id == n)?;
        let item = self.blocks.remove(at)?;
        let v = item.1.clone();
        self.blocks.push_front(item);
        Some(v)
    }
    fn put(&mut self, n: u32, block: Arc<Block>) {
        self.loads = self.loads.saturating_add(1);
        let cost = block.cost();
        if cost > 64 << 20 {
            return;
        }
        while self.size + cost > 64 << 20 || self.blocks.len() >= 256 {
            if let Some((_, b)) = self.blocks.pop_back() {
                self.size -= b.cost()
            } else {
                break;
            }
        }
        self.size += cost;
        self.blocks.push_front((n, block))
    }
}
pub struct Index {
    pub root: Id,
    pub info: Option<Value>,
    entries: Vec<Slot>,
    decode: Decode,
    cache: Mutex<Cache>,
}
fn at(data: &[u8], pos: usize) -> Result<Cursor<'_>> {
    if pos >= data.len() {
        return Err(Invalid("desplazamiento"));
    }
    Ok(Cursor { buf: data, pos })
}
fn header(cur: &mut Cursor<'_>) -> Result<Id> {
    let id = Id(
        cur.uint()?.try_into().map_err(|_| Invalid("objeto"))?,
        cur.uint()?.try_into().map_err(|_| Invalid("generación"))?,
    );
    cur.expect(b"obj")?;
    Ok(id)
}
fn stream(cur: &mut Cursor<'_>, len: usize) -> Result<Range<usize>> {
    match cur.rest() {
        [13, 10, ..] => cur.pos += 2,
        [10 | 13, ..] => cur.pos += 1,
        _ => return Err(Invalid("inicio del flujo")),
    }
    let start = cur.pos;
    cur.pos = cur
        .pos
        .checked_add(len)
        .filter(|n| *n <= cur.buf.len())
        .ok_or(Incomplete)?;
    let end = cur.pos;
    cur.expect(b"endstream")?;
    Ok(start..end)
}

impl Index {
    pub fn open(data: &[u8], decode: Decode, limit: usize) -> Result<Self> {
        Self::open_with(data, decode, limit, |d, src, limit, _| {
            decode(d, src, limit)
        })
    }
    /// El decodificador de tablas conoce la longitud de salida declarada
    /// por W e Index. La longitud y cada entrada se vuelven a validar aquí.
    pub fn open_with(
        data: &[u8],
        decode: Decode,
        limit: usize,
        xref: impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        if !data
            .get(..data.len().min(1024))
            .unwrap_or_default()
            .windows(5)
            .any(|s| s == b"%PDF-")
        {
            return Err(Invalid("cabecera"));
        }
        let tail = &data[data.len().saturating_sub(65536)..];
        let last = tail
            .windows(9)
            .rposition(|s| s == b"startxref")
            .ok_or(Invalid("startxref"))?;
        let mut next = Some(Cursor::new(&tail[last + 9..]).uint()?);
        let mut me = Self {
            root: Id::default(),
            info: None,
            entries: vec![],
            decode,
            cache: Mutex::default(),
        };
        let mut visited = HashSet::new();
        let limit = limit.min(8_000_000);
        while let Some(off) = next {
            if visited.len() >= 1024 || !visited.insert(off) {
                return Err(Invalid("historial de referencias"));
            }
            let mut cur = at(data, off)?;
            cur.skip();
            let trailer = if cur.rest().starts_with(b"xref") {
                cur.expect(b"xref")?;
                let mut entries = Vec::new();
                loop {
                    cur.skip();
                    if cur.rest().starts_with(b"trailer") {
                        cur.expect(b"trailer")?;
                        break;
                    }
                    let start = cur.uint()?;
                    let len = cur.uint()?;
                    if start.saturating_add(len) > limit || entries.len() + len > limit {
                        return Err(Limit("referencias"));
                    }
                    for i in start..start + len {
                        let offset = cur.uint()?;
                        let generation = cur.uint()?;
                        let ent = match cur.word()? {
                            b"n" => Entry::Plain(
                                offset,
                                generation.try_into().map_err(|_| Invalid("generación"))?,
                            ),
                            b"f" => Entry::Free,
                            _ => return Err(Invalid("entrada de referencias")),
                        };
                        entries.push((i, ent))
                    }
                }
                let trailer = cur.value()?;
                if let Some(hybrid) = trailer.dict()?.opt("XRefStm") {
                    let mut extra = at(data, hybrid.uint()?)?;
                    me.xref_stream(&mut extra, limit, &xref)?;
                }
                for (i, e) in entries {
                    me.put(i, e, limit)?
                }
                trailer
            } else {
                me.xref_stream(&mut cur, limit, &xref)?
            };
            let t = trailer.dict()?;
            if t.opt("Encrypt").is_some() {
                return Err(Unsupported("cifrado"));
            }
            if me.info.is_none() {
                me.info = t.get(b"Info".as_slice()).cloned()
            }
            if me.root.0 == 0
                && let Some(v) = t.opt("Root")
            {
                me.root = v.id()?
            }
            next = t.opt("Prev").map(Value::uint).transpose()?;
        }
        if me.root.0 == 0 {
            return Err(Invalid("catálogo"));
        }
        Ok(me)
    }
    fn put(&mut self, i: usize, e: Entry, limit: usize) -> Result<()> {
        if i >= limit {
            return Err(Limit("referencias"));
        }
        if i >= self.entries.len() {
            self.entries
                .try_reserve(i + 1 - self.entries.len())
                .map_err(|_| Limit("referencias"))?;
            self.entries.resize(i + 1, Slot::default())
        }
        if matches!(self.entries[i].entry(), Entry::Missing) {
            self.entries[i] = Slot::new(e)?
        }
        Ok(())
    }
    fn xref_stream(
        &mut self,
        cur: &mut Cursor<'_>,
        limit: usize,
        decode: impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
    ) -> Result<Value> {
        header(cur)?;
        let obj = cur.value()?;
        let d = obj.dict()?;
        if d.req("Type")?.name()? != b"XRef" {
            return Err(Invalid("tabla comprimida"));
        }
        let w = d.req("W")?.array()?;
        if w.len() != 3 {
            return Err(Invalid("W"));
        }
        let widths = [w[0].uint()?, w[1].uint()?, w[2].uint()?];
        if widths.iter().any(|&v| v > 8) || widths == [0; 3] {
            return Err(Invalid("W"));
        }
        let size = d.req("Size")?.uint()?;
        if size > limit {
            return Err(Limit("referencias"));
        }
        let pairs = if let Some(index) = d.opt("Index") {
            index
                .array()?
                .iter()
                .map(Value::uint)
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![0, size]
        };
        if pairs.len() % 2 != 0 {
            return Err(Invalid("Index"));
        }
        cur.expect(b"stream")?;
        let range = stream(cur, d.req("Length")?.uint()?)?;
        let maximum = limit.saturating_mul(24).min(128 << 20);
        let stride = widths.iter().sum::<usize>();
        let expected = pairs
            .chunks_exact(2)
            .try_fold(0usize, |sum, pair| sum.checked_add(pair[1]))
            .and_then(|n| n.checked_mul(stride))
            .filter(|&n| n <= maximum)
            .ok_or(Limit("longitud de tabla"))?;
        let raw = decode(d, &cur.buf[range], maximum, expected)?;
        if raw.len() != expected {
            return Err(Invalid("longitud de tabla"));
        }
        // Tablas completas con generación de dos bytes. Leer los campos
        // contiguos una sola vez. Las actualizaciones parciales conservan
        // la precedencia de las entradas procesadas anteriormente.
        if self.entries.is_empty()
            && pairs.as_slice() == [0, size]
            && matches!(widths, [1, 6, 2] | [1, 4, 2])
        {
            self.entries
                .try_reserve_exact(size)
                .map_err(|_| Limit("referencias"))?;
            let mut append = |kind: u8, both: u64| -> Result<()> {
                let pos = both >> 16;
                self.entries.push(Slot::new(match kind {
                    0 => Entry::Free,
                    1 => Entry::Plain(
                        usize::try_from(pos).map_err(|_| Invalid("posición"))?,
                        both as u16,
                    ),
                    2 => Entry::Packed(
                        u32::try_from(pos).map_err(|_| Invalid("ObjStm"))?,
                        u32::from(both as u16),
                    ),
                    _ => return Err(Unsupported("tipo de referencia")),
                })?);
                Ok(())
            };
            if stride == 9 {
                for &[kind, a, b, c, d, e, f, g, h] in raw.as_chunks::<9>().0 {
                    append(kind, u64::from_be_bytes([a, b, c, d, e, f, g, h]))?;
                }
            } else {
                for &[kind, a, b, c, d, e, f] in raw.as_chunks::<7>().0 {
                    append(kind, u64::from_be_bytes([0, 0, a, b, c, d, e, f]))?;
                }
            }
            return Ok(obj);
        }
        let mut bytes = raw.chunks_exact(stride);
        for pair in pairs.chunks_exact(2) {
            let end = pair[0]
                .checked_add(pair[1])
                .filter(|&v| v <= size)
                .ok_or(Invalid("Index"))?;
            for i in pair[0]..end {
                let row = bytes.next().ok_or(Incomplete)?;
                let (kind, rest) = row.split_at(widths[0]);
                let (a, b) = rest.split_at(widths[1]);
                let field =
                    |part: &[u8]| part.iter().fold(0u64, |acc, &v| (acc << 8) | u64::from(v));
                // Las dos últimas columnas suelen caber en una sola carga.
                let (first, second) = if let Ok(word) = <&[u8; 8]>::try_from(rest)
                    && widths[2] < 8
                {
                    let combined = u64::from_be_bytes(*word);
                    let shift = widths[2] * 8;
                    (combined >> shift, combined & ((1u64 << shift) - 1))
                } else {
                    (field(a), field(b))
                };
                let v = [if kind.is_empty() { 1 } else { field(kind) }, first, second];
                let ent = match v[0] {
                    0 => Entry::Free,
                    1 => Entry::Plain(
                        usize::try_from(v[1]).map_err(|_| Invalid("posición"))?,
                        u16::try_from(v[2]).map_err(|_| Invalid("generación"))?,
                    ),
                    2 => Entry::Packed(
                        u32::try_from(v[1]).map_err(|_| Invalid("ObjStm"))?,
                        u32::try_from(v[2]).map_err(|_| Invalid("ObjStm"))?,
                    ),
                    _ => return Err(Unsupported("tipo de referencia")),
                };
                self.put(i, ent, limit)?;
            }
        }
        if bytes.next().is_some() {
            return Err(Invalid("longitud de tabla"));
        }
        Ok(obj)
    }
    pub fn get(&self, bytes: &[u8], id: Id) -> Result<Object> {
        self.lookup(bytes, id, 0)
    }
    pub fn resolve(&self, bytes: &[u8], mut v: Value) -> Result<Value> {
        for _ in 0..32 {
            if let Value::Ref(id) = v {
                v = self.get(bytes, id)?.value
            } else {
                return Ok(v);
            }
        }
        Err(Limit("referencias encadenadas"))
    }
    fn plain(
        bytes: &[u8],
        offset: usize,
        id: Id,
        length: impl FnOnce(Id) -> Result<usize>,
    ) -> Result<Object> {
        let mut cur = at(bytes, offset)?;
        if header(&mut cur)? != id {
            return Err(Invalid("identidad de objeto"));
        }
        let value = cur.value()?;
        let range = match cur.word()? {
            b"stream" => {
                let len = match value.dict()?.req("Length")? {
                    Value::Ref(child) => length(*child)?,
                    v => v.uint()?,
                };
                let range = stream(&mut cur, len)?;
                cur.expect(b"endobj")?;
                Some(range)
            }
            b"endobj" => None,
            _ => return Err(Invalid("final de objeto")),
        };
        Ok(Object {
            value,
            stream: range,
            source: Some(offset..cur.pos),
        })
    }
    fn lookup(&self, bytes: &[u8], id: Id, depth: usize) -> Result<Object> {
        if depth >= 16 {
            return Err(Limit("referencias indirectas"));
        }
        match self.entries.get(id.0 as usize).copied().map(Slot::entry) {
            Some(Entry::Plain(offset, g)) if g == id.1 => Self::plain(bytes, offset, id, |child| {
                self.lookup(bytes, child, depth + 1)?.value.uint()
            }),
            Some(Entry::Packed(n, i)) if id.1 == 0 => {
                let block = self.block(bytes, n, depth)?;
                let &(object, offset) = block
                    .offsets
                    .get(i as usize)
                    .ok_or(Invalid("posición en ObjStm"))?;
                if object != id.0 {
                    return Err(Invalid("número en ObjStm"));
                }
                Ok(Object {
                    value: at(&block.bytes, offset)?.value()?,
                    stream: None,
                    source: None,
                })
            }
            _ => Err(Invalid("objeto ausente")),
        }
    }
    fn block(&self, bytes: &[u8], n: u32, depth: usize) -> Result<Arc<Block>> {
        if let Some(block) = self.cache.lock().map_err(|_| Invalid("caché"))?.find(n) {
            return Ok(block);
        }
        let block = Arc::new(self.parse_block(bytes, n, depth)?);
        self.cache
            .lock()
            .map_err(|_| Invalid("caché"))?
            .put(n, block.clone());
        Ok(block)
    }
    fn parse_block(&self, bytes: &[u8], n: u32, depth: usize) -> Result<Block> {
        let obj = self.lookup(bytes, Id(n, 0), depth + 1)?;
        self.unpack(bytes, obj)
    }
    fn unpack(&self, bytes: &[u8], obj: Object) -> Result<Block> {
        let d = obj.value.dict()?;
        if d.req("Type")?.name()? != b"ObjStm" {
            return Err(Invalid("ObjStm"));
        }
        let count = d.req("N")?.uint()?;
        if count > 1_000_000 {
            return Err(Limit("objetos en flujo"));
        }
        let first = d.req("First")?.uint()?;
        let stream = bytes.get(obj.stream.ok_or(Incomplete)?).ok_or(Incomplete)?;
        let raw = (self.decode)(d, stream, 32 << 20)?;
        let mut cur = Cursor::new(raw.get(..first).ok_or(Incomplete)?);
        let mut offsets = Vec::new();
        for _ in 0..count {
            let id = cur.uint()?.try_into().map_err(|_| Invalid("índice"))?;
            let off = first
                .checked_add(cur.uint()?)
                .filter(|&a| a < raw.len())
                .ok_or(Invalid("índice"))?;
            offsets.push((id, off))
        }
        Ok(Block {
            bytes: raw,
            offsets,
        })
    }
    pub fn capacity(&self) -> usize {
        self.entries.len()
    }
    pub fn block_loads(&self) -> u64 {
        self.cache.lock().map_or(u64::MAX, |cache| cache.loads)
    }
    pub fn packed_blocks(&self) -> Vec<u32> {
        let mut ids = vec![0u64; self.entries.len().div_ceil(64)];
        for entry in &self.entries {
            if let Entry::Packed(id, _) = entry.entry()
                && let Some(bits) = ids.get_mut(id as usize / 64)
            {
                *bits |= 1 << (id % 64);
            }
        }
        let mut list = vec![];
        for (i, mut bits) in ids.into_iter().enumerate() {
            while bits != 0 {
                list.push(i as u32 * 64 + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
        list
    }
    /// Recorrido físico para índices secundarios. Se omiten objetos
    /// reemplazados en revisiones más recientes, igual que en get().
    pub fn visit_block(&self, bytes: &[u8], id: u32, f: impl FnMut(Id, &Value)) -> Result<usize> {
        let mut f = f;
        self.visit(id, self.parse_block(bytes, id, 0)?, |id, mut cursor| {
            if let Ok(value) = cursor.value() {
                f(id, &value)
            }
        })
    }
    /// Lee un bloque pequeño sin hacer residentes las páginas de archivo
    /// de los objetos vecinos. En flujos grandes se usa el lector ordinario.
    pub fn visit_block_at(
        &self,
        bytes: &[u8],
        id: u32,
        scratch: &mut [u8],
        read: impl FnOnce(&mut [u8], u64) -> std::io::Result<()>,
        f: impl FnMut(Id, Cursor<'_>),
    ) -> Result<usize> {
        if let Some(Entry::Plain(start, 0)) =
            self.entries.get(id as usize).copied().map(Slot::entry)
        {
            let len = scratch.len().min(bytes.len().saturating_sub(start));
            let part = &mut scratch[..len];
            if read(part, start as u64).is_ok()
                && let Ok(obj) = Self::plain(part, 0, Id(id, 0), |_| Err(Incomplete))
                && obj
                    .source
                    .as_ref()
                    .is_some_and(|s| s.end < len || start + len == bytes.len())
            {
                return self.visit(id, self.unpack(part, obj)?, f);
            }
        }
        self.visit(id, self.parse_block(bytes, id, 0)?, f)
    }
    fn visit(&self, id: u32, block: Block, mut f: impl FnMut(Id, Cursor<'_>)) -> Result<usize> {
        for (i, &(num, offset)) in block.offsets.iter().enumerate() {
            if matches!(self.entries.get(num as usize).copied().map(Slot::entry),Some(Entry::Packed(n,j)) if n==id&&j as usize==i)
            {
                f(Id(num, 0), at(&block.bytes, offset)?)
            }
        }
        Ok(block.bytes.len())
    }
}

#[test]
fn slot_limits() {
    assert_eq!(size_of::<Slot>(), 8);
    let offset = usize::try_from((1u64 << 46) - 1).unwrap_or(usize::MAX);
    assert!(
        matches!(Slot::new(Entry::Plain(offset,u16::MAX)).unwrap().entry(),Entry::Plain(v,u16::MAX) if v==offset)
    );
    assert!(matches!(
        Slot::new(Entry::Packed(u32::MAX, 1_000_000))
            .unwrap()
            .entry(),
        Entry::Packed(u32::MAX, 1_000_000)
    ));
    assert!(Slot::new(Entry::Packed(1, 1 << 30)).is_err());
    assert!(matches!(Slot::default().entry(), Entry::Missing));
    assert!(matches!(
        Slot::new(Entry::Free).unwrap().entry(),
        Entry::Free
    ));
}
