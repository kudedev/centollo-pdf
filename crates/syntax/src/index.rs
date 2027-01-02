use super::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
mod recovery;
mod salvage;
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
    /// Un `Slot` por objeto. Como enteros, la tabla nace a cero sin tocarla.
    entries: Vec<u64>,
    single_classic: bool,
    recovery: Option<Box<recovery::Recovery>>,
    #[cfg(feature = "write")]
    revision: Revision,
    decode: Decode,
    cache: Mutex<Cache>,
    #[cfg(feature = "passwords")]
    protection: Option<Arc<protection::Protection>>,
    /// Solo en un índice reconstruido: sus objetos se leen con tolerancia.
    found: Option<Box<salvage::Found>>,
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

/// El cierre de un archivo que empieza por la cabecera de un PDF: desde el
/// último `startxref` de sus últimos 64 KiB.
fn closing(data: &[u8]) -> Result<&[u8]> {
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
    Ok(&tail[last..])
}
/// Filas de una tabla clásica, hasta su `trailer`: el número de cada objeto y
/// lo que la tabla dice de él.
fn rows(
    cur: &mut Cursor<'_>,
    limit: usize,
    expected_trailer: &mut Option<usize>,
) -> Result<Vec<(usize, Entry)>> {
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
    Ok(entries)
}
/// Comprueba que una revisión declara el mismo cifrado que la última, que es
/// quien lo fija, y lo anota al verlo en ella.
#[cfg(feature = "passwords")]
fn same_cipher(
    t: &Dict,
    _entry: &Value,
    encrypted: &mut Option<(Value, Vec<u8>)>,
    last: bool,
) -> Result<()> {
    let identifier = match t.opt("ID") {
        Some(Value::Array(a)) if let Some(Value::Bytes(b)) = a.first() => b.as_slice(),
        None => &[],
        _ => return Err(Invalid("ID de documento")),
    };
    if let Some((entry, first)) = &encrypted {
        if entry != _entry || first != identifier {
            return Err(Invalid("cambio de cifrado entre revisiones"));
        }
    } else if last {
        *encrypted = Some((_entry.clone(), identifier.to_vec()));
    } else {
        return Err(Invalid("falta Encrypt en la última revisión"));
    }
    Ok(())
}
#[cfg(feature = "write")]
impl Revision {
    /// Anota lo que el tráiler de una revisión, la que hace `depth` desde la
    /// última, deja para escribir otra: el tamaño y las claves propias.
    fn carry(&mut self, t: &Dict, depth: usize) {
        self.depth = depth;
        let size = t.opt("Size").and_then(|v| v.uint().ok());
        let size = size.unwrap_or_default();
        // El último Size decide qué objetos existen.
        self.exact &= self.depth == 1 || size <= self.size;
        self.size = self.size.max(size);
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
            if !self.trailer.contains_key(key) {
                self.trailer.insert(key.clone(), value.clone());
            }
        }
    }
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

/// Filas de cada tramo de una tabla que se rellena a la vez.
const SHARE: usize = 1 << 14;

