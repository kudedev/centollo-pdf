use super::*;
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex};
mod recovery;
#[cfg(feature = "write")]
mod strict;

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
    /// Suma de lo descomprimido en esas cargas.
    bytes: u64,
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
        self.bytes = self.bytes.saturating_add(block.bytes.len() as u64);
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
/// Datos del cierre original necesarios al crear otra revisión.
#[cfg(feature = "write")]
#[derive(Default)]
pub struct Revision {
    pub startxref: usize,
    pub stream: bool,
    pub size: usize,
    pub trailer: Dict,
    pub repaired: bool,
    pub depth: usize,
    /// Todos los programas encuentran y leen igual sus cierres.
    pub exact: bool,
}

pub struct Index {
    pub root: Id,
    pub info: Option<Value>,
    entries: Vec<Slot>,
    single_classic: bool,
    recovery: Option<Box<recovery::Recovery>>,
    #[cfg(feature = "write")]
    revision: Revision,
    decode: Decode,
    cache: Mutex<Cache>,
    #[cfg(feature = "passwords")]
    protection: Option<Box<protection::Protection>>,
}
fn at(data: &[u8], pos: usize) -> Result<Cursor<'_>> {
    if pos >= data.len() {
        return Err(Invalid("desplazamiento"));
    }
    Ok(Cursor { buf: data, pos })
}
// Algunos productores añaden una revisión vacía cuyo Prev apunta al
// trailer inmediatamente anterior. Solo admitimos el startxref de ese
// mismo cierre y comprobamos al leer la tabla que termina en ese trailer.
fn table_before_empty_revision(data: &[u8], trailer: usize, end: usize, root: Id) -> Result<usize> {
    let invalid = Invalid("cierre de revisión anterior");
    let bytes = data
        .get(trailer..end)
        .filter(|s| s.len() <= 65536)
        .ok_or(invalid)?;
    let mut previous = Cursor::new(bytes);
    previous.expect(b"trailer")?;
    if previous.value()?.dict()?.req("Root")?.id()? != root {
        return Err(invalid);
    }
    previous.expect(b"startxref")?;
    let table = previous.uint()?;
    let end = previous
        .rest()
        .trim_ascii_start()
        .strip_prefix(b"%%EOF")
        .ok_or(invalid)?;
    if !end.iter().all(|&b| space(b))
        || !data
            .get(table..trailer)
            .is_some_and(|s| s.starts_with(b"xref"))
    {
        return Err(invalid);
    }
    Ok(table)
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

// Una tabla completa admite filas contiguas. Conservar como máximo una
// fila incompleta entre tramos, sin retener todo el flujo descomprimido.
struct Rows {
    slots: Vec<Slot>,
    carry: [u8; 9],
    pending: usize,
    size: usize,
}
impl Rows {
    fn append(&mut self, kind: u8, both: u64) -> Result<()> {
        let pos = both >> 16;
        self.slots.push(Slot::new(match kind {
            0 => Entry::Free,
            1 => Entry::Plain(
                usize::try_from(pos).map_err(|_| Invalid("posición"))?,
                both as u16,
            ),
            2 => Entry::Packed(
                u32::try_from(pos).map_err(|_| Invalid("ObjStm"))?,
                u32::from(both as u16),
            ),
            _ => Entry::Free, // ISO 32000-2, 7.5.8.3: los tipos desconocidos se leen como null.
        })?);
        Ok(())
    }
    fn push(&mut self, mut data: &[u8], stride: usize) -> Result<()> {
        if data.len() > (self.size - self.slots.len()) * stride - self.pending {
            return Err(Invalid("longitud de tabla"));
        }
        if self.slots.is_empty() && !data.is_empty() {
            self.slots
                .try_reserve_exact(self.size)
                .map_err(|_| Limit("referencias"))?;
        }
        if self.pending > 0 {
            let n = data.len().min(stride - self.pending);
            self.carry[self.pending..self.pending + n].copy_from_slice(&data[..n]);
            self.pending += n;
            if self.pending < stride {
                return Ok(());
            }
            let both = self.carry[1..stride]
                .iter()
                .fold(0u64, |v, &b| v << 8 | u64::from(b));
            self.append(self.carry[0], both)?;
            data = &data[n..];
            self.pending = 0;
        }
        let rest = if stride == 9 {
            let (rows, rest) = data.as_chunks::<9>();
            for &[kind, a, b, c, d, e, f, g, h] in rows {
                self.append(kind, u64::from_be_bytes([a, b, c, d, e, f, g, h]))?;
            }
            rest
        } else {
            let (rows, rest) = data.as_chunks::<7>();
            for &[kind, a, b, c, d, e, f] in rows {
                self.append(kind, u64::from_be_bytes([0, 0, a, b, c, d, e, f]))?;
            }
            rest
        };
        self.pending = rest.len();
        self.carry[..rest.len()].copy_from_slice(rest);
        Ok(())
    }
}

type Batch<'a> = dyn FnMut(&[u8]) -> Result<()> + 'a;
type StreamTable<'a> = dyn Fn(&Dict, Range<usize>, usize, &mut Batch<'_>) -> bool + 'a;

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
        Self::open_progressive(data, decode, limit, xref, &|_, _, _, _| false)
    }
    /// El lector recibe intervalos absolutos y devuelve true solo tras
    /// validar todo el flujo. Al devolver false se descarta cada fila.
    pub fn open_progressive(
        data: &[u8],
        decode: Decode,
        limit: usize,
        xref: impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
        read: &StreamTable<'_>,
    ) -> Result<Self> {
        Self::open_authenticated(data, decode, limit, xref, read, "")
    }

    pub fn open_authenticated(
        data: &[u8],
        decode: Decode,
        limit: usize,
        xref: impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
        read: &StreamTable<'_>,
        _password: &str,
    ) -> Result<Self> {
        Self::read_index(data, decode, limit, xref, read, _password, false)
    }

    /// La apertura de solo lectura puede reconocer errores de numeración
    /// comprobables con las cabeceras reales de los objetos.
    pub fn open_for_rendering(
        data: &[u8],
        decode: Decode,
        limit: usize,
        xref: impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
        read: &StreamTable<'_>,
        password: &str,
    ) -> Result<Self> {
        Self::read_index(data, decode, limit, xref, read, password, true)
    }

    fn read_index(
        data: &[u8],
        decode: Decode,
        limit: usize,
        xref: impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
        read: &StreamTable<'_>,
        _password: &str,
        preview: bool,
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
        let startxref = Cursor::new(&tail[last + 9..]).uint()?;
        let mut next = Some(startxref);
        let mut me = Self {
            root: Id::default(),
            info: None,
            entries: vec![],
            single_classic: true,
            recovery: None,
            #[cfg(feature = "write")]
            revision: Revision {
                startxref,
                // El índice puede ser legible aun cuando se haya perdido
                // el cierre. En ese caso no se puede ampliar esta revisión.
                repaired: preview || !tail[last + 9..].windows(5).any(|s| s == b"%%EOF"),
                exact: tail.len() - last <= 1024 && strict::ends(&tail[last..]),
                ..Default::default()
            },
            decode,
            cache: Mutex::default(),
            #[cfg(feature = "passwords")]
            protection: None,
        };
        #[cfg(feature = "passwords")]
        let mut encrypted: Option<(Value, Vec<u8>)> = None;
        let mut visited = HashSet::new();
        let mut expected_trailer = None;
        let limit = limit.min(8_000_000);
        while let Some(off) = next {
            if visited.len() >= 1024 || !visited.insert(off) {
                return Err(Invalid("historial de referencias"));
            }
            let mut cur = at(data, off)?;
            cur.skip();
            let mut empty_table = false;
            let trailer = if cur.rest().starts_with(b"xref") {
                cur.expect(b"xref")?;
                let mut entries = Vec::new();
                loop {
                    cur.skip();
                    if cur.rest().starts_with(b"trailer") {
                        if expected_trailer.take().is_some_and(|pos| pos != cur.pos) {
                            return Err(Invalid("posición del trailer anterior"));
                        }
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
                #[cfg(feature = "write")]
                {
                    me.revision.exact &= strict::closes(data, cur.pos, visited.len() == 1);
                }
                let trailer = cur.value()?;
                // Solo el tramo de origen coincide con todos sus objetos.
                // put preserva las bajas y reemplazos de tramos más nuevos.
                if preview {
                    recovery::align_rows(data, trailer.dict()?, &mut entries);
                }
                empty_table = entries.is_empty() && trailer.dict()?.opt("XRefStm").is_none();
                // La tabla manda sobre el suplemento, que completa los objetos
                // que ella oculta como libres (ISO 32000-2, 7.5.8.4).
                let (used, free): (Vec<_>, Vec<_>) = entries
                    .into_iter()
                    .partition(|(_, e)| !matches!(e, Entry::Free));
                for (i, e) in used {
                    me.put(i, e, limit)?
                }
                if let Some(hybrid) = trailer.dict()?.opt("XRefStm") {
                    me.single_classic = false;
                    let mut extra = at(data, hybrid.uint()?)?;
                    let size = if preview {
                        trailer.dict()?.opt("Size").and_then(|v| v.uint().ok())
                    } else {
                        None
                    };
                    me.xref_stream(&mut extra, limit, &xref, read, size)?;
                }
                for (i, e) in free {
                    me.put(i, e, limit)?
                }
                trailer
            } else {
                me.single_classic = false;
                #[cfg(feature = "write")]
                {
                    let mut own = cur;
                    header(&mut own)?;
                    me.revision.exact &= strict::closes(data, own.pos, visited.len() == 1);
                    me.revision.stream |= visited.len() == 1;
                }
                me.xref_stream(&mut cur, limit, &xref, read, None)?
            };
            let t = trailer.dict()?;
            #[cfg(feature = "write")]
            {
                let rev = &mut me.revision;
                rev.depth = visited.len();
                let size = t.opt("Size").and_then(|v| v.uint().ok());
                let size = size.unwrap_or_default();
                // El último Size decide qué objetos existen.
                rev.exact &= rev.depth == 1 || size <= rev.size;
                rev.size = rev.size.max(size);
                // Nunca trasladar parámetros del flujo de referencias a una tabla clásica.
                for (key, value) in t {
                    if matches!(
                        key.as_slice(),
                        b"Size"
                            | b"Prev"
                            | b"Root"
                            | b"Info"
                            | b"Encrypt"
                            | b"XRefStm"
                            | b"Type"
                            | b"W"
                            | b"Index"
                            | b"Length"
                            | b"Filter"
                            | b"DecodeParms"
                            | b"DL"
                            | b"F"
                            | b"FFilter"
                            | b"FDecodeParms"
                    ) {
                        continue;
                    }
                    if !rev.trailer.contains_key(key) {
                        rev.trailer.insert(key.clone(), value.clone());
                    }
                }
            }
            if let Some(_entry) = t.opt("Encrypt") {
                #[cfg(not(feature = "passwords"))]
                return Err(Unsupported("cifrado"));
                #[cfg(feature = "passwords")]
                {
                    let identifier = match t.opt("ID") {
                        Some(Value::Array(a)) if let Some(Value::Bytes(b)) = a.first() => {
                            b.as_slice()
                        }
                        None => &[],
                        _ => return Err(Invalid("ID de documento")),
                    };
                    if let Some((entry, first)) = &encrypted {
                        if entry != _entry || first != identifier {
                            return Err(Invalid("cambio de cifrado entre revisiones"));
                        }
                    } else if visited.len() == 1 {
                        encrypted = Some((_entry.clone(), identifier.to_vec()));
                    } else {
                        return Err(Invalid("falta Encrypt en la última revisión"));
                    }
                }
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
            me.single_classic &= next.is_none();
            if empty_table
                && visited.len() == 1
                && let Some(prev) = next
                && data
                    .get(prev..off)
                    .is_some_and(|s| s.starts_with(b"trailer"))
            {
                #[cfg(feature = "write")]
                {
                    me.revision.repaired = true;
                }
                next = Some(table_before_empty_revision(data, prev, off, me.root)?);
                expected_trailer = Some(prev);
            }
        }
        if me.root.0 == 0 {
            return Err(Invalid("catálogo"));
        }
        #[cfg(feature = "passwords")]
        if let Some((entry, identifier)) = encrypted {
            me.protection = Some(Box::new(protection::Protection::open(
                &me,
                data,
                &entry,
                &identifier,
                _password,
            )?));
        }
        Ok(me)
    }

    pub fn access(&self) -> Option<Access> {
        #[cfg(feature = "passwords")]
        {
            self.protection.as_ref().map(|p| p.permissions())
        }
        #[cfg(not(feature = "passwords"))]
        {
            None
        }
    }

    pub fn stream_data<'a>(
        &self,
        bytes: &'a [u8],
        _id: Id,
        _dict: &Dict,
        range: Range<usize>,
        _limit: usize,
    ) -> Result<std::borrow::Cow<'a, [u8]>> {
        let data = bytes.get(range).ok_or(Incomplete)?;
        #[cfg(feature = "passwords")]
        if let Some(protection) = &self.protection {
            return protection.stream(_id, _dict, data, _limit);
        }
        Ok(data.into())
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
        read: &StreamTable<'_>,
        hybrid_size: Option<usize>,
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
        let (pairs, remainder) = pairs.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(Invalid("Index"));
        }
        let count = pairs
            .iter()
            .try_fold(0usize, |sum, &[_, count]| sum.checked_add(count))
            .ok_or(Limit("longitud de tabla"))?;
        // En algunas tablas híbridas Size es el número de filas del
        // suplemento. El tráiler principal delimita los números de objeto.
        let size = match hybrid_size {
            Some(full)
                if full <= limit && full > size && count == size && d.opt("Index").is_some() =>
            {
                full
            }
            _ => size,
        };
        cur.expect(b"stream")?;
        let range = stream(cur, d.req("Length")?.uint()?)?;
        let maximum = limit.saturating_mul(24).min(128 << 20);
        let stride = widths.iter().sum::<usize>();
        let expected = count
            .checked_mul(stride)
            .filter(|&n| n <= maximum)
            .ok_or(Limit("longitud de tabla"))?;
        if self.entries.is_empty()
            && pairs == [[0, size]]
            && matches!(widths, [1, 6, 2] | [1, 4, 2])
        {
            let mut rows = Rows {
                slots: Vec::new(),
                carry: [0; 9],
                pending: 0,
                size,
            };
            let mut valid = Ok(());
            if read(d, range.clone(), expected, &mut |buf| {
                if valid.is_ok() {
                    valid = rows.push(buf, stride);
                }
                valid
            }) {
                valid?;
            } else {
                rows.slots.clear();
                rows.pending = 0;
                let raw = decode(d, &cur.buf[range], maximum, expected)?;
                rows.push(&raw, stride)?;
            }
            if rows.slots.len() != size || rows.pending != 0 {
                return Err(Invalid("longitud de tabla"));
            }
            self.entries = rows.slots;
            return Ok(obj);
        }
        let raw = decode(d, &cur.buf[range], maximum, expected)?;
        if raw.len() != expected {
            return Err(Invalid("longitud de tabla"));
        }
        let mut bytes = raw.chunks_exact(stride);
        for &[start, count] in pairs {
            let end = start
                .checked_add(count)
                .filter(|&v| v <= size)
                .ok_or(Invalid("Index"))?;
            for i in start..end {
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
                    _ => Entry::Free, // ISO 32000-2, 7.5.8.3: los tipos desconocidos se leen como null.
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
        match self.lookup(bytes, id, 0) {
            Err(error @ (Invalid(_) | Incomplete)) if self.recovery.is_some() => {
                self.retry_object(bytes, id, error)
            }
            result => result,
        }
    }
    // Las referencias indefinidas equivalen a null (7.3.10). Los accesos
    // que requieren un objeto físico, como la escritura, siguen siendo estrictos.
    pub(super) fn undefined(&self, id: Id) -> bool {
        match self.entries.get(id.0 as usize).copied().map(Slot::entry) {
            Some(Entry::Plain(_, g)) => id.1 != g,
            Some(Entry::Packed(..)) => id.1 != 0,
            _ => true,
        }
    }
    pub fn resolve(&self, bytes: &[u8], mut v: Value) -> Result<Value> {
        for _ in 0..32 {
            if let Value::Ref(id) = v {
                if self.undefined(id) {
                    return Ok(Value::Null);
                }
                v = self.get(bytes, id)?.value
            } else {
                return Ok(v);
            }
        }
        Err(Limit("referencias encadenadas"))
    }
    /// Reconoce un diccionario sin interpretarlo.
    pub(super) fn starts_dictionary(&self, bytes: &[u8], id: Id) -> bool {
        let Some(Entry::Plain(offset, _)) =
            self.entries.get(id.0 as usize).copied().map(Slot::entry)
        else {
            return false;
        };
        at(bytes, offset).is_ok_and(|mut cur| {
            header(&mut cur).is_ok() && {
                cur.skip();
                cur.rest().starts_with(b"<<")
            }
        })
    }
    fn plain(
        bytes: &[u8],
        offset: usize,
        id: Id,
        length: impl FnOnce(Id) -> Result<usize>,
    ) -> Result<Object> {
        Self::plain_with(bytes, offset, id, Cursor::value, length)
    }
    fn plain_with<'a>(
        bytes: &'a [u8],
        offset: usize,
        id: Id,
        read: impl FnOnce(&mut Cursor<'a>) -> Result<Value>,
        length: impl FnOnce(Id) -> Result<usize>,
    ) -> Result<Object> {
        let mut cur = at(bytes, offset)?;
        if header(&mut cur)? != id {
            return Err(Invalid("identidad de objeto"));
        }
        let value = read(&mut cur)?;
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
            Some(Entry::Plain(offset, g)) if g == id.1 => {
                let obj = Self::plain(bytes, offset, id, |child| {
                    match self.lookup(bytes, child, depth + 1) {
                        Err(Invalid("número")) if self.recovery.is_some() => {
                            self.joined_length(bytes, child)
                        }
                        result => result?.value.uint(),
                    }
                })?;
                #[cfg(feature = "passwords")]
                if let Some(p) = &self.protection {
                    let mut obj = obj;
                    p.strings(id, &mut obj.value)?;
                    return Ok(obj);
                }
                Ok(obj)
            }
            Some(Entry::Packed(n, i)) if id.1 == 0 => {
                let (block, offset) = self.packed(bytes, id, n, i, depth)?;
                Ok(Object {
                    value: at(&block.bytes, offset)?.value()?,
                    stream: None,
                    source: None,
                })
            }
            _ => Err(Invalid("objeto ausente")),
        }
    }
    /// Flujo que guarda el objeto y lugar que ocupa dentro.
    fn packed(
        &self,
        bytes: &[u8],
        id: Id,
        n: u32,
        i: u32,
        depth: usize,
    ) -> Result<(Arc<Block>, usize)> {
        let block = self.block(bytes, n, depth)?;
        let &(object, offset) = block
            .offsets
            .get(i as usize)
            .ok_or(Invalid("posición en ObjStm"))?;
        if object != id.0 {
            return Err(Invalid("número en ObjStm"));
        }
        Ok((block, offset))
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
        self.unpack(bytes, n, obj)
    }
    fn unpack(&self, bytes: &[u8], n: u32, obj: Object) -> Result<Block> {
        let d = obj.value.dict()?;
        if d.req("Type")?.name()? != b"ObjStm" {
            return Err(Invalid("ObjStm"));
        }
        let count = d.req("N")?.uint()?;
        if count > 1_000_000 {
            return Err(Limit("objetos en flujo"));
        }
        let first = d.req("First")?.uint()?;
        let stream =
            self.stream_data(bytes, Id(n, 0), d, obj.stream.ok_or(Incomplete)?, 32 << 20)?;
        let raw = (self.decode)(d, &stream, 32 << 20)?;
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
    #[cfg(feature = "write")]
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(n, slot)| match slot.entry() {
                Entry::Plain(_, g) => Some(Id(n as u32, g)),
                Entry::Packed(_, _) => Some(Id(n as u32, 0)),
                _ => None,
            })
    }
    /// Objetos que otra revisión de los mismos bytes guarda en otro lugar, con
    /// su identificador en cada una. Compara posiciones sin leer los objetos.
    #[cfg(feature = "write")]
    pub fn moved<'a>(
        &'a self,
        later: &'a Self,
    ) -> impl Iterator<Item = (Option<Id>, Option<Id>)> + 'a {
        let slot = |index: &Self, n: usize| index.entries.get(n).copied().unwrap_or_default();
        let id = |n: usize, slot: Slot| match slot.entry() {
            Entry::Plain(_, g) => Some(Id(n as u32, g)),
            Entry::Packed(..) => Some(Id(n as u32, 0)),
            _ => None,
        };
        (0..self.entries.len().max(later.entries.len())).filter_map(move |n| {
            let (a, b) = (slot(self, n), slot(later, n));
            let same = a.0 == b.0
                && match a.entry() {
                    Entry::Packed(block, _) => {
                        slot(self, block as usize).0 == slot(later, block as usize).0
                    }
                    _ => true,
                };
            let pair = (id(n, a), id(n, b));
            (!same && pair != (None, None)).then_some(pair)
        })
    }
    #[cfg(feature = "write")]
    pub fn revision(&self) -> &Revision {
        &self.revision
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
                return self.visit(id, self.unpack(part, id, obj)?, f);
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
fn xref_batches_cover_split_rows_and_discard_failed_attempts() {
    fn identity(_: &Dict, bytes: &[u8], _: usize) -> Result<Vec<u8>> {
        Ok(bytes.to_vec())
    }
    for width in [4usize, 6] {
        let mut data = b"%PDF-1.7\n".to_vec();
        let start = data.len();
        let mut raw = Vec::new();
        for (kind, pos, number) in [(0, 0u64, 65535u16), (1, 42, 19), (2, 1234567, 11)] {
            raw.push(kind);
            raw.extend_from_slice(&pos.to_be_bytes()[8 - width..]);
            raw.extend_from_slice(&number.to_be_bytes());
        }
        data.extend(format!("3 0 obj\n<< /Type /XRef /Size 3 /Root 1 19 R /W [1 {width} 2] /Length {} >>\nstream\n",raw.len()).bytes());
        data.extend_from_slice(&raw);
        data.extend(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").bytes());
        let check = |index: Index| {
            assert_eq!(index.entries.len(), 3);
            assert!(matches!(index.entries[0].entry(), Entry::Free));
            assert!(matches!(index.entries[1].entry(), Entry::Plain(42, 19)));
            assert!(matches!(
                index.entries[2].entry(),
                Entry::Packed(1234567, 11)
            ));
        };
        for size in 1..=raw.len() {
            check(
                Index::open_progressive(
                    &data,
                    identity,
                    8,
                    |_, _, _, _| panic!("relectura"),
                    &|_, range, n, emit| {
                        assert_eq!(n, raw.len());
                        for part in data[range].chunks(size) {
                            emit(part).unwrap();
                        }
                        true
                    },
                )
                .unwrap(),
            );
        }
        check(
            Index::open_progressive(
                &data,
                identity,
                8,
                |d, s, m, _| identity(d, s, m),
                &|_, _, _, emit| {
                    emit(&[0; 12]).unwrap();
                    false
                },
            )
            .unwrap(),
        );
        for len in [raw.len() - 1, raw.len() + 1] {
            assert!(
                Index::open_progressive(
                    &data,
                    identity,
                    8,
                    |_, _, _, _| panic!("relectura"),
                    &|_, _, _, emit| {
                        let _ = emit(&vec![0; len]);
                        true
                    }
                )
                .is_err()
            );
        }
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

#[cfg(all(feature = "passwords", feature = "write"))]
impl Index {
    /// Política para copiar objetos con su identificador y cifrado originales.
    pub fn preserved_encryption(&self) -> Result<Id> {
        self.protection
            .as_ref()
            .ok_or(Invalid("sin cifrado"))?
            .preserved_reference()
    }
    /// Objeto independiente, sin descifrar las cadenas. No se puede extraer un
    /// objeto empaquetado sin volver a cifrarlo fuera del flujo que lo contiene.
    pub fn encrypted_object(&self, bytes: &[u8], id: Id) -> Result<Object> {
        self.preserved_encryption()?;
        match self.entries.get(id.0 as usize).copied().map(Slot::entry) {
            Some(Entry::Plain(offset, g)) if g == id.1 => Self::plain(bytes, offset, id, |child| {
                self.lookup(bytes, child, 1)?.value.uint()
            }),
            Some(Entry::Packed(..)) => {
                Err(Unsupported("reescritura de objeto cifrado empaquetado"))
            }
            _ => Err(Invalid("objeto ausente")),
        }
    }
    /// Referencia de la política original para una revisión incremental.
    pub fn encryption_reference(&self) -> Result<Id> {
        self.protection
            .as_ref()
            .ok_or(Invalid("sin cifrado"))?
            .output_reference()
    }
    pub fn protect_change(
        &self,
        id: Id,
        value: &mut Value,
        data: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>> {
        self.protection
            .as_ref()
            .ok_or(Invalid("sin cifrado"))?
            .protect_change(id, value, data)
    }
}
