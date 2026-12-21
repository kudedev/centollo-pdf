//! Cada edición sustituye solo una entrada del árbol EmbeddedFiles. Se
//! materializa la última versión de cada archivo al preparar la revisión.
use super::*;

#[derive(Clone)]
struct Descriptor {
    spec: Dict,
    subtype: Option<Value>,
}

pub(super) struct AttachmentEdit {
    key: String,
    file: Option<(Descriptor, Vec<u8>)>,
}

impl Editor {
    fn attachment(&self, key: &str) -> Result<Option<Descriptor>> {
        self.room()?;
        for change in self.history[..self.cursor].iter().rev() {
            if let Change::Attachment(edit) = change
                && edit.key == key
            {
                return Ok(edit.file.as_ref().map(|(spec, _)| spec.clone()));
            }
        }
        let doc = &self.view;
        let Some(spec) = doc.embedded_files(&|| false)?.remove(key) else {
            return Ok(None);
        };
        let spec = doc.resolve(&spec)?.dict()?.clone();
        if doc
            .object(doc.0.index.root)?
            .value
            .dict()?
            .opt("AF")
            .is_some()
            || ["AFRelationship", "RF", "FS"]
                .iter()
                .any(|k| spec.opt(k).is_some())
        {
            return Err(Error::Unsupported("archivo asociado o externo"));
        }
        let stream = doc.object(doc.embedded_stream(&spec)?)?;
        Ok(Some(Descriptor {
            spec,
            subtype: stream.value.dict()?.opt("Subtype").cloned(),
        }))
    }

    fn put_attachment(&mut self, key: &str, descriptor: Descriptor, data: Vec<u8>) -> Result<()> {
        // El historial conserva los bytes para deshacer y rehacer.
        let mut budget = self
            .view
            .0
            .options
            .surface_bytes
            .min(self.view.0.options.file_bytes as usize);
        for change in &self.history[..self.cursor] {
            if let Change::Attachment(edit) = change
                && let Some((_, bytes)) = &edit.file
            {
                budget = budget.saturating_sub(bytes.len());
            }
        }
        if data.len() > budget {
            return Err(Error::Limit("bytes de adjuntos"));
        }
        self.push(Change::Attachment(AttachmentEdit {
            key: key.to_owned(),
            file: Some((descriptor, data)),
        }));
        Ok(())
    }
    /// Incrusta bytes bajo un nombre de archivo sin ruta. El tipo MIME es opcional.
    pub fn add_attachment(
        &mut self,
        filename: &str,
        data: Vec<u8>,
        media_type: Option<&str>,
        description: Option<&str>,
    ) -> Result<()> {
        if filename.trim().is_empty()
            || matches!(filename, "." | "..")
            || filename.len() > 1024
            || filename.contains(['/', '\\', ':'])
            || filename.chars().any(char::is_control)
        {
            return Err(Error::Pdf("nombre de adjunto"));
        }
        if description.is_some_and(|s| s.len() > 4096) {
            return Err(Error::Limit("descripción del adjunto"));
        }
        if let Some(mime) = media_type {
            let valid = |s: &str| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
            };
            if mime.len() > 127
                || !mime
                    .split_once('/')
                    .is_some_and(|(a, b)| valid(a) && valid(b))
            {
                return Err(Error::Pdf("tipo de adjunto"));
            }
        }
        if self.attachment(filename)?.is_some() {
            return Err(Error::Pdf("adjunto duplicado"));
        }
        let encoded = string(filename);
        let mut spec = dict([
            ("Type", name("Filespec")),
            ("F", encoded.clone()),
            ("UF", encoded),
        ]);
        if let Some(text) = description {
            put(&mut spec, "Desc", string(text));
        }
        self.put_attachment(
            filename,
            Descriptor {
                spec,
                subtype: media_type.map(name),
            },
            data,
        )
    }
    /// Sustituye el contenido de un adjunto manteniendo su nombre y descripción.
    pub fn replace_attachment(&mut self, key: &str, data: Vec<u8>) -> Result<()> {
        let descriptor = self.attachment(key)?.ok_or(Error::Pdf("adjunto ausente"))?;
        self.put_attachment(key, descriptor, data)
    }
    /// Retira la entrada del catálogo. Las revisiones incrementales conservan el historial.
    pub fn remove_attachment(&mut self, key: &str) -> Result<()> {
        self.attachment(key)?.ok_or(Error::Pdf("adjunto ausente"))?;
        self.push(Change::Attachment(AttachmentEdit {
            key: key.to_owned(),
            file: None,
        }));
        Ok(())
    }
}

impl<'a> Revision<'a> {
    pub(super) fn attachments(
        &mut self,
        changes: &'a [Change],
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let mut pending = BTreeMap::new();
        for change in changes {
            if let Change::Attachment(edit) = change {
                pending.insert(&edit.key, &edit.file);
            }
        }
        if pending.is_empty() {
            return Ok(false);
        }
        let doc = self.document;
        let root = doc.0.index.root;
        let mut files = doc.embedded_files(cancel)?;
        let mut names = doc
            .object(root)?
            .value
            .dict()?
            .opt("Names")
            .map(|v| Ok::<_, Error>(doc.resolve(v)?.dict()?.clone()))
            .transpose()?
            .unwrap_or_default();
        for (key, file) in pending {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let Some((desc, data)) = file else {
                files.remove(key);
                continue;
            };
            let mut d = dict([
                ("Type", name("EmbeddedFile")),
                ("Params", Value::Dict(dict([("Size", number(data.len()))]))),
                ("Length", number(data.len())),
            ]);
            if let Some(t) = &desc.subtype {
                put(&mut d, "Subtype", t.clone());
            }
            let stream = self.add_borrowed(d, data)?;
            let mut spec = desc.spec.clone();
            put(
                &mut spec,
                "EF",
                Value::Dict(dict([
                    ("F", Value::Ref(stream)),
                    ("UF", Value::Ref(stream)),
                ])),
            );
            let id = self.add(spec, None)?;
            files.insert(key.clone(), Value::Ref(id));
        }
        if files.len() > 65536 {
            return Err(Error::Limit("adjuntos"));
        }
        if files.is_empty() {
            names.remove(b"EmbeddedFiles".as_slice());
        } else {
            // Una sola codificación para que los lectores que comparan texto
            // y los que comparan bytes coincidan al mezclar acentos y ASCII.
            let unicode = files.keys().any(|key| !key.is_ascii());
            let sorted: BTreeMap<_, _> = files
                .into_iter()
                .map(|(key, v)| {
                    let bytes = if unicode {
                        utf16_bytes(&key)
                    } else {
                        key.into_bytes()
                    };
                    (bytes, v)
                })
                .collect();
            let pairs = sorted
                .into_iter()
                .flat_map(|(k, v)| [Value::Bytes(k), v])
                .collect();
            let tree = self.add(dict([("Names", Value::Array(pairs))]), None)?;
            put(&mut names, "EmbeddedFiles", Value::Ref(tree));
        }
        let catalog = self.update(root)?;
        if names.is_empty() {
            catalog.remove(b"Names".as_slice());
        } else {
            put(catalog, "Names", Value::Dict(names));
        }
        Ok(true)
    }
}
