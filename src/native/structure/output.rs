//! Serialización binaria. Las cadenas del documento nunca se interpretan
//! como operadores. Las posiciones se cuentan en bytes desde el inicio.
use super::*;
use std::io::{self, Write};

pub(in crate::native) fn number(n: usize) -> Value {
    Value::Num(n as f64)
}
pub(in crate::native) fn numbers<const N: usize>(v: [f64; N]) -> Value {
    Value::Array(v.map(Value::Num).into())
}
pub(in crate::native) fn name(s: &str) -> Value {
    Value::Name(s.as_bytes().to_vec())
}
pub(in crate::native) fn put(d: &mut Dict, k: &str, v: Value) {
    d.insert(k.as_bytes().to_vec(), v);
}

fn hex(out: &mut impl Write, byte: u8) -> Result<()> {
    const DIGITS: &[u8] = b"0123456789ABCDEF";
    out.write_all(&[
        DIGITS[usize::from(byte >> 4)],
        DIGITS[usize::from(byte & 15)],
    ])?;
    Ok(())
}

fn key(out: &mut impl Write, bytes: &[u8]) -> Result<()> {
    out.write_all(b"/")?;
    for &b in bytes {
        if !(33..=126).contains(&b) || b == b'#' || centollo_syntax::delimiter(b) {
            out.write_all(b"#")?;
            hex(out, b)?;
        } else {
            out.write_all(&[b])?;
        }
    }
    Ok(())
}

pub(in crate::native) fn value(out: &mut impl Write, v: &Value) -> Result<()> {
    match v {
        Value::Null => out.write_all(b"null")?,
        Value::Bool(b) => write!(out, "{b}")?,
        Value::Num(n) if n.is_finite() => write!(out, "{n}")?,
        Value::Num(_) => return Err(Error::Pdf("número no finito")),
        Value::Ref(Id(n, g)) => write!(out, "{n} {g} R")?,
        // El texto ASCII legible se conserva como literal. Mantener el
        // formato hexadecimal para cadenas binarias y caracteres de escape.
        Value::Bytes(bytes)
            if bytes
                .iter()
                .all(|b| matches!(b, b' '..=b'~') && !matches!(b, b'(' | b')' | b'\\')) =>
        {
            out.write_all(b"(")?;
            out.write_all(bytes)?;
            out.write_all(b")")?;
        }
        Value::Bytes(bytes) => {
            out.write_all(b"<")?;
            for &b in bytes {
                hex(out, b)?;
            }
            out.write_all(b">")?;
        }
        Value::Name(bytes) => key(out, bytes)?,
        Value::Array(a) => {
            out.write_all(b"[")?;
            for item in a {
                value(out, item)?;
                out.write_all(b" ")?;
            }
            out.write_all(b"]")?;
        }
        Value::Dict(d) => {
            out.write_all(b"<<")?;
            for (k, v) in d {
                out.write_all(b" ")?;
                key(out, k)?;
                out.write_all(b" ")?;
                value(out, v)?;
            }
            out.write_all(b" >>")?;
        }
    }
    Ok(())
}

/// Salida que cuenta los bytes escritos, con su límite y su cancelación.
pub(in crate::native) struct Output<'a, W> {
    pub dest: W,
    pub offset: usize,
    pub limit: usize,
    pub cancel: &'a dyn Fn() -> bool,
}

