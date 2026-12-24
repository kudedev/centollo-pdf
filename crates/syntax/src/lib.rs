//! Objetos PDF y referencias. El motor proporciona los filtros de flujo.
#![forbid(unsafe_code)]
use std::{collections::BTreeMap, fmt};
mod direct;
mod index;
#[cfg(all(feature = "passwords", feature = "write"))]
mod protected_output;
#[cfg(feature = "passwords")]
mod protection;
#[cfg(all(feature = "passwords", feature = "write"))]
pub use protected_output::ProtectedOutput;

/// Permisos efectivos de la sesión autenticada.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub owner: bool,
    pub copy: bool,
    pub print: bool,
    pub print_high_resolution: bool,
    pub modify: bool,
    pub annotate: bool,
    pub fill_forms: bool,
    pub assemble: bool,
}

#[cfg(feature = "write")]
pub use index::Revision;
pub use index::{Decode, Index, Object};

pub type Result<T> = std::result::Result<T, Error>;
pub type Dict = BTreeMap<Vec<u8>, Value>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Password,
    Invalid(&'static str),
    Unsupported(&'static str),
    Limit(&'static str),
    Incomplete,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password => f.write_str("Contraseña necesaria o incorrecta"),
            Self::Invalid(s) => write!(f, "PDF incorrecto ({s})"),
            Self::Unsupported(s) => write!(f, "Capacidad pendiente ({s})"),
            Self::Limit(s) => write!(f, "Límite excedido ({s})"),
            Self::Incomplete => f.write_str("Objeto PDF incompleto"),
        }
    }
}
impl std::error::Error for Error {}
use Error::*;
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Ord, PartialOrd)]
pub struct Id(pub u32, pub u16);

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Name(Vec<u8>),
    Bytes(Vec<u8>),
    Ref(Id),
    Array(Vec<Value>),
    Dict(Dict),
}
impl Value {
    pub fn number(&self) -> Result<f64> {
        match self {
            Self::Num(n) => Ok(*n),
            _ => Err(Invalid("número")),
        }
    }
    pub fn uint(&self) -> Result<usize> {
        let n = self.number()?;
        if n >= 0. && n.fract() == 0. && n <= (usize::MAX as f64).min(9_007_199_254_740_991.) {
            Ok(n as usize)
        } else {
            Err(Invalid("entero"))
        }
    }
    pub fn id(&self) -> Result<Id> {
        match self {
            Self::Ref(n) => Ok(*n),
            _ => Err(Invalid("referencia")),
        }
    }
    pub fn name(&self) -> Result<&[u8]> {
        match self {
            Self::Name(n) => Ok(n),
            _ => Err(Invalid("nombre")),
        }
    }
    pub fn array(&self) -> Result<&[Value]> {
        match self {
            Self::Array(n) => Ok(n),
            _ => Err(Invalid("array")),
        }
    }
    pub fn dict(&self) -> Result<&Dict> {
        match self {
            Self::Dict(n) => Ok(n),
            _ => Err(Invalid("diccionario")),
        }
    }
    /// Rectángulo con la esquina menor primero. Un archivo puede dar dos
    /// esquinas opuestas cualesquiera (ISO 32000-2, 7.9.5).
    pub fn rectangle(&self) -> Result<[f64; 4]> {
        let [x, y, a, b] = self.numbers()?;
        Ok([x.min(a), y.min(b), x.max(a), y.max(b)])
    }
    pub fn numbers<const N: usize>(&self) -> Result<[f64; N]> {
        let a = self.array()?;
        if a.len() != N {
            return Err(Invalid("dimensiones del array"));
        }
        let mut v = [0.; N];
        for (n, x) in v.iter_mut().zip(a) {
            *n = x.number()?;
        }
        Ok(v)
    }
}
pub trait Keys {
    fn opt(&self, key: &str) -> Option<&Value>;
    fn req(&self, key: &str) -> Result<&Value> {
        self.opt(key).ok_or(Invalid("clave obligatoria"))
    }
}
impl Keys for Dict {
    fn opt(&self, key: &str) -> Option<&Value> {
        self.get(key.as_bytes())
            .filter(|v| !matches!(v, Value::Null))
    }
}
pub fn space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}
pub fn delimiter(c: u8) -> bool {
    space(c)
        || matches!(
            c,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}
fn hex(b: u8) -> Result<u8> {
    (b as char)
        .to_digit(16)
        .map(|d| d as u8)
        .ok_or(Invalid("hexadecimal"))
}

#[derive(Clone, Copy)]
pub struct Cursor<'a> {
    buf: &'a [u8],
    pub pos: usize,
}
impl<'a> Cursor<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    #[inline]
    pub fn rest(&self) -> &'a [u8] {
        self.buf.get(self.pos..).unwrap_or_default()
    }
    #[inline]
    pub fn byte(&mut self) -> Result<u8> {
        let b = *self.rest().first().ok_or(Incomplete)?;
        self.pos += 1;
        Ok(b)
    }
    #[inline]
    pub fn skip(&mut self) {
        while let Some(&c) = self.rest().first() {
            if space(c) {
                self.pos += 1
            } else if c == b'%' {
                self.pos += self
                    .rest()
                    .iter()
                    .position(|b| matches!(b, 10 | 13))
                    .unwrap_or(self.rest().len())
            } else {
                break;
            }
        }
    }
    #[inline]
    pub fn word(&mut self) -> Result<&'a [u8]> {
        self.skip();
        let r = self.rest();
        if r.is_empty() {
            return Err(Incomplete);
        }
        let len = r.iter().position(|&b| delimiter(b)).unwrap_or(r.len());
        if len == 0 {
            return Err(Invalid("palabra"));
        }
        if len > 1 << 20 {
            return Err(Limit("token"));
        }
        self.pos += len;
        Ok(&r[..len])
    }
    pub fn expect(&mut self, b: &[u8]) -> Result<()> {
        if self.word()? == b {
            Ok(())
        } else {
            Err(Invalid("palabra inesperada"))
        }
    }
    pub fn uint(&mut self) -> Result<usize> {
        self.skip();
        // Los índices tienen millones de enteros cortos. El resto de casos,
        // y los errores, quedan para la conversión general.
        let mut value = 0;
        for (i, &byte) in self.rest().iter().take(10).enumerate() {
            let digit = byte.wrapping_sub(b'0');
            if digit > 9 || i == 9 {
                if i > 0 && delimiter(byte) {
                    self.pos += i;
                    return Ok(value);
                }
                break;
            }
            value = value * 10 + usize::from(digit);
        }
        let w = self.word()?;
        std::str::from_utf8(w)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(Invalid("entero"))
    }
    pub fn name(&mut self) -> Result<Vec<u8>> {
        if self.byte()? != b'/' {
            return Err(Invalid("nombre"));
        }
        let mut out = Vec::new();
        while let Some(&b) = self.rest().first() {
            if delimiter(b) {
                break;
            }
            self.pos += 1;
            if out.len() >= 65536 {
                return Err(Limit("nombre"));
            }
            out.push(if b == b'#' {
                (hex(self.byte()?)? << 4) | hex(self.byte()?)?
            } else {
                b
            });
        }
        Ok(out)
    }
    fn string(&mut self) -> Result<Value> {
        self.pos += 1;
        let mut level = 1;
        let mut out = Vec::new();
        while level > 0 {
            if out.len() > 16 << 20 {
                return Err(Limit("cadena"));
            }
            let b = self.byte()?;
            out.push(match b {
                b'(' => {
                    level += 1;
                    b
                }
                b')' => {
                    level -= 1;
                    if level == 0 {
                        break;
                    }
                    b
                }
                13 => {
                    if self.rest().first() == Some(&10) {
                        self.pos += 1
                    }
                    10
                }
                b'\\' => match self.byte()? {
                    b'n' => 10,
                    b't' => 9,
                    b'r' => 13,
                    b'b' => 8,
                    b'f' => 12,
                    10 => continue,
                    13 => {
                        if self.rest().first() == Some(&10) {
                            self.pos += 1
                        }
                        continue;
                    }
                    a @ b'0'..=b'7' => {
                        let mut n = a - b'0';
                        for _ in 0..2 {
                            if let Some(&d @ b'0'..=b'7') = self.rest().first() {
                                n = n.wrapping_mul(8) + (d - b'0');
                                self.pos += 1
                            } else {
                                break;
                            }
                        }
                        n
                    }
                    c => c,
                },
                c => c,
            });
        }
        Ok(Value::Bytes(out))
    }
    fn hex_string(&mut self) -> Result<Value> {
        self.pos += 1;
        let (mut hi, mut out) = (None, Vec::new());
        loop {
            if out.len() > 16 << 20 {
                return Err(Limit("cadena"));
            }
            let b = self.byte()?;
            if b == b'>' {
                break;
            }
            if space(b) {
                continue;
            }
            let n = hex(b)?;
            if let Some(h) = hi.take() {
                out.push(h | n)
            } else {
                hi = Some(n << 4)
            }
        }
        if let Some(h) = hi {
            out.push(h)
        }
        Ok(Value::Bytes(out))
    }
    pub fn value(&mut self) -> Result<Value> {
        self.parse(0, true, false, &mut 1_000_000)
    }
    // Leer cuatro cifras de una vez. Los bits altos de cada byte
    // detectan signos, separadores y valores fuera de ASCII.
    #[inline]
    fn four_digits(bytes: &[u8]) -> Option<u64> {
        let v = u32::from_le_bytes(*bytes.first_chunk::<4>()?);
        if ((v.wrapping_add(0x46464646) | v.wrapping_sub(0x30303030)) & 0x80808080) != 0 {
            return None;
        }
        let digits = v - 0x30303030;
        let pairs = digits.wrapping_mul(10).wrapping_add(digits >> 8) & 0x00ff00ff;
        Some(u64::from((pairs & 255) * 100 + (pairs >> 16)))
    }

    /// Decimal corto de contenido. Numerador y potencia de diez son
    /// enteros representables exactamente. Solo la división redondea.
    /// No consume un prefijo si falta el delimitador del token.
    #[inline]
    pub fn short_number(&mut self) -> Option<f64> {
        let bytes = self.rest();
        let negative = bytes.first() == Some(&b'-');
        let mut i = usize::from(negative || bytes.first() == Some(&b'+'));
        let start = i;
        let mut value = 0u64;
        if let Some(n) = Self::four_digits(&bytes[i..]) {
            value = n;
            i += 4;
        }
        while let Some(&v @ b'0'..=b'9') = bytes.get(i) {
            if i - start >= 15 {
                return None;
            }
            value = value * 10 + u64::from(v - b'0');
            i += 1;
        }
        let mut n = value as f64;
        if bytes.get(i) == Some(&b'.') {
            i += 1;
            let point = i;
            if i - start <= 12
                && let Some(n) = Self::four_digits(&bytes[i..])
            {
                value = value * 10_000 + n;
                i += 4;
            }
            while let Some(&v @ b'0'..=b'9') = bytes.get(i) {
                if i - start > 15 {
                    return None;
                }
                value = value * 10 + u64::from(v - b'0');
                i += 1;
            }
            if i == start + 1 {
                return None;
            }
            const POW: [f64; 16] = [
                1., 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
            ];
            n = value as f64 / POW[i - point];
        } else if i == start {
            return None;
        }
        if !delimiter(*bytes.get(i)?) {
            return None;
        }
        self.pos += i;
        Some(if negative { -n } else { n })
    }
    pub fn operand(&mut self) -> Result<Value> {
        self.parse(0, false, false, &mut 1_000_000)
    }
    fn parse(
        &mut self,
        depth: usize,
        refs: bool,
        long_decimals: bool,
        budget: &mut usize,
    ) -> Result<Value> {
        if depth > 64 || *budget == 0 {
            return Err(Limit("objetos anidados"));
        }
        *budget -= 1;
        self.skip();
        match self.rest().first().ok_or(Incomplete)? {
            b'/' => Ok(Value::Name(self.name()?)),
            b'(' => self.string(),
            b'<' if self.rest().starts_with(b"<<") => {
                self.pos += 2;
                let mut dict = Dict::new();
                loop {
                    self.skip();
                    if self.rest().starts_with(b">>") {
                        self.pos += 2;
                        break;
                    }
                    let k = self.name()?;
                    let val = self.parse(depth + 1, refs, long_decimals, budget)?;
                    dict.insert(k, val);
                }
                Ok(Value::Dict(dict))
            }
            b'<' => self.hex_string(),
            b'[' => {
                self.pos += 1;
                let mut a = Vec::new();
                loop {
                    self.skip();
                    if self.rest().first() == Some(&b']') {
                        self.pos += 1;
                        break;
                    }
                    a.push(self.parse(depth + 1, refs, long_decimals, budget)?);
                }
                Ok(Value::Array(a))
            }
            _ => match self.word()? {
                b"true" => Ok(Value::Bool(true)),
                b"false" => Ok(Value::Bool(false)),
                b"null" => Ok(Value::Null),
                word => {
                    let n = if long_decimals && word.len() > 128 && word.contains(&b'.') {
                        decimal(word)?
                    } else {
                        number(word)?
                    };
                    if refs
                        && n >= 0.
                        && n <= u32::MAX as f64
                        && word.iter().all(u8::is_ascii_digit)
                    {
                        let mut copy = *self;
                        if let Ok(g) = copy.uint()
                            && let Ok(g) = u16::try_from(g)
                            && copy.expect(b"R").is_ok()
                        {
                            *self = copy;
                            return Ok(Value::Ref(Id(n as u32, g)));
                        }
                    }
                    Ok(Value::Num(n))
                }
            },
        }
    }
}
pub fn number(w: &[u8]) -> Result<f64> {
    if w.len() > 128 {
        return Err(Invalid("número"));
    }
    decimal(w)
}
fn decimal(w: &[u8]) -> Result<f64> {
    if !w
        .iter()
        .all(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.'))
    {
        return Err(Invalid("número"));
    }
    std::str::from_utf8(w)
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .ok_or(Invalid("número"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_decimals_validate_every_digit_and_preserve_rounding() {
        for n in 0..10_000 {
            let word = format!("{n:04}.{n:04} ");
            let mut cursor = Cursor::new(word.as_bytes());
            assert_eq!(
                cursor.short_number().unwrap().to_bits(),
                word.trim().parse::<f64>().unwrap().to_bits()
            );
            assert_eq!(cursor.rest(), b" ");
        }
        for i in 0..4 {
            for b in 0..=u8::MAX {
                let mut raw = *b"4321";
                raw[i] = b;
                assert_eq!(Cursor::four_digits(&raw).is_some(), b.is_ascii_digit());
            }
        }
    }
    #[test]
    fn decimal_matches_standard_parser() {
        for raw in [
            "-0",
            "0.",
            "+1",
            "-.00025",
            ".005",
            "+0.0123400",
            "5812.492",
            "999999999999999",
            ".123456789012345",
        ] {
            let stream = format!("{raw}/X");
            let mut cursor = Cursor::new(stream.as_bytes());
            assert_eq!(
                cursor.short_number().unwrap().to_bits(),
                number(raw.as_bytes()).unwrap().to_bits()
            );
            assert_eq!(cursor.rest(), b"/X");
            for i in 0..=raw.len() {
                let mut split = Cursor::new(&stream.as_bytes()[..i]);
                assert!(split.short_number().is_none());
                assert_eq!(split.pos, 0)
            }
        }
        for raw in [
            "12f ",
            "- ",
            ".. ",
            ". ",
            "1234567890123456 ",
            "-12.34567890123456 ",
        ] {
            let mut cursor = Cursor::new(raw.as_bytes());
            assert!(cursor.short_number().is_none());
            assert_eq!(cursor.pos, 0);
        }
    }
    #[test]
    fn tokens() {
        let mut r = Cursor::new(
            b" % nota\r\n <</T#79pe /Page /X[2 1 R (a(b)\\053\\n) <Af1> 1 -2.3 true null]>>",
        );
        let value = r.value().unwrap();
        let d = value.dict().unwrap();
        assert_eq!(d.req("Type").unwrap().name().unwrap(), b"Page");
        let a = d.req("X").unwrap().array().unwrap();
        assert_eq!(a[0], Value::Ref(Id(2, 1)));
        assert_eq!(a[1], Value::Bytes(b"a(b)+\n".to_vec()));
        assert_eq!(a[2], Value::Bytes(vec![175, 16]));
        assert_eq!(a.len(), 7);
    }
}