/// Tabla completa que se rellena por partes, en cualquier orden y desde varios
/// hilos. Solo se retienen las filas que quedan cortadas entre dos partes.
struct Rows<'a> {
    shares: Vec<Mutex<&'a mut [u64]>>,
    stride: usize,
    size: usize,
    /// Bytes de las filas cortadas y cuántos han llegado.
    seams: Mutex<HashMap<usize, ([u8; 9], usize)>>,
    done: AtomicUsize,
    failed: Mutex<Option<Error>>,
}
impl<'a> Rows<'a> {
    fn new(entries: &'a mut [u64], stride: usize) -> Self {
        Self {
            size: entries.len(),
            shares: entries.chunks_mut(SHARE).map(Mutex::new).collect(),
            stride,
            seams: Mutex::default(),
            done: AtomicUsize::new(0),
            failed: Mutex::default(),
        }
    }
    fn slot(row: &[u8]) -> Result<u64> {
        let kind = row[0];
        let both = match *row {
            [_, a, b, c, d, e, f, g, h] => u64::from_be_bytes([a, b, c, d, e, f, g, h]),
            [_, a, b, c, d, e, f] => u64::from_be_bytes([0, 0, a, b, c, d, e, f]),
            _ => return Err(Invalid("longitud de tabla")),
        };
        let pos = both >> 16;
        let slot = Slot::new(match kind {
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
        })?;
        Ok(slot.0)
    }
    /// Filas enteras y seguidas a partir de una.
    fn fill<const N: usize>(&self, mut first: usize, mut rows: &[[u8; N]]) -> Result<()> {
        self.done.fetch_add(rows.len(), Relaxed);
        while !rows.is_empty() {
            let (share, at) = (first / SHARE, first % SHARE);
            let (part, rest) = rows.split_at(rows.len().min(SHARE - at));
            let mut slots = self.shares[share].lock().map_err(|_| Incomplete)?;
            for (slot, row) in slots[at..at + part.len()].iter_mut().zip(part) {
                *slot = Self::slot(row)?;
            }
            first += part.len();
            rows = rest;
        }
        Ok(())
    }
    /// Trozo de una fila cortada, desde uno de sus bytes.
    fn join(&self, row: usize, at: usize, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let whole = {
            let mut seams = self.seams.lock().map_err(|_| Incomplete)?;
            let (data, count) = seams.entry(row).or_default();
            data[at..at + bytes.len()].copy_from_slice(bytes);
            *count += bytes.len();
            if *count < self.stride {
                return Ok(());
            }
            let whole = *data;
            seams.remove(&row);
            whole
        };
        match self.stride {
            9 => self.fill(row, &[whole]),
            _ => self.fill(row, whole[..7].as_chunks::<7>().0),
        }
    }
    fn put(&self, offset: usize, data: &[u8]) -> Result<()> {
        let result = self.split(offset, data);
        if let Err(error) = &result
            && let Ok(mut failed) = self.failed.lock()
        {
            failed.get_or_insert(*error);
        }
        result
    }
    fn split(&self, offset: usize, data: &[u8]) -> Result<()> {
        let stride = self.stride;
        if offset
            .checked_add(data.len())
            .is_none_or(|end| end > self.size * stride)
        {
            return Err(Invalid("longitud de tabla"));
        }
        let at = offset % stride;
        let head = if at > 0 { stride - at } else { 0 };
        let (head, data) = data.split_at(head.min(data.len()));
        self.join(offset / stride, at, head)?;
        let first = offset.div_ceil(stride);
        let rest = match stride {
            9 => {
                let (rows, rest) = data.as_chunks::<9>();
                self.fill(first, rows)?;
                rest
            }
            _ => {
                let (rows, rest) = data.as_chunks::<7>();
                self.fill(first, rows)?;
                rest
            }
        };
        self.join(first + data.len() / stride, 0, rest)
    }
    /// Comprueba que han llegado todas las filas.
    fn finish(self) -> Result<()> {
        if let Some(error) = self.failed.into_inner().map_err(|_| Incomplete)? {
            return Err(error);
        }
        if self.done.into_inner() != self.size {
            return Err(Invalid("longitud de tabla"));
        }
        Ok(())
    }
}

