//! Lectura sin tolerancia de lo añadido detrás de una revisión. Lo que aquí
//! solo se tolera, otro programa puede leerlo de otra manera y mostrar objetos
//! distintos.
use super::*;
use std::collections::BTreeSet;

const WRONG: Error = Invalid("revisión con más de una lectura");
/// Filas y bytes descomprimidos que se examinan antes de renunciar.
const ROWS: usize = 8_000_000;
const DECODED: usize = 1 << 30;

/// Lee un valor y anota lo que admite otra lectura.
#[derive(Default)]
pub(super) struct Reader {
    /// Un diccionario repite una clave: unos usan la primera y otros la última.
    pub repeated: bool,
    /// Contiene comentarios o números de referencia con signo.
    odd: bool,
    /// Claves exteriores con números que no son solo cifras. La clave vacía es
    /// el propio valor.
    loose: BTreeSet<Vec<u8>>,
}
impl Reader {
    pub fn read(&mut self, cur: &mut Cursor<'_>) -> Result<Value> {
        self.value(cur, 0, b"", &mut 1_000_000)
    }
    fn skip(&mut self, cur: &mut Cursor<'_>) {
        let from = cur.pos;
        cur.skip();
        self.odd |= cur.buf[from..cur.pos].contains(&b'%');
    }
    fn value(
        &mut self,
        cur: &mut Cursor<'_>,
        depth: usize,
        outer: &[u8],
        budget: &mut usize,
    ) -> Result<Value> {
        self.skip(cur);
        let rest = cur.rest();
        let dict = rest.starts_with(b"<<");
        if !dict && !rest.starts_with(b"[") {
            let from = cur.pos;
            let value = cur.parse(depth, true, false, budget)?;
            let text = &cur.buf[from..cur.pos];
            match value {
                Value::Num(_) if !text.iter().all(u8::is_ascii_digit) => {
                    self.loose.insert(outer.to_vec());
                }
                Value::Ref(_) => {
                    let plain = |b: &u8| b.is_ascii_digit() || space(*b) || *b == b'R';
                    self.odd |= !text.iter().all(plain);
                }
                _ => {}
            }
            return Ok(value);
        }
        if depth > 64 || *budget == 0 {
            return Err(Limit("objetos anidados"));
        }
        *budget -= 1;
        cur.pos += if dict { 2 } else { 1 };
        let (mut keys, mut list) = (Dict::new(), Vec::new());
        loop {
            self.skip(cur);
            if cur.rest().starts_with(if dict { b">>" } else { b"]" }) {
                cur.pos += if dict { 2 } else { 1 };
                break;
            }
            if !dict {
                list.push(self.value(cur, depth + 1, outer, budget)?);
                continue;
            }
            let key = cur.name()?;
            let outer = if depth == 0 { &key } else { outer };
            let value = self.value(cur, depth + 1, outer, budget)?;
            self.repeated |= keys.insert(key, value).is_some();
        }
        Ok(if dict {
            Value::Dict(keys)
        } else {
            Value::Array(list)
        })
    }
    /// Entero escrito solo con cifras.
    fn whole(&self, d: &Dict, key: &str) -> Result<usize> {
        if self.loose.contains(key.as_bytes()) {
            return Err(WRONG);
        }
        d.req(key)?.uint()
    }
    fn exact(&self) -> Result<()> {
        if self.repeated || self.odd {
            return Err(WRONG);
        }
        Ok(())
    }
}

