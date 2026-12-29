//! Acceso de bajo nivel para editores que conservan las referencias originales.
//! Un índice se refiere siempre a una sola instantánea inmutable.
pub use super::filters::decode;
pub use super::write::encode::ObjectWriter;
use super::{Document, Error, Result};
pub use centollo_syntax::{Cursor, Dict, Id, Keys, Object, Revision, Value, delimiter, space};

/// Índice de objetos de una instantánea sin cifrar. El consumidor debe
/// garantizar que los bytes no cambian durante la consulta.
pub struct Objects<'a> {
    bytes: &'a [u8],
    index: &'a centollo_syntax::Index,
}
impl<'a> Objects<'a> {
    pub fn trailer(&self) -> Dict {
        let mut trailer = self.revision().trailer.clone();
        trailer.insert(b"Root".to_vec(), Value::Ref(self.index.root));
        if let Some(info) = &self.index.info {
            trailer.insert(b"Info".to_vec(), info.clone());
        }
        trailer
    }
    pub fn revision(&self) -> &Revision {
        self.index.revision()
    }
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.index.ids()
    }
    pub fn get(&self, id: Id) -> Result<Object> {
        Ok(self.index.get(self.bytes, id)?)
    }
}
pub fn encode(out: &mut impl std::io::Write, value: &Value) -> Result<()> {
    super::write::encode::value(out, value)
}
/// Texto PDF según PDFDocEncoding o su marcador Unicode.
pub fn decode_string(bytes: &[u8]) -> Result<String> {
    super::interactive::string(&Value::Bytes(bytes.to_vec()))
}
pub struct PageInfo {
    pub id: Id,
    pub unit: f64,
    pub matrix: [f64; 6],
    pub size: [f64; 2],
    pub rotation: i32,
}
impl Document {
    /// Acceso para editores solo sobre una revisión íntegra sin cifrar.
    pub fn objects(&self) -> Result<Objects<'_>> {
        if self.access().is_some() {
            return Err(Error::CopyRestricted);
        }
        if self.is_repaired() {
            return Err(Error::Unsupported("revisión reparada"));
        }
        Ok(Objects {
            bytes: self.bytes(),
            index: self.index(),
        })
    }
    /// Consulta la geometría y la referencia de la hoja sin cargar contenidos,
    /// anotaciones ni recursos indirectos. Se validan al usar la página.
    pub fn page_info(&self, n: usize) -> Result<PageInfo> {
        self.inner
            .tree
            .lock()
            .map_err(|_| Error::Render)?
            .page_info(self, n)
    }
    /// El modo de recuperación nunca habilita cambios.
    pub fn is_repaired(&self) -> bool {
        self.inner.repaired || self.index().revision().repaired
    }
}

mod inspect;
pub use inspect::{Article, Bead, CidDescriptor, PageBoxes, Signature};
mod tagged;
pub use tagged::{Attribute, ContentItem, DocumentPart, StructureElement};
mod files;
pub use files::{AssociatedFile, FileOwner, RelatedFile};

use super::interactive::string;
use std::collections::{BTreeMap, BTreeSet};

/// Presupuesto compartido por los recorridos recursivos de una consulta.
struct Walk<'a> {
    doc: &'a Document,
    left: usize,
    bytes: usize,
    seen: BTreeSet<Id>,
}
impl<'a> Walk<'a> {
    fn new(doc: &'a Document) -> Result<Self> {
        if doc.access().is_some_and(|p| !p.copy) {
            return Err(Error::CopyRestricted);
        }
        Ok(Self {
            doc,
            left: doc.options().objects.min(250_000),
            bytes: doc.options().surface_bytes.min(64 << 20),
            seen: BTreeSet::new(),
        })
    }
    // Cobrar también los datos indirectos repetidos y los atributos de clase:
    // el tamaño de un PDF comprimido no acota el de la estructura expandida.
    fn charge(&mut self, size: usize) -> Result<()> {
        self.bytes = self
            .bytes
            .checked_sub(size)
            .ok_or(Error::Limit("metadatos de estructura"))?;
        Ok(())
    }
    fn value_size(&mut self, v: &Value) -> Result<()> {
        self.charge(size_of::<Value>())?;
        match v {
            Value::Bytes(b) | Value::Name(b) => self.charge(b.len())?,
            Value::Array(a) => {
                for item in a {
                    self.value_size(item)?;
                }
            }
            Value::Dict(d) => self.dictionary_size(d)?,
            _ => {}
        }
        Ok(())
    }
    fn dictionary_size(&mut self, d: &Dict) -> Result<()> {
        for (key, value) in d {
            self.charge(key.len() + size_of::<Vec<u8>>())?;
            self.value_size(value)?;
        }
        Ok(())
    }
    fn step(&mut self, depth: usize) -> Result<()> {
        self.left = self
            .left
            .checked_sub(1)
            .ok_or(Error::Limit("estructura del documento"))?;
        if depth > 64 {
            return Err(Error::Limit("profundidad de estructura"));
        }
        Ok(())
    }
    fn node(&mut self, v: &Value, depth: usize) -> Result<Value> {
        self.step(depth)?;
        if let Value::Ref(id) = v
            && !self.seen.insert(*id)
        {
            return Err(Error::Pdf("ciclo en estructura"));
        }
        let resolved = self.doc.resolve(v)?;
        self.value_size(&resolved)?;
        Ok(resolved)
    }
}
fn text(doc: &Document, d: &Dict, key: &str) -> Result<Option<String>> {
    d.opt(key).map(|v| string(&doc.resolve(v)?)).transpose()
}
fn dictionary(doc: &Document, d: &Dict, key: &str) -> Result<Dict> {
    match d.opt(key).map(|v| doc.resolve(v)).transpose()? {
        Some(Value::Dict(d)) => Ok(d),
        None | Some(Value::Null) => Ok(Dict::new()),
        _ => Err(Error::Pdf("se esperaba un diccionario")),
    }
}
fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        Value::Null => &[],
        _ => std::slice::from_ref(v),
    }
}
