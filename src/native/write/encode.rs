//! Serialización binaria. Las cadenas del documento nunca se interpretan
//! como operadores. Las posiciones se cuentan en bytes desde el inicio.
use super::*;
#[cfg(feature = "flate")]
mod packed;
use std::io::{self, Write};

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

struct Output<'a, W> {
    dest: W,
    offset: usize,
    limit: usize,
    cancel: &'a dyn Fn() -> bool,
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
    fn check(&self) -> Result<()> {
        if (self.cancel)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
    fn copy(&mut self, bytes: &[u8]) -> Result<()> {
        for part in bytes.chunks(256 << 10) {
            self.check()?;
            self.write_all(part)?;
        }
        Ok(())
    }
    fn object(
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
    fn finish_stream(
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

    fn finish(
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

// La revisión completa recorre solo objetos alcanzables. Se conservan las
// referencias y generaciones aunque el original usara flujos de objetos.
pub(super) fn enqueue(
    v: &Value,
    pending: &mut BTreeSet<Id>,
    done: &BTreeMap<u32, (usize, u16)>,
    limit: usize,
) -> Result<()> {
    match v {
        Value::Ref(id) => {
            if let Some((_, g)) = done.get(&id.0) {
                if *g != id.1 {
                    return Err(Error::Pdf("generaciones en conflicto"));
                }
            } else {
                pending.insert(*id);
                if pending.len() + done.len() > limit {
                    return Err(Error::Limit("objetos de salida"));
                }
            }
        }
        Value::Dict(d) => {
            for item in d.values() {
                enqueue(item, pending, done, limit)?;
            }
        }
        Value::Array(a) => {
            for item in a {
                enqueue(item, pending, done, limit)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn header_version(doc: &Document) -> Option<&[u8]> {
    let source = doc.bytes();
    source[..source.len().min(1024)]
        .windows(8)
        .find(|w| w.starts_with(b"%PDF-"))
        .map(|w| &w[5..])
}

impl Revision<'_> {
    pub(super) fn write(
        &self,
        dest: impl Write,
        mode: SaveMode,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        let doc = self.document;
        let index = doc.index();
        let rev = index.revision();
        let limit = doc.options().file_bytes.min(crate::MAX_FILE) as usize;
        let mut out = Output {
            dest,
            offset: 0,
            limit,
            cancel,
        };
        let mut offsets = BTreeMap::new();
        let mut trailer = rev.trailer.clone();
        #[cfg(feature = "passwords")]
        if doc.access().is_some() {
            if mode != SaveMode::Incremental {
                return Err(Error::Unsupported("reescritura de original protegido"));
            }
            put(
                &mut trailer,
                "Encrypt",
                Value::Ref(index.encryption_reference()?),
            );
        }
        put(&mut trailer, "Root", Value::Ref(index.root));
        put(&mut trailer, "Size", number(self.next as usize));
        if let Some(info) = &self.info {
            put(&mut trailer, "Info", info.clone());
        }
        update_identifier(&mut trailer)?;
        match mode {
            SaveMode::Incremental => {
                out.copy(doc.bytes())?;
                if self.objects.is_empty() {
                    out.flush()?;
                    return out.check();
                }
                if rev.depth >= 1024 {
                    return Err(Error::Limit("revisiones incrementales"));
                }
                out.write_all(b"\n")?;
                put(&mut trailer, "Prev", number(rev.startxref));
                for (&id, o) in &self.objects {
                    #[cfg(feature = "passwords")]
                    if doc.access().is_some() {
                        let mut value = o.value.clone();
                        let bytes = index.protect_change(id, &mut value, self.raw(id))?;
                        out.object(&mut offsets, id, &value, bytes.as_deref())?;
                        continue;
                    }
                    out.object(&mut offsets, id, &o.value, self.raw(id))?;
                }
                if rev.stream {
                    if self.next as usize >= doc.options().objects.min(8_000_000) {
                        return Err(Error::Limit("flujo de referencias"));
                    }
                    return out.finish_stream(offsets, self.next, trailer);
                }
            }
            #[cfg(feature = "flate")]
            SaveMode::Optimized => unreachable!("modo normalizado en for_output"),
            SaveMode::Full => {
                out.write_all(if self.pdf2 {
                    b"%PDF-2.0\n%\xE2\xE3\xCF\xD3\n"
                } else {
                    b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n"
                })?;
                #[cfg(feature = "flate")]
                let mut pack = packed::Pack::new(self);
                let mut pending = BTreeSet::new();
                for v in trailer.values() {
                    enqueue(
                        v,
                        &mut pending,
                        &offsets,
                        doc.options().objects.min(8_000_000),
                    )?;
                }
                while let Some(id) = pending.pop_first() {
                    out.check()?;
                    let raw;
                    let (v, data) = if let Some(o) = self.objects.get(&id) {
                        (&o.value, self.raw(id))
                    } else {
                        raw = doc.object(id)?;
                        if !self.layout.is_empty() {
                            organize::check_resource(&raw.value)?;
                        }
                        let bytes = raw.stream.clone().map(|r| &doc.bytes()[r]);
                        (&raw.value, bytes)
                    };
                    #[cfg(feature = "flate")]
                    if let Some(batch) = &mut pack {
                        batch.object(&mut out, &mut offsets, id, v, data)?;
                    } else {
                        out.object(&mut offsets, id, v, data)?;
                    }
                    #[cfg(not(feature = "flate"))]
                    out.object(&mut offsets, id, v, data)?;
                    enqueue(
                        v,
                        &mut pending,
                        &offsets,
                        doc.options().objects.min(8_000_000),
                    )?;
                }
                #[cfg(feature = "flate")]
                if let Some(batch) = pack {
                    return batch.finish(&mut out, offsets, trailer);
                }
            }
        }
        out.finish(offsets, self.next as usize, trailer, mode == SaveMode::Full)
    }
}

pub(super) fn blank(width: f64, height: f64) -> Result<Vec<u8>> {
    if ![width, height]
        .into_iter()
        .all(|v| v.is_finite() && v > 0. && v <= 14400.)
    {
        return Err(Error::Size);
    }
    let mut out = Output {
        dest: Vec::new(),
        offset: 0,
        limit: 4096,
        cancel: &|| false,
    };
    out.write_all(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n")?;
    let mut offsets = BTreeMap::new();
    let pages = Value::Ref(Id(2, 0));
    let objects = [
        dict([("Type", name("Catalog")), ("Pages", pages.clone())]),
        dict([
            ("Type", name("Pages")),
            ("Count", number(1)),
            ("Kids", Value::Array(vec![Value::Ref(Id(3, 0))])),
        ]),
        dict([
            ("Type", name("Page")),
            ("Parent", pages),
            ("MediaBox", numbers([0., 0., width, height])),
            ("Resources", Value::Dict(Dict::new())),
        ]),
    ];
    for (i, obj) in objects.into_iter().enumerate() {
        out.object(&mut offsets, Id((i + 1) as u32, 0), &Value::Dict(obj), None)?;
    }
    out.finish(
        offsets,
        4,
        dict([("Root", Value::Ref(Id(1, 0))), ("Size", number(4))]),
        true,
    )?;
    Ok(out.dest)
}

mod raster;
pub use raster::RasterPdf;
#[cfg(feature = "flate")]
pub use raster::Redaction;

/// Serialización acotada para editores que administran identificadores y
/// recursos por su cuenta. Una revisión incremental solo devuelve el sufijo.
/// El consumidor debe validar el árbol de páginas y la política de edición.
pub struct ObjectWriter {
    out: Output<'static, Vec<u8>>,
    offsets: BTreeMap<u32, (usize, u16)>,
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

#[cfg(feature = "passwords")]
impl Document {
    /// Copia protegida de la revisión íntegra sin cifrar, con claves distintas
    /// de 8 a 127 bytes ASCII imprimibles. Conserva los objetos alcanzables.
    pub fn protected_copy(
        &self,
        owner: &str,
        user: &str,
        print: bool,
        copy: bool,
    ) -> Result<Vec<u8>> {
        revision::check_source(self)?;
        if !self.edits.is_empty() {
            return Err(Error::Unsupported("guarde antes los campos editados"));
        }
        let index = self.objects()?;
        let limit = self.options().file_bytes.min(crate::MAX_FILE) as usize;
        let mut writer = ObjectWriter::protected(limit, owner, user, print, copy)?;
        let mut trailer = index.trailer();
        trailer.retain(|k, _| matches!(k.as_slice(), b"Root" | b"Info"));
        let max = self.options().objects.min(8_000_000);
        let mut pending = BTreeSet::new();
        for value in trailer.values() {
            enqueue(value, &mut pending, &writer.offsets, max)?;
        }
        while let Some(id) = pending.pop_first() {
            let obj = index.get(id)?;
            enqueue(&obj.value, &mut pending, &writer.offsets, max)?;
            let bytes = obj.stream.map(|r| &self.bytes()[r]);
            writer.object(id, obj.value, bytes)?;
            pending.remove(&id);
        }
        let next = u32::try_from(index.revision().size).map_err(|_| Error::TooLarge)?;
        writer.finish(trailer, next)
    }
}

fn update_identifier(trailer: &mut Dict) -> Result<()> {
    // El identificador de archivo se mantiene. Solo cambia el de la revisión.
    if let Some(Value::Array(ids)) = trailer.get_mut(b"ID".as_slice())
        && let [Value::Bytes(_), revision] = ids.as_mut_slice()
    {
        let mut id = vec![0u8; 16];
        getrandom::fill(&mut id).map_err(|e| io::Error::other(e.to_string()))?;
        *revision = Value::Bytes(id);
    }
    Ok(())
}

#[cfg(feature = "passwords")]
impl Document {
    /// Gira una página de una sesión con permiso de modificación. Se conservan
    /// la política, los identificadores de objeto y los bytes cifrados. No
    /// permite introducir cadenas o flujos nuevos ni modificar firmas.
    pub fn rotate_protected_page(
        &self,
        page: usize,
        degrees: i32,
        mode: SaveMode,
        password: &str,
    ) -> Result<Vec<u8>> {
        if degrees % 90 != 0 {
            return Err(Error::Size);
        }
        let access = self
            .access()
            .ok_or(Error::Unsupported("se requiere un PDF protegido"))?;
        if !access.modify {
            return Err(Error::CopyRestricted);
        }
        if !self.edits.is_empty() {
            return Err(Error::Unsupported("valores de formulario pendientes"));
        }
        revision::check_structure(self, false)?;
        let info = self.page_info(page)?;
        let angle = (info.rotation.rem_euclid(360) + degrees.rem_euclid(360)) % 360;
        let index = self.index();
        let rev = index.revision();
        let limit = self.options().file_bytes.min(crate::MAX_FILE) as usize;
        let object_limit = self.options().objects.min(8_000_000);
        let next = rev.size.max(index.capacity());
        if next >= object_limit {
            return Err(Error::Limit("objetos de salida"));
        }
        let mut trailer = rev.trailer.clone();
        put(
            &mut trailer,
            "Encrypt",
            Value::Ref(index.preserved_encryption()?),
        );
        put(&mut trailer, "Root", Value::Ref(index.root));
        if let Some(v) = &index.info {
            put(&mut trailer, "Info", v.clone());
        }
        update_identifier(&mut trailer)?;
        let mut pending = BTreeSet::new();
        let mut writer = match mode {
            SaveMode::Incremental => {
                if rev.depth >= 1024 {
                    return Err(Error::Limit("revisiones incrementales"));
                }
                pending.insert(info.id);
                ObjectWriter::increment(self.bytes(), rev.startxref, rev.stream, limit)?
            }
            SaveMode::Full => {
                let version = header_version(self)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .ok_or(Error::Pdf("versión del archivo"))?;
                let writer = ObjectWriter::full(version, limit)?;
                for v in trailer.values() {
                    enqueue(v, &mut pending, &writer.offsets, object_limit)?;
                }
                writer
            }
            #[cfg(feature = "flate")]
            SaveMode::Optimized => {
                return Err(Error::Unsupported("optimización de documento protegido"));
            }
        };
        while let Some(id) = pending.pop_first() {
            let mut raw = index.encrypted_object(self.bytes(), id)?;
            if id == info.id {
                let Value::Dict(ref mut d) = raw.value else {
                    return Err(Error::Pdf("página"));
                };
                put(d, "Rotate", number(angle as usize));
            }
            let stream = raw.stream.map(|r| &self.bytes()[r]);
            if mode == SaveMode::Full {
                enqueue(&raw.value, &mut pending, &writer.offsets, object_limit)?;
                pending.remove(&id);
            }
            writer.object(id, raw.value, stream)?;
        }
        let mut bytes = writer.finish(trailer, next as u32)?;
        if mode == SaveMode::Incremental {
            let mut all = self.bytes().to_vec();
            all.append(&mut bytes);
            bytes = all;
        }
        let owned = Arc::new(bytes);
        let reopened = Document::from_snapshot_with_password(
            SharedBytes(owned.clone()),
            password,
            self.options().clone(),
        )?;
        if reopened.access() != Some(access)
            || reopened.is_repaired()
            || reopened.page_count() != self.page_count()
            || reopened.page_info(page)?.rotation.rem_euclid(360) != angle
        {
            return Err(Error::CopyRestricted);
        }
        drop(reopened);
        Arc::try_unwrap(owned).map_err(|_| Error::Render)
    }
}
