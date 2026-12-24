use super::*;

pub(super) fn check_source(doc: &Document) -> Result<usize> {
    check_form(doc, false)
}

// Solo la escritura sincronizada de datos XFA puede conservar el paquete.
pub(super) fn check_form(doc: &Document, synchronized_xfa: bool) -> Result<usize> {
    if doc.access().is_some() {
        return Err(Error::Unsupported("escritura de PDF cifrado"));
    }
    check_structure(doc, synchronized_xfa)
}

/// Formulario del documento si se le puede añadir una revisión.
pub(super) fn check_catalog(doc: &Document, synchronized_xfa: bool) -> Result<Option<Dict>> {
    if doc.0.repaired || doc.0.index.revision().repaired {
        return Err(Error::Unsupported("escritura tras reparación"));
    }
    let root = doc.object(doc.0.index.root)?;
    let catalog = root.value.dict()?;
    let Some(value) = catalog.opt("AcroForm") else {
        return Ok(None);
    };
    let form = doc.resolve(value)?.dict()?.clone();
    if !synchronized_xfa && form.opt("XFA").is_some() {
        return Err(Error::Unsupported("escritura de XFA"));
    }
    Ok(Some(form))
}

pub(super) fn check_structure(doc: &Document, synchronized_xfa: bool) -> Result<usize> {
    let form = check_catalog(doc, synchronized_xfa)?;
    let root = doc.object(doc.0.index.root)?;
    if root.value.dict()?.opt("Perms").is_some() {
        return Err(Error::Unsupported("permisos o firma de documento"));
    }
    let Some(form) = form else {
        return Ok(0);
    };
    if let Some(flags) = form.opt("SigFlags")
        && doc.resolve(flags)?.uint()? & 3 != 0
    {
        return Err(Error::Unsupported("formulario firmado"));
    }
    let mut seen = BTreeSet::new();
    let mut count = 0;
    fn check(
        doc: &Document,
        fields: &Value,
        depth: usize,
        seen: &mut BTreeSet<Id>,
        count: &mut usize,
    ) -> Result<()> {
        if depth > 32 {
            return Err(Error::Limit("jerarquía del formulario"));
        }
        for item in doc.resolve(fields)?.array()? {
            *count += 1;
            if *count > 65536 {
                return Err(Error::Limit("campos"));
            }
            if let Value::Ref(id) = item
                && !seen.insert(*id)
            {
                return Err(Error::Pdf("campo repetido"));
            }
            let field = doc.resolve(item)?;
            let d = field.dict()?;
            if let Some(ft) = d.opt("FT")
                && doc.resolve(ft)?.name()? == b"Sig"
            {
                return Err(Error::Unsupported("campo de firma"));
            }
            if let Some(kids) = d.opt("Kids") {
                check(doc, kids, depth + 1, seen, count)?;
            }
        }
        Ok(())
    }
    if let Some(fields) = form.opt("Fields") {
        check(doc, fields, 0, &mut seen, &mut count)?;
    }
    Ok(count)
}

