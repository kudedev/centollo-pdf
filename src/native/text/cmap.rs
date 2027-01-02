//! CMap ToUnicode (ISO 32000-2, 9.10.3) y métricas de las fuentes CID.
mod embedded;
use super::*;
use centollo_syntax::Cursor;
pub(super) use embedded::{Code, Encoding};
#[cfg(feature = "cjk")]
pub(super) use embedded::{Rows, Space};

fn bytes(v: Value) -> Result<Vec<u8>> {
    if let Value::Bytes(b) = v
        && !b.is_empty()
        && b.len() <= 256
    {
        Ok(b)
    } else {
        Err(Error::Pdf("cadena de CMap"))
    }
}
fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |n, &b| n << 8 | u32::from(b))
}
fn code(c: &mut Cursor) -> Result<(u32, usize)> {
    let b = bytes(c.operand()?)?;
    if b.len() > 4 {
        return Err(Error::Pdf("longitud de CMap"));
    }
    Ok((number(&b), b.len()))
}
/// Texto de destino, de hasta 512 bytes. Vacío si el código no representa nada.
fn target(v: Value) -> Result<Vec<u8>> {
    match v {
        Value::Bytes(b) if b.len() <= 512 => Ok(b),
        _ => Err(Error::Pdf("cadena de CMap")),
    }
}
fn utf16(raw: &[u8]) -> Result<String> {
    if !raw.len().is_multiple_of(2) {
        return Err(Error::Pdf("UTF-16 de CMap"));
    }
    let units = raw
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_be_bytes);
    Ok(char::decode_utf16(units)
        .map(|v| v.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect())
}
/// Un intervalo UTF-16 consecutivo puede describir todo el plano básico.
/// Guardar el primer intervalo largo en lugar de crear miles de cadenas.
/// Las entradas posteriores (incluido un CMap derivado) tienen prioridad.
#[derive(Debug, Default)]
pub(super) struct Unicode {
    pub explicit: HashMap<u64, String>,
    mixed: bool,
    linear: Option<(std::ops::RangeInclusive<u64>, u16)>,
}
impl Unicode {
    pub fn new(mixed: bool) -> Self {
        Self {
            mixed,
            ..Self::default()
        }
    }

    // Con longitud fija se toleran los ceros de relleno de algunos productores.
    // Con varias longitudes, <01> y <0001> pueden ser dos letras distintas.
    fn key(&self, source: u32, width: usize) -> u64 {
        let prefix = if self.mixed { (width as u64) << 32 } else { 0 };
        prefix | u64::from(source)
    }

    pub fn get<'a>(&'a self, code: &Code, buf: &'a mut [u8; 4]) -> Option<&'a str> {
        self.lookup(self.key(code.source, code.width), buf)
    }

    // Los productores suelen dividir un tramo consecutivo en grupos de
    // 256 códigos. Conservarlo compacto también entre bloques beginbfrange.
    fn consecutive(&mut self, first: u64, last: u64, unit: u16) -> bool {
        if !self.explicit.is_empty() {
            return false;
        }
        if let Some((range, start)) = &mut self.linear {
            let origin = *range.start();
            if range.end().checked_add(1) != Some(first)
                || start.wrapping_add((first - origin) as u16) != unit
            {
                return false;
            }
            *range = origin..=last;
        } else {
            self.linear = Some((first..=last, unit));
        }
        true
    }

    pub fn is_empty(&self) -> bool {
        self.linear.is_none() && self.explicit.is_empty()
    }

    fn scalar(first: u16, offset: u64) -> char {
        let unit = first.wrapping_add(offset as u16);
        char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER)
    }

    pub fn lookup<'a>(&'a self, code: u64, buf: &'a mut [u8; 4]) -> Option<&'a str> {
        if let Some(text) = self.explicit.get(&code) {
            return Some(text);
        }
        let (range, first) = self.linear.as_ref()?;
        if !range.contains(&code) {
            return None;
        }
        Some(Self::scalar(*first, code - range.start()).encode_utf8(buf))
    }

    /// Las codificaciones simples y las fuentes de sustitución consultan
    /// o completan el mapa entero al elegir los glifos.
    pub fn expand(&mut self) {
        if let Some((range, first)) = self.linear.take() {
            for (i, code) in range.enumerate() {
                self.explicit
                    .entry(code)
                    .or_insert_with(|| Self::scalar(first, i as u64).to_string());
            }
        }
    }
}

