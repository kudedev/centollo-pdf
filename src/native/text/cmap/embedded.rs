//! CMap incrustado de códigos de uno o dos bytes a CID. Se conservan
//! intervalos ordenados sin materializar todos los códigos posibles.
use super::*;

struct Range {
    width: usize,
    first: u16,
    last: u16,
    cid: u16,
}

pub(in crate::native::text) struct Encoding {
    pub(in crate::native::text) stride: Option<usize>,
    single: [bool; 256],
    pub(in crate::native::text) vertical: bool,
    ranges: Vec<Range>,
}

fn read_code(cur: &mut Cursor, stride: &mut usize) -> Result<u16> {
    let v = bytes(cur.operand()?)?;
    if *stride != 0 && *stride != v.len() {
        return Err(Error::Pdf("longitudes distintas en intervalo CID"));
    }
    *stride = v.len();
    match v.as_slice() {
        [a] => Ok(u16::from(*a)),
        [a, b] => Ok(u16::from_be_bytes([*a, *b])),
        _ => Err(Error::Unsupported("longitud de CMap")),
    }
}

fn sorted(ranges: &mut [Range]) -> Result<()> {
    ranges.sort_unstable_by_key(|r| (r.width, r.first));
    if ranges
        .windows(2)
        .any(|p| p[0].width == p[1].width && p[0].last >= p[1].first)
    {
        return Err(Error::Pdf("intervalos CMap solapados"));
    }
    Ok(())
}

impl Encoding {
    pub(in crate::native::text) fn load(doc: &Document, id: Id) -> Result<Self> {
        let o = doc.object(id)?;
        let d = o.value.dict()?;
        if d.opt("UseCMap").is_some() {
            return Err(Error::Unsupported("CMap heredado"));
        }
        let mode = d.opt("WMode").map(Value::uint).transpose()?;
        let data = filters::decode(d, &doc.stream(id, &o, "CMap")?, 8 << 20)?;
        Self::parse(&data, mode)
    }

