//! Datos de navegación. Leer un destino no abre archivos ni ejecuta acciones.
pub(super) mod attachments;
pub(super) mod fields;
pub(super) mod trees;
use super::{Document, Error, Result, pages::Page};
use crate::limits;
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
pub struct PageRef(pub(super) Id);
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
// En cadenas Unicode, ESC lang [country] ESC cambia el idioma del
// texto siguiente y no aporta caracteres a su representación visual.
fn without_language(s: String) -> String {
    if !s.contains('\u{1b}') {
        return s;
    }
    let mut rest = s.as_str();
    let mut plain = String::with_capacity(s.len());
    while let Some((before, after)) = rest.split_once('\u{1b}') {
        plain.push_str(before);
        if let Some(n) = after.as_bytes().iter().take(5).position(|&b| b == 27)
            && let code = &after[..n]
            && matches!(code.len(), 0 | 2 | 4)
            && code.bytes().all(|c| c.is_ascii_alphabetic())
        {
            rest = &after[code.len() + 1..];
        } else {
            plain.push('\u{1b}');
            rest = after;
        }
    }
    plain.push_str(rest);
    plain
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
        return Ok(without_language(String::from_utf16_lossy(&units)));
    }
    if let Some(utf8) = data.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Ok(without_language(String::from_utf8_lossy(utf8).into_owned()));
    }
    let high = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '�', '€',
    ];
    Ok(data
        .iter()
        .map(|&c| {
            if (24..=31).contains(&c) {
                ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'][(c - 24) as usize]
            } else if (128..=160).contains(&c) {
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
// ISO 32000-2, tabla 171.
const STANDARD: [&[u8]; 28] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Caret",
    b"Stamp",
    b"Ink",
    b"Popup",
    b"FileAttachment",
    b"Sound",
    b"Movie",
    b"Screen",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
    b"Watermark",
    b"3D",
    b"Redact",
    b"Projection",
    b"RichMedia",
];
pub(super) fn visible(d: &Dict) -> Result<bool> {
    // Hidden y NoView valen para todas. Invisible, solo para los tipos que la
    // norma no define (ISO 32000-2, 12.5.3).
    let mask = match d.opt("Subtype").and_then(|v| v.name().ok()) {
        Some(kind) if STANDARD.contains(&kind) => 34,
        _ => 35,
    };
    Ok(d.opt("F").map(Value::uint).transpose()?.unwrap_or(0) & mask == 0)
}
impl Document {
    /// Diccionario Info de la revisión más reciente. Solo devuelve entradas de texto.
    pub fn metadata(&self) -> Result<BTreeMap<String, String>> {
        let mut info = BTreeMap::new();
        if let Some(v) = &self.index().info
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
                b"GoTo" => self.destination(a.opt("SD").unwrap_or(a.req("D")?)),
                _ => Ok(None),
            };
        } else {
            return Ok(None);
        };
        self.destination(dest)
    }
    fn first_content_page(
        &self,
        v: &Value,
        page: Option<Id>,
        depth: usize,
        left: &mut usize,
    ) -> Result<Option<Id>> {
        if depth > 64 || *left == 0 {
            return Err(Error::Limit("destino de estructura"));
        }
        *left -= 1;
        let value = self.resolve(v)?;
        match &value {
            Value::Num(_) => Ok(page),
            Value::Array(items) => {
                for item in items {
                    if let Some(id) = self.first_content_page(item, page, depth + 1, left)? {
                        return Ok(Some(id));
                    }
                }
                Ok(None)
            }
            Value::Dict(d) => {
                let page = d.opt("Pg").map(Value::id).transpose()?.or(page);
                if matches!(
                    d.opt("Type").and_then(|v| v.name().ok()),
                    Some(b"MCR" | b"OBJR")
                ) {
                    return Ok(page);
                }
                if let Some(k) = d.opt("K") {
                    return self.first_content_page(k, page, depth + 1, left);
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
    fn destination(&self, v: &Value) -> Result<Option<Destination>> {
        let v = self.resolve(v)?;
        Ok(match &v {
            Value::Array(a) => {
                let Some(first) = a.first() else {
                    return Ok(None);
                };
                let mut id = first.id()?;
                let obj = self.object(id)?;
                let d = obj.value.dict()?;
                if d.opt("Type").and_then(|v| v.name().ok()) == Some(b"StructElem")
                    || (d.opt("S").is_some() && d.opt("P").is_some())
                {
                    let mut left = self.options().objects;
                    id = match self.first_content_page(first, None, 0, &mut left)? {
                        Some(pg) => pg,
                        None => self
                            .inner
                            .tree
                            .lock()
                            .map_err(|_| Error::Render)?
                            .page_id(self, 1)?,
                    };
                }
                Some(Destination::Page(PageRef(id)))
            }
            Value::Bytes(_) | Value::Name(_) => Some(Destination::Named(string(&v)?)),
            _ => None,
        })
    }
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let root = self.object(self.index().root)?;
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
            if seen.len() > self.options().objects.min(100_000) || depth > 1024 {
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
        let mut tree = self.inner.tree.lock().map_err(|_| Error::Render)?;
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
