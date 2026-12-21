use super::*;
use super::{forms::Forms, navigation::Navigation};

pub(in crate::native::write) fn check_resource(v: &Value) -> Result<()> {
    // Impedir que una referencia secundaria vuelva a incorporar el árbol viejo.
    if let Value::Dict(d) = v
        && matches!(d.opt("Type"),Some(Value::Name(kind))
        if matches!(kind.as_slice(),b"Catalog"|b"Pages"|b"Page"|b"Outlines"))
    {
        return Err(Error::Unsupported("referencia al árbol de origen"));
    }
    Ok(())
}

pub(super) fn remove(d: &mut Dict, k: &str) -> Option<Value> {
    d.remove(k.as_bytes())
}

// Cada documento posee su propio espacio de números y generaciones.
// Las referencias se reservan antes de copiar su valor para admitir ciclos.
pub(super) struct Source<'a> {
    pub doc: &'a Document,
    pub base: bool,
    pub catalog: Dict,
    labels: labels::Labels,
    pub pages: BTreeMap<Id, Vec<Id>>,
    pub aliases: BTreeMap<Vec<u8>, Value>,
    pub widgets: BTreeMap<usize, BTreeMap<Id, Id>>,
    ids: BTreeMap<Id, Id>,
    queue: Vec<(Id, Id)>,
}

impl<'a> Source<'a> {
    fn new(doc: &'a Document, base: bool, cancel: &dyn Fn() -> bool) -> Result<Self> {
        let catalog = doc.object(doc.0.index.root)?.value.dict()?.clone();
        if catalog.opt("StructTreeRoot").is_some() {
            return Err(Error::Unsupported(
                "reorganización de PDF con árbol de accesibilidad",
            ));
        }
        if !base && catalog.opt("OCProperties").is_some() {
            return Err(Error::Unsupported("importación de capas opcionales"));
        }
        Ok(Self {
            doc,
            base,
            labels: labels::Labels::read(doc, &catalog, cancel)?,
            catalog,
            pages: BTreeMap::new(),
            aliases: BTreeMap::new(),
            widgets: BTreeMap::new(),
            ids: BTreeMap::new(),
            queue: Vec::new(),
        })
    }
    fn allocate(&mut self, old: Id, copy: usize, rev: &mut Revision) -> Result<Id> {
        let id = if self.base && copy == 0 {
            old
        } else {
            rev.reserve()?
        };
        if copy == 0 && self.ids.insert(old, id).is_some() {
            return Err(Error::Pdf("referencia estructural repetida"));
        }
        Ok(id)
    }
    pub(super) fn translate(&mut self, v: &mut Value, rev: &mut Revision) -> Result<()> {
        if self.base {
            return Ok(());
        }
        match v {
            Value::Ref(id) => {
                if let Some(new) = self.ids.get(id) {
                    *id = *new;
                } else {
                    let new = rev.reserve()?;
                    self.ids.insert(*id, new);
                    self.queue.push((*id, new));
                    *id = new;
                }
            }
            Value::Array(values) => {
                for item in values {
                    self.translate(item, rev)?;
                }
            }
            Value::Dict(d) => self.translate_dict(d, rev)?,
            _ => {}
        }
        Ok(())
    }
    pub(super) fn translate_dict(&mut self, d: &mut Dict, rev: &mut Revision) -> Result<()> {
        if !self.base {
            for v in d.values_mut() {
                self.translate(v, rev)?;
            }
        }
        Ok(())
    }
    fn resources(&mut self, rev: &mut Revision<'a>, cancel: &dyn Fn() -> bool) -> Result<()> {
        while let Some((old, id)) = self.queue.pop() {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let mut obj = self.doc.object(old)?;
            check_resource(&obj.value)?;
            if let Some(range) = obj.stream {
                // Conservar los bytes codificados. Un recurso compartido se
                // escribe una vez, sin volver a comprimirlo ni copiarlo en RAM.
                rev.borrowed.insert(id, &self.doc.0.bytes[range]);
            }
            self.translate(&mut obj.value, rev)?;
            rev.store(id, obj.value)?;
        }
        Ok(())
    }

    fn annotations(
        &mut self,
        rev: &mut Revision,
        page: &Page,
        id: Id,
        copy: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        if page.annotations.len() > 65536 {
            return Err(Error::Limit("anotaciones por página"));
        }
        let mut entries = Vec::new();
        let mut local = BTreeMap::new();
        for v in &page.annotations {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let mut d = self.doc.resolve(v)?.dict()?.clone();
            let kind = d.req("Subtype")?.name()?;
            let widget = kind == b"Widget";
            let link = kind == b"Link";
            // Source::new ya ha descartado los catálogos con StructTreeRoot.
            // Algún productor deja el índice huérfano al quitar la estructura.
            remove(&mut d, "StructParent");
            if d.opt("AA").is_some() {
                return Err(Error::Unsupported("anotación con acciones adicionales"));
            }
            let mut nav = Dict::new();
            for key in ["Dest", "A"] {
                if let Some(dest) = remove(&mut d, key) {
                    put(&mut nav, key, dest);
                }
            }
            if !self.retarget(&mut nav, rev, copy)? && link {
                continue;
            }
            let key = if let Value::Ref(old) = v {
                let new = self.allocate(*old, copy, rev)?;
                local.insert(*old, new);
                if widget {
                    self.widgets.entry(copy).or_default().insert(*old, new);
                }
                new
            } else if widget {
                return Err(Error::Unsupported("control directo"));
            } else {
                rev.reserve()?
            };
            remove(&mut d, "P");
            if widget {
                remove(&mut d, "Parent");
                self.resolve_field_name(&mut d)?;
            }
            if copy > 0 {
                remove(&mut d, "NM");
            }
            entries.push((key, d, nav));
        }
        for (key, mut d, nav) in entries {
            let mut linked = Dict::new();
            for k in ["Popup", "IRT", "Parent"] {
                if let Some(v) = remove(&mut d, k) {
                    let sibling = local
                        .get(&v.id()?)
                        .ok_or(Error::Unsupported("anotaciones entre páginas"))?;
                    put(&mut linked, k, Value::Ref(*sibling));
                }
            }
            self.translate_dict(&mut d, rev)?;
            d.extend(linked);
            d.extend(nav);
            put(&mut d, "P", Value::Ref(id));
            rev.store(key, Value::Dict(d))?;
            out.push(Value::Ref(key));
        }
        Ok(out)
    }

