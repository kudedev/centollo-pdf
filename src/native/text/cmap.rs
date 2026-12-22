//! CMap ToUnicode para códigos de uno y dos bytes.
mod embedded;
use super::*;
use centollo_syntax::Cursor;
pub(super) use embedded::Encoding;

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
fn code(c: &mut Cursor) -> Result<u16> {
    let b = bytes(c.operand()?)?;
    match b.as_slice() {
        [a] => Ok(*a as u16),
        [a, b] => Ok(u16::from_be_bytes([*a, *b])),
        _ => Err(Error::Unsupported("longitud de CMap")),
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
pub(super) fn parse(data: &[u8]) -> Result<HashMap<u16, String>> {
    let mut c = Cursor::new(data);
    let mut map = HashMap::new();
    let mut count = 0usize;
    let mut total = 0usize;
    loop {
        c.skip();
        let Some(&next) = c.rest().first() else { break };
        if matches!(next, b'/' | b'<' | b'[' | b'(') {
            c.operand()?;
            continue;
        }
        let w = c.word()?;
        match w {
            b"beginbfchar" | b"beginbfrange" => {
                if count > 65536 {
                    return Err(Error::Limit("CMap"));
                }
                for _ in 0..count {
                    let first = code(&mut c)?;
                    let last = if w == b"beginbfrange" {
                        code(&mut c)?
                    } else {
                        first
                    };
                    if last < first {
                        return Err(Error::Pdf("intervalo de CMap"));
                    }
                    let len = usize::from(last - first) + 1;
                    total += len;
                    if total > 65536 {
                        return Err(Error::Limit("entradas CMap"));
                    }
                    let v = c.operand()?;
                    if let Value::Array(values) = v {
                        if values.len() != len {
                            return Err(Error::Pdf("array de CMap"));
                        }
                        for (index, value) in (first..=last).zip(values) {
                            map.insert(index, utf16(&bytes(value)?)?);
                        }
                    } else {
                        let mut raw = bytes(v)?;
                        for index in first..=last {
                            map.insert(index, utf16(&raw)?);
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
            b"usecmap" => return Err(Error::Unsupported("CMap heredado")),
            _ => {
                count = std::str::from_utf8(w)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0)
            }
        }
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
        let ids = if let Some(v) = d.opt("CIDToGIDMap")
            && v.name().ok() != Some(b"Identity")
        {
            let obj = doc.object(v.id()?)?;
            Some(filters::decode(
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
                let start = start.uint()?;
                let entry = list.next().ok_or(Error::Pdf("anchuras CID"))?;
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
    pub fn glyph(&self, code: u16) -> Result<skrifa::GlyphId> {
        let id = if let Some(data) = &self.ids {
            let p = data
                .as_chunks::<2>()
                .0
                .get(code as usize)
                .ok_or(Error::Pdf("CID sin glifo"))?;
            u16::from_be_bytes(*p)
        } else {
            code
        };
        Ok(skrifa::GlyphId::new(id as u32))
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
                let first = u16::try_from(first.uint()?).map_err(|_| Error::Pdf("CID"))?;
                let item = list.next().ok_or_else(missing)?;
                let triple = |v: &[Value; 3]| -> Result<[f64; 3]> {
                    Ok([v[0].number()?, v[1].number()?, v[2].number()?].map(|x| x / 1000.))
                };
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
    fn ranges_and_ligatures() {
        let m=parse(b"1 beginbfchar <01> <00660069> endbfchar 2 beginbfrange <02> <04> <0041> <06> <07> [<00F1> <D83DDE80>] endbfrange").unwrap();
        assert_eq!(m[&1], "fi");
        assert_eq!(m[&4], "C");
        assert_eq!(m[&6], "ñ");
        assert_eq!(m[&7], "🚀");
    }
}
