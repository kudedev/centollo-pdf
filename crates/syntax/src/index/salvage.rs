//! Último recurso para mostrar un archivo dañado. Se recorre entero sin contar
//! con sus tablas y vale la última definición de cada objeto, como en una
//! actualización incremental. Nunca sirve para editar: lo que se omite aquí
//! puede ser justo lo que otro programa sí leería.
use super::*;

const MAX_BYTES: usize = 256 << 20;
const INVALID: Error = Invalid("archivo no recuperable");
/// Mayor número de objeto verosímil (ISO 32000-1, C.2). Uno superior es basura.
const MAX_OBJECT: usize = 8_388_607;
/// Bytes que se descomprimen en busca de objetos.
const MAX_PACKED: usize = 256 << 20;
/// Parte de una cadena que se lee aunque ya se haya releído demasiado.
const MIN_STRING: usize = 256;

/// Lo que el recorrido sabe de los objetos, por la posición de cada uno.
#[derive(Default)]
pub(super) struct Found {
    /// Cuerpo de cada flujo.
    bodies: HashMap<usize, Range<usize>>,
    /// Final de los que dejan una cadena sin cerrar.
    cut: HashMap<usize, usize>,
}
impl Found {
    /// El archivo hasta donde llega un objeto. Así una cadena sin cerrar no se
    /// lee hasta el final del archivo cada vez que se pide el suyo.
    pub fn until<'a>(&self, bytes: &'a [u8], offset: usize) -> &'a [u8] {
        self.cut.get(&offset).map_or(bytes, |&end| &bytes[..end])
    }
}

struct Scan {
    entries: Vec<u64>,
    /// Posición de la definición vigente de cada objeto.
    places: Vec<usize>,
    found: Found,
    packs: Vec<(u32, usize)>,
    trailer: Dict,
    catalog: Option<Id>,
}

fn ends_value(rest: &[u8]) -> bool {
    [
        b"endobj".as_slice(),
        b"endstream",
        b"stream",
        b"obj",
        b"xref",
        b"trailer",
        b"startxref",
    ]
    .iter()
    .any(|word| {
        rest.strip_prefix(*word)
            .is_some_and(|after| after.first().is_none_or(|&b| delimiter(b)))
    })
}

