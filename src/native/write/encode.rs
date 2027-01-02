//! Guardado de una revisión: qué objetos salen, en qué orden y con qué
//! tráiler. La serialización de cada objeto está en `structure::output`.
use super::*;
#[cfg(feature = "flate")]
mod packed;
#[cfg(feature = "passwords")]
use super::super::structure::output::ObjectWriter;
use super::super::structure::output::Output;
pub(super) use super::super::structure::output::value;
use std::io::{self, Write};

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
