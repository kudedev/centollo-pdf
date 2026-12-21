//! Datos de navegación. Leer un destino no abre archivos ni ejecuta acciones.
pub(super) mod attachments;
pub(super) mod fields;
pub(super) mod trees;
use super::{Document, Error, Result, pages::Page};
use centollo_raster::Matrix;
use centollo_syntax::{Dict, Id, Keys, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub title: String,
    pub depth: usize,
    pub destination: Option<Destination>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Page(PageRef),
    Named(String),
    Uri(String),
}
/// Referencia de una página dentro de la revisión actual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRef(Id);
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    pub kind: String,
    pub name: Option<String>,
    /// Límites en puntos a partir de la esquina superior izquierda de la página visible.
    pub bounds: [f64; 4],
    pub contents: Option<String>,
    pub author: Option<String>,
    pub destination: Option<Destination>,
    pub visible: bool,
    pub has_appearance: bool,
}
pub(super) fn string(v: &Value) -> Result<String> {
    let data = match v {
        Value::Name(s) | Value::Bytes(s) => s,
        _ => return Err(Error::Pdf("cadena")),
    };
    if let Some(raw) = data.strip_prefix(&[0xfe, 0xff]) {
        if !raw.len().is_multiple_of(2) {
            return Err(Error::Pdf("texto UTF-16"));
        }
        let units = raw
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .collect::<Vec<_>>();
        return Ok(String::from_utf16_lossy(&units));
    }
    if let Some(utf8) = data.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Ok(String::from_utf8_lossy(utf8).into_owned());
    }
    let high = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '�', '€',
    ];
    Ok(data
        .iter()
        .map(|&c| {
            if (128..=160).contains(&c) {
                high[(c - 128) as usize]
            } else {
                char::from(c)
            }
        })
        .collect())
}
pub(super) fn bounds(m: Matrix, [x, y, u, v]: [f64; 4]) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [a, b0] in [[x, y], [u, y], [x, v], [u, v]].map(|p| m.map(p)) {
        b = [b[0].min(a), b[1].min(b0), b[2].max(a), b[3].max(b0)]
    }
    b
}
pub(super) fn visible(d: &Dict) -> Result<bool> {
    Ok(d.opt("F").map(Value::uint).transpose()?.unwrap_or(0) & 35 == 0)
}
impl Document {
    /// Diccionario Info de la revisión más reciente. Solo devuelve entradas de texto.
    pub fn metadata(&self) -> Result<BTreeMap<String, String>> {
        let mut info = BTreeMap::new();
        if let Some(v) = &self.0.index.info
            && *v != Value::Null
        {
            let value = self.resolve(v)?;
            for (k, v) in value.dict()? {
                let v = self.resolve(v)?;
                if matches!(v, Value::Bytes(_) | Value::Name(_)) {
                    info.insert(String::from_utf8_lossy(k).into_owned(), string(&v)?);
                }
            }
        }
        Ok(info)
    }
    fn target(&self, d: &Dict) -> Result<Option<Destination>> {
        let action = if let Some(v) = d.opt("A") {
            Some(self.resolve(v)?)
        } else {
            None
        };
        let dest = if let Some(target) = d.opt("Dest") {
            target
        } else if let Some(a) = action {
            let a = a.dict()?;
            return match a.req("S")?.name()? {
                b"URI" => Ok(Some(Destination::Uri(string(
                    &self.resolve(a.req("URI")?)?,
                )?))),
                b"GoTo" => self.destination(a.req("D")?),
                _ => Ok(None),
            };
        } else {
            return Ok(None);
        };
        self.destination(dest)
    }
    fn destination(&self, v: &Value) -> Result<Option<Destination>> {
        let v = self.resolve(v)?;
        Ok(match &v {
            Value::Array(a) => a
                .first()
                .map(Value::id)
                .transpose()?
                .map(|id| Destination::Page(PageRef(id))),
            Value::Bytes(_) | Value::Name(_) => Some(Destination::Named(string(&v)?)),
            _ => None,
        })
    }
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let root = self.object(self.0.index.root)?;
        let Some(tree) = root.value.dict()?.opt("Outlines") else {
            return Ok(vec![]);
        };
        let tree = self.resolve(tree)?;
        let mut todo = vec![];
        if let Some(v) = tree.dict()?.opt("First") {
            todo.push((v.id()?, 0))
        }
        let mut seen = BTreeSet::new();
        let mut out = vec![];
        while let Some((id, depth)) = todo.pop() {
            if !seen.insert(id) {
                return Err(Error::Pdf("ciclo de marcadores"));
            }
            if seen.len() > self.0.options.objects.min(100_000) || depth > 1024 {
                return Err(Error::Limit("marcadores"));
            }
            let object = self.object(id)?;
            let d = object.value.dict()?;
            out.push(Bookmark {
                title: string(&self.resolve(d.req("Title")?)?)?,
                depth,
                destination: self.target(d)?,
            });
            for (key, n) in [("Next", depth), ("First", depth + 1)] {
                if let Some(v) = d.opt(key) {
                    todo.push((v.id()?, n))
                }
            }
        }
        Ok(out)
    }
    /// Traduce el identificador de un destino local al número de página desde 1.
    pub fn page_number(&self, id: PageRef) -> Result<usize> {
        let mut tree = self.0.tree.lock().map_err(|_| Error::Render)?;
        tree.locate(self, id.0)
    }
    pub fn annotations(&self, page: usize) -> Result<Vec<Annotation>> {
        let page = self.page(page)?;
        self.annotation_values(&page)?
            .iter()
            .map(|v| {
                let d = v.dict()?;
                let text = |key| d.opt(key).map(|v| string(&self.resolve(v)?)).transpose();
                Ok(Annotation {
                    kind: string(d.req("Subtype")?)?,
                    name: text("Name")?,
                    bounds: bounds(page.matrix, self.resolve(d.req("Rect")?)?.numbers()?),
                    author: text("T")?,
                    contents: text("Contents")?,
                    destination: self.target(d)?,
                    visible: visible(d)? && self.object_visible(d)?,
                    has_appearance: d.opt("AP").is_some(),
                })
            })
            .collect()
    }
    pub(super) fn annotation_values(&self, page: &Page) -> Result<Vec<Value>> {
        if page.annotations.len() > 65536 {
            return Err(Error::Limit("anotaciones"));
        }
        page.annotations.iter().map(|v| self.resolve(v)).collect()
    }
}