pub(super) struct Pending {
    pub value: Value,
    pub data: Option<Vec<u8>>,
}
pub(super) struct Revision<'a> {
    pub document: &'a Document,
    pub next: u32,
    pub objects: BTreeMap<Id, Pending>,
    pub pages: BTreeSet<usize>,
    pub layout: Vec<Id>,
    pub borrowed: BTreeMap<Id, &'a [u8]>,
    #[cfg(feature = "flate")]
    pub optimized: bool,
    pub pdf2: bool,
    pub info: Option<Value>,
    pub images: BTreeMap<usize, Id>,
    pub stream_budget: usize,
    #[cfg(feature = "fonts")]
    pub font: Option<Id>,
}
impl<'a> Revision<'a> {
    pub fn new(document: &'a Document) -> Result<Self> {
        let index = &document.0.index;
        let next = index.revision().size.max(index.capacity());
        if next > document.0.options.objects.min(8_000_000) {
            return Err(Error::Limit("tabla de referencias"));
        }
        Ok(Self {
            document,
            next: next as u32,
            objects: BTreeMap::new(),
            pages: BTreeSet::new(),
            layout: Vec::new(),
            borrowed: BTreeMap::new(),
            info: index.info.clone(),
            #[cfg(feature = "flate")]
            optimized: false,
            pdf2: encode::header_version(document) == Some(b"2.0"),
            images: BTreeMap::new(),
            stream_budget: document
                .0
                .options
                .surface_bytes
                .min(document.0.options.file_bytes.min(crate::MAX_FILE) as usize),
            #[cfg(feature = "fonts")]
            font: None,
        })
    }
    pub fn add(&mut self, mut d: Dict, data: Option<Vec<u8>>) -> Result<Id> {
        if let Some(bytes) = &data {
            self.stream_budget = self
                .stream_budget
                .checked_sub(bytes.len())
                .ok_or(Error::Limit("flujos de edición"))?;
            put(&mut d, "Length", number(bytes.len()));
        }
        let id = self.reserve()?;
        self.objects.insert(
            id,
            Pending {
                value: Value::Dict(d),
                data,
            },
        );
        Ok(id)
    }
    pub fn add_borrowed(&mut self, d: Dict, data: &'a [u8]) -> Result<Id> {
        self.stream_budget = self
            .stream_budget
            .checked_sub(data.len())
            .ok_or(Error::Limit("flujos de edición"))?;
        let id = self.add(d, None)?;
        self.borrowed.insert(id, data);
        Ok(id)
    }
    pub fn reserve(&mut self) -> Result<Id> {
        if self.next as usize >= self.document.0.options.objects.min(8_000_000) {
            return Err(Error::Limit("objetos de salida"));
        }
        let id = Id(self.next, 0);
        self.next += 1;
        Ok(id)
    }
    pub fn raw(&self, id: Id) -> Option<&[u8]> {
        self.borrowed
            .get(&id)
            .copied()
            .or_else(|| self.objects.get(&id)?.data.as_deref())
    }
    pub fn update(&mut self, id: Id) -> Result<&mut Dict> {
        let item = match self.objects.entry(id) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let old = self.document.object(id)?;
                if old.stream.is_some() {
                    return Err(Error::Pdf("edición de un flujo como diccionario"));
                }
                e.insert(Pending {
                    value: old.value,
                    data: None,
                })
            }
        };
        match &mut item.value {
            Value::Dict(d) => Ok(d),
            _ => Err(Error::Pdf("diccionario de edición")),
        }
    }
    #[cfg(feature = "fonts")]
    pub fn font(&mut self) -> Result<Id> {
        if let Some(id) = self.font {
            return Ok(id);
        }
        let id = self.base_font("Helvetica")?;
        self.font = Some(id);
        Ok(id)
    }
    #[cfg(feature = "fonts")]
    pub(super) fn base_font(&mut self, font: &str) -> Result<Id> {
        self.add(
            dict([
                ("Type", name("Font")),
                ("Subtype", name("Type1")),
                ("BaseFont", name(font)),
                ("Encoding", name("WinAnsiEncoding")),
            ]),
            None,
        )
    }
    pub fn validate(&self, reopened: &Document, cancel: &dyn Fn() -> bool) -> Result<()> {
        let count = if self.layout.is_empty() {
            self.document.page_count()
        } else {
            self.layout.len()
        };
        if reopened.page_count() != count || reopened.0.index.root != self.document.0.index.root {
            return Err(Error::Pdf("catálogo de la copia"));
        }
        for (&id, pending) in &self.objects {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let mut obj = reopened.object(id)?;
            let data = if obj.stream.is_some() {
                Some(reopened.stream(id, &obj, "flujo de salida")?)
            } else {
                None
            };
            if reopened.access().is_some()
                && let Some(bytes) = &data
                && let Value::Dict(d) = &mut obj.value
            {
                // Length en disco incluye el relleno del flujo cifrado.
                put(d, "Length", number(bytes.len()));
            }
            if obj.value != pending.value || data.as_deref() != self.raw(id) {
                return Err(Error::Pdf("objeto distinto tras guardar"));
            }
        }
        for (i, &id) in self.layout.iter().enumerate() {
            if cancel() {
                return Err(Error::Cancelled);
            }
            if reopened.page(i + 1)?.id != id {
                return Err(Error::Pdf("orden de páginas de la copia"));
            }
        }
        for &n in &self.pages {
            if cancel() {
                return Err(Error::Cancelled);
            }
            reopened.page(n)?;
        }
        Ok(())
    }
}

impl Revision<'_> {
    pub fn store(&mut self, id: Id, value: Value) -> Result<()> {
        if self
            .objects
            .insert(id, Pending { value, data: None })
            .is_some()
        {
            return Err(Error::Pdf("objeto de organización repetido"));
        }
        Ok(())
    }
}