/// Lee un valor sin rechazarlo entero por una parte ilegible, que queda nula.
struct Loose<'a, 'b> {
    cur: Cursor<'a>,
    budget: usize,
    /// Bytes que aún se pueden releer por cadenas sin cerrar.
    spare: &'b mut usize,
    unclosed: bool,
}
impl Loose<'_, '_> {
    /// `None` si el objeto termina antes de dar un valor.
    fn value(&mut self, depth: usize) -> Option<Value> {
        self.cur.skip();
        let rest = self.cur.rest();
        self.budget = self.budget.checked_sub(1)?;
        let &first = rest.first()?;
        if ends_value(rest) {
            return None;
        }
        if depth > 64 {
            self.cur.pos += 1;
            return Some(Value::Null);
        }
        Some(match first {
            b'/' => Value::Name(self.name()),
            b'(' => self.string(),
            b'<' if rest.starts_with(b"<<") => {
                self.cur.pos += 2;
                Value::Dict(self.dict(depth))
            }
            b'<' => self.hex(),
            b'[' => {
                self.cur.pos += 1;
                Value::Array(self.array(depth))
            }
            b if delimiter(b) => {
                self.cur.pos += 1;
                Value::Null
            }
            _ => self.word(),
        })
    }
    fn dict(&mut self, depth: usize) -> Dict {
        let mut dict = Dict::new();
        loop {
            self.cur.skip();
            let rest = self.cur.rest();
            if rest.starts_with(b">>") {
                self.cur.pos += 2;
                return dict;
            }
            if rest.first() != Some(&b'/') {
                // Un resto sin clave se salta entero.
                match self.value(depth + 1) {
                    Some(_) => continue,
                    None => return dict,
                }
            }
            let key = self.name();
            self.cur.skip();
            if self.cur.rest().starts_with(b">>") {
                continue;
            }
            match self.value(depth + 1) {
                Some(value) => dict.insert(key, value),
                None => return dict,
            };
        }
    }
    fn array(&mut self, depth: usize) -> Vec<Value> {
        let mut out = Vec::new();
        loop {
            self.cur.skip();
            let rest = self.cur.rest();
            if rest.first() == Some(&b']') {
                self.cur.pos += 1;
                return out;
            }
            if rest.starts_with(b">>") {
                return out;
            }
            match self.value(depth + 1) {
                Some(value) => out.push(value),
                None => return out,
            }
        }
    }
    fn name(&mut self) -> Vec<u8> {
        let rest = &self.cur.rest()[1..];
        let len = rest
            .iter()
            .position(|&b| delimiter(b))
            .unwrap_or(rest.len());
        self.cur.pos += 1 + len;
        let raw = &rest[..len.min(65536)];
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while let Some(&b) = raw.get(i) {
            // Una almohadilla sin dos cifras detrás se representa a sí misma.
            if b == b'#'
                && let Some(&[h, l]) = raw.get(i + 1..i + 3)
                && let (Ok(h), Ok(l)) = (hex(h), hex(l))
            {
                out.push(h << 4 | l);
                i += 3;
            } else {
                out.push(b);
                i += 1;
            }
        }
        out
    }
    fn string(&mut self) -> Value {
        let from = self.cur.pos;
        // Miles de cadenas sin cerrar no pueden leer cada una hasta el final.
        let window = (*self.spare).max(MIN_STRING);
        let end = self.cur.buf.len().min(from.saturating_add(window));
        let mut cur = Cursor {
            buf: &self.cur.buf[..end],
            pos: from,
        };
        if let Ok(value) = cur.string() {
            self.cur.pos = cur.pos;
            return value;
        }
        self.unclosed = true;
        *self.spare = self.spare.saturating_sub(cur.pos - from);
        // Sin cierre. Se conserva su línea y se sigue leyendo detrás.
        self.cur.pos += 1;
        let line = self.cur.rest();
        let len = line
            .iter()
            .position(|b| matches!(b, 10 | 13))
            .unwrap_or(line.len());
        self.cur.pos += len;
        Value::Bytes(line[..len.min(65536)].to_vec())
    }
    fn hex(&mut self) -> Value {
        self.cur.pos += 1;
        let rest = self.cur.rest();
        let len = rest
            .iter()
            .position(|&b| matches!(b, b'>' | b'<' | b'/'))
            .unwrap_or(rest.len());
        self.cur.pos += len + usize::from(rest.get(len) == Some(&b'>'));
        let digits: Vec<u8> = rest[..len.min(32 << 20)]
            .iter()
            .filter_map(|&b| hex(b).ok())
            .collect();
        Value::Bytes(
            digits
                .chunks(2)
                .map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0))
                .collect(),
        )
    }
    fn word(&mut self) -> Value {
        let from = self.cur.pos;
        let rest = self.cur.rest();
        let len = rest
            .iter()
            .position(|&b| delimiter(b))
            .unwrap_or(rest.len());
        let word = &rest[..len];
        self.cur.pos += len;
        match word {
            b"true" => return Value::Bool(true),
            b"false" => return Value::Bool(false),
            _ => {}
        }
        let mut end = word
            .iter()
            .position(|b| !matches!(b, b'+' | b'-'))
            .unwrap_or(len);
        let digits = end;
        let mut point = false;
        while let Some(&b) = word.get(end) {
            if !(b.is_ascii_digit() || b == b'.' && !point) {
                break;
            }
            point |= b == b'.';
            end += 1;
        }
        let text = std::str::from_utf8(&word[digits..end]).unwrap_or_default();
        let Ok(n) = text.parse::<f64>() else {
            return Value::Null;
        };
        if end < len {
            // «123endobj» son dos palabras. En otro caso el resto se descarta.
            if word[end..].starts_with(b"endobj") {
                self.cur.pos = from + end;
            }
        } else if digits == 0 && !point && n <= f64::from(u32::MAX) {
            let mut look = self.cur;
            if let Ok(g) = look.uint()
                && let Ok(g) = u16::try_from(g)
                && look.expect(b"R").is_ok()
            {
                self.cur = look;
                return Value::Ref(Id(n as u32, g));
            }
        }
        let negative = word[..digits].contains(&b'-');
        Value::Num(if negative { -n } else { n })
    }
}