/// Añade las correspondencias de un CMap a las del que toma como base.
pub(super) fn parse(data: &[u8], mut map: Unicode) -> Result<Unicode> {
    let mut c = Cursor::new(data);
    let mut count = 0usize;
    let mut total = 0usize;
    let mut dictionaries = 0usize;
    loop {
        c.skip();
        let Some(&next) = c.rest().first() else { break };
        // El prólogo de un CMap es PostScript. CIDSystemInfo puede contener
        // «def» tras cada valor, que no es sintaxis de diccionario PDF.
        if c.rest().starts_with(b"<<") {
            if dictionaries == 32 {
                return Err(Error::Limit("diccionarios de CMap"));
            }
            dictionaries += 1;
            c.pos += 2;
            continue;
        }
        if dictionaries != 0 && c.rest().starts_with(b">>") {
            dictionaries -= 1;
            c.pos += 2;
            continue;
        }
        if matches!(next, b'/' | b'<' | b'[' | b'(') {
            c.operand()?;
            continue;
        }
        let w = c.word()?;
        if dictionaries != 0 {
            continue;
        }
        match w {
            b"beginbfchar" | b"beginbfrange" => {
                if count > 65536 {
                    return Err(Error::Limit("CMap"));
                }
                for _ in 0..count {
                    let (first, width) = code(&mut c)?;
                    let (last, end_width) = if w == b"beginbfrange" {
                        code(&mut c)?
                    } else {
                        (first, width)
                    };
                    // Un intervalo no puede atravesar espacios de código
                    // con distinta longitud. Validarlo antes de expandirlo.
                    if width != end_width || last < first {
                        return Err(Error::Pdf("intervalo de CMap"));
                    }
                    let len = ((last - first) as usize).saturating_add(1);
                    total = len.saturating_add(total);
                    if total > 65536 {
                        return Err(Error::Limit("entradas CMap"));
                    }
                    let first = map.key(first, width);
                    let last = map.key(last, width);
                    let v = c.operand()?;
                    if let Value::Array(values) = v {
                        if values.len() > len {
                            return Err(Error::Pdf("array de CMap"));
                        }
                        for (index, value) in (first..=last).zip(values) {
                            map.explicit.insert(index, utf16(&target(value)?)?);
                        }
                    } else {
                        let mut raw = target(v)?;
                        if len >= 256
                            && let [hi, lo] = raw[..]
                            && map.consecutive(first, last, u16::from_be_bytes([hi, lo]))
                        {
                            continue;
                        }
                        for index in first..=last {
                            map.explicit.insert(index, utf16(&raw)?);
                            for b in raw.iter_mut().rev() {
                                *b = b.wrapping_add(1);
                                if *b != 0 {
                                    break;
                                }
                            }
                        }
                    }
                }
                c.expect(if w == b"beginbfchar" {
                    b"endbfchar"
                } else {
                    b"endbfrange"
                })?;
            }
            // El mapa heredado llega por UseCMap.
            _ => {
                count = std::str::from_utf8(w)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0)
            }
        }
    }
    if dictionaries != 0 {
        return Err(Error::Pdf("diccionario de CMap"));
    }
    Ok(map)
}
#[derive(Default)]
pub(super) struct Cid {
    pub vertical: Option<Vertical>,
    pub widths: HashMap<u16, f64>,
    pub fallback: f64,
    pub ids: Option<Vec<u8>>,
}
impl Cid {
    pub fn load(doc: &Document, d: &Dict, vertical: bool) -> Result<Self> {
        if !matches!(d.req("Subtype")?.name()?, b"CIDFontType2" | b"CIDFontType0") {
            return Err(Error::Unsupported("tipo CID"));
        }
        // Los índices solo se refieren al programa incrustado, nunca al
        // tipo de letra sustituto del sistema (9.7.4.2).
        let embedded = if let Some(fd) = d.opt("FontDescriptor") {
            let descriptor = doc.resolve(fd)?;
            let fd = descriptor.dict()?;
            fd.opt("FontFile2").is_some() || fd.opt("FontFile3").is_some()
        } else {
            false
        };
        let ids = if embedded
            && let Some(v) = d.opt("CIDToGIDMap")
            && v.name().ok() != Some(b"Identity")
        {
            let obj = doc.object(v.id()?)?;
            Some(doc.decode(
                obj.value.dict()?,
                &doc.stream(v.id()?, &obj, "CIDToGIDMap")?,
                131072,
            )?)
        } else {
            None
        };
        let mut widths = HashMap::new();
        if let Some(w) = d.opt("W") {
            let value = doc.resolve(w)?;
            let mut list = value.array()?.iter();
            let mut count = 0;
            while let Some(start) = list.next() {
                let entry = list.next().ok_or(Error::Pdf("anchuras CID"))?;
                // Un rango completamente fuera de los CID de 16 bits no
                // representa ningún glifo. Consumirlo sin expandirlo.
                if doc.preview()
                    && start.number()? > 65535.
                    && entry.number().is_ok_and(|v| v > 65535.)
                {
                    list.next().ok_or(Error::Pdf("ancho CID"))?.number()?;
                    continue;
                }
                let start = start.uint()?;
                if let Value::Array(a) = entry {
                    for (i, v) in a.iter().enumerate() {
                        let code = (start + i).try_into().map_err(|_| Error::Pdf("CID"))?;
                        widths.insert(code, v.number()? / 1000.);
                    }
                } else {
                    let end = entry.uint()?;
                    if start > end || end > 65535 {
                        return Err(Error::Pdf("anchos CID"));
                    }
                    count += end - start + 1;
                    if count > 65536 {
                        return Err(Error::Limit("anchos CID"));
                    }
                    let width = list.next().ok_or(Error::Pdf("ancho CID"))?.number()? / 1000.;
                    for k in start..=end {
                        widths.insert(k as u16, width);
                    }
                }
            }
        }
        let fallback = d.opt("DW").map(Value::number).transpose()?.unwrap_or(1000.) / 1000.;
        Ok(Self {
            vertical: vertical.then(|| Vertical::load(doc, d)).transpose()?,
            ids,
            widths,
            fallback,
        })
    }
    /// Glifo de un CID. Los que faltan en CIDToGIDMap usan el del CID 0
    /// (ISO 32000-2, 9.7.6.3).
    pub fn glyph(&self, code: u16) -> skrifa::GlyphId {
        let id = if let Some(data) = &self.ids {
            let ids = data.as_chunks::<2>().0;
            let id = ids.get(code as usize).or(ids.first());
            id.map_or(0, |p| u16::from_be_bytes(*p))
        } else {
            code
        };
        skrifa::GlyphId::new(id as u32)
    }
}
pub(super) struct Vertical {
    default: [f64; 2],
    metrics: HashMap<u16, [f64; 3]>,
}
impl Vertical {
    fn load(doc: &Document, d: &Dict) -> Result<Self> {
        let default = d
            .opt("DW2")
            .map(|v| doc.resolve(v)?.numbers().map_err(Error::from))
            .transpose()?
            .unwrap_or([880., -1000.]);
        let mut metrics = HashMap::new();
        if let Some(value) = d.opt("W2") {
            let list = doc.resolve(value)?;
            let mut list = list.array()?.iter();
            let missing = || Error::Pdf("métricas verticales CID");
            let mut total = 0;
            while let Some(first) = list.next() {
                let item = list.next().ok_or_else(missing)?;
                let triple = |v: &[Value; 3]| -> Result<[f64; 3]> {
                    Ok([v[0].number()?, v[1].number()?, v[2].number()?].map(|x| x / 1000.))
                };
                if doc.preview()
                    && first.number()? > 65535.
                    && item.number().is_ok_and(|v| v > 65535.)
                {
                    triple(list.as_slice().first_chunk().ok_or_else(missing)?)?;
                    list.nth(2);
                    continue;
                }
                let first = u16::try_from(first.uint()?).map_err(|_| Error::Pdf("CID"))?;
                if let Value::Array(values) = item {
                    let (triples, rest) = values.as_chunks::<3>();
                    if !rest.is_empty() || triples.len() + first as usize > 65536 {
                        return Err(Error::Pdf("W2"));
                    }
                    total += triples.len();
                    if total > 65536 {
                        return Err(Error::Limit("W2"));
                    }
                    for (i, t) in triples.iter().enumerate() {
                        metrics.insert(first + i as u16, triple(t)?);
                    }
                } else {
                    let last = u16::try_from(item.uint()?).map_err(|_| Error::Pdf("CID"))?;
                    if last < first || list.len() < 3 {
                        return Err(Error::Pdf("W2"));
                    }
                    total += usize::from(last - first) + 1;
                    if total > 65536 {
                        return Err(Error::Limit("W2"));
                    }
                    let numbers = triple(list.as_slice().first_chunk().ok_or(Error::Pdf("W2"))?)?;
                    list.nth(2);
                    for i in first..=last {
                        metrics.insert(i, numbers);
                    }
                }
            }
        }
        Ok(Self {
            default: default.map(|n| n / 1000.),
            metrics,
        })
    }
}
impl Cid {
    pub fn vertical_metrics(&self, code: u16) -> Option<[f64; 3]> {
        let vert = self.vertical.as_ref()?;
        let w = self.widths.get(&code).copied().unwrap_or(self.fallback);
        Some(vert.metrics.get(&code).copied().unwrap_or([
            vert.default[1],
            w * 0.5,
            vert.default[0],
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_code_width_is_not_a_valid_but_expensive_range() {
        for (start, expected) in [
            ("0000", Error::Pdf("intervalo de CMap")),
            ("00000000", Error::Limit("entradas CMap")),
        ] {
            let source = format!("1 beginbfrange <{start}> <FFFFFFFF> <> endbfrange");
            let error = parse(source.as_bytes(), Unicode::default()).unwrap_err();
            assert_eq!(error.to_string(), expected.to_string());
        }
    }
    #[test]
    fn mixed_linear_range_keeps_its_width_when_expanded() {
        let map = parse(
            b"1 beginbfrange <0000> <00ff> <0041> endbfrange",
            Unicode::new(true),
        )
        .unwrap();
        let mut map = parse(b"2 beginbfchar <01> <0058> <0002> <> endbfchar", map).unwrap();
        for _ in 0..2 {
            let lookup = |source, width| {
                let code = Code {
                    source,
                    width,
                    cid: 0,
                };
                map.get(&code, &mut [0; 4]).map(str::to_owned)
            };
            assert_eq!(lookup(1, 1).as_deref(), Some("X"));
            assert_eq!(lookup(1, 2).as_deref(), Some("B"));
            assert_eq!(lookup(2, 2).as_deref(), Some(""));
            assert_eq!(lookup(1, 3), None);
            map.expand();
        }
    }

    #[test]
    fn consecutive_ranges_keep_their_offsets_and_inherited_exceptions() {
        let base = parse(
            b"1 beginbfrange <0000> <00ff> <ff00> endbfrange
              2 beginbfrange <0100> <01ff> <0000> <0200> <02ff> <0100> endbfrange",
            Unicode::default(),
        )
        .unwrap();
        assert!(base.explicit.is_empty());
        let mut buf = [0; 4];
        assert_eq!(base.lookup(0x141, &mut buf), Some("A"));
        let map = parse(
            b"2 beginbfrange <0300> <03ff> <0041> <0200> <02ff> <0042> endbfrange",
            base,
        )
        .unwrap();
        assert_eq!(map.lookup(0x300, &mut buf), Some("A"));
        assert_eq!(map.lookup(0x200, &mut buf), Some("B"));
        assert_eq!(map.lookup(0x141, &mut buf), Some("A"));
    }
    #[test]
    fn large_unicode_ranges_preserve_overrides_surrogates_and_wrap() {
        let base = parse(
            b"1 beginbfrange <0000> <FFFF> <0001> endbfrange",
            Unicode::default(),
        )
        .unwrap();
        assert!(base.explicit.is_empty());
        let mut map = parse(b"2 beginbfchar <0041> <00660069> <0042> <> endbfchar", base).unwrap();
        let mut buf = [0; 4];
        for (code, text) in [
            (0x40, "A"),
            (0x41, "fi"),
            (0x42, ""),
            (0xd7ff, "�"),
            (0xffff, "\0"),
        ] {
            assert_eq!(map.lookup(code, &mut buf), Some(text));
        }
        assert_eq!(map.lookup(65536, &mut buf), None);
        map.expand();
        assert_eq!(map.explicit.len(), 65536);
        assert_eq!(map.explicit[&0x41], "fi");
        assert_eq!(map.explicit[&0xd7ff], "�");
    }
    #[test]
    fn ranges_and_ligatures() {
        let m=parse(b"1 beginbfchar <01> <00660069> endbfchar 2 beginbfrange <02> <04> <0041> <06> <07> [<00F1> <D83DDE80>] endbfrange", Unicode::default()).unwrap();
        assert_eq!(m.explicit[&1], "fi");
        assert_eq!(m.explicit[&4], "C");
        assert_eq!(m.explicit[&6], "ñ");
        assert_eq!(m.explicit[&7], "🚀");
        // Un mapa derivado cambia o vacía lo que hereda. Un código puede
        // tener hasta cuatro bytes.
        let m = parse(
            b"3 beginbfchar <01> <0042> <04> <> <D840DC0B> <D840DC0B> endbfchar",
            m,
        )
        .unwrap();
        assert_eq!(
            [&m.explicit[&1], &m.explicit[&2], &m.explicit[&4]],
            ["B", "A", ""]
        );
        assert_eq!(m.explicit[&0xd840_dc0b], "\u{2000b}");
        assert!(parse(b"1 beginbfrange <00000000> <FFFFFFFF> <0041> endbfrange", m).is_err());
    }
}

#[test]
fn postscript_headers_are_skipped_with_bounded_nesting() {
    let source = b"/CIDSystemInfo << /Registry (Adobe) def /Ordering (UCS) def >> def
        1 beginbfchar <01> <0041> endbfchar";
    let map = parse(source, Unicode::default()).unwrap();
    assert_eq!(map.explicit[&1], "A");
    assert!(matches!(
        parse(&b"<<".repeat(33), Unicode::default()),
        Err(Error::Limit(_))
    ));
    assert!(parse(b"/CIDSystemInfo <<", Unicode::default()).is_err());
}