impl<W: Write> Write for Output<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.offset {
            return Err(io::Error::other("límite de tamaño del PDF"));
        }
        let count = self.dest.write(bytes)?;
        self.offset += count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.dest.flush()
    }
}
impl<W: Write> Output<'_, W> {
    pub fn check(&self) -> Result<()> {
        if (self.cancel)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
    pub fn copy(&mut self, bytes: &[u8]) -> Result<()> {
        for part in bytes.chunks(limits::STEP) {
            self.check()?;
            self.write_all(part)?;
        }
        Ok(())
    }
    pub fn object(
        &mut self,
        offsets: &mut BTreeMap<u32, (usize, u16)>,
        id: Id,
        v: &Value,
        data: Option<&[u8]>,
    ) -> Result<()> {
        self.check()?;
        if id.0 == 0 || offsets.insert(id.0, (self.offset, id.1)).is_some() {
            return Err(Error::Pdf("identificador de salida duplicado"));
        }
        writeln!(self, "{} {} obj", id.0, id.1)?;
        value(self, v)?;
        if let Some(bytes) = data {
            self.write_all(b"\nstream\n")?;
            self.copy(bytes)?;
            self.write_all(b"\nendstream")?;
        }
        self.write_all(b"\nendobj\n")?;
        Ok(())
    }
    // Mantener el formato de la revisión anterior permite a otros lectores
    // localizar objetos comprimidos que no cambiaron en esta revisión.
    pub fn finish_stream(
        &mut self,
        mut offsets: BTreeMap<u32, (usize, u16)>,
        next: u32,
        mut trailer: Dict,
    ) -> Result<()> {
        let startxref = self.offset;
        offsets.insert(next, (startxref, 0));
        let rows: Vec<_> = offsets.into_iter().collect();
        let mut index = Vec::new();
        let mut data = Vec::with_capacity(rows.len() * 7);
        for run in rows.chunk_by(|a, b| a.0 + 1 == b.0) {
            self.check()?;
            index.extend([number(run[0].0 as usize), number(run.len())]);
            for (_, (offset, generation)) in run {
                let position =
                    u32::try_from(*offset).map_err(|_| Error::Limit("desplazamiento de objeto"))?;
                data.push(1);
                data.extend_from_slice(&position.to_be_bytes());
                data.extend_from_slice(&generation.to_be_bytes());
            }
        }
        put(&mut trailer, "Type", name("XRef"));
        put(&mut trailer, "Size", number(next as usize + 1));
        put(&mut trailer, "Index", Value::Array(index));
        put(&mut trailer, "W", numbers([1., 4., 2.]));
        put(&mut trailer, "Length", number(data.len()));
        self.object(
            &mut BTreeMap::new(),
            Id(next, 0),
            &Value::Dict(trailer),
            Some(&data),
        )?;
        write!(self, "startxref\n{startxref}\n%%EOF\n")?;
        self.flush()?;
        self.check()
    }

    pub fn finish(
        &mut self,
        offsets: BTreeMap<u32, (usize, u16)>,
        size: usize,
        trailer: Dict,
        full: bool,
    ) -> Result<()> {
        let startxref = self.offset;
        self.write_all(b"xref\n")?;
        if full {
            writeln!(self, "0 {size}")?;
            // No reutilizar los huecos de revisiones anteriores.
            for n in 0..size as u32 {
                if n % 4096 == 0 {
                    self.check()?;
                }
                if let Some((off, g)) = offsets.get(&n) {
                    writeln!(self, "{off:010} {g:05} n ")?;
                } else {
                    self.write_all(b"0000000000 65535 f \n")?;
                }
            }
        } else {
            // Solo las subsecciones modificadas. El resto sigue en Prev.
            let rows: Vec<_> = offsets.into_iter().collect();
            for run in rows.chunk_by(|a, b| a.0 + 1 == b.0) {
                self.check()?;
                writeln!(self, "{} {}", run[0].0, run.len())?;
                for (_, (off, g)) in run {
                    writeln!(self, "{off:010} {g:05} n ")?;
                }
            }
        }
        self.write_all(b"trailer\n")?;
        value(self, &Value::Dict(trailer))?;
        write!(self, "\nstartxref\n{startxref}\n%%EOF\n")?;
        self.flush()?;
        self.check()
    }
}