impl Cursor<'_> {
    /// Lee un operando mal escrito de un contenido. Lo que no se entiende queda
    /// nulo. Solo para mostrar. De `spare` se descuenta lo que se lee dos veces.
    pub fn recover_operand(&mut self, spare: &mut usize) -> Option<Value> {
        let mut loose = Loose {
            cur: *self,
            budget: 1_000_000,
            spare,
            unclosed: false,
        };
        let value = loose.value(0);
        self.pos = loose.cur.pos;
        value
    }
}

/// Lo que ya se sabe de los cierres del archivo, para no volver a buscarlos
/// desde cada objeto.
#[derive(Default)]
struct Closings {
    /// Desde aquí no hay ninguno.
    open: Option<usize>,
    /// Aquí no hay ningún flujo cerrado seguido del final de su objeto.
    loose: Range<usize>,
}

/// Si detrás del cierre de un flujo termina también su objeto, o empieza otro.
fn ends_object(rest: &[u8]) -> bool {
    let rest = &rest[..rest.len().min(4096)];
    let number = |rest: &mut &[u8]| {
        let text = rest.trim_ascii_start();
        let len = text.iter().take_while(|b| b.is_ascii_digit()).count();
        *rest = &text[len..];
        (1..=10).contains(&len)
    };
    let mut next = rest;
    let header = number(&mut next) && number(&mut next);
    rest.trim_ascii_start().starts_with(b"endobj")
        || header && next.trim_ascii_start().starts_with(b"obj")
}

/// Cuerpo del flujo cuya palabra `stream` termina en `at`. Si la longitud no
/// lleva a su cierre se busca: el bueno es el que precede a `endobj` o, si
/// falta, a otro objeto.
fn body(bytes: &[u8], at: usize, declared: Option<usize>, closings: &mut Closings) -> Range<usize> {
    let line = bytes[at..]
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(0);
    let start = at
        + match &bytes[at + line..] {
            [13, 10, ..] => line + 2,
            [10 | 13, ..] => line + 1,
            _ => 0,
        };
    let closes = |end: usize| {
        let mut cur = Cursor {
            buf: bytes,
            pos: end,
        };
        // Muchos flujos pueden declarar el mismo final lejano.
        let blank = cur.rest().iter().take(4096);
        cur.pos += blank.take_while(|&&b| space(b)).count();
        cur.rest().starts_with(b"endstream") || cur.rest().starts_with(b"endobj")
    };
    if let Some(end) = declared
        .and_then(|len| start.checked_add(len))
        .filter(|&end| end <= bytes.len() && closes(end))
    {
        return start..end;
    }
    if closings.open.is_some_and(|from| from <= start) {
        return start..bytes.len();
    }
    let mut first = None;
    let mut pos = start;
    let end = loop {
        let Some(found) = bytes[pos..].windows(3).position(|w| w == b"end") else {
            if first.is_none() {
                closings.open = Some(start);
            }
            closings.loose = start..bytes.len();
            break first.unwrap_or(bytes.len());
        };
        pos += found;
        if bytes[pos..].starts_with(b"endstream") {
            if ends_object(&bytes[pos + 9..]) {
                break pos;
            }
            let end = *first.get_or_insert(pos);
            if closings.loose.contains(&start) && closings.loose.contains(&pos) {
                break end;
            }
        } else if bytes[pos..].starts_with(b"endobj") {
            closings.loose = start..pos;
            break first.unwrap_or(pos);
        }
        pos += 3;
    };
    let end = match &bytes[start..end] {
        [.., 13, 10] => end - 2,
        [.., 10 | 13] => end - 1,
        _ => end,
    };
    start..end
}

