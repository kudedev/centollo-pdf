//! Estructura lógica y particiones de PDF 2.0. Los índices remiten al vector
//! en orden de lectura, sin seguir las referencias inversas Parent y P.
use super::*;

#[derive(Debug)]
pub struct Attribute {
    pub owner: Option<String>,
    pub revision: usize,
    pub values: Dict,
}
#[derive(Debug)]
pub enum ContentItem {
    Marked {
        page: Option<Id>,
        stream: Option<Id>,
        mcid: usize,
    },
    Object {
        page: Option<Id>,
        object: Id,
    },
    Child(usize),
}
#[derive(Debug)]
pub struct StructureElement {
    pub depth: usize,
    pub id: Option<Id>,
    pub role: String,
    pub language: Option<String>,
    pub effective_language: Option<String>,
    pub alternate: Option<String>,
    pub actual: Option<String>,
    pub expansion: Option<String>,
    pub namespace: Option<String>,
    pub revision: usize,
    pub attributes: Vec<Attribute>,
    pub properties: BTreeMap<String, Value>,
    pub content: Vec<ContentItem>,
    pub(super) associated: Vec<Value>,
}
#[derive(Debug)]
pub struct DocumentPart {
    pub depth: usize,
    pub id: Option<Id>,
    pub first: Option<usize>,
    pub last: Option<usize>,
    pub metadata: Dict,
    pub(super) associated: Vec<Value>,
}
#[derive(Default)]
struct Tree {
    roles: Dict,
    classes: Dict,
    elements: Vec<StructureElement>,
}
impl Tree {
    fn role(&self, doc: &Document, name: &Value) -> Result<String> {
        let mut role = doc.resolve(name)?;
        for _ in 0..64 {
            let Some(mapped) = self.roles.get(role.name()?) else {
                return string(&role);
            };
            role = doc.resolve(mapped)?;
        }
        Err(Error::Limit("RoleMap cíclico"))
    }
}
impl Document {
    pub fn structure_elements(&self) -> Result<Vec<StructureElement>> {
        let mut walk = Walk::new(self)?;
        let d = dictionary(
            self,
            self.object(self.0.index.root)?.value.dict()?,
            "StructTreeRoot",
        )?;
        let mut tree = Tree {
            roles: dictionary(self, &d, "RoleMap")?,
            classes: dictionary(self, &d, "ClassMap")?,
            ..Default::default()
        };
        if let Some(k) = d.opt("K") {
            let lang = self.language()?;
            walk.children(k, 0, None, lang.as_deref(), &mut tree, false)?;
        }
        Ok(tree.elements)
    }
    pub fn document_parts(&self) -> Result<Vec<DocumentPart>> {
        let mut walk = Walk::new(self)?;
        let d = dictionary(
            self,
            self.object(self.0.index.root)?.value.dict()?,
            "DPartRoot",
        )?;
        let mut parts = Vec::new();
        if let Some(root) = d.opt("DPartRootNode") {
            walk.parts(root, 0, &mut parts)?;
        }
        Ok(parts)
    }
}
fn associated(doc: &Document, d: &Dict) -> Result<Vec<Value>> {
    match d.opt("AF").map(|v| doc.resolve(v)).transpose()? {
        Some(Value::Array(a)) => Ok(a),
        None => Ok(Vec::new()),
        _ => Err(Error::Pdf("AF")),
    }
}
impl Walk<'_> {
    fn parts(&mut self, v: &Value, depth: usize, out: &mut Vec<DocumentPart>) -> Result<()> {
        let node = self.node(v, depth)?;
        if let Value::Array(children) = node {
            for child in children {
                self.parts(&child, depth + 1, out)?;
            }
            return Ok(());
        }
        let d = node.dict()?;
        let page = |key| {
            d.opt(key)
                .map(|p| self.doc.page_number(super::super::PageRef(p.id()?)))
                .transpose()
        };
        let first = page("Start")?;
        let last = page("End")?.or(first);
        let metadata = dictionary(self.doc, d, "DPM")?;
        self.dictionary_size(&metadata)?;
        let associated = associated(self.doc, d)?;
        for v in &associated {
            self.value_size(v)?;
        }
        out.push(DocumentPart {
            depth,
            id: v.id().ok(),
            first,
            last,
            metadata,
            associated,
        });
        if let Some(children) = d.opt("DParts") {
            self.parts(children, depth + 1, out)?;
        }
        Ok(())
    }
    fn children(
        &mut self,
        k: &Value,
        depth: usize,
        page: Option<Id>,
        lang: Option<&str>,
        tree: &mut Tree,
        in_array: bool,
    ) -> Result<Vec<ContentItem>> {
        let doc = self.doc;
        let mut out = Vec::new();
        let value = self.node(k, depth)?;
        if let Value::Array(values) = value {
            if in_array {
                return Err(Error::Pdf("array K anidado"));
            }
            for child in values {
                out.extend(self.children(&child, depth, page, lang, tree, true)?);
            }
            return Ok(out);
        }
        if let Value::Num(_) = value {
            out.push(ContentItem::Marked {
                page,
                stream: None,
                mcid: value.uint()?,
            });
            return Ok(out);
        }
        if matches!(value, Value::Null) {
            return Ok(out);
        }
        let d = value.dict()?;
        let page = d.opt("Pg").map(Value::id).transpose()?.or(page);
        match d.opt("Type").map(Value::name).transpose()? {
            Some(b"OBJR") => {
                if let Some(Value::Ref(object)) = d.opt("Obj") {
                    out.push(ContentItem::Object {
                        page,
                        object: *object,
                    });
                }
            }
            Some(b"MCR") => out.push(ContentItem::Marked {
                page,
                stream: d.opt("Stm").map(Value::id).transpose()?,
                mcid: doc.resolve(d.req("MCID")?)?.uint()?,
            }),
            _ => {
                let language = text(doc, d, "Lang")?;
                let effective = language.as_deref().or(lang);
                let mut element = StructureElement {
                    depth,
                    id: k.id().ok(),
                    role: tree.role(doc, d.req("S")?)?,
                    alternate: text(doc, d, "Alt")?,
                    actual: text(doc, d, "ActualText")?,
                    expansion: text(doc, d, "E")?,
                    effective_language: effective.map(str::to_owned),
                    language: language.clone(),
                    namespace: text(doc, &dictionary(doc, d, "NS")?, "NS")?,
                    revision: d
                        .opt("R")
                        .map(|v| doc.resolve(v)?.uint().map_err(Error::from))
                        .transpose()?
                        .unwrap_or(0),
                    attributes: Vec::new(),
                    properties: BTreeMap::new(),
                    content: Vec::new(),
                    associated: associated(doc, d)?,
                };
                if let Some(classes) = d.opt("C") {
                    let classes = doc.resolve(classes)?;
                    let classes = items(&classes);
                    for (i, key) in classes.iter().enumerate() {
                        let key = doc.resolve(key)?;
                        if let Value::Name(name) = key
                            && let Some(v) = tree.classes.get(&name)
                        {
                            let rev = self.revision(classes, i)?;
                            self.attributes(v, rev, &mut element)?;
                        }
                    }
                }
                if let Some(attributes) = d.opt("A") {
                    self.attributes(attributes, 0, &mut element)?;
                }
                self.charge(size_of::<StructureElement>() + element.role.len())?;
                for s in [
                    &element.language,
                    &element.effective_language,
                    &element.alternate,
                    &element.actual,
                    &element.expansion,
                    &element.namespace,
                ]
                .into_iter()
                .flatten()
                {
                    self.charge(s.len())?;
                }
                for v in &element.associated {
                    self.value_size(v)?;
                }
                let index = tree.elements.len();
                tree.elements.push(element);
                out.push(ContentItem::Child(index));
                if let Some(children) = d.opt("K") {
                    let content =
                        self.children(children, depth + 1, page, effective, tree, false)?;
                    tree.elements[index].content = content;
                }
            }
        }
        Ok(out)
    }
    fn revision(&self, a: &[Value], i: usize) -> Result<usize> {
        if let Some(v) = a.get(i + 1)
            && let Value::Num(n) = self.doc.resolve(v)?
        {
            return Ok(Value::Num(n).uint()?);
        }
        Ok(0)
    }
    fn attributes(&mut self, v: &Value, revision: usize, el: &mut StructureElement) -> Result<()> {
        let attrs = self.doc.resolve(v)?;
        let attrs = items(&attrs);
        for (i, item) in attrs.iter().enumerate() {
            self.step(0)?;
            let value = self.doc.resolve(item)?;
            if matches!(value, Value::Num(_)) {
                continue;
            }
            self.value_size(&value)?;
            let Value::Dict(mut values) = value else {
                return Err(Error::Pdf("atributo de estructura"));
            };
            let owner = text(self.doc, &values, "O")?;
            values.remove(b"O".as_slice());
            if owner.as_deref() == Some("UserProperties")
                && let Some(properties) = values.opt("P")
            {
                for p in self.doc.resolve(properties)?.array()? {
                    self.step(0)?;
                    let p = self.doc.resolve(p)?;
                    let d = p.dict()?;
                    let name = string(&self.doc.resolve(d.req("N")?)?)?;
                    let value = self.doc.resolve(d.req("V")?)?;
                    self.charge(name.len())?;
                    self.value_size(&value)?;
                    el.properties.insert(name, value);
                }
            }
            let rev = self.revision(attrs, i)?;
            el.attributes.push(Attribute {
                owner,
                revision: if rev == 0 { revision } else { rev },
                values,
            });
        }
        Ok(())
    }
}
