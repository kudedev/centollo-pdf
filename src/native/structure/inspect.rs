//! Propiedades de documento, páginas, artículos y descriptores de fuente.
use super::*;

#[derive(Debug)]
pub struct PageBoxes {
    pub media: [f64; 4],
    pub crop: [f64; 4],
    pub bleed: [f64; 4],
    pub trim: [f64; 4],
    pub art: [f64; 4],
}
/// Datos declarados por el firmante. Su lectura no valida la firma.
#[derive(Debug)]
pub struct Signature {
    pub subfilter: Option<String>,
    pub byte_range: Vec<usize>,
    pub reason: Option<String>,
}
#[derive(Debug)]
pub struct Article {
    pub title: Option<String>,
    pub beads: Vec<Bead>,
}
#[derive(Debug)]
pub struct Bead {
    pub page: usize,
    pub bounds: [f64; 4],
}
#[derive(Debug)]
pub struct CidDescriptor {
    pub resource: Vec<u8>,
    pub panose: Option<[u8; 12]>,
    pub defaults: Dict,
    pub classes: BTreeMap<Vec<u8>, Dict>,
}
impl CidDescriptor {
    /// Consulta la excepción de la clase antes de la métrica general.
    pub fn metric(&self, class: &[u8], name: &str) -> Option<&Value> {
        self.classes
            .get(class)
            .and_then(|d| d.opt(name))
            .or_else(|| self.defaults.opt(name))
    }
}
impl Document {
    pub fn page_boxes(&self, n: usize) -> Result<PageBoxes> {
        let page = self.page(n)?;
        let obj = self.object(page.id)?;
        let bounds = |key| -> Result<[f64; 4]> {
            Ok(match obj.value.dict()?.opt(key) {
                Some(v) => self.resolve(v)?.rectangle()?,
                None => page.crop,
            })
        };
        Ok(PageBoxes {
            media: page.media,
            crop: page.crop,
            bleed: bounds("BleedBox")?,
            trim: bounds("TrimBox")?,
            art: bounds("ArtBox")?,
        })
    }
    /// Tamaño en píxeles de la miniatura incrustada, sin descomprimir la imagen.
    pub fn thumbnail_size(&self, n: usize) -> Result<Option<[usize; 2]>> {
        let obj = self.object(self.page_info(n)?.id)?;
        let Some(v) = obj.value.dict()?.opt("Thumb") else {
            return Ok(None);
        };
        let thumbnail = self.object(v.id()?)?;
        if thumbnail.stream.is_none() {
            return Err(Error::Pdf("miniatura sin flujo"));
        }
        let d = thumbnail.value.dict()?;
        Ok(Some([
            self.resolve(d.req("Width")?)?.uint()?,
            self.resolve(d.req("Height")?)?.uint()?,
        ]))
    }
    pub fn file_identifiers(&self) -> Result<Option<[Vec<u8>; 2]>> {
        let Some(ids) = self.0.index.revision().trailer.opt("ID") else {
            return Ok(None);
        };
        let [Value::Bytes(a), Value::Bytes(b)] = ids.array()? else {
            return Err(Error::Pdf("identificadores de archivo"));
        };
        Ok(Some([a.clone(), b.clone()]))
    }
    pub fn language(&self) -> Result<Option<String>> {
        text(self, self.object(self.0.index.root)?.value.dict()?, "Lang")
    }
    pub fn viewer_preferences(&self) -> Result<Dict> {
        Walk::new(self)?;
        let mut d = dictionary(
            self,
            self.object(self.0.index.root)?.value.dict()?,
            "ViewerPreferences",
        )?;
        for v in d.values_mut() {
            *v = self.resolve(v)?;
        }
        Ok(d)
    }
    /// Recorre los campos de firma, incluidos los que carecen de widget visible.
    pub fn signature_info(&self) -> Result<Vec<Signature>> {
        let mut walk = Walk::new(self)?;
        let form = dictionary(
            self,
            self.object(self.0.index.root)?.value.dict()?,
            "AcroForm",
        )?;
        let mut out = Vec::new();
        if let Some(fields) = form.opt("Fields") {
            walk.signatures(fields, 0, false, &mut out)?;
        }
        Ok(out)
    }
    pub fn articles(&self) -> Result<Vec<Article>> {
        let mut walk = Walk::new(self)?;
        let mut articles = Vec::new();
        let root = self.object(self.0.index.root)?;
        let Some(threads) = root.value.dict()?.opt("Threads") else {
            return Ok(articles);
        };
        for reference in self.resolve(threads)?.array()? {
            let thread = walk.node(reference, 0)?;
            let d = thread.dict()?;
            let title = text(self, &dictionary(self, d, "I")?, "Title")?;
            walk.charge(title.as_ref().map_or(0, String::len))?;
            let first = d.req("F")?.id()?;
            let mut id = first;
            let mut beads = Vec::new();
            loop {
                let bead = walk.node(&Value::Ref(id), 1)?;
                let b = bead.dict()?;
                beads.push(Bead {
                    page: self.page_number(super::super::PageRef(b.req("P")?.id()?))?,
                    bounds: self.resolve(b.req("R")?)?.rectangle()?,
                });
                id = b.req("N")?.id()?;
                if id == first || walk.seen.contains(&id) {
                    break;
                }
            }
            articles.push(Article { title, beads });
        }
        Ok(articles)
    }
    /// Descriptores CID de las fuentes declaradas en los recursos de la página.
    pub fn cid_descriptors(&self, n: usize) -> Result<Vec<CidDescriptor>> {
        let mut walk = Walk::new(self)?;
        let mut out = Vec::new();
        for (resource, font) in dictionary(self, &self.page(n)?.resources, "Font")? {
            let font = self.resolve(&font)?;
            let Some(children) = font.dict()?.opt("DescendantFonts") else {
                continue;
            };
            for child in self.resolve(children)?.array()? {
                walk.step(0)?;
                let fd = dictionary(self, self.resolve(child)?.dict()?, "FontDescriptor")?;
                walk.dictionary_size(&fd)?;
                walk.charge(resource.len())?;
                let style = dictionary(self, &fd, "Style")?;
                let panose = match style.opt("Panose").map(|v| self.resolve(v)).transpose()? {
                    Some(Value::Bytes(b)) => Some(b.try_into().map_err(|_| Error::Pdf("Panose"))?),
                    None => None,
                    _ => return Err(Error::Pdf("Panose")),
                };
                let mut classes = BTreeMap::new();
                for (key, v) in dictionary(self, &fd, "FD")? {
                    walk.step(1)?;
                    let desc = self.resolve(&v)?;
                    walk.value_size(&desc)?;
                    classes.insert(key, desc.dict()?.clone());
                }
                out.push(CidDescriptor {
                    resource: resource.clone(),
                    panose,
                    defaults: fd,
                    classes,
                });
            }
        }
        Ok(out)
    }
}
impl Walk<'_> {
    fn signatures(
        &mut self,
        fields: &Value,
        depth: usize,
        inherited: bool,
        out: &mut Vec<Signature>,
    ) -> Result<()> {
        for field in self.doc.resolve(fields)?.array()? {
            let obj = self.node(field, depth)?;
            let d = obj.dict()?;
            let signed = d
                .opt("FT")
                .map(Value::name)
                .transpose()?
                .map_or(inherited, |v| v == b"Sig");
            if signed && let Some(v) = d.opt("V") {
                let sig = self.doc.resolve(v)?;
                let sig = sig.dict()?;
                let byte_range = match sig.opt("ByteRange") {
                    Some(v) => self
                        .doc
                        .resolve(v)?
                        .array()?
                        .iter()
                        .map(Value::uint)
                        .collect::<std::result::Result<_, _>>()?,
                    None => Vec::new(),
                };
                out.push(Signature {
                    subfilter: text(self.doc, sig, "SubFilter")?,
                    byte_range,
                    reason: text(self.doc, sig, "Reason")?,
                });
            }
            if let Some(kids) = d.opt("Kids") {
                self.signatures(kids, depth + 1, signed, out)?;
            }
        }
        Ok(())
    }
}