/// Número, generación y comienzo de la cabecera cuya palabra `obj` está en `at`.
fn header_before(bytes: &[u8], at: usize) -> Option<(usize, u16, usize)> {
    if bytes.get(at + 3).is_some_and(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let back = |mut end: usize, accept: fn(u8) -> bool, most: usize| {
        let from = end;
        while end > 0 && from - end < most && accept(bytes[end - 1]) {
            end -= 1;
        }
        end
    };
    let digits = |b: u8| b.is_ascii_digit();
    let generation = back(at, space, 16);
    let first = back(generation, digits, 6);
    let gap = back(first, space, 16);
    let start = back(gap, digits, 11);
    if first == generation || gap == first || start == gap {
        return None;
    }
    let number = |range: Range<usize>| std::str::from_utf8(&bytes[range]).ok()?.parse().ok();
    let n: usize = number(start..gap)?;
    Some((n, number(first..generation)?.try_into().ok()?, start))
}

impl Scan {
    fn new(bytes: &[u8], limit: usize) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(INVALID);
        }
        let mut me = Self {
            entries: Vec::new(),
            places: Vec::new(),
            found: Found::default(),
            packs: Vec::new(),
            trailer: Dict::new(),
            catalog: None,
        };
        let mut spare = bytes.len().saturating_mul(4).max(1 << 20);
        let mut closings = Closings::default();
        let mut pos = 0;
        while let Some(found) = bytes[pos..]
            .iter()
            .position(|b| matches!(b, b'o' | b't' | b'x'))
        {
            pos += found;
            let rest = &bytes[pos..];
            if rest.starts_with(b"obj")
                && let Some((n, generation, start)) = header_before(bytes, pos)
            {
                pos += 3;
                if n == 0 || n > MAX_OBJECT {
                    continue;
                }
                if n >= limit {
                    return Err(Limit("referencias"));
                }
                pos = me.object(
                    bytes,
                    pos,
                    (Id(n as u32, generation), start),
                    (&mut spare, &mut closings),
                )?;
            } else if rest.starts_with(b"trailer") {
                let mut loose = Loose {
                    cur: Cursor {
                        buf: bytes,
                        pos: pos + 7,
                    },
                    budget: 1_000_000,
                    spare: &mut spare,
                    unclosed: false,
                };
                if let Some(Value::Dict(d)) = loose.value(0) {
                    me.close(&d);
                }
                pos = loose.cur.pos.max(pos + 7);
            } else if rest.starts_with(b"xref") && rest.get(4).is_some_and(|&b| space(b)) {
                let mut cur = Cursor {
                    buf: bytes,
                    pos: pos + 4,
                };
                me.release(&mut cur);
                pos = cur.pos;
            } else {
                pos += 1;
            }
        }
        Ok(me)
    }
    fn close(&mut self, d: &Dict) {
        for key in ["Root", "Encrypt", "ID", "Info"] {
            if let Some(value) = d.opt(key) {
                self.trailer.insert(key.into(), value.clone());
            }
        }
    }
    fn object(
        &mut self,
        bytes: &[u8],
        from: usize,
        (id, start): (Id, usize),
        (spare, closings): (&mut usize, &mut Closings),
    ) -> Result<usize> {
        let mut loose = Loose {
            cur: Cursor {
                buf: bytes,
                pos: from,
            },
            budget: 1_000_000,
            spare,
            unclosed: false,
        };
        let value = loose.value(0);
        let mut cur = loose.cur;
        if loose.unclosed {
            self.found.cut.insert(start, cur.pos);
        }
        if let Some(Value::Dict(d)) = &value {
            cur.skip();
            let ty = d.opt("Type").and_then(|v| v.name().ok());
            if cur.rest().starts_with(b"stream") {
                let declared = d.opt("Length").and_then(|v| v.uint().ok());
                let range = body(bytes, cur.pos + 6, declared, closings);
                // Sin ningún cierre detrás el flujo llega al final del archivo,
                // pero los objetos que siguen se buscan igualmente.
                cur.pos = if range.end == bytes.len()
                    && closings.open.is_some_and(|o| o <= range.start)
                {
                    range.start
                } else {
                    range.end
                };
                self.found.bodies.insert(start, range);
                match ty {
                    Some(b"XRef") => self.close(d),
                    Some(b"ObjStm") => self.packs.push((id.0, start)),
                    _ => {}
                }
            } else if ty == Some(b"Catalog") {
                self.catalog = Some(id);
            }
        }
        let i = id.0 as usize;
        if i >= self.entries.len() {
            self.entries
                .try_reserve(i + 1 - self.entries.len())
                .map_err(|_| Limit("referencias"))?;
            self.entries.resize(i + 1, 0);
            self.places.resize(i + 1, 0);
        }
        self.entries[i] = Slot::new(Entry::Plain(start, id.1))?.0;
        self.places[i] = start;
        Ok(cur.pos.max(from))
    }
    /// Un objeto que una tabla posterior da por libre sigue borrado. El cursor
    /// queda donde la tabla deja de entenderse, para no volver a leerla.
    fn release(&mut self, cur: &mut Cursor) -> Option<()> {
        let uint = |cur: &mut Cursor| {
            cur.skip();
            let mut look = *cur;
            let n = look.uint().ok()?;
            *cur = look;
            Some(n)
        };
        loop {
            let (first, count) = (uint(cur)?, uint(cur)?);
            for i in first..first.saturating_add(count) {
                let (_, generation) = (uint(cur)?, uint(cur)?);
                cur.skip();
                let free = match cur.rest() {
                    [b'f', ..] => true,
                    [b'n', ..] => false,
                    _ => return None,
                };
                cur.pos += 1;
                if free
                    && generation != 65535
                    && let Some(slot) = self.entries.get_mut(i)
                    && matches!(Slot(*slot).entry(), Entry::Plain(..))
                {
                    *slot = 1;
                }
            }
        }
    }
}

