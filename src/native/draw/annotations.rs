use super::super::interactive::{bounds, visible};
use super::*;

impl Draw<'_> {
    pub(super) fn annotations(&mut self, page: &Page) -> Result<()> {
        for value in self.doc.annotation_values(page)? {
            let d = value.dict()?;
            if !visible(d)? || !self.doc.object_visible(d)? {
                continue;
            }
            let [x, y, a, b] = bounds(
                Matrix::default(),
                self.doc.resolve(d.req("Rect")?)?.numbers()?,
            );
            if x >= a || y >= b {
                continue;
            }
            let Some(ap) = d.opt("AP") else {
                if d.req("Subtype")?.name()? != b"Link" {
                    return Err(Error::Unsupported("anotación sin apariencia"));
                }
                let width = if let Some(v) = d.opt("BS") {
                    self.doc
                        .resolve(v)?
                        .dict()?
                        .opt("W")
                        .map(Value::number)
                        .transpose()?
                        .unwrap_or(1.)
                } else if let Some(v) = d.opt("Border") {
                    v.array()?.get(2).ok_or(Error::Pdf("Border"))?.number()?
                } else {
                    1.
                };
                if width > 0. {
                    self.state.stroke = d
                        .opt("C")
                        .map(|v| color(v.array()?))
                        .transpose()?
                        .unwrap_or([0.; 3]);
                    self.state.width = width;
                    self.path.rect(self.base, [x, y, a - x, b - y])?;
                    self.stroke()?;
                    self.path.clear()
                }
                continue;
            };
            let ap = self.doc.resolve(ap)?;
            let normal = ap.dict()?.req("N")?;
            let obj = if let Value::Ref(id) = normal {
                Some(self.doc.object(*id)?)
            } else {
                None
            };
            let id = if obj.is_some_and(|o| o.stream.is_some()) {
                normal.id()?
            } else {
                let states = self.doc.resolve(normal)?;
                let name = d.req("AS")?.name()?;
                states
                    .dict()?
                    .get(name)
                    .ok_or(Error::Pdf("apariencia de anotación"))?
                    .id()?
            };
            let form = self.doc.object(id)?;
            let dict = form.value.dict()?;
            let m = dict
                .opt("Matrix")
                .map(Value::numbers)
                .transpose()?
                .map(Matrix)
                .unwrap_or_default();
            let [u, v, r, s] = bounds(m, dict.req("BBox")?.numbers()?);
            if r <= u || s <= v {
                return Err(Error::Pdf("apariencia sin superficie"));
            }
            let (dx, dy) = ((a - x) / (r - u), (b - y) / (s - v));
            self.state.matrix = self
                .base
                .concat(Matrix([dx, 0., 0., dy, x - dx * u, y - dy * v]));
            let mut items = Dict::new();
            items.insert(b"AP".to_vec(), Value::Ref(id));
            let mut res = page.resources.clone();
            res.insert(b"XObject".to_vec(), Value::Dict(items));
            self.operator(b"Do", &[Value::Name(b"AP".to_vec())], &res)?;
            self.state.matrix = self.base;
        }
        Ok(())
    }
}
