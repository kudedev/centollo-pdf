//! CMap de códigos de uno a cuatro bytes a CID (ISO 32000-2, 9.7.5 y 9.7.6).
//! Los incrustados y los predefinidos comparten filas ordenadas, sin
//! materializar todos los códigos posibles.
use super::*;
use std::borrow::Cow;

/// Código extraído de una cadena y el CID que le corresponde.
pub(in crate::native::text) struct Code {
    pub source: u32,
    pub width: usize,
    pub cid: u16,
}

/// Rango de códigos válidos. Cada byte tiene sus propios límites.
#[derive(Clone, Copy)]
pub(in crate::native::text) struct Space {
    pub width: usize,
    pub first: [u8; 4],
    pub last: [u8; 4],
}

impl Space {
    /// Cuántos bytes iniciales caben en el rango.
    fn matches(&self, bytes: &[u8]) -> usize {
        let limits = self.first.iter().zip(&self.last).take(self.width);
        bytes
            .iter()
            .zip(limits)
            .take_while(|(b, (low, high))| (*low..=*high).contains(b))
            .count()
    }
    fn contains(&self, code: u32, width: usize) -> bool {
        self.width == width && self.matches(&code.to_be_bytes()[4 - width..]) == width
    }
    /// Si algún código de uno puede empezar por un código del otro.
    fn overlaps(&self, other: &Self) -> bool {
        (0..self.width.min(other.width))
            .all(|i| self.first[i] <= other.last[i] && other.first[i] <= self.last[i])
    }
}