    fn parse(data: &[u8], mut mode: Option<usize>) -> Result<Self> {
        let mut c = Cursor::new(data);
        let mut ranges = Vec::new();
        let mut spaces = Vec::new();
        let mut count = None;
        loop {
            c.skip();
            let Some(&next) = c.rest().first() else { break };
            if next == b'/' {
                if c.name()? == b"WMode" {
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
                count = Some(c.uint()?);
                continue;
            }
            let word = c.word()?;
            let n = count.take();
            let end: &[u8] = match word {
                b"begincodespacerange" => b"endcodespacerange",
                b"begincidchar" => b"endcidchar",
                b"begincidrange" => b"endcidrange",
                b"usecmap" | b"beginnotdefrange" | b"beginnotdefchar" | b"beginbfchar"
                | b"beginbfrange" => return Err(Error::Unsupported("operador de CMap CID")),
                _ => continue,
            };
            let n = n.ok_or(Error::Pdf("recuento CMap"))?;
            let space = word == b"begincodespacerange";
            let dest = if space { &mut spaces } else { &mut ranges };
            if n > 65536 - dest.len() {
                return Err(Error::Limit("intervalos CMap"));
            }
            for _ in 0..n {
                let mut stride = 0;
                let first = read_code(&mut c, &mut stride)?;
                let last = if word == b"begincidchar" {
                    first
                } else {
                    read_code(&mut c, &mut stride)?
                };
                let cid = if space {
                    0
                } else {
                    u16::try_from(c.uint()?).map_err(|_| Error::Pdf("CID"))?
                };
                if last < first || cid.checked_add(last - first).is_none() {
                    return Err(Error::Pdf("intervalo CID"));
                }
                dest.push(Range {
                    width: stride,
                    first,
                    last,
                    cid,
                });
            }
            c.expect(end)?;
        }
        sorted(&mut ranges)?;
        sorted(&mut spaces)?;
        if ranges.is_empty()
            || ranges.iter().any(|r| {
                let i = spaces.partition_point(|s| (s.width, s.last) < (r.width, r.first));
                spaces
                    .get(i)
                    .is_none_or(|s| s.width != r.width || s.first > r.first || s.last < r.last)
            })
        {
            return Err(Error::Pdf("código fuera del espacio CMap"));
        }
        let vertical = match mode.unwrap_or(0) {
            0 => false,
            1 => true,
            _ => return Err(Error::Pdf("WMode")),
        };
        // Una longitud fija evita consultar el prefijo en el caso habitual.
        // Dos longitudes solo son válidas si el primer byte las distingue.
        let mut single = [false; 256];
        for s in spaces.iter().filter(|s| s.width == 1) {
            single[s.first as usize..=s.last as usize].fill(true);
        }
        let mut prefix = [0u16; 257];
        for (i, &used) in single.iter().enumerate() {
            prefix[i + 1] = prefix[i] + u16::from(used);
        }
        for s in spaces.iter().filter(|s| s.width == 2) {
            if prefix[(s.first >> 8) as usize] != prefix[(s.last >> 8) as usize + 1] {
                return Err(Error::Pdf("prefijo CMap ambiguo"));
            }
        }
        let width = spaces[0].width;
        let stride = spaces.iter().all(|s| s.width == width).then_some(width);
        Ok(Self {
            single,
            stride,
            vertical,
            ranges,
        })
    }

    pub(in crate::native::text) fn width(&self, first: u8) -> usize {
        self.stride
            .unwrap_or_else(|| if self.single[first as usize] { 1 } else { 2 })
    }
    pub(in crate::native::text) fn cid(&self, source: u16, width: usize) -> Result<u16> {
        let i = self
            .ranges
            .partition_point(|r| (r.width, r.last) < (width, source));
        let r = self
            .ranges
            .get(i)
            .filter(|r| r.width == width && r.first <= source)
            .ok_or(Error::Unsupported("código sin CID"))?;
        Ok(r.cid + (source - r.first))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_widths() {
        let m=Encoding::parse(b"2 begincodespacerange <10> <40> <8000> <FFFF> endcodespacerange 2 begincidrange <20> <32> 1 <8000> <81FF> 54 endcidrange",None).unwrap();
        assert_eq!(m.width(0x20), 1);
        assert_eq!(m.width(0x80), 2);
        assert_eq!(m.cid(0x20, 1).unwrap(), 1);
        assert_eq!(m.cid(0x8101, 2).unwrap(), 311);
        assert!(m.cid(0x20, 2).is_err());
        assert!(Encoding::parse(b"2 begincodespacerange <20> <40> <3000> <4000> endcodespacerange 1 begincidchar <20> 1 endcidchar",None).is_err());
    }
    #[test]
    fn bounded_intervals_and_modes() {
        let header = "1 begincodespacerange <10> <40> endcodespacerange ";
        let read = |s: &str| Encoding::parse(format!("{header}{s}").as_bytes(), Some(1));
        let m = read("1 begincidchar <35> 8 endcidchar 1 begincidrange <10> <33> 42 endcidrange")
            .unwrap();
        assert_eq!(m.cid(0x33, 1).unwrap(), 77);
        assert!(m.cid(0x34, 1).is_err());
        assert_eq!(m.cid(0x35, 1).unwrap(), 8);
        for bad in [
            "2 begincidrange <10> <18> 0 <18> <20> 8 endcidrange",
            "1 begincidrange <10> <18> 65535 endcidrange",
            "1 begincidchar <0F> 1 endcidchar",
            "1 begincidchar <0010> 1 endcidchar",
            "1 begincidchar <10> 1 endcidchar /WMode 0 def",
            "1 begincidchar <10> 1 endcidchar /Other usecmap",
            "1 begincidrange <20> <10> 1 endcidrange",
            "65537 begincidchar",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