    fn page(
        &mut self,
        rev: &mut Revision,
        s: Sheet,
        leaf: &Leaf,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        let page = self.doc.page(s.page)?;
        let mut d = self.doc.object(page.id)?.value.dict()?.clone();
        if d.opt("AA").is_some() || d.opt("B").is_some() {
            return Err(Error::Unsupported(
                "página con acciones adicionales o artículos",
            ));
        }
        for key in ["Parent", "Annots", "Thumb", "StructParents"] {
            remove(&mut d, key);
        }
        put(&mut d, "Type", name("Page"));
        put(&mut d, "MediaBox", numbers(page.media));
        put(&mut d, "CropBox", numbers(s.crop.unwrap_or(page.crop)));
        put(
            &mut d,
            "Rotate",
            number(((page.rotation + s.rotation) % 360) as usize),
        );
        let res = page
            .resource_source
            .as_deref()
            .cloned()
            .unwrap_or_else(|| Value::Dict(Dict::new()));
        put(&mut d, "Resources", res);
        self.translate_dict(&mut d, rev)?;
        let annots = self.annotations(rev, &page, leaf.id, leaf.copy, cancel)?;
        if !annots.is_empty() {
            put(&mut d, "Annots", Value::Array(annots));
        }
        rev.store(leaf.id, Value::Dict(d))
    }
}

struct Leaf {
    id: Id,
    copy: usize,
}

// Agrupar hojas por niveles evita un diccionario raíz de cientos de miles de entradas.
fn tree(rev: &mut Revision, cancel: &dyn Fn() -> bool) -> Result<Id> {
    let mut level: Vec<_> = rev.layout.iter().map(|&id| (id, 1usize)).collect();
    loop {
        let mut next = Vec::new();
        for chunk in level.chunks(64) {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let count = chunk.iter().map(|(_, n)| n).sum();
            let kids = chunk.iter().map(|&(id, _)| Value::Ref(id)).collect();
            let parent = rev.add(
                dict([
                    ("Type", name("Pages")),
                    ("Count", number(count)),
                    ("Kids", Value::Array(kids)),
                ]),
                None,
            )?;
            for &(id, _) in chunk {
                put(rev.update(id)?, "Parent", Value::Ref(parent));
            }
            next.push((parent, count));
        }
        if next.len() == 1 {
            return Ok(next[0].0);
        }
        level = next;
    }
}

impl PageEditor {
    pub(super) fn prepare(&self, cancel: &dyn Fn() -> bool) -> Result<Revision<'_>> {
        let base = &self.sources[0];
        let mut rev = Revision::new(base)?;
        let mut sources = BTreeMap::new();
        sources.insert(0, Source::new(base, true, cancel)?);
        let mut leaves = Vec::with_capacity(self.order.len());
        let mut labels = labels::OutputLabels::default();
        for (pos, &s) in self.order.iter().enumerate() {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let source = match sources.entry(s.source) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    let doc = &self.sources[s.source];
                    rev.pdf2 |= encode::header_version(doc) == Some(b"2.0");
                    e.insert(Source::new(doc, false, cancel)?)
                }
            };
            let old = source.doc.page(s.page)?.id;
            let copy = source.pages.get(&old).map_or(0, Vec::len);
            let id = source.allocate(old, copy, &mut rev)?;
            source.pages.entry(old).or_default().push(id);
            rev.layout.push(id);
            leaves.push(Leaf { id, copy });
            labels.push(
                &source.labels,
                s.page - 1,
                pos,
                base.0.options.surface_bytes,
            )?;
        }
        let mut catalog = sources[&0].catalog.clone();
        let mut nav = Navigation::default();
        for source in sources.values_mut() {
            source.navigation(&mut nav, &mut rev, cancel)?;
        }
        nav.finish(&mut catalog, &mut rev)?;
        remove(&mut catalog, "PageLabels");
        labels.finish(&mut catalog, &mut rev, cancel)?;
        for (&s, leaf) in self.order.iter().zip(&leaves) {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let source = sources
                .get_mut(&s.source)
                .ok_or(Error::Pdf("origen de página"))?;
            source.page(&mut rev, s, leaf, cancel)?;
        }
        put(&mut catalog, "Pages", Value::Ref(tree(&mut rev, cancel)?));
        let mut forms = Forms::default();
        for source in sources.values_mut() {
            source.fields(&mut forms, &mut rev, cancel)?;
            source.resources(&mut rev, cancel)?;
        }
        forms.finish(&mut catalog, &mut rev)?;
        rev.store(base.0.index.root, Value::Dict(catalog))?;
        Ok(rev)
    }
}