/// Filas de ocho bytes por longitud de código: primer código, códigos que lo
/// siguen y primer CID.
pub(in crate::native::text) type Rows = [Cow<'static, [u8]>; 4];

fn lookup(rows: &Rows, code: u32, width: usize) -> Option<(u16, u16)> {
    let (rows, _) = rows.get(width.checked_sub(1)?)?.as_chunks::<8>();
    let first = |r: &[u8; 8]| u32::from_be_bytes([r[0], r[1], r[2], r[3]]);
    let pos = rows.partition_point(|r| first(r) <= code).checked_sub(1)?;
    let r = &rows[pos];
    let delta = u16::try_from(code - first(r)).ok()?;
    (delta <= u16::from_be_bytes([r[4], r[5]])).then(|| (u16::from_be_bytes([r[6], r[7]]), delta))
}

/// Ordena los intervalos leídos y los pasa a filas.
fn pack(mut ranges: Vec<(usize, [u32; 2], u16)>) -> Result<Rows> {
    ranges.sort_unstable();
    let mut rows: [Vec<u8>; 4] = Default::default();
    let mut prior = None;
    for (width, [first, last], cid) in ranges {
        if prior.is_some_and(|p| p >= (width, first)) {
            return Err(Error::Pdf("intervalos CMap solapados"));
        }
        prior = Some((width, last));
        let delta = u16::try_from(last - first).map_err(|_| Error::Limit("intervalo CMap"))?;
        let row = &mut rows[width - 1];
        row.extend(first.to_be_bytes());
        row.extend(delta.to_be_bytes());
        row.extend(cid.to_be_bytes());
    }
    Ok(rows.map(Cow::Owned))
}

#[derive(Default)]
pub(in crate::native::text) struct Encoding {
    /// Longitud de todos los códigos, si es la misma.
    pub stride: Option<usize>,
    pub vertical: bool,
    /// Los códigos son caracteres en UTF-16.
    pub unicode: bool,
    pub predefined: bool,
    spaces: Vec<Space>,
    rows: Rows,
    /// CID para los códigos sin glifo. Todo el intervalo usa el mismo.
    blanks: Rows,
    parent: Option<Box<Encoding>>,
}

fn read_code(cur: &mut Cursor) -> Result<(usize, u32)> {
    let v = bytes(cur.operand()?)?;
    if v.len() > 4 {
        return Err(Error::Pdf("longitud de CMap"));
    }
    Ok((v.len(), number(&v)))
}

/// Mapa que otro toma como base. `depth` corta las cadenas circulares.
fn parent(doc: &Document, v: &Value, depth: usize) -> Result<Encoding> {
    if let Value::Ref(id) = v
        && !matches!(&doc.object(*id)?.value, Value::Name(_))
    {
        return Encoding::nested(doc, *id, depth + 1);
    }
    Encoding::named(doc.resolve(v)?.name()?)
}

impl Encoding {
    pub fn load(doc: &Document, id: Id) -> Result<Self> {
        Self::nested(doc, id, 0)
    }

    fn nested(doc: &Document, id: Id, depth: usize) -> Result<Self> {
        if depth > 8 {
            return Err(Error::Limit("CMap heredados"));
        }
        let o = doc.object(id)?;
        let d = o.value.dict()?;
        let base = d
            .opt("UseCMap")
            .map(|v| parent(doc, v, depth))
            .transpose()?;
        let mode = d.opt("WMode").map(Value::uint).transpose()?;
        let data = doc.decode(d, &doc.stream(id, &o, "CMap")?, limits::CMAP)?;
        Self::parse(&data, mode, base, doc.preview())
    }

    /// Mapa predefinido (tabla 116).
    pub fn named(name: &[u8]) -> Result<Self> {
        match name {
            b"Identity-H" | b"Identity-V" => {
                let mut rows = Rows::default();
                rows[1] = Cow::Borrowed(&[0, 0, 0, 0, 0xff, 0xff, 0, 0]);
                let space = Space {
                    width: 2,
                    first: [0; 4],
                    last: [0xff; 4],
                };
                Ok(Self::new(vec![space], rows, Rows::default(), None)?
                    .with_mode(name.ends_with(b"V")))
            }
            #[cfg(feature = "cjk")]
            _ => cjk::predefined(name),
            #[cfg(not(feature = "cjk"))]
            _ => Err(Error::Unsupported("codificación CID")),
        }
    }

    pub fn with_mode(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// Une los códigos propios con los del mapa que se toma como base.
    pub fn new(
        mut spaces: Vec<Space>,
        rows: Rows,
        blanks: Rows,
        parent: Option<Box<Encoding>>,
    ) -> Result<Self> {
        spaces.extend(parent.iter().flat_map(|p| &p.spaces));
        if spaces.len() > 2048 {
            return Err(Error::Limit("espacios CMap"));
        }
        spaces.sort_by_key(|s| s.width);
        let width = spaces.first().ok_or(Error::Pdf("espacio CMap"))?.width;
        let stride = spaces.iter().all(|s| s.width == width).then_some(width);
        // Dos longitudes solo son válidas si los primeros bytes las distinguen.
        if stride.is_none()
            && spaces.iter().enumerate().any(|(i, a)| {
                let longer = spaces[i..].iter().filter(|b| b.width > a.width);
                longer.into_iter().any(|b| a.overlaps(b))
            })
        {
            return Err(Error::Pdf("prefijo CMap ambiguo"));
        }
        Ok(Self {
            stride,
            spaces,
            rows,
            blanks,
            parent,
            ..Self::default()
        })
    }

    /// Con `loose` se admite un mapa mal escrito, solo para mostrar el texto.
    fn parse(
        data: &[u8],
        mut mode: Option<usize>,
        mut base: Option<Self>,
        loose: bool,
    ) -> Result<Self> {
        let mut c = Cursor::new(data);
        let mut ranges = Vec::new();
        let mut blanks = Vec::new();
        let mut spaces = Vec::new();
        let mut count = None;
        let mut name = Vec::new();
        loop {
            c.skip();
            let Some(&next) = c.rest().first() else { break };
            if next == b'/' {
                name = c.name()?;
                if name == b"WMode" {
                    let n = c.uint()?;
                    c.expect(b"def")?;
                    if mode.replace(n).is_some_and(|m| m != n) {
                        return Err(Error::Pdf("WMode contradictorio"));
                    }
                }
                count = None;
                continue;
            }
            if matches!(next, b'<' | b'[' | b'(') {
                c.operand()?;
                count = None;
                continue;
            }
            if next.is_ascii_digit() {
                // CMapVersion puede llevar decimales. No es un recuento.
                count = c.operand()?.uint().ok();
                continue;
            }
            let word = c.word()?;
            let n = count.take();
            let end: &[u8] = match word {
                b"begincodespacerange" => b"endcodespacerange",
                b"begincidchar" => b"endcidchar",
                b"begincidrange" => b"endcidrange",
                b"beginnotdefchar" => b"endnotdefchar",
                b"beginnotdefrange" => b"endnotdefrange",
                b"usecmap" => {
                    // El mapa debe figurar también en UseCMap (9.7.5.4).
                    if base.is_none() {
                        base = Some(Self::named(&name)?);
                    }
                    continue;
                }
                // Algún productor escribe aquí los CID con los operadores de
                // ToUnicode.
                b"beginbfchar" if loose => b"endbfchar",
                b"beginbfrange" if loose => b"endbfrange",
                b"beginbfchar" | b"beginbfrange" => {
                    return Err(Error::Pdf("operador de CMap CID"));
                }
                _ => continue,
            };
            let n = match n {
                None if !loose => return Err(Error::Pdf("recuento CMap")),
                n => n.unwrap_or(0),
            };
            // El recuento también puede estar mal. Manda el final de la lista.
            let used = (ranges.len() + blanks.len() + spaces.len()).min(65536);
            let n = if loose { 65536 - used } else { n };
            let space = word == b"begincodespacerange";
            let notdef = word.starts_with(b"beginnotdef");
            if n > 65536 - (ranges.len() + blanks.len() + spaces.len()).min(65536) {
                return Err(Error::Limit("intervalos CMap"));
            }
            for _ in 0..n {
                c.skip();
                if loose && c.rest().first() != Some(&b'<') {
                    break;
                }
                let (width, first) = read_code(&mut c)?;
                let last = if word.ends_with(b"char") {
                    first
                } else {
                    let (other, last) = read_code(&mut c)?;
                    if other != width {
                        return Err(Error::Pdf("longitudes distintas en intervalo CID"));
                    }
                    last
                };
                if last < first {
                    return Err(Error::Pdf("intervalo CID"));
                }
                if space {
                    let limits = [first, last].map(|v| (v << (32 - 8 * width)).to_be_bytes());
                    if (0..width).any(|i| limits[0][i] > limits[1][i]) {
                        return Err(Error::Pdf("espacio CMap"));
                    }
                    spaces.push(Space {
                        width,
                        first: limits[0],
                        last: limits[1],
                    });
                    continue;
                }
                let cid = if end.starts_with(b"endbf") {
                    read_code(&mut c)?.1 as usize
                } else {
                    c.uint()?
                };
                let cid = u16::try_from(cid).map_err(|_| Error::Pdf("CID"))?;
                if !notdef && u32::from(u16::MAX - cid) < last - first {
                    return Err(Error::Pdf("intervalo CID"));
                }
                let dest = if notdef { &mut blanks } else { &mut ranges };
                dest.push((width, [first, last], cid));
            }
            c.expect(end)?;
        }
        let limits: Vec<_> = ranges
            .iter()
            .filter(|_| !loose)
            .flat_map(|&(width, ends, _)| ends.map(|code| (width, code)))
            .collect();
        let vertical = match mode.unwrap_or(0) {
            0 => false,
            1 => true,
            _ => return Err(Error::Pdf("WMode")),
        };
        let map = Self::new(spaces, pack(ranges)?, pack(blanks)?, base.map(Box::new))?;
        let mut hint = 0;
        for (width, code) in limits {
            // Los códigos consecutivos suelen compartir el rango.
            if !map.spaces[hint].contains(code, width) {
                let spaces = map.spaces.iter();
                hint = spaces
                    .into_iter()
                    .position(|s| s.contains(code, width))
                    .ok_or(Error::Pdf("código fuera del espacio CMap"))?;
            }
        }
        Ok(map.with_mode(vertical))
    }

    /// Longitud del código que empieza la cadena (9.7.6.2). Si no es válido,
    /// la del rango que coincide en más bytes y, a igualdad, la menor (9.7.6.3).
    fn width(&self, bytes: &[u8]) -> usize {
        if let Some(width) = self.stride {
            return width;
        }
        let mut best = (0, self.spaces[0].width);
        for s in &self.spaces {
            let n = s.matches(bytes);
            if n == s.width {
                return n;
            }
            if n > best.0 {
                best = (n, s.width);
            }
        }
        best.1
    }

    pub fn next(&self, bytes: &mut &[u8]) -> Result<Code> {
        let width = self.width(bytes);
        let raw = bytes.split_off(..width).ok_or(Error::Pdf("cadena CID"))?;
        let source = number(raw);
        let cid = self
            .cid(source, width)
            .or_else(|| self.blank(source, width));
        Ok(Code {
            source,
            width,
            cid: cid.unwrap_or(0),
        })
    }

    fn cid(&self, source: u32, width: usize) -> Option<u16> {
        match lookup(&self.rows, source, width) {
            Some((cid, delta)) => cid.checked_add(delta),
            None => self.parent.as_ref()?.cid(source, width),
        }
    }
    /// CID que sustituye al de un código sin glifo.
    pub fn blank(&self, source: u32, width: usize) -> Option<u16> {
        match lookup(&self.blanks, source, width) {
            Some((cid, _)) => Some(cid),
            None => self.parent.as_ref()?.blank(source, width),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(data: &str) -> Result<Encoding> {
        Encoding::parse(data.as_bytes(), None, None, false)
    }
    /// CID y longitud de cada código de una cadena.
    fn codes(map: &Encoding, mut bytes: &[u8]) -> Vec<(u16, usize)> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let code = map.next(&mut bytes).unwrap();
            out.push((code.cid, code.width));
        }
        out
    }
    #[test]
    fn mixed_widths() {
        let m = parse("2 begincodespacerange <10> <40> <8000> <FFFF> endcodespacerange 2 begincidrange <20> <32> 1 <8000> <81FF> 54 endcidrange").unwrap();
        assert_eq!(codes(&m, b"\x20\x81\x01"), [(1, 1), (311, 2)]);
        assert!(parse("2 begincodespacerange <20> <40> <3000> <4000> endcodespacerange 1 begincidchar <20> 1 endcidchar").is_err());
        // Un código de un byte y otro de dos con el mismo valor son distintos.
        let m = parse("2 begincodespacerange <20> <7E> <0000> <00FF> endcodespacerange 2 begincidchar <20> 5 <0020> 6 endcidchar").unwrap();
        assert_eq!(codes(&m, b"\x20\x00\x20"), [(5, 1), (6, 2)]);
    }
    #[test]
    fn long_codes_limit_every_byte() {
        let m = parse("3 begincodespacerange <00> <7F> <8140> <FEFE> <81308130> <FE39FE39> endcodespacerange 1 beginnotdefrange <00> <1F> 9 endnotdefrange 3 begincidrange <20> <7E> 1 <8140> <8140> 100 <81308130> <81308139> 200 endcidrange").unwrap();
        assert_eq!(
            codes(&m, b"A\x81\x40\x81\x30\x81\x32\x03"),
            [(34, 1), (100, 2), (202, 4), (9, 1)]
        );
        // <8120> solo coincide en el primer byte y toma la longitud menor.
        // Con <813081FF> coinciden tres y se consumen los cuatro.
        assert_eq!(codes(&m, b"\x81\x20A"), [(0, 2), (34, 1)]);
        assert_eq!(codes(&m, b"\x81\x30\x81\xffA"), [(0, 4), (34, 1)]);
        // Ningún rango empieza por FF.
        assert_eq!(codes(&m, b"\xffA"), [(0, 1), (34, 1)]);
        assert!(m.next(&mut &b"\x81"[..]).is_err());
    }
    #[test]
    fn inherited_maps_keep_what_they_do_not_replace() {
        let base = parse("1 begincodespacerange <00> <7F> endcodespacerange 1 beginnotdefchar <01> 7 endnotdefchar 1 begincidrange <20> <7E> 1 endcidrange").unwrap();
        let data = b"/CMapVersion 10.001 def /Base usecmap 1 begincodespacerange <8000> <80FF> endcodespacerange 2 begincidchar <41> 500 <8001> 600 endcidchar";
        let m = Encoding::parse(data, Some(1), Some(base), false).unwrap();
        assert!(m.vertical);
        assert_eq!(
            codes(&m, b"AB\x80\x01\x01\x02"),
            [(500, 1), (35, 1), (600, 2), (7, 1), (0, 1)]
        );
    }
    #[test]
    fn bounded_intervals_and_modes() {
        let header = "1 begincodespacerange <10> <40> endcodespacerange ";
        let read =
            |s: &str| Encoding::parse(format!("{header}{s}").as_bytes(), Some(1), None, false);
        let m = read("1 begincidchar <35> 8 endcidchar 1 begincidrange <10> <33> 42 endcidrange")
            .unwrap();
        // Un código sin CID usa el 0 (9.7.6.3).
        assert_eq!(codes(&m, b"\x33\x34\x35"), [(77, 1), (0, 1), (8, 1)]);
        for bad in [
            "2 begincidrange <10> <18> 0 <18> <20> 8 endcidrange",
            "1 begincidrange <10> <18> 65535 endcidrange",
            "1 begincidchar <0F> 1 endcidchar",
            "1 begincidchar <0010> 1 endcidchar",
            "1 begincidchar <10> 1 endcidchar /WMode 0 def",
            "1 begincidchar <10> 1 endcidchar /Other usecmap",
            "1 begincidrange <20> <10> 1 endcidrange",
            "1 begincidrange <10> <0020> 1 endcidrange",
            "1 beginbfchar <10> <0041> endbfchar",
            "65537 begincidchar",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