fn ends_line(b: &u8) -> bool {
    matches!(b, 10 | 13)
}
/// Las tres últimas líneas de una revisión (ISO 32000-2, 7.5.5). Si no son
/// exactas, hay programas que retroceden hasta la revisión anterior. Devuelve
/// la posición de la tabla y lo que ocupan sin el último fin de línea.
fn closing(text: &[u8]) -> Option<(usize, usize)> {
    let line = |text: &[u8]| match text {
        [13, 10, ..] => Some(2),
        [10 | 13, ..] => Some(1),
        _ => None,
    };
    let mut at = b"startxref".len();
    let rest = text.strip_prefix(b"startxref")?;
    at += line(rest)?;
    let count = text[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    let start = Cursor::new(&text[at..at + count]).uint().ok()?;
    at += count;
    at += line(&text[at..])?;
    at += text[at..].strip_prefix(b"%%EOF").map(|_| 5)?;
    let ends = text.get(at).is_none_or(ends_line);
    ends.then_some((start, at))
}
/// Lo que empieza en el último startxref lo termina.
pub(super) fn ends(text: &[u8]) -> bool {
    closing(text).is_some_and(|(_, len)| text[len..].iter().all(ends_line))
}

/// El tráiler de una revisión tiene una sola lectura. Los anteriores al último
/// solo aportan claves que este no tenga.
pub(super) fn closes(data: &[u8], pos: usize, last: bool) -> bool {
    let mut reader = Reader::default();
    let Ok(Value::Dict(d)) = at(data, pos).and_then(|mut cur| reader.read(&mut cur)) else {
        return false;
    };
    let whole = |key| d.opt(key).is_none() || reader.whole(&d, key).is_ok();
    !reader.repeated
        && whole("Prev")
        && (!last || reader.whole(&d, "Size").is_ok() && d.opt("Root").is_some())
}

/// Tramos de una tabla que se pisan. Cada lector elige una fila distinta.
fn overlap(mut spans: Vec<[usize; 2]>) -> bool {
    spans.retain(|&[_, count]| count > 0);
    spans.sort_unstable();
    spans.windows(2).any(|w| w[0][0] + w[0][1] > w[1][0])
}

type Row = (usize, Entry);

/// Recorre las revisiones añadidas, una detrás de otra.
struct Tail<'a> {
    index: &'a Index,
    old: &'a Index,
    cur: Cursor<'a>,
    /// Principio de cada objeto añadido.
    objects: BTreeMap<usize, Id>,
    /// Números de los objetos que guarda cada flujo añadido.
    blocks: BTreeMap<u32, Vec<u32>>,
    trailers: BTreeSet<usize>,
    rows: usize,
    decoded: usize,
}
impl Tail<'_> {
    fn blank(&mut self) {
        let count = self.cur.rest().iter().take_while(|&&b| space(b)).count();
        self.cur.pos += count;
    }
    /// Separación entre objetos. Un comentario no puede parecer otra cosa.
    fn gap(&mut self) -> Result<()> {
        let from = self.cur.pos;
        self.cur.skip();
        let text = &self.cur.buf[from..self.cur.pos];
        let hides = |word: &[u8]| text.windows(word.len()).any(|w| w == word);
        if text.contains(&b'%') && (hides(b"obj") || hides(b"xref") || hides(b"trailer")) {
            return Err(WRONG);
        }
        Ok(())
    }
    fn expect(&mut self, word: &[u8]) -> Result<()> {
        if !self.cur.rest().starts_with(word) {
            return Err(WRONG);
        }
        self.cur.pos += word.len();
        Ok(())
    }
    /// Entero sin signo seguido de un espacio.
    fn digits(&mut self) -> Result<usize> {
        self.blank();
        let rest = self.cur.rest();
        let count = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if !rest.get(count).is_some_and(|&b| space(b)) {
            return Err(WRONG);
        }
        self.cur.uint()
    }
    fn line(&mut self) -> Result<()> {
        let blank = |b: &&u8| matches!(b, 9 | 32);
        self.cur.pos += self.cur.rest().iter().take_while(blank).count();
        self.cur.pos += match self.cur.rest() {
            [13, 10, ..] => 2,
            [10 | 13, ..] => 1,
            _ => return Err(WRONG),
        };
        Ok(())
    }
    fn count(&mut self, rows: usize) -> Result<()> {
        self.rows = self.rows.saturating_add(rows);
        if self.rows > ROWS {
            return Err(Limit("referencias"));
        }
        Ok(())
    }

    fn walk(&mut self) -> Result<()> {
        let (bytes, from) = (self.cur.buf, self.cur.pos);
        // Más atrás, muchos programas ya no buscan el cierre.
        let end = &bytes[bytes.len().saturating_sub(1024)..];
        if !end.windows(9).any(|w| w == b"startxref") {
            return Err(WRONG);
        }
        // La última línea firmada debe seguir siendo la misma.
        let lines = |b: Option<&u8>| b.is_none_or(ends_line);
        if !lines(bytes[..from].last()) && !lines(bytes.get(from)) {
            return Err(WRONG);
        }
        let mut previous = self.old.revision.startxref;
        // Detrás del último cierre no cabe nada más.
        while !self.cur.rest().iter().all(ends_line) {
            self.gap()?;
            previous = self.revision(previous)?;
        }
        self.hidden(from)
    }
    /// Objetos, la tabla que los cita a todos y su cierre. Devuelve dónde
    /// empieza la tabla.
    fn revision(&mut self, previous: usize) -> Result<usize> {
        let mut fresh = BTreeMap::new();
        let (start, own, reader, value, rows) = loop {
            let start = self.cur.pos;
            if self.cur.rest().starts_with(b"xref") {
                let rows = self.table()?;
                let mut reader = Reader::default();
                let value = reader.read(&mut self.cur)?;
                break (start, None, reader, value, rows);
            }
            let (id, object, reader) = self.object()?;
            let kind = object.value.dict().ok().and_then(|d| d.opt("Type"));
            match kind.and_then(|v| v.name().ok()) {
                Some(b"XRef") => {
                    self.objects.insert(start, id);
                    let rows = self.compressed(&object, &reader)?;
                    break (start, Some(id), reader, object.value, rows);
                }
                Some(b"ObjStm") => self.block(id, object, &reader)?,
                _ => {}
            }
            fresh.insert(start, id);
            self.gap()?;
        };
        reader.exact()?;
        let d = value.dict()?;
        let size = reader.whole(d, "Size")?;
        if reader.whole(d, "Prev")? != previous
            || size < self.old.revision.size
            || d.opt("Root") != Some(&Value::Ref(self.old.root))
            || d.opt("XRefStm").is_some()
            || d.opt("Encrypt").is_some()
        {
            return Err(WRONG);
        }
        // Un objeto cuyo número no cabe en Size no existe para algunos. Lo
        // añadido no puede ocultar ni destapar los que ya se firmaron.
        let old = self.old.entries.iter().take(size);
        let mut shown = old.skip(self.old.revision.size);
        if shown.any(|slot| !matches!(slot.entry(), Entry::Missing | Entry::Free)) {
            return Err(WRONG);
        }
        let mut listed = 0;
        for (number, entry) in rows {
            let same = || {
                let slot = self.old.entries.get(number).copied().unwrap_or_default();
                Slot::new(entry).is_ok_and(|new| new.0 == slot.0)
            };
            let known = match entry {
                Entry::Plain(offset, g) => {
                    let id = Id(number as u32, g);
                    let new = fresh.get(&offset) == Some(&id);
                    listed += usize::from(new);
                    new || start == offset && own == Some(id)
                        || self.objects.get(&offset) == Some(&id)
                        || same()
                }
                Entry::Packed(block, i) => {
                    let block = self.blocks.get(&block);
                    block.and_then(|b| b.get(i as usize)) == Some(&(number as u32)) || same()
                }
                Entry::Free | Entry::Missing => true,
            };
            if !known {
                return Err(WRONG);
            }
        }
        // Un objeto sin citar aparece en los programas que rehacen la tabla.
        if listed != fresh.len() {
            return Err(WRONG);
        }
        self.objects.append(&mut fresh);
        self.gap()?;
        let (place, len) = closing(self.cur.rest()).ok_or(WRONG)?;
        if place != start || !ends_line(&self.cur.buf[self.cur.pos - 1]) {
            return Err(WRONG);
        }
        self.cur.pos += len;
        Ok(start)
    }
    fn object(&mut self) -> Result<(Id, Object, Reader)> {
        let start = self.cur.pos;
        let id = Id(
            self.digits()?.try_into().map_err(|_| WRONG)?,
            self.digits()?.try_into().map_err(|_| WRONG)?,
        );
        self.blank();
        self.expect(b"obj")?;
        if !self.cur.rest().first().is_some_and(|&b| delimiter(b)) {
            return Err(WRONG);
        }
        let mut reader = Reader::default();
        let value = reader.read(&mut self.cur)?;
        reader.exact()?;
        if matches!(value, Value::Num(_)) && reader.loose.contains(&b""[..]) {
            return Err(WRONG);
        }
        self.blank();
        let mut stream = None;
        if self.cur.rest().starts_with(b"stream") {
            self.cur.pos += 6;
            self.cur.pos += match self.cur.rest() {
                [13, 10, ..] => 2,
                [10, ..] => 1,
                _ => return Err(WRONG),
            };
            let d = value.dict()?;
            let len = match d.req("Length")? {
                Value::Ref(id) => self.index.lookup(self.cur.buf, *id, 1)?.value.uint()?,
                _ => reader.whole(d, "Length")?,
            };
            let from = self.cur.pos;
            let end = from.checked_add(len).ok_or(WRONG)?;
            let rest = self.cur.buf.get(end..).ok_or(WRONG)?;
            let blank = rest.iter().take(2).take_while(|&&b| space(b)).count();
            self.cur.pos = end + blank;
            self.expect(b"endstream")?;
            self.blank();
            stream = Some(from..end);
        }
        self.expect(b"endobj")?;
        if self.cur.rest().first().is_some_and(|&b| !space(b)) {
            return Err(WRONG);
        }
        let source = Some(start..self.cur.pos);
        let object = Object {
            value,
            stream,
            source,
        };
        Ok((id, object, reader))
    }
    /// Hay programas que leen estos objetos en orden, sin mirar su posición, y
    /// otros que los buscan por su número.
    fn block(&mut self, id: Id, object: Object, reader: &Reader) -> Result<()> {
        let d = object.value.dict()?;
        let first = reader.whole(d, "First")?;
        reader.whole(d, "N")?;
        if id.1 != 0 {
            return Err(WRONG);
        }
        let block = self.index.unpack(self.cur.buf, id.0, object)?;
        self.decoded += block.bytes.len();
        if self.decoded > DECODED {
            return Err(Limit("objetos en flujo"));
        }
        let mut cur = Cursor::new(&block.bytes);
        cur.pos = first;
        let mut numbers = BTreeSet::new();
        for &(number, offset) in &block.offsets {
            let from = cur.pos;
            cur.pos += cur.rest().iter().take_while(|&&b| space(b)).count();
            if !(from..=cur.pos).contains(&offset) || !numbers.insert(number) {
                return Err(WRONG);
            }
            let mut reader = Reader::default();
            let value = reader.read(&mut cur)?;
            reader.exact()?;
            if matches!(value, Value::Num(_)) && reader.loose.contains(&b""[..]) {
                return Err(WRONG);
            }
        }
        let numbers = block.offsets.iter().map(|&(number, _)| number);
        self.blocks.insert(id.0, numbers.collect());
        Ok(())
    }
    /// Tabla clásica, con filas de veinte bytes (ISO 32000-2, 7.5.4).
    fn table(&mut self) -> Result<Vec<Row>> {
        self.expect(b"xref")?;
        self.line()?;
        let (mut rows, mut spans) = (Vec::new(), Vec::new());
        loop {
            self.blank();
            if self.cur.rest().starts_with(b"trailer") {
                break;
            }
            let (start, count) = (self.digits()?, self.digits()?);
            self.line()?;
            self.count(count)?;
            if start.saturating_add(count) > ROWS {
                return Err(Limit("referencias"));
            }
            spans.push([start, count]);
            let text = self.cur.rest().get(..count * 20).ok_or(WRONG)?;
            for (i, row) in text.as_chunks::<20>().0.iter().enumerate() {
                let number = |part: &[u8]| {
                    let digits = part.iter().all(u8::is_ascii_digit);
                    let fold = |n: usize, b: &u8| n * 10 + usize::from(b - b'0');
                    digits.then(|| part.iter().fold(0, fold)).ok_or(WRONG)
                };
                let (offset, generation) = (number(&row[..10])?, number(&row[11..16])?);
                let ends = matches!(row[18..], [32, 10 | 13] | [13, 10]);
                if row[10] != b' ' || row[16] != b' ' || !ends {
                    return Err(WRONG);
                }
                let entry = match row[17] {
                    b'n' => Entry::Plain(offset, generation.try_into().map_err(|_| WRONG)?),
                    b'f' => Entry::Free,
                    _ => return Err(WRONG),
                };
                rows.push((start + i, entry));
            }
            self.cur.pos += count * 20;
        }
        if spans.is_empty() || overlap(spans) {
            return Err(WRONG);
        }
        self.trailers.insert(self.cur.pos);
        self.expect(b"trailer")?;
        Ok(rows)
    }
    /// Tabla guardada en un flujo (7.5.8).
    fn compressed(&mut self, object: &Object, reader: &Reader) -> Result<Vec<Row>> {
        let d = object.value.dict()?;
        let numbers = |key: &str| {
            let list = d.req(key)?.array()?.iter().map(Value::uint);
            list.collect::<Result<Vec<_>>>()
        };
        if reader.loose.contains(&b"W"[..]) || reader.loose.contains(&b"Index"[..]) {
            return Err(WRONG);
        }
        let widths: [usize; 3] = numbers("W")?.try_into().map_err(|_| WRONG)?;
        let spans = match d.opt("Index") {
            Some(_) => numbers("Index")?,
            None => vec![0, reader.whole(d, "Size")?],
        };
        let (spans, []) = spans.as_chunks::<2>() else {
            return Err(WRONG);
        };
        let mut total = 0usize;
        for &[start, count] in spans {
            if start.saturating_add(count) > ROWS {
                return Err(Limit("referencias"));
            }
            self.count(count)?;
            total += count;
        }
        let stride: usize = widths.iter().fold(0, |sum, &w| sum.saturating_add(w));
        if !(1..=24).contains(&stride) || widths.iter().any(|&w| w > 8) || overlap(spans.to_vec()) {
            return Err(WRONG);
        }
        let range = object.stream.clone().ok_or(WRONG)?;
        let raw = (self.index.decode)(d, &self.cur.buf[range], total * stride)?;
        if raw.len() != total * stride {
            return Err(WRONG);
        }
        let numbers = spans
            .iter()
            .flat_map(|&[start, count]| start..start + count);
        let row = |(number, row): (usize, &[u8])| {
            let (kind, rest) = row.split_at(widths[0]);
            let (a, b) = rest.split_at(widths[1]);
            let field = |part: &[u8]| part.iter().fold(0u64, |n, &b| n << 8 | u64::from(b));
            let kind = if kind.is_empty() { 1 } else { field(kind) };
            let (a, b) = (field(a), field(b));
            let entry = match kind {
                0 => Entry::Free,
                1 => Entry::Plain(
                    a.try_into().map_err(|_| WRONG)?,
                    b.try_into().map_err(|_| WRONG)?,
                ),
                2 => Entry::Packed(
                    a.try_into().map_err(|_| WRONG)?,
                    b.try_into().map_err(|_| WRONG)?,
                ),
                _ => return Err(WRONG),
            };
            Ok((number, entry))
        };
        numbers.zip(raw.chunks_exact(stride)).map(row).collect()
    }
    /// Al rehacer la tabla, algunos programas también encuentran objetos dentro
    /// de cadenas y flujos.
    fn hidden(&self, from: usize) -> Result<()> {
        let bytes = self.cur.buf;
        let back = |mut end: usize, test: fn(&u8) -> bool| {
            let start = end;
            while end > from && test(&bytes[end - 1]) {
                end -= 1;
            }
            (end < start).then_some(end)
        };
        let blank = |b: &u8| space(*b);
        for at in (from..bytes.len()).filter(|&i| bytes[i] == b'o') {
            if !bytes[at..].starts_with(b"obj") {
                continue;
            }
            let start = back(at, blank)
                .and_then(|end| back(end, u8::is_ascii_digit))
                .and_then(|end| back(end, blank))
                .and_then(|end| back(end, u8::is_ascii_digit));
            if start.is_some_and(|start| !self.objects.contains_key(&start)) {
                return Err(WRONG);
            }
        }
        for at in (from..bytes.len()).filter(|&i| bytes[i] == b't') {
            let Some(rest) = bytes[at..].strip_prefix(b"trailer") else {
                continue;
            };
            let count = rest.iter().take_while(|&&b| space(b)).count();
            if rest[count..].starts_with(b"<<") && !self.trailers.contains(&at) {
                return Err(WRONG);
            }
        }
        Ok(())
    }
}

