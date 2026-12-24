//! Qué cambió después de firmar. Se compara el PDF con la revisión firmada y
//! cada objeto distinto debe tener una explicación conocida. Lo demás cuenta
//! como otro cambio, aunque no se vea.
use super::super::form::{self, Field};
use super::*;
use centollo_syntax::Object;

/// Cambio de mayor alcance entre la revisión firmada y el documento abierto.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Changes {
    None,
    /// Datos de validación, sellos de tiempo del documento o metadatos.
    Validation,
    /// Campos rellenados u otras firmas.
    Forms,
    /// Anotaciones, incluidas las firmas visibles añadidas.
    Annotations,
    /// Cualquier otro cambio, también del contenido.
    Other,
}

pub(super) struct Difference {
    pub level: Changes,
    /// Campos cuyo valor o aspecto pudo cambiar.
    pub fields: BTreeSet<String>,
    /// Campos que dicen contener un sello de tiempo, pendientes de comprobar.
    pub stamps: BTreeSet<String>,
}

// Lo que cambia al rellenar un campo o al volver a componer su apariencia.
const FILLED: [&[u8]; 8] = [b"V", b"AP", b"AS", b"I", b"RV", b"DA", b"Q", b"M"];
/// Claves de un campo de firma que nadie ejecuta ni dibuja fuera de su caja.
const SIGNING: [&[u8]; 26] = [
    b"Type",
    b"Subtype",
    b"FT",
    b"T",
    b"TU",
    b"TM",
    b"V",
    b"F",
    b"Ff",
    b"Rect",
    b"P",
    b"AP",
    b"AS",
    b"MK",
    b"BS",
    b"Border",
    b"C",
    b"DA",
    b"Q",
    b"H",
    b"M",
    b"NM",
    b"Lock",
    b"SV",
    b"Contents",
    b"StructParent",
];
/// Bytes que se examinan entre todas las firmas antes de renunciar a comparar.
pub(super) const WORK: u64 = 4 << 30;
/// Lo que cuesta examinar un elemento, en esos mismos bytes.
const ITEM: u64 = 64;

/// Objeto que contiene una referencia y clave exterior donde aparece.
type Source = (Option<Id>, Vec<u8>);

/// Quién usa cada objeto de la revisión firmada.
#[derive(Default)]
struct Map {
    /// Por número de objeto: hay lectores que no miran la generación.
    sources: BTreeMap<u32, Vec<Source>>,
    /// Páginas con su lista de anotaciones.
    pages: BTreeSet<Id>,
    /// Listas de anotaciones guardadas en su propio objeto.
    lists: BTreeSet<Id>,
    /// Anotaciones que no son controles.
    notes: BTreeSet<Id>,
    /// Diccionarios AP de los campos guardados en su propio objeto.
    looks: BTreeSet<Id>,
    /// Flujos con una tabla de referencias.
    tables: BTreeSet<Id>,
    /// Objetos ilegibles o con claves repetidas: otros programas pueden ver en
    /// ellos referencias que aquí no constan.
    unsure: BTreeSet<u32>,
}

/// Contenedor del almacén DSS (ISO 32000-2, 12.8.4.3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shelf {
    Store,
    /// Diccionario VRI, con una entrada por firma.
    Names,
    Entry,
    List,
}
impl Shelf {
    /// La clave lleva a otro contenedor o a los datos.
    fn holds(self, key: &[u8]) -> bool {
        match self {
            Self::Store => [&b"Certs"[..], b"CRLs", b"OCSPs", b"VRI"].contains(&key),
            Self::Names => key.len() == 40 && key.iter().all(u8::is_ascii_hexdigit),
            Self::Entry => [&b"Cert"[..], b"CRL", b"OCSP", b"TS"].contains(&key),
            Self::List => key.is_empty(),
        }
    }
}

struct Compare<'a> {
    old: &'a Document,
    new: &'a Document,
    work: &'a mut Work,
    level: Changes,
    touched: BTreeSet<String>,
    stamps: BTreeSet<String>,
    /// Catálogo y formulario firmados.
    catalog: Dict,
    form: Dict,
    fields: Vec<Field>,
    /// Campo al que pertenece cada objeto del formulario.
    owners: BTreeMap<Id, usize>,
    /// Apariciones de los campos de firma añadidos.
    added: BTreeSet<Id>,
    map: Map,
    store: BTreeMap<Id, Shelf>,
    /// Contenedores del almacén que nada más utiliza.
    kept: BTreeMap<u32, bool>,
}

