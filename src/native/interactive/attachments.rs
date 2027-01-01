//! Archivos incrustados en el índice del catálogo. Los nombres son datos
//! procedentes del PDF y nunca se usan para abrir rutas del sistema.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// Identificador en EmbeddedFiles. Puede diferir del nombre visible.
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub media_type: Option<String>,
    /// Tamaño declarado por el productor. No se usa para reservar memoria.
    pub size: Option<usize>,
}

impl Document {
    pub(crate) fn embedded_files(
        &self,
        cancel: &dyn Fn() -> bool,
    ) -> Result<BTreeMap<String, Value>> {
        if self.access().is_some_and(|p| !p.copy) {
            return Err(Error::CopyRestricted);
        }
        let mut files = BTreeMap::new();
        let catalog = self.object(self.index().root)?;
        let Some(names) = catalog.value.dict()?.opt("Names") else {
            return Ok(files);
        };
        let names = self.resolve(names)?;
        if let Some(tree) = names.dict()?.opt("EmbeddedFiles") {
            for (key, spec) in trees::index_entries(self, tree, "Names", cancel)? {
                let label = string(&key)?;
                let Value::Bytes(_) = key else {
                    return Err(Error::Pdf("clave de adjunto"));
                };
                if files.len() >= 65536 {
                    return Err(Error::Limit("adjuntos"));
                }
                if files.insert(label, spec).is_some() {
                    return Err(Error::Pdf("clave de adjunto ambigua"));
                }
            }
        }
        Ok(files)
    }
    pub(crate) fn embedded_stream(&self, spec: &Dict) -> Result<Id> {
        let ef = self.resolve(spec.req("EF")?)?;
        let ef = ef.dict()?;
        ef.opt("UF")
            .or_else(|| ef.opt("F"))
            .ok_or(Error::Pdf("archivo sin flujo incrustado"))?
            .id()
            .map_err(Into::into)
    }
    /// Enumera el índice EmbeddedFiles sin descomprimir los archivos.
    pub fn attachments(&self) -> Result<Vec<Attachment>> {
        let mut result = Vec::new();
        let mut remaining = self.options().surface_bytes.min(limits::ATTACHMENTS);
        for (key, spec) in self.embedded_files(&|| false)? {
            let raw = self.resolve(&spec)?;
            let spec = raw.dict()?;
            let display = spec.opt("UF").or_else(|| spec.opt("F"));
            let name = display
                .map(|v| string(&self.resolve(v)?))
                .transpose()?
                .unwrap_or_else(|| key.clone());
            let description = spec
                .opt("Desc")
                .map(|v| string(&self.resolve(v)?))
                .transpose()?;
            let file = self.object(self.embedded_stream(spec)?)?;
            let attrs = file.value.dict()?;
            let media_type = attrs
                .opt("Subtype")
                .map(|v| string(&self.resolve(v)?))
                .transpose()?;
            let size = match attrs.opt("Params") {
                Some(p) => self
                    .resolve(p)?
                    .dict()?
                    .opt("Size")
                    .map(|n| Ok::<_, Error>(self.resolve(n)?.uint()?))
                    .transpose()?,
                None => None,
            };
            let bytes = key.len()
                + name.len()
                + description.as_ref().map_or(0, String::len)
                + media_type.as_ref().map_or(0, String::len);
            remaining = remaining
                .checked_sub(bytes)
                .ok_or(Error::Limit("metadatos de adjuntos"))?;
            result.push(Attachment {
                key,
                name,
                description,
                media_type,
                size,
            });
        }
        Ok(result)
    }
    /// Extrae el contenido en memoria con el límite de descompresión del documento.
    pub fn attachment_bytes(&self, key: &str) -> Result<Vec<u8>> {
        let spec = self
            .embedded_files(&|| false)?
            .remove(key)
            .ok_or(Error::Pdf("adjunto ausente"))?;
        let id = self.embedded_stream(self.resolve(&spec)?.dict()?)?;
        let file = self.object(id)?;
        let data = self.stream(id, &file, "adjunto sin datos")?;
        Ok(crate::native::filters::decode(
            file.value.dict()?,
            &data,
            self.options().surface_bytes,
        )?)
    }
}