/// Recibe la posición de cada trozo descomprimido y sus bytes, en cualquier
/// orden y desde cualquier hilo.
type Batch<'a> = dyn Fn(usize, &[u8]) -> Result<()> + Sync + 'a;
type StreamTable<'a> = dyn Fn(&Dict, Range<usize>, usize, &Batch<'_>) -> bool + 'a;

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
        let closing = closing(data)?;
        let startxref = Cursor::new(&closing[9..]).uint()?;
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
                repaired: preview || !closing[9..].windows(5).any(|s| s == b"%%EOF"),
                exact: closing.len() <= 1024 && strict::ends(closing),
                ..Default::default()
            },
            decode,
            cache: Mutex::default(),
            #[cfg(feature = "passwords")]
            protection: None,
            found: None,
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
                let mut entries = rows(&mut cur, limit, &mut expected_trailer)?;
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
                me.supplement(data, trailer.dict()?, limit, preview, &xref, read)?;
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
            me.revision.carry(t, visited.len());
            if let Some(_entry) = t.opt("Encrypt") {
                #[cfg(not(feature = "passwords"))]
                return Err(Unsupported("cifrado"));
                #[cfg(feature = "passwords")]
                same_cipher(t, _entry, &mut encrypted, visited.len() == 1)?;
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
            me.protection = Some(Arc::new(protection::Protection::open(
                &me,
                data,
                &entry,
                &identifier,
                _password,
                preview,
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

    /// Lee el suplemento de una tabla clásica, si su tráiler lo declara.
    fn supplement(
        &mut self,
        data: &[u8],
        trailer: &Dict,
        limit: usize,
        preview: bool,
        xref: &impl Fn(&Dict, &[u8], usize, usize) -> Result<Vec<u8>>,
        read: &StreamTable<'_>,
    ) -> Result<()> {
        if let Some(hybrid) = trailer.opt("XRefStm") {
            self.single_classic = false;
            let mut extra = at(data, hybrid.uint()?)?;
            let size = if preview {
                trailer.opt("Size").and_then(|v| v.uint().ok())
            } else {
                None
            };
            self.xref_stream(&mut extra, limit, xref, read, size)?;
        }
        Ok(())
    }
    fn put(&mut self, i: usize, e: Entry, limit: usize) -> Result<()> {
        if i >= limit {
            return Err(Limit("referencias"));
        }
        if i >= self.entries.len() {
            self.entries
                .try_reserve(i + 1 - self.entries.len())
                .map_err(|_| Limit("referencias"))?;
            self.entries.resize(i + 1, 0)
        }
        if matches!(Slot(self.entries[i]).entry(), Entry::Missing) {
            self.entries[i] = Slot::new(e)?.0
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
            Vec::<u64>::new()
                .try_reserve_exact(size)
                .map_err(|_| Limit("referencias"))?;
            let mut entries = vec![0; size];
            let rows = Rows::new(&mut entries, stride);
            if read(d, range.clone(), expected, &|at, part| rows.put(at, part)) {
                rows.finish()?;
            } else {
                let raw = decode(d, &cur.buf[range], maximum, expected)?;
                let rows = Rows::new(&mut entries, stride);
                rows.put(0, &raw)?;
                rows.finish()?;
            }
            self.entries = entries;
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
        match self.entries.get(id.0 as usize).map(|&v| Slot(v).entry()) {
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
            self.entries.get(id.0 as usize).map(|&v| Slot(v).entry())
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
        match self.entries.get(id.0 as usize).map(|&v| Slot(v).entry()) {
            Some(Entry::Plain(offset, g)) if g == id.1 => {
                let source = match &self.found {
                    Some(known) => known.until(bytes, offset),
                    None => bytes,
                };
                let found = Self::plain(source, offset, id, |child| {
                    match self.lookup(bytes, child, depth + 1) {
                        Err(Invalid("número")) if self.recovery.is_some() => {
                            self.joined_length(bytes, child)
                        }
                        result => result?.value.uint(),
                    }
                });
                let obj = match (&self.found, found) {
                    (Some(known), Err(Invalid(_) | Incomplete)) => {
                        salvage::read(bytes, offset, id, known)?
                    }
                    (_, found) => found?,
                };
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
            .filter_map(|(n, &slot)| match Slot(slot).entry() {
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
        let slot = |index: &Self, n: usize| Slot(index.entries.get(n).copied().unwrap_or(0));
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
    #[cfg(test)]
    fn slot(&self, n: usize) -> Entry {
        Slot(self.entries[n]).entry()
    }
    pub fn block_loads(&self) -> u64 {
        self.cache.lock().map_or(u64::MAX, |cache| cache.loads)
    }
    pub fn packed_blocks(&self, tasks: usize) -> Vec<u32> {
        /// Entradas con las que compensa crear un hilo.
        const SHARE: usize = 1 << 17;
        let last = self.entries.len();
        // Los dos tipos de objeto se alternan sin orden, y saltar según el tipo
        // costaría más que marcar: lo que no cuenta va a la última posición.
        let mark = |entries: &[u64]| {
            let mut used = vec![0u64; last / 64 + 1];
            for entry in entries {
                let packed = entry >> 62 == 2;
                let block = (*entry as u32 as usize).min(last);
                let place = if packed { block } else { last };
                used[place / 64] |= 1 << (place % 64);
            }
            used
        };
        let mut used = std::thread::scope(|scope| {
            let share = last.div_ceil(tasks.max(1)).max(SHARE);
            let mut shares = self.entries.chunks(share);
            let first = shares.next().unwrap_or_default();
            let rest: Vec<_> = shares
                .map(|part| {
                    let job = std::thread::Builder::new().spawn_scoped(scope, || mark(part));
                    (part, job)
                })
                .collect();
            let mut used = mark(first);
            for (part, job) in rest {
                let other = job.ok().and_then(|job| job.join().ok());
                for (word, other) in used.iter_mut().zip(other.unwrap_or_else(|| mark(part))) {
                    *word |= other;
                }
            }
            used
        });
        used[last / 64] &= !(1 << (last % 64));
        let mut blocks = Vec::new();
        for (i, mut word) in used.into_iter().enumerate() {
            while word != 0 {
                blocks.push((i * 64) as u32 + word.trailing_zeros());
                word &= word - 1;
            }
        }
        blocks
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
            self.entries.get(id as usize).map(|&v| Slot(v).entry())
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
        // Los números pueden estar repartidos por toda la tabla. Consultarla
        // antes de leer los objetos deja al procesador solapar los accesos.
        let mut valid = [false; 256];
        for (k, part) in block.offsets.chunks(valid.len()).enumerate() {
            for (i, (valid, &(num, _))) in valid.iter_mut().zip(part).enumerate() {
                let i = k * 256 + i;
                *valid = matches!(self.entries.get(num as usize).map(|&v| Slot(v).entry()),Some(Entry::Packed(n,j)) if n==id&&j as usize==i);
            }
            for (&valid, &(num, offset)) in valid.iter().zip(part) {
                if valid {
                    f(Id(num, 0), at(&block.bytes, offset)?)
                }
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
            assert!(matches!(index.slot(0), Entry::Free));
            assert!(matches!(index.slot(1), Entry::Plain(42, 19)));
            assert!(matches!(index.slot(2), Entry::Packed(1234567, 11)));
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
                        // Primero las partes impares, como si otro hilo fuera por delante.
                        let parts = data[range].chunks(size).enumerate();
                        for turn in [1, 0] {
                            for (i, part) in parts.clone().filter(|(i, _)| i % 2 == turn) {
                                emit(i * size, part).unwrap();
                            }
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
                    emit(0, &[0; 12]).unwrap();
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
                        let _ = emit(0, &vec![0; len]);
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
        match self.entries.get(id.0 as usize).map(|&v| Slot(v).entry()) {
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