/// Lee un objeto por su posición con los cuerpos hallados en el recorrido.
pub(super) fn read(bytes: &[u8], offset: usize, id: Id, found: &Found) -> Result<Object> {
    let bytes = found.until(bytes, offset);
    let head = &bytes[offset.min(bytes.len())..];
    let at = head[..head.len().min(48)]
        .windows(3)
        .position(|w| w == b"obj")
        .ok_or(INVALID)?;
    match header_before(bytes, offset + at) {
        Some((n, generation, _)) if n == id.0 as usize && generation == id.1 => {}
        _ => return Err(INVALID),
    }
    let mut spare = 1 << 16;
    let mut loose = Loose {
        cur: Cursor {
            buf: bytes,
            pos: offset + at + 3,
        },
        budget: 1_000_000,
        spare: &mut spare,
        unclosed: false,
    };
    let mut value = loose.value(0).unwrap_or(Value::Null);
    let mut end = loose.cur.pos;
    let stream = found.bodies.get(&offset).cloned();
    if let (Some(range), Value::Dict(d)) = (&stream, &mut value) {
        d.insert(b"Length".to_vec(), Value::Num(range.len() as f64));
        end = range.end;
    }
    Ok(Object {
        value,
        stream,
        source: Some(offset..end),
    })
}