/// Límite común a todas las comparaciones de un documento.
pub(super) struct Work(pub u64);
impl Work {
    fn spend(&mut self, bytes: u64) -> Result<()> {
        let left = self.0.checked_sub(bytes);
        self.0 = left.ok_or(Error::Limit("cambios del documento"))?;
        Ok(())
    }
    /// Lee un objeto y cuenta también los flujos que obligue a descomprimir.
    fn read(&mut self, doc: &Document, id: Id) -> Result<Object> {
        let before = doc.0.index.decoded();
        let object = raw(doc, id);
        self.spend(ITEM + doc.0.index.decoded().saturating_sub(before))?;
        object
    }
}

fn raw(doc: &Document, id: Id) -> Result<Object> {
    Ok(doc.0.index.get(&doc.0.bytes, id)?)
}
fn kind<'a>(d: &'a Dict, key: &str) -> Option<&'a [u8]> {
    d.opt(key).and_then(|v| v.name().ok())
}
fn data<'a>(doc: &'a Document, object: &Object) -> Option<&'a [u8]> {
    object.stream.clone().map(|range| &doc.0.bytes[range])
}
/// Lista de anotaciones. Una lista con otros valores puede ser un color.
fn annotations(list: &[Value]) -> bool {
    let item = |v: &Value| matches!(v, Value::Ref(_) | Value::Dict(_) | Value::Null);
    list.iter().all(item)
}
/// Subtipo de una anotación, sin contar los controles de formulario.
fn note(object: &Object) -> Option<&[u8]> {
    let d = object.value.dict().ok()?;
    let plain = object.stream.is_none() && matches!(kind(d, "Type"), None | Some(b"Annot"));
    kind(d, "Subtype").filter(|k| plain && *k != b"Widget")
}

