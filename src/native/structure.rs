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
            bytes: &self.0.bytes,
            index: &self.0.index,
        })
    }
    /// Consulta la geometría y la referencia de la hoja sin cargar contenidos,
    /// anotaciones ni recursos indirectos. Se validan al usar la página.
    pub fn page_info(&self, n: usize) -> Result<PageInfo> {
        self.0
            .tree
            .lock()
            .map_err(|_| Error::Render)?
            .page_info(self, n)
    }
    /// El modo de recuperación nunca habilita cambios.
    pub fn is_repaired(&self) -> bool {
        self.0.repaired || self.0.index.revision().repaired
    }
}
