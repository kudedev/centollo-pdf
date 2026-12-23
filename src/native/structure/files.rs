//! Archivos asociados y relacionados. Los nombres se devuelven como datos,
//! nunca se interpretan como rutas del sistema anfitrión.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileOwner {
    Catalog,
    Page(usize),
    Annotation(usize, usize),
    XObject(Id),
    MarkedContent(usize),
    Structure(usize),
    Part(usize),
}
#[derive(Debug)]
pub struct AssociatedFile {
    pub owner: FileOwner,
    pub name: Option<String>,
    pub relationship: Option<String>,
    pub id: Option<Id>,
}
#[derive(Debug)]
pub struct RelatedFile {
    pub name: String,
    pub key: Vec<u8>,
    pub stream: Id,
}
impl Document {
    /// Pares de nombre y flujo de las entradas RF, agrupados por clave.
    pub fn related_files(&self, key: &str) -> Result<Vec<RelatedFile>> {
        let mut walk = Walk::new(self)?;
        let spec = self
            .embedded_files(&|| false)?
            .remove(key)
            .ok_or(Error::Pdf("adjunto ausente"))?;
        let spec = self.resolve(&spec)?;
        let mut out = Vec::new();
        for (key, value) in dictionary(self, spec.dict()?, "RF")? {
            let value = self.resolve(&value)?;
            let (pairs, remainder) = value.array()?.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err(Error::Pdf("pares de archivos relacionados"));
            }
            for [name, stream] in pairs {
                walk.step(0)?;
                let stream = stream.id()?;
                if self.object(stream)?.stream.is_none() {
                    return Err(Error::Pdf("archivo relacionado sin flujo"));
                }
                let name = string(&self.resolve(name)?)?;
                walk.charge(size_of::<RelatedFile>() + key.len() + name.len())?;
                out.push(RelatedFile {
                    name,
                    key: key.clone(),
                    stream,
                });
            }
        }
        Ok(out)
    }
    /// Enumera asociaciones del catálogo, la estructura y las particiones.
    pub fn associated_files(&self) -> Result<Vec<AssociatedFile>> {
        let mut walk = Walk::new(self)?;
        let mut out = Vec::new();
        walk.files(
            self.object(self.0.index.root)?.value.dict()?,
            FileOwner::Catalog,
            &mut out,
        )?;
        for (i, el) in self.structure_elements()?.iter().enumerate() {
            walk.specs(&el.associated, FileOwner::Structure(i), &mut out)?;
        }
        for (i, part) in self.document_parts()?.iter().enumerate() {
            walk.specs(&part.associated, FileOwner::Part(i), &mut out)?;
        }
        Ok(out)
    }
    /// Incluye las anotaciones, los recursos XObject y las marcas AF de la página.
    pub fn page_associated_files(&self, n: usize) -> Result<Vec<AssociatedFile>> {
        let mut walk = Walk::new(self)?;
        let page = self.page(n)?;
        let mut out = Vec::new();
        walk.files(
            self.object(page.id)?.value.dict()?,
            FileOwner::Page(n),
            &mut out,
        )?;
        for (i, v) in self.annotation_values(&page)?.iter().enumerate() {
            walk.files(v.dict()?, FileOwner::Annotation(n, i), &mut out)?;
        }
        walk.xobjects(&page.resources, 0, &mut out)?;
        let props = dictionary(self, &page.resources, "Properties")?;
        if !props.is_empty() {
            let bytes = super::super::write::objects::decoded(self, &page, &|| false)?;
            let mut cursor = Cursor::new(&bytes);
            let mut operands = Vec::new();
            let mut left = self.0.options.operations;
            loop {
                cursor.skip();
                let Some(&first) = cursor.rest().first() else {
                    break;
                };
                if matches!(
                    first,
                    b'0'..=b'9' | b'+' | b'-' | b'.' | b'/' | b'(' | b'[' | b'<'
                ) {
                    if operands.len() >= 1024 {
                        return Err(Error::Limit("operandos"));
                    }
                    operands.push(cursor.operand()?);
                    continue;
                }
                left = left.checked_sub(1).ok_or(Error::Limit("operaciones"))?;
                match cursor.word()? {
                    b"BI" => {
                        super::super::images::inline(&mut cursor, self, &page.resources, true)?;
                    }
                    b"BDC" => {
                        if let [Value::Name(tag), Value::Name(key)] = operands.as_slice()
                            && tag == b"AF"
                            && let Some(v) = props.get(key)
                        {
                            walk.specs(
                                self.resolve(v)?.array()?,
                                FileOwner::MarkedContent(n),
                                &mut out,
                            )?;
                        }
                    }
                    _ => {}
                }
                operands.clear();
            }
        }
        Ok(out)
    }
}
impl Walk<'_> {
    fn xobjects(
        &mut self,
        resources: &Dict,
        depth: usize,
        out: &mut Vec<AssociatedFile>,
    ) -> Result<()> {
        for v in dictionary(self.doc, resources, "XObject")?.values() {
            self.step(depth)?;
            let id = v.id()?;
            if !self.seen.insert(id) {
                continue;
            }
            let obj = self.doc.object(id)?;
            let d = obj.value.dict()?;
            self.files(d, FileOwner::XObject(id), out)?;
            if let Some(res) = d.opt("Resources") {
                self.xobjects(self.doc.resolve(res)?.dict()?, depth + 1, out)?;
            }
        }
        Ok(())
    }
    fn files(&mut self, d: &Dict, owner: FileOwner, out: &mut Vec<AssociatedFile>) -> Result<()> {
        if let Some(v) = d.opt("AF") {
            self.specs(self.doc.resolve(v)?.array()?, owner, out)?;
        }
        Ok(())
    }
    fn specs(
        &mut self,
        values: &[Value],
        owner: FileOwner,
        out: &mut Vec<AssociatedFile>,
    ) -> Result<()> {
        for v in values {
            self.step(0)?;
            let spec = self.doc.resolve(v)?;
            let d = spec.dict()?;
            let name = d
                .opt("UF")
                .or_else(|| d.opt("F"))
                .map(|v| string(&self.doc.resolve(v)?))
                .transpose()?;
            let relationship = text(self.doc, d, "AFRelationship")?;
            self.charge(
                size_of::<AssociatedFile>()
                    + name.as_ref().map_or(0, String::len)
                    + relationship.as_ref().map_or(0, String::len),
            )?;
            out.push(AssociatedFile {
                owner,
                name,
                id: v.id().ok(),
                relationship,
            });
        }
        Ok(())
    }
}
