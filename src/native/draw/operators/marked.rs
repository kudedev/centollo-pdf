//! Contenido marcado: capas opcionales y texto de sustitución.
use super::*;

impl Draw<'_> {
    /// `BDC` y `BMC`: abre una secuencia. La de una capa oculta deja sin pintar
    /// lo que contiene.
    pub(super) fn begin_marked(&mut self, a: &[Value], res: &Dict, visible: bool) -> Result<()> {
        let tag = a.first().ok_or(Error::Pdf("marca de contenido"))?;
        let name = match tag {
            Value::Num(_) if self.doc.preview() && !self.extracting() => b"".as_slice(),
            _ => tag.name()?,
        };
        if self.visibility.len() >= 256 {
            return Err(Error::Limit("marcas de contenido"));
        }
        let enabled = if name == b"OC" && visible {
            // Sin una propiedad válida es una marca como las demás.
            match a.get(1) {
                Some(Value::Name(key)) => match res.opt("Properties") {
                    Some(v) => self
                        .doc
                        .resolve(v)?
                        .dict()?
                        .get(key)
                        .map_or(Ok(true), |v| self.doc.property_visible(v))?,
                    None => true,
                },
                Some(property) => self.doc.property_visible(property)?,
                None => true,
            }
        } else {
            visible
        };
        self.visibility.push(enabled);
        #[cfg(feature = "fonts")]
        if self.extracting() {
            if self.fonts.marked.len() >= 256 {
                return Err(Error::Limit("marcas de contenido"));
            }
            let named;
            let props = match a.get(1) {
                Some(Value::Dict(d)) => Some(d),
                Some(Value::Name(key)) if enabled && name != b"OC" => {
                    let dict = self.doc.resolve(res.req("Properties")?)?;
                    named = self.doc.resolve(
                        dict.dict()?
                            .get(key)
                            .ok_or(Error::Pdf("propiedades de texto"))?,
                    )?;
                    Some(named.dict()?)
                }
                _ => None,
            };
            let replacement = props
                .and_then(|d| d.opt("ActualText"))
                .map(|v| crate::native::interactive::string(&self.doc.resolve(v)?))
                .transpose()?
                .map(crate::native::text::Replacement::new);
            if name == b"ReversedChars" {
                self.fonts
                    .reverse_depth
                    .get_or_insert(self.fonts.marked.len());
            }
            self.fonts.marked.push(replacement)
        }
        Ok(())
    }
    /// `EMC`: cierra la última secuencia abierta.
    pub(super) fn end_marked(&mut self) -> Result<()> {
        if self.doc.preview() && self.visibility.is_empty() {
            return Ok(());
        }
        #[cfg(feature = "fonts")]
        if self.extracting() {
            self.fonts.marked.pop().ok_or(Error::Pdf("EMC"))?;
            if self.fonts.reverse_depth == Some(self.fonts.marked.len()) {
                self.fonts.reverse_depth = None;
            }
        }
        self.visibility.pop().ok_or(Error::Pdf("EMC"))?;
        Ok(())
    }
}