impl Index {
    /// Reconstruye el índice de un archivo dañado recorriéndolo entero.
    pub fn rebuild(bytes: &[u8], decode: Decode, limit: usize, _password: &str) -> Result<Self> {
        let mut scan = Scan::new(bytes, limit.min(8_000_000))?;
        let trailer = std::mem::take(&mut scan.trailer);
        let (packs, places, catalog) = (
            std::mem::take(&mut scan.packs),
            std::mem::take(&mut scan.places),
            scan.catalog,
        );
        let mut me = Self::salvaged(scan, decode);
        if let Some(entry) = trailer.opt("Encrypt") {
            // Sin un diccionario legible no hay nada que descifrar. La página se
            // muestra con lo que se pueda leer de ella.
            if let Value::Dict(_) = me.resolve(bytes, entry.clone()).unwrap_or(Value::Null) {
                #[cfg(not(feature = "passwords"))]
                return Err(Unsupported("cifrado"));
                #[cfg(feature = "passwords")]
                {
                    let id = match trailer.opt("ID") {
                        Some(Value::Array(a)) => match a.first() {
                            Some(Value::Bytes(b)) => b.as_slice(),
                            _ => &[],
                        },
                        _ => &[],
                    };
                    me.protection = Some(Arc::new(protection::Protection::open(
                        &me, bytes, entry, id, _password, true,
                    )?));
                }
            }
        }
        me.unpack_all(bytes, packs, places, limit)?;
        me.info = trailer.get(b"Info".as_slice()).cloned();
        me.root = me
            .catalog(bytes, trailer.opt("Root"), catalog)
            .ok_or(Invalid("catálogo"))?;
        Ok(me)
    }
    /// La misma reconstrucción para un documento cuyo índice sí se pudo abrir.
    pub(super) fn rebuilt(&self, bytes: &[u8], limit: usize) -> Result<Self> {
        let mut scan = Scan::new(bytes, limit.min(8_000_000))?;
        let (packs, places) = (
            std::mem::take(&mut scan.packs),
            std::mem::take(&mut scan.places),
        );
        let mut me = Self::salvaged(scan, self.decode);
        #[cfg(feature = "passwords")]
        {
            me.protection = self.protection.clone();
        }
        me.unpack_all(bytes, packs, places, limit)?;
        me.root = self.root;
        Ok(me)
    }
    fn salvaged(scan: Scan, decode: Decode) -> Self {
        Self {
            root: Id::default(),
            entries: scan.entries,
            single_classic: false,
            info: None,
            decode,
            cache: Mutex::default(),
            recovery: None,
            found: Some(Box::new(scan.found)),
            #[cfg(feature = "write")]
            revision: Revision {
                repaired: true,
                depth: 1,
                ..Default::default()
            },
            #[cfg(feature = "passwords")]
            protection: None,
        }
    }
    /// Añade los objetos comprimidos. Entre dos definiciones vale la que está
    /// más adelante en el archivo.
    fn unpack_all(
        &mut self,
        bytes: &[u8],
        packs: Vec<(u32, usize)>,
        mut places: Vec<usize>,
        limit: usize,
    ) -> Result<()> {
        let mut decoded = 0;
        for (n, place) in packs {
            if !matches!(Slot(self.entries[n as usize]).entry(), Entry::Plain(at, _) if at == place)
                || decoded > MAX_PACKED
            {
                continue;
            }
            let Ok(block) = self.block(bytes, n, 0) else {
                continue;
            };
            decoded += block.bytes.len();
            for (i, &(object, _)) in block.offsets.iter().enumerate() {
                let at = object as usize;
                if at == 0 || at > MAX_OBJECT || object == n {
                    continue;
                }
                if at >= limit {
                    return Err(Limit("referencias"));
                }
                if at >= self.entries.len() {
                    self.entries
                        .try_reserve(at + 1 - self.entries.len())
                        .map_err(|_| Limit("referencias"))?;
                    self.entries.resize(at + 1, 0);
                    places.resize(at + 1, 0);
                }
                if places[at] <= place {
                    self.entries[at] = Slot::new(Entry::Packed(n, i as u32))?.0;
                    places[at] = place;
                }
            }
        }
        Ok(())
    }
    fn catalog(&self, bytes: &[u8], root: Option<&Value>, found: Option<Id>) -> Option<Id> {
        let usable = |id: &Id| {
            let object = self.get(bytes, *id).ok();
            object.is_some_and(|o| o.value.dict().is_ok_and(|d| d.opt("Pages").is_some()))
        };
        let named = root.and_then(|v| v.id().ok()).filter(usable);
        named.or(found.filter(usable)).or_else(|| {
            // Puede estar comprimido, sin un cierre que lo señale.
            let packed = self
                .entries
                .iter()
                .enumerate()
                .filter(|&(_, &slot)| matches!(Slot(slot).entry(), Entry::Packed(..)));
            packed
                .take(100_000)
                .map(|(n, _)| Id(n as u32, 0))
                .find(|id| {
                    let object = self.get(bytes, *id).ok();
                    object.is_some_and(|o| {
                        o.value.dict().is_ok_and(|d| {
                            d.opt("Type").and_then(|v| v.name().ok()) == Some(b"Catalog")
                                && d.opt("Pages").is_some()
                        })
                    })
                })
        })
    }
}
