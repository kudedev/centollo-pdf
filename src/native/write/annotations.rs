//! Cambios locales sobre anotaciones. Los índices siempre pertenecen a la
//! revisión base. Ni eliminar una nota ni añadir otra renumera la selección.
use super::super::pages::Page;
use super::*;

pub(super) enum ChangeAnnotation {
    Move([f64; 2]),
    Note(String),
    Delete,
}

impl Editor {
    fn modify_annotation(
        &mut self,
        n: usize,
        index: usize,
        change: ChangeAnnotation,
    ) -> Result<()> {
        self.room()?;
        let page = self.view.page(n)?;
        let item = page
            .annotations
            .get(index)
            .ok_or(Error::Pdf("anotación ausente"))?;
        let raw = self.view.resolve(item)?;
        let d = raw.dict()?;
        let kind = d.req("Subtype")?.name()?;
        let flags = d.opt("F").map(Value::uint).transpose()?.unwrap_or(0);
        if !matches!(
            kind,
            b"Text"
                | b"FreeText"
                | b"Highlight"
                | b"Underline"
                | b"StrikeOut"
                | b"Squiggly"
                | b"Ink"
                | b"Stamp"
                | b"Square"
                | b"Circle"
        ) || flags & (64 | 128 | 512) != 0
            || ["Popup", "IRT", "Parent", "StructParent", "CL", "RC"]
                .iter()
                .any(|key| d.opt(key).is_some())
        {
            return Err(Error::Unsupported(
                "anotación vinculada, bloqueada o compleja",
            ));
        }
        if matches!(change, ChangeAnnotation::Note(_)) && kind != b"Text" {
            return Err(Error::Unsupported("se requiere una nota de texto"));
        }
        if let Value::Ref(_) = item {
            for other in &page.annotations {
                let v = self.view.resolve(other)?;
                let attrs = v.dict()?;
                if attrs.opt("IRT") == Some(item) || attrs.opt("Parent") == Some(item) {
                    return Err(Error::Unsupported("anotación con respuestas"));
                }
            }
        }
        if self.history[..self.cursor].iter().any(|c|matches!(c,Change::Page(p,Mark::Existing(i,ChangeAnnotation::Delete)) if *p==n && *i==index)) {
            return Err(Error::Pdf("anotación ya eliminada"));
        }
        self.push(Change::Page(n, Mark::Existing(index, change)));
        Ok(())
    }
    /// Modifica el comentario de una nota de tipo Text sin reemplazar su icono.
    pub fn set_note(&mut self, n: usize, index: usize, contents: &str) -> Result<()> {
        if contents.len() > 65536 {
            return Err(Error::Limit("nota"));
        }
        self.modify_annotation(n, index, ChangeAnnotation::Note(contents.into()))
    }
    /// Desplazamiento en puntos de la vista, positivo a la derecha y hacia abajo.
    pub fn move_annotation(&mut self, n: usize, index: usize, offset: [f64; 2]) -> Result<()> {
        if !offset.iter().all(|v| v.is_finite() && v.abs() <= 1.1e9) {
            return Err(Error::Size);
        }
        self.modify_annotation(n, index, ChangeAnnotation::Move(offset))
    }
    pub fn remove_annotation(&mut self, n: usize, index: usize) -> Result<()> {
        self.modify_annotation(n, index, ChangeAnnotation::Delete)
    }
}

fn shift(doc: &Document, value: &Value, offset: [f64; 2], stride: usize) -> Result<Value> {
    let raw = doc.resolve(value)?;
    let v = raw.array()?;
    if v.is_empty() || !v.len().is_multiple_of(stride) || v.len() > 131072 {
        return Err(Error::Pdf("coordenadas de anotación"));
    }
    Ok(Value::Array(
        v.iter()
            .enumerate()
            .map(|(i, x)| {
                let result = x.number()? + offset[i % 2];
                if !result.is_finite() {
                    return Err(Error::Size);
                }
                Ok(Value::Num(result))
            })
            .collect::<Result<_>>()?,
    ))
}

impl Revision<'_> {
    pub(super) fn edit_annotations(
        &mut self,
        page: &Page,
        inv: Matrix,
        marks: &[&Mark],
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<Value>> {
        let doc = self.document;
        let mut edits = BTreeMap::<usize, Vec<&ChangeAnnotation>>::new();
        for mark in marks {
            if let Mark::Existing(index, change) = mark {
                edits.entry(*index).or_default().push(change);
            }
        }
        let mut out = Vec::with_capacity(page.annotations.len());
        for (index, item) in page.annotations.iter().enumerate() {
            let Some(changes) = edits.get(&index) else {
                out.push(item.clone());
                continue;
            };
            if cancel() {
                return Err(Error::Cancelled);
            }
            if matches!(changes.last(), Some(ChangeAnnotation::Delete)) {
                continue;
            }
            let mut d = doc.resolve(item)?.dict()?.clone();
            let [a, b, c, e, ..] = inv.0;
            let mut delta = [0., 0.];
            for change in changes {
                match change {
                    ChangeAnnotation::Move([dx, dy]) => {
                        delta[0] += a * dx + c * dy;
                        delta[1] += b * dx + e * dy;
                    }
                    ChangeAnnotation::Note(contents) => put(&mut d, "Contents", string(contents)),
                    ChangeAnnotation::Delete => return Err(Error::Pdf("anotación eliminada")),
                }
            }
            if delta != [0., 0.] {
                let rect = shift(doc, d.req("Rect")?, delta, 4)?;
                rect.numbers::<4>()?;
                put(&mut d, "Rect", rect);
                if let Some(q) = d.opt("QuadPoints") {
                    let points = shift(doc, q, delta, 8)?;
                    put(&mut d, "QuadPoints", points);
                }
                if let Some(lines) = d.opt("InkList") {
                    let lines = doc.resolve(lines)?;
                    let strokes = lines
                        .array()?
                        .iter()
                        .map(|v| shift(doc, v, delta, 2))
                        .collect::<Result<_>>()?;
                    put(&mut d, "InkList", Value::Array(strokes));
                }
            }
            put(&mut d, "P", Value::Ref(page.id));
            out.push(Value::Ref(self.add(d, None)?));
        }
        Ok(out)
    }
}