impl Index {
    /// Lo que hay desde `from` son revisiones completas de `old` que cualquier
    /// programa lee igual: cada una cita todos sus objetos y enlaza la anterior.
    pub fn extends(&self, old: &Self, bytes: &[u8], from: usize) -> Result<bool> {
        let mut cur = Cursor::new(bytes);
        cur.pos = from.min(bytes.len());
        let mut tail = Tail {
            index: self,
            old,
            cur,
            objects: BTreeMap::new(),
            blocks: BTreeMap::new(),
            trailers: BTreeSet::new(),
            rows: 0,
            decoded: 0,
        };
        match tail.walk() {
            Ok(()) => Ok(true),
            Err(error @ Limit(_)) => Err(error),
            Err(_) => Ok(false),
        }
    }
    /// Lee un objeto e indica si alguno de sus diccionarios repite una clave.
    /// Las cadenas de un documento cifrado quedan sin descifrar.
    pub fn examine(&self, bytes: &[u8], id: Id) -> Result<(Object, bool)> {
        let mut reader = Reader::default();
        let object = match self.entries.get(id.0 as usize).copied().map(Slot::entry) {
            Some(Entry::Plain(offset, g)) if g == id.1 => Self::plain_with(
                bytes,
                offset,
                id,
                |cur| reader.read(cur),
                |child| self.lookup(bytes, child, 1)?.value.uint(),
            )?,
            Some(Entry::Packed(n, i)) if id.1 == 0 => {
                let (block, offset) = self.packed(bytes, id, n, i, 0)?;
                Object {
                    value: reader.read(&mut at(&block.bytes, offset)?)?,
                    stream: None,
                    source: None,
                }
            }
            _ => return Err(Invalid("objeto ausente")),
        };
        Ok((object, reader.repeated))
    }
    /// Todos los objetos. Los de un mismo flujo salen seguidos, para
    /// descomprimirlo una sola vez.
    pub fn stored(&self) -> Vec<Id> {
        let (mut out, mut packed) = (Vec::new(), Vec::new());
        for (n, slot) in self.entries.iter().enumerate() {
            match slot.entry() {
                Entry::Plain(_, g) => out.push(Id(n as u32, g)),
                Entry::Packed(block, _) => packed.push((block, n as u32)),
                _ => {}
            }
        }
        packed.sort_unstable();
        out.extend(packed.into_iter().map(|(_, n)| Id(n, 0)));
        out
    }
    /// Bytes de flujos de objetos descomprimidos hasta ahora.
    pub fn decoded(&self) -> u64 {
        self.cache.lock().map_or(u64::MAX, |cache| cache.bytes)
    }
}