impl Map {
    /// Clasifica los objetos de la revisión firmada.
    fn survey(doc: &Document, owners: &BTreeMap<Id, usize>, work: &mut Work) -> Result<Self> {
        let mut out = Self::default();
        Self::visit(doc, work, |id, object| {
            let Some((object, false)) = object else {
                out.unsure.insert(id.0);
                return Ok(());
            };
            if note(object).is_some() {
                out.notes.insert(id);
            }
            let Value::Dict(d) = &object.value else {
                return Ok(());
            };
            if kind(d, "Type") == Some(b"Page") {
                match d.opt("Annots") {
                    Some(Value::Ref(list)) => {
                        out.lists.insert(*list);
                        out.pages.insert(id);
                    }
                    Some(list) if !list.array().is_ok_and(annotations) => {}
                    _ => drop(out.pages.insert(id)),
                }
            }
            if kind(d, "Type") == Some(b"XRef") && object.stream.is_some() {
                out.tables.insert(id);
            }
            if let Some(Value::Ref(look)) = d.opt("AP")
                && owners.contains_key(&id)
            {
                out.looks.insert(*look);
            }
            Ok(())
        })?;
        let mut lists = std::mem::take(&mut out.lists);
        lists.retain(|&id| {
            let list = work.read(doc, id);
            list.is_ok_and(|list| list.value.array().is_ok_and(annotations))
        });
        out.lists = lists;
        Ok(out)
    }
    /// Recorre todos los objetos. El segundo dato indica si repite claves.
    fn visit(
        doc: &Document,
        work: &mut Work,
        mut f: impl FnMut(Id, Option<(&Object, bool)>) -> Result<()>,
    ) -> Result<()> {
        let index = &doc.0.index;
        for id in index.stored() {
            let before = index.decoded();
            let object = index.examine(&doc.0.bytes, id);
            work.spend(ITEM + index.decoded().saturating_sub(before))?;
            f(
                id,
                object.as_ref().ok().map(|(object, twice)| (object, *twice)),
            )?;
        }
        Ok(())
    }
    /// Busca quién usa los objetos pedidos en todo el documento.
    fn find(&mut self, doc: &Document, targets: &BTreeSet<u32>, work: &mut Work) -> Result<()> {
        let mut left = 2_000_000;
        Self::visit(doc, work, |id, object| {
            // Lo que contiene un objeto ilegible se trata aparte.
            let Some((object, _)) = object else {
                return Ok(());
            };
            self.scan(&object.value, Some(id), b"", targets, &mut left)
        })?;
        let index = &doc.0.index;
        for (key, value) in &index.revision().trailer {
            self.scan(value, None, key, targets, &mut left)?;
        }
        if let Some(info) = &index.info {
            self.scan(info, None, b"Info", targets, &mut left)?;
        }
        Ok(())
    }
    fn scan(
        &mut self,
        v: &Value,
        from: Option<Id>,
        key: &[u8],
        targets: &BTreeSet<u32>,
        left: &mut usize,
    ) -> Result<()> {
        match v {
            Value::Ref(id) if targets.contains(&id.0) => {
                let list = self.sources.entry(id.0).or_default();
                if list
                    .last()
                    .is_none_or(|last| last.0 != from || last.1 != key)
                {
                    *left = left
                        .checked_sub(1)
                        .ok_or(Error::Limit("referencias del documento"))?;
                    list.push((from, key.to_vec()));
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.scan(item, from, key, targets, left)?;
                }
            }
            Value::Dict(d) => {
                for (k, item) in d {
                    let key = if key.is_empty() { k } else { key };
                    self.scan(item, from, key, targets, left)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn uses(&self, id: Id) -> &[Source] {
        self.sources.get(&id.0).map_or(&[], Vec::as_slice)
    }
    /// La referencia sale de la lista de anotaciones de una página.
    fn listed(&self, from: Id, key: &[u8]) -> bool {
        let page = |from: Id, key: &[u8]| key == b"Annots" && self.pages.contains(&from);
        page(from, key)
            || key.is_empty()
                && self.lists.contains(&from)
                && (self.uses(from).iter()).all(|(from, key)| from.is_some_and(|id| page(id, key)))
    }
    /// Una anotación que cita a otra. No basta la clave: el mismo objeto podría
    /// ser además un diccionario de recursos o un nodo de otro árbol.
    fn cites(&self, from: Id, key: &[u8]) -> bool {
        let parent = key == b"Parent";
        if !self.notes.contains(&from) || !parent && key != b"Popup" && key != b"IRT" {
            return false;
        }
        self.uses(from).iter().all(|(source, key)| {
            let Some(source) = *source else { return false };
            match key.as_slice() {
                b"K" | b"Obj" | b"Popup" => true,
                b"Parent" | b"IRT" => !parent,
                key => self.listed(source, key),
            }
        })
    }
}

/// Contenedores del almacén DSS que tienen su propio objeto.
fn store(doc: &Document, catalog: &Dict) -> Result<BTreeMap<Id, Shelf>> {
    let mut out = BTreeMap::new();
    let first = catalog.opt("DSS").cloned();
    let mut pending: Vec<_> = first.into_iter().map(|v| (v, Shelf::Store)).collect();
    while let Some((v, shelf)) = pending.pop() {
        if let Value::Ref(id) = v {
            if out.len() >= 65536 {
                return Err(Error::Limit("almacén de validación"));
            }
            if out.insert(id, shelf).is_some() {
                continue;
            }
        }
        // Un almacén dañado equivale a no tenerlo.
        let Ok(Value::Dict(d)) = &doc.resolve(&v) else {
            continue;
        };
        for (key, item) in d.iter().filter(|(key, _)| shelf.holds(key)) {
            let next = match shelf {
                Shelf::Store if key == b"VRI" => Shelf::Names,
                Shelf::Names => Shelf::Entry,
                Shelf::Entry if key == b"TS" => continue,
                _ => Shelf::List,
            };
            pending.push((item.clone(), next));
        }
    }
    Ok(out)
}

/// Compara una revisión con el documento que la continúa. Los bytes de `old`
/// son el principio de los de `new`.
pub(super) fn compare(old: &Document, new: &Document, work: &mut Work) -> Result<Difference> {
    let end = old.0.bytes.len();
    work.spend((new.0.bytes.len() - end) as u64)?;
    let added = &new.0.bytes[end..];
    let blank = added.iter().all(|&b| matches!(b, 10 | 13));
    // Si la revisión firmada ya admite dos lecturas, lo añadido puede cambiar
    // cuál de ellas se ve.
    if !blank && !old.0.index.revision().exact {
        return Err(Error::Unsupported("cierre de la revisión firmada"));
    }
    let mut changed = BTreeSet::new();
    let mut created = BTreeSet::new();
    for (before, after) in old.0.index.moved(&new.0.index) {
        if let Some(id) = before {
            // Algunos programas repiten un objeto sin modificarlo.
            if after == Some(id)
                && let (Ok(a), Ok(b)) = (work.read(old, id), work.read(new, id))
                && a.value == b.value
                && data(old, &a) == data(new, &b)
            {
                continue;
            }
            changed.insert(id);
        }
        // Con otra generación también es un objeto nuevo.
        created.extend(after.filter(|_| after != before));
        if changed.len() + created.len() > 1_000_000 {
            return Err(Error::Limit("cambios del documento"));
        }
    }
    let mut result = Difference {
        level: Changes::None,
        fields: BTreeSet::new(),
        stamps: BTreeSet::new(),
    };
    // Otro programa no debe poder ver en lo añadido objetos que esta
    // comparación no ve.
    if !new.0.index.extends(&old.0.index, &new.0.bytes, end)?
        || old.access().is_some() != new.access().is_some()
        || old.0.index.root != new.0.index.root
    {
        result.level = Changes::Other;
        return Ok(result);
    }
    if old.0.index.info != new.0.index.info {
        result.level = Changes::Validation;
    }
    if changed.is_empty() && created.is_empty() {
        return Ok(result);
    }
    let root = old.0.index.root;
    let catalog = raw(old, root)?.value.dict()?.clone();
    let form = form::form(old)?.unwrap_or_default();
    let fields = form::read(old, &form)?;
    let mut owners = BTreeMap::new();
    for (i, field) in fields.iter().enumerate() {
        for &id in &field.widgets {
            owners.insert(id, i);
        }
    }
    let store = store(old, &catalog)?;
    // Dos recorridos de todo lo firmado.
    work.spend(2 * end as u64)?;
    let mut map = Map::survey(old, &owners, work)?;
    let targets = changed.iter().chain(&created).chain(store.keys());
    let targets = targets.chain(owners.keys()).chain(&map.lists);
    let targets = targets.chain(&map.notes).chain(&map.looks);
    let targets = targets.chain(&map.tables);
    let targets = targets.map(|id| id.0).chain(map.unsure.iter().copied());
    map.find(old, &targets.collect(), work)?;
    let hides = |n: &u32| *n == root.0 || map.sources.contains_key(n);
    if map.unsure.iter().any(hides) {
        return Err(Error::Unsupported("objeto firmado ilegible"));
    }
    // Una referencia rota que cobra sentido al añadir su objeto puede cambiar
    // lo que se ve sin tocar nada de lo firmado.
    if created.iter().any(|id| map.sources.contains_key(&id.0)) {
        result.level = Changes::Other;
        return Ok(result);
    }
    let mut compare = Compare {
        old,
        new,
        work,
        level: result.level,
        touched: BTreeSet::new(),
        stamps: BTreeSet::new(),
        catalog,
        form,
        fields,
        owners,
        added: BTreeSet::new(),
        map,
        store,
        kept: BTreeMap::new(),
    };
    // El catálogo y el formulario van primero: declaran los campos nuevos.
    compare.root()?;
    for id in changed {
        if id != root {
            compare.object(id)?;
        }
    }
    result.level = compare.level;
    result.fields = compare.touched;
    result.stamps = compare.stamps;
    Ok(result)
}

impl Compare<'_> {
    fn note(&mut self, level: Changes) {
        self.level = self.level.max(level);
    }
    fn spend(&mut self, count: usize) -> Result<()> {
        self.work.spend(ITEM * count as u64)
    }
    /// Anota el campo y los que heredan de él, que le siguen en la lista.
    fn touch(&mut self, owner: usize) {
        let name = &self.fields[owner].name;
        if !self.touched.insert(name.clone()) {
            return;
        }
        let prefix = if name.is_empty() {
            String::new()
        } else {
            format!("{name}.")
        };
        if !self.fields[owner].leaf {
            let heirs = self.fields[owner + 1..].iter();
            let heirs = heirs.take_while(|f| f.name.starts_with(&prefix));
            self.touched.extend(heirs.map(|f| f.name.clone()));
        }
    }
    /// Lo que comparten todos los campos cambia el aspecto de cualquiera.
    fn touch_all(&mut self) {
        let names = self.fields.iter().filter(|f| !f.signs);
        self.touched.extend(names.map(|f| f.name.clone()));
    }
    /// Claves con valores distintos.
    fn keys(old: &Dict, new: &Dict) -> BTreeSet<Vec<u8>> {
        old.keys()
            .chain(new.keys())
            .filter(|k| old.get(*k) != new.get(*k))
            .cloned()
            .collect()
    }
    fn dictionary(doc: &Document, v: Option<&Value>) -> Result<Dict> {
        match v {
            Some(v) => Ok(doc.resolve(v)?.dict()?.clone()),
            None => Ok(Dict::new()),
        }
    }
    fn list(doc: &Document, v: Option<&Value>) -> Result<Vec<Value>> {
        match v {
            Some(v) => Ok(doc.resolve(v)?.array()?.to_vec()),
            None => Ok(vec![]),
        }
    }
    fn root(&mut self) -> Result<()> {
        let new = raw(self.new, self.old.0.index.root)?.value;
        let new = new.dict()?;
        for key in Self::keys(&self.catalog, new) {
            match key.as_slice() {
                b"AcroForm" => {}
                b"DSS" | b"Extensions" | b"Metadata" | b"Version" => {
                    self.note(Changes::Validation);
                }
                _ => self.note(Changes::Other),
            }
        }
        let old = self.form.clone();
        let new = Self::dictionary(self.new, new.opt("AcroForm"))?;
        self.form(&old, &new)
    }
    fn form(&mut self, old: &Dict, new: &Dict) -> Result<()> {
        for key in Self::keys(old, new) {
            match key.as_slice() {
                b"Fields" | b"SigFlags" => {}
                b"DR" => {
                    let old = Self::dictionary(self.old, old.opt("DR"))?;
                    let new = Self::dictionary(self.new, new.opt("DR"))?;
                    self.resources(&old, &new)?;
                }
                b"NeedAppearances" | b"DA" | b"Q" => {
                    self.note(Changes::Forms);
                    self.touch_all();
                }
                _ => self.note(Changes::Other),
            }
        }
        let old = Self::list(self.old, old.opt("Fields"))?;
        let new = Self::list(self.new, new.opt("Fields"))?;
        let before: BTreeSet<_> = old.iter().filter_map(|v| v.id().ok()).collect();
        let after: BTreeSet<_> = new.iter().filter_map(|v| v.id().ok()).collect();
        let direct = |list: &[Value]| {
            let list = list.iter().filter(|v| v.id().is_err()).cloned();
            list.collect::<Vec<_>>()
        };
        if !before.is_subset(&after) || direct(&old) != direct(&new) {
            self.note(Changes::Other);
        }
        let known = self.fields.iter().filter(|f| f.root);
        let known = known.map(|f| f.name.clone()).collect();
        for &id in after.difference(&before) {
            self.new_field(id, &known)?;
        }
        Ok(())
    }
    /// Recursos comunes de los campos. Añadir otros solo altera los campos que
    /// ya los nombraban.
    fn resources(&mut self, old: &Dict, new: &Dict) -> Result<()> {
        self.note(Changes::Forms);
        for (key, old) in old {
            let kept = match new.get(key) {
                Some(new) if new == old => true,
                Some(new) => match (self.old.resolve(old)?, self.new.resolve(new)?) {
                    (Value::Dict(old), Value::Dict(new)) => {
                        self.spend(old.len() + new.len())?;
                        old.iter().all(|(name, v)| new.get(name) == Some(v))
                    }
                    _ => false,
                },
                None => false,
            };
            if !kept {
                self.touch_all();
                return Ok(());
            }
        }
        let before = Self::dictionary(self.old, old.opt("Font"))?;
        let mut fonts = Self::dictionary(self.new, new.opt("Font"))?;
        fonts.retain(|name, _| !before.contains_key(name));
        if fonts.is_empty() {
            return Ok(());
        }
        if self.names(&self.form, &fonts)? {
            self.touch_all();
        }
        let owners: Vec<_> = self.owners.iter().map(|(&id, &i)| (id, i)).collect();
        for (id, owner) in owners {
            let object = self.work.read(self.old, id)?;
            if !self.fields[owner].signs && self.names(object.value.dict()?, &fonts)? {
                self.touch(owner);
            }
        }
        Ok(())
    }
    /// La apariencia por defecto usa alguna de estas fuentes.
    fn names(&self, d: &Dict, fonts: &Dict) -> Result<bool> {
        let Some(text) = d.opt("DA") else {
            return Ok(false);
        };
        let Value::Bytes(text) = self.old.resolve(text)? else {
            return Ok(false);
        };
        let mut starts = (0..text.len()).filter(|&i| text[i] == b'/');
        Ok(starts.any(|i| {
            let name = centollo_syntax::Cursor::new(&text[i..]).name();
            name.is_ok_and(|name| fonts.contains_key(&name))
        }))
    }
    /// Un campo añadido solo puede ser una firma o un sello de tiempo.
    fn new_field(&mut self, id: Id, known: &BTreeSet<String>) -> Result<()> {
        let object = self.new.object(id)?;
        let d = object.value.dict()?;
        let title = match d.opt("T") {
            Some(v) => decode(&self.new.resolve(v)?)?,
            None => String::new(),
        };
        // Dos campos con el mismo nombre son el mismo campo.
        if kind(d, "FT") != Some(b"Sig")
            || object.stream.is_some()
            || !d.keys().all(|k| SIGNING.contains(&k.as_slice()))
            || title.is_empty()
            || known.contains(&title)
        {
            self.note(Changes::Other);
            return Ok(());
        }
        self.added.insert(id);
        if !self.quiet(self.new, d)? {
            self.touched.insert(title);
            self.note(Changes::Annotations);
        } else if self.stamps(d)? {
            self.stamps.insert(title);
            self.note(Changes::Validation);
        } else {
            self.note(Changes::Forms);
        }
        Ok(())
    }
    /// No ocupa sitio ni en pantalla ni en papel. NoView no basta: se imprime.
    fn quiet(&self, doc: &Document, field: &Dict) -> Result<bool> {
        let hidden = match field.opt("F") {
            Some(flags) => doc.resolve(flags)?.uint()? & 2 != 0,
            None => false,
        };
        let empty = match field.opt("Rect") {
            Some(rect) => {
                let [x, y, a, b] = doc.resolve(rect)?.rectangle()?;
                x >= a || y >= b
            }
            None => true,
        };
        Ok(hidden || empty)
    }
    /// El campo dice contener un sello de tiempo del documento. Que lo sea se
    /// comprueba al validar su firma.
    fn stamps(&self, field: &Dict) -> Result<bool> {
        let value = Self::dictionary(self.new, field.opt("V"))?;
        Ok(kind(&value, "Type") == Some(b"DocTimeStamp")
            && kind(&value, "SubFilter") == Some(b"ETSI.RFC3161")
            && field.opt("Kids").is_none())
    }
    /// Pertenece al almacén de validación y nada más lo utiliza.
    fn stored(&mut self, id: u32, depth: usize) -> bool {
        if let Some(&kept) = self.kept.get(&id) {
            return kept;
        }
        let root = self.old.0.index.root;
        let sources = self.map.sources.get(&id).cloned().unwrap_or_default();
        let mut kept = depth < 8 && !sources.is_empty();
        for (from, key) in sources {
            kept = kept
                && from.is_some_and(|from| {
                    if from == root {
                        return key == b"DSS";
                    }
                    let shelf = self.store.get(&from);
                    shelf.is_some_and(|shelf| shelf.holds(&key)) && self.stored(from.0, depth + 1)
                });
            if !kept {
                break;
            }
        }
        self.kept.insert(id, kept);
        kept
    }
    /// Campos cuyo valor o apariencia sale de esta referencia.
    fn filled(&self, from: Id, key: &[u8]) -> Option<Vec<usize>> {
        let own = |from: Id, key: &[u8]| {
            let owner = *self.owners.get(&from)?;
            let plain = !self.fields[owner].signs && self.controls(from, false);
            (plain && FILLED.contains(&key)).then_some(owner)
        };
        if !self.map.looks.contains(&from) || self.owners.contains_key(&from) {
            return own(from, key).map(|owner| vec![owner]);
        }
        let uses = self.map.uses(from).iter();
        uses.map(|(from, key)| own((*from)?, key).filter(|_| key == b"AP"))
            .collect()
    }
    /// Todo lo que usa este objeto lo toma por un campo. Si no, sus claves
    /// pueden significar otra cosa.
    fn controls(&self, id: Id, action: bool) -> bool {
        self.map.uses(id).iter().all(|(from, key)| {
            let Some(from) = from else { return false };
            match key.as_slice() {
                b"" | b"Fields" | b"Kids" | b"Parent" | b"Annots" | b"CO" => true,
                b"K" | b"Obj" | b"Nums" | b"ParentTree" => true,
                b"AcroForm" => *from == self.old.0.index.root,
                b"A" | b"AA" | b"Next" | b"T" => !action,
                _ => false,
            }
        })
    }
    fn object(&mut self, id: Id) -> Result<()> {
        let Some(sources) = self.map.sources.get(&id.0).cloned() else {
            // Nada de lo firmado llega hasta aquí.
            return Ok(());
        };
        let root = self.old.0.index.root;
        self.spend(sources.len())?;
        let before = self.work.read(self.old, id)?;
        let after = self.work.read(self.new, id).ok();
        let owner = self.owners.get(&id).copied();
        let all = |f: &dyn Fn(Option<Id>, &[u8]) -> bool| {
            sources.iter().all(|(from, key)| f(*from, key.as_slice()))
        };
        // Datos que no se dibujan. Su contenido puede ser cualquiera.
        let table = |id: Id| self.map.tables.contains(&id) && self.map.uses(id).is_empty();
        if all(&|from, key| match from {
            Some(id) if key == b"Info" => table(id),
            Some(id) => id == root && key == b"Metadata",
            None => key == b"Info",
        }) || self.stored(id.0, 0)
        {
            self.note(Changes::Validation);
            return Ok(());
        }
        // Valor o apariencia de un campo guardados en su propio objeto.
        if owner.is_none()
            && let Some(owners) = sources
                .iter()
                .map(|(from, key)| self.filled((*from)?, key))
                .collect::<Option<Vec<_>>>()
        {
            for owner in owners.into_iter().flatten() {
                self.touch(owner);
            }
            self.note(Changes::Forms);
            return Ok(());
        }
        // Los demás cambios admisibles son de diccionarios y listas.
        let new = after.as_ref().map_or(&Value::Null, |o| &o.value);
        let old = &before.value;
        if data(self.old, &before) != after.as_ref().and_then(|o| data(self.new, o)) {
            self.note(Changes::Other);
            return Ok(());
        }
        let itself = Some(&Value::Ref(id));
        let place = self.catalog.opt("AcroForm");
        // El formulario y su lista de campos ya se compararon con el catálogo.
        if place == itself && all(&|from, key| from == Some(root) && key == b"AcroForm") {
            return Ok(());
        }
        let holder = place.and_then(|v| v.id().ok());
        let of_form = |name: &[u8]| {
            all(&|from, key| match holder {
                Some(form) => from == Some(form) && key == name,
                None => from == Some(root) && key == b"AcroForm",
            })
        };
        if self.form.opt("Fields") == itself && of_form(b"Fields") {
            return Ok(());
        }
        if self.form.opt("DR") == itself
            && of_form(b"DR")
            && let (Value::Dict(old), Value::Dict(new)) = (old, new)
        {
            return self.resources(old, new);
        }
        if let Some(owner) = owner {
            let action = |v: &Value| v.dict().is_ok_and(|d| d.opt("S").is_some());
            let action = action(old) || action(new);
            if before.stream.is_none() && self.controls(id, action) {
                return self.field(owner, old, new);
            }
            self.note(Changes::Other);
            return Ok(());
        }
        if self.map.pages.contains(&id)
            && let (Value::Dict(old), Value::Dict(new)) = (old, new)
        {
            if Self::keys(old, new).iter().any(|key| key != b"Annots") {
                self.note(Changes::Other);
            }
            let old = Self::list(self.old, old.opt("Annots"))?;
            let new = Self::list(self.new, new.opt("Annots"))?;
            return self.annotations(&old, &new);
        }
        let listed = all(&|from, key| {
            from.is_some_and(|from| {
                let cites = || self.map.cites(from, key) && !self.owners.contains_key(&from);
                self.map.listed(from, key) || cites()
            })
        });
        if listed {
            if self.map.lists.contains(&id)
                && let (Value::Array(old), Value::Array(new)) = (old, new)
            {
                return self.annotations(old, new);
            }
            // Una anotación modificada o borrada. Los controles ya se trataron.
            let same = after.as_ref().is_some_and(|o| note(o) == note(&before));
            if note(&before).is_some() && (*new == Value::Null || same) {
                self.note(Changes::Annotations);
                return Ok(());
            }
        }
        self.note(Changes::Other);
        Ok(())
    }
    fn field(&mut self, owner: usize, old: &Value, new: &Value) -> Result<()> {
        let field = &self.fields[owner];
        let (name, signs) = (field.name.clone(), field.signs);
        let signed = field.dict.opt("V").is_some();
        let (Value::Dict(old), Value::Dict(new)) = (old, new) else {
            self.note(Changes::Other);
            return Ok(());
        };
        let keys = Self::keys(old, new);
        // Un sello puede ocupar un campo reservado si no cambia lo que se ve.
        let only = |list: &[&[u8]]| keys.iter().all(|key| list.contains(&key.as_slice()));
        let unseen = only(&[b"V", b"M"])
            || only(&FILLED) && self.quiet(self.old, old)? && self.quiet(self.new, new)?;
        if signs && !signed && unseen && self.stamps(new)? {
            self.touch(owner);
            self.stamps.insert(name);
            self.note(Changes::Validation);
            return Ok(());
        }
        for key in keys {
            let bits = |d: &Dict, doc: &Document| match d.opt("Ff") {
                Some(flags) => Ok(doc.resolve(flags)?.uint()?),
                None => Result::Ok(0),
            };
            match key.as_slice() {
                // Una firma ya hecha no admite ningún cambio.
                _ if signs && signed => self.note(Changes::Other),
                // Pasar a solo lectura es lo que hace quien bloquea un campo.
                b"Ff" if bits(new, self.new)? == bits(old, self.old)? | 1 => {
                    self.note(Changes::Forms);
                }
                key if FILLED.contains(&key) || matches!(key, b"F" | b"Ff") => {
                    self.touch(owner);
                    self.note(Changes::Forms);
                }
                _ => self.note(Changes::Other),
            }
        }
        Ok(())
    }
    fn annotations(&mut self, old: &[Value], new: &[Value]) -> Result<()> {
        self.spend(old.len() + new.len())?;
        // Una lista con otros valores no es de anotaciones.
        if !annotations(old) || !annotations(new) {
            self.note(Changes::Other);
            return Ok(());
        }
        // Las que siguen deben conservar su orden: decide cuál tapa a cuál.
        let ids = |list: &[Value]| list.iter().filter_map(|v| v.id().ok()).collect();
        let (before, after): (BTreeSet<Id>, BTreeSet<Id>) = (ids(old), ids(new));
        let kept = |list: &[Value], other: &BTreeSet<Id>| {
            let list = list.iter().filter(|v| match v {
                Value::Ref(id) => other.contains(id),
                _ => true,
            });
            list.cloned().collect::<Vec<_>>()
        };
        if kept(old, &after) != kept(new, &before) {
            self.note(Changes::Other);
        }
        for (doc, ids) in [
            (self.old, before.difference(&after)),
            (self.new, after.difference(&before)),
        ] {
            for id in ids.filter(|id| !self.added.contains(id)).copied() {
                // Quitar un control retira un campo de la vista.
                let value = doc.resolve(&Value::Ref(id))?;
                let control = value
                    .dict()
                    .is_ok_and(|d| kind(d, "Subtype") == Some(b"Widget"));
                self.level = self.level.max(if control {
                    Changes::Other
                } else {
                    Changes::Annotations
                });
            }
        }
        Ok(())
    }
}