/// Serialización acotada para editores que administran identificadores y
/// recursos por su cuenta. Una revisión incremental solo devuelve el sufijo.
/// El consumidor debe validar el árbol de páginas y la política de edición.
pub struct ObjectWriter {
    out: Output<'static, Vec<u8>>,
    pub(in crate::native) offsets: BTreeMap<u32, (usize, u16)>,
    previous: Option<(usize, bool)>,
    #[cfg(feature = "passwords")]
    protection: Option<Box<centollo_syntax::ProtectedOutput>>,
}
impl ObjectWriter {
    fn new(start: usize, limit: usize, previous: Option<(usize, bool)>) -> Result<Self> {
        let limit = start
            .checked_add(limit)
            .ok_or(Error::TooLarge)?
            .min(crate::MAX_FILE as usize);
        if start > limit {
            return Err(Error::TooLarge);
        }
        Ok(Self {
            out: Output {
                dest: Vec::new(),
                offset: start,
                limit,
                cancel: &|| false,
            },
            offsets: BTreeMap::new(),
            previous,
            #[cfg(feature = "passwords")]
            protection: None,
        })
    }
    /// Crea un PDF 2.0 protegido con el manejador estándar. Solo se
    /// admiten objetos materializados, sin cifrar y sin firmas previas.
    #[cfg(feature = "passwords")]
    pub fn protected(
        limit: usize,
        owner: &str,
        user: &str,
        print: bool,
        copy: bool,
    ) -> Result<Self> {
        let mut writer = Self::full("2.0", limit)?;
        writer.protection = Some(Box::new(centollo_syntax::ProtectedOutput::new(
            owner, user, print, copy,
        )?));
        Ok(writer)
    }
    pub fn full(version: &str, limit: usize) -> Result<Self> {
        if !matches!(version.as_bytes(), [b'1', b'.', b'0'..=b'7'] | b"2.0") {
            return Err(Error::Pdf("versión del archivo"));
        }
        let mut writer = Self::new(0, limit, None)?;
        writeln!(writer.out, "%PDF-{version}")?;
        writer.out.write_all(b"%\xE2\xE3\xCF\xD3\n")?;
        Ok(writer)
    }
    pub fn increment(source: &[u8], startxref: usize, stream: bool, limit: usize) -> Result<Self> {
        if startxref == 0 || startxref >= source.len() {
            return Err(Error::Pdf("inicio de revisión"));
        }
        let mut writer = Self::new(source.len(), limit, Some((startxref, stream)))?;
        if !source.ends_with(b"\n") {
            writer.out.write_all(b"\n")?
        }
        Ok(writer)
    }
    pub fn object(&mut self, id: Id, mut value: Value, data: Option<&[u8]>) -> Result<()> {
        #[cfg(feature = "passwords")]
        let encrypted;
        #[cfg(feature = "passwords")]
        let data = if let Some(policy) = self.protection.as_ref() {
            policy.protect(id, &mut value)?;
            if let Some(bytes) = data {
                if bytes.len() > self.out.limit.saturating_sub(self.out.offset) {
                    return Err(Error::TooLarge);
                }
                let d = value.dict()?;
                if d.opt("F").is_some()
                    || d.opt("Filter").is_some_and(|v| match v {
                        Value::Name(n) => n == b"Crypt",
                        Value::Array(a) => {
                            a.iter().any(|v| !matches!(v,Value::Name(n) if n!=b"Crypt"))
                        }
                        _ => true,
                    })
                {
                    return Err(Error::Unsupported("filtro de flujo para protección"));
                }
                encrypted = policy.stream(id, bytes)?;
                Some(encrypted.as_slice())
            } else {
                None
            }
        } else {
            data
        };
        if let Some(bytes) = data {
            let Value::Dict(ref mut d) = value else {
                return Err(Error::Pdf("diccionario de flujo"));
            };
            put(d, "Length", number(bytes.len()));
        }
        self.out.object(&mut self.offsets, id, &value, data)
    }
    pub fn finish(mut self, mut trailer: Dict, next: u32) -> Result<Vec<u8>> {
        if next == 0
            || next > 8_000_000
            || self
                .offsets
                .keys()
                .next_back()
                .is_some_and(|&id| id >= next)
        {
            return Err(Error::Limit("identificadores de objetos"));
        }
        trailer.req("Root")?.id()?;
        for key in [
            "Type",
            "Prev",
            "XRefStm",
            "DecodeParms",
            "Filter",
            "Length",
            "W",
            "Index",
        ] {
            trailer.remove(key.as_bytes());
        }
        #[cfg(feature = "passwords")]
        let next = if let Some(policy) = self.protection.take() {
            if next >= 8_000_000 || trailer.opt("Encrypt").is_some() {
                return Err(Error::Unsupported("protección de salida"));
            }
            let mut uid = [0u8; 16];
            getrandom::fill(&mut uid).map_err(|e| io::Error::other(e.to_string()))?;
            let identifier = Value::Bytes(uid.to_vec());
            // No trasladar cadenas sin cifrar de un tráiler personalizado.
            trailer.retain(|k, _| matches!(k.as_slice(), b"Root" | b"Info"));
            if let Some(info) = trailer.opt("Info") {
                info.id()?;
            }
            let id = Id(next, 0);
            self.out.object(
                &mut self.offsets,
                id,
                &Value::Dict(policy.dictionary()),
                None,
            )?;
            put(
                &mut trailer,
                "ID",
                Value::Array(vec![identifier.clone(), identifier]),
            );
            put(&mut trailer, "Encrypt", Value::Ref(id));
            next + 1
        } else {
            next
        };
        put(&mut trailer, "Size", number(next as usize));
        if let Some((prev, _)) = self.previous {
            put(&mut trailer, "Prev", number(prev))
        }
        if matches!(self.previous, Some((_, true))) {
            self.out.finish_stream(self.offsets, next, trailer)?;
        } else {
            self.out.finish(
                self.offsets,
                next as usize,
                trailer,
                self.previous.is_none(),
            )?;
        }
        Ok(self.out.dest)
    }
}
