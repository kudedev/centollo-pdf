use super::super::interactive::{bounds, visible};
use super::super::{FieldKind, FormField};
use super::*;

impl Draw<'_> {
    pub(super) fn annotations(&mut self, page: &Page) -> Result<()> {
        for (i, value) in self.doc.annotation_values(page)?.into_iter().enumerate() {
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
            let widget = if d.opt("Subtype").and_then(|v| v.name().ok()) == Some(b"Widget")
                && (d.opt("AP").is_none() || d.opt("AS").is_none() || !self.doc.3.is_empty())
            {
                Some(self.doc.widget(page, i, d)?)
            } else {
                None
            };
            if let Some(w) = &widget
                && (d.opt("AP").is_none()
                    || (w.edited
                        && matches!(
                            w.field.kind,
                            FieldKind::Text | FieldKind::Combo | FieldKind::List
                        )))
            {
                self.widget_preview(&w.field, [x, y, a, b], d)?;
                continue;
            }
            let Some(ap) = d.opt("AP") else {
                match d.req("Subtype")?.name()? {
                    b"Text" => {
                        // La nota emergente no tiene una apariencia obligatoria.
                        // Solo se pinta su icono, nunca el comentario almacenado.
                        let ink = match d.opt("C") {
                            Some(v) => {
                                let v = self.doc.resolve(v)?;
                                match v.array()? {
                                    [] => [1., 0.9, 0.3].map(channel),
                                    c => color(c)?,
                                }
                            }
                            None => [1., 0.9, 0.3].map(channel),
                        };
                        let m = self.base.concat(Matrix([a - x, 0., 0., b - y, x, y]));
                        self.path.clear();
                        self.path.rect(m, [0., 0., 1., 1.])?;
                        self.canvas.fill_ink(&self.path, ink, false)?;
                        self.path.clear();
                        let pen = if ink.iter().sum::<f32>() > 382.5 {
                            0
                        } else {
                            255
                        };
                        for y in [0.26, 0.46, 0.66] {
                            self.path.rect(m, [0.18, y, 0.64, 0.08])?;
                        }
                        self.canvas.fill(&self.path, [pen; 3], false)?;
                        self.path.clear();
                        continue;
                    }
                    b"Link" => {}
                    _ => return Err(Error::Unsupported("anotación sin apariencia")),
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
                    // Algunos productores escriben [] para un enlace sin borde.
                    match self.doc.resolve(v)?.array()? {
                        [] => 0.,
                        [_, _, width, ..] => self.doc.resolve(width)?.number()?,
                        _ => return Err(Error::Pdf("Border")),
                    }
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
                if let Some(w) = &widget
                    && w.edited
                {
                    self.widget_preview(&w.field, [x, y, a, b], d)?;
                    continue;
                }
                normal.id()?
            } else {
                let states = self.doc.resolve(normal)?;
                let name = if let Some(state) = widget.as_ref().and_then(|w| w.state.as_deref()) {
                    state
                } else {
                    d.req("AS")?.name()?
                };
                let Some(state) = states.dict()?.get(name) else {
                    if let Some(w) = &widget
                        && matches!(w.field.kind, FieldKind::Checkbox | FieldKind::Radio)
                    {
                        self.widget_preview(&w.field, [x, y, a, b], d)?;
                        continue;
                    }
                    return Err(Error::Pdf("apariencia de anotación"));
                };
                state.id()?
            };
            let form = self.doc.object(id)?;
            let dict = form.value.dict()?;
            let m = dict
                .opt("Matrix")
                .map(Value::numbers)
                .transpose()?
                .map(Matrix)
                .unwrap_or_default();
            let bbox = dict.req("BBox")?.numbers()?;
            // Una apariencia recortada a una caja vacía no pinta nada.
            // La anotación sigue disponible para consultar su destino.
            if bbox[0] == bbox[2] || bbox[1] == bbox[3] {
                continue;
            }
            let [u, v, r, s] = bounds(m, bbox);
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

    // Apariencia local para controles sin /AP y campos de texto modificados.
    // Los datos de usuario siempre se pasan como valores, nunca como operadores.
    fn widget_preview(
        &mut self,
        field: &FormField,
        [x, y, a, b]: [f64; 4],
        _widget: &Dict,
    ) -> Result<()> {
        let w = a - x;
        let h = b - y;
        let rect = [x, y, w, h];
        let saved = self.state.clone();
        let clip = self.canvas.save_clip();
        self.path.clear();
        self.path.rect(self.base, rect)?;
        self.canvas.clip(&self.path, false)?;
        self.path.clear();
        self.state.stroke = [0.; 3];
        self.state.fill = [0.; 3];
        self.state.width = (w.min(h) * 0.065).min(1.5);
        match field.kind {
            FieldKind::Checkbox | FieldKind::Radio => {
                let side = w.min(h);
                let m = self.base.concat(Matrix([
                    side,
                    0.,
                    0.,
                    side,
                    x + (w - side) / 2.,
                    y + (h - side) / 2.,
                ]));
                if field.kind == FieldKind::Radio {
                    let circle = |p: &mut Path, r: f64| -> Result<()> {
                        p.begin(m.map([0.5 + r, 0.5]))?;
                        for i in 1..=48 {
                            let (sin, cos) = (f64::from(i) * std::f64::consts::TAU / 48.).sin_cos();
                            p.line(m.map([0.5 + r * cos, 0.5 + r * sin]))?;
                        }
                        p.close()?;
                        Ok(())
                    };
                    circle(&mut self.path, 0.45)?;
                    self.stroke()?;
                    self.path.clear();
                    if field.checked {
                        circle(&mut self.path, 0.25)?;
                        self.canvas.fill(&self.path, [0; 3], false)?;
                    }
                } else {
                    self.path.rect(m, [0.05, 0.05, 0.9, 0.9])?;
                    self.stroke()?;
                    self.path.clear();
                    if field.checked {
                        self.state.width = side * 0.1;
                        self.path.begin(m.map([0.2, 0.5]))?;
                        self.path.line(m.map([0.4, 0.25]))?;
                        self.path.line(m.map([0.82, 0.8]))?;
                        self.stroke()?;
                    }
                }
            }
            FieldKind::Text | FieldKind::Combo | FieldKind::List if !field.password => {
                self.path.rect(self.base, rect)?;
                self.stroke()?;
                self.path.clear();
                #[cfg(feature = "fonts")]
                if let Some(value) = field.values.first() {
                    use super::super::interactive::fields::{appearance_matrix, label_rows};
                    let choice = field.choices.iter().position(|c| c.value == *value);
                    let label = choice.map_or(value, |n| &field.choices[n].label);
                    let positions: Vec<_> = if field.kind == FieldKind::List {
                        let selected: std::collections::BTreeSet<_> = field.values.iter().collect();
                        field
                            .choices
                            .iter()
                            .enumerate()
                            .filter_map(|(i, c)| selected.contains(&c.value).then_some(i))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let list = (field.kind == FieldKind::List)
                        .then_some((field.choices.as_slice(), positions.as_slice()));
                    let rotation = self.doc.widget_rotation(_widget)?;
                    let (w, h) = if rotation % 180 == 0 { (w, h) } else { (h, w) };
                    self.state.matrix = self
                        .base
                        .concat(Matrix([1., 0., 0., 1., x, y]))
                        .concat(appearance_matrix(w, h, rotation));
                    for row in label_rows(w, h, label, list) {
                        if let Some(bg) = row.highlight {
                            self.path.rect(self.state.matrix, bg)?;
                            self.canvas.fill_ink(
                                &self.path,
                                [0.78, 0.88, 1.].map(channel),
                                false,
                            )?;
                            self.path.clear();
                        }
                        if !row.text.is_empty() {
                            self.widget_label(&row)?;
                        }
                    }
                }
            }
            _ => {}
        }
        self.path.clear();
        self.state = saved;
        self.canvas.restore_clip(clip)?;
        self.canvas.set_composite(self.state.composite.clone())?;
        Ok(())
    }

    #[cfg(feature = "fonts")]
    fn widget_label(
        &mut self,
        row: &super::super::interactive::fields::LabelRow<'_>,
    ) -> Result<()> {
        let font = Dict::from([
            (b"Type".to_vec(), Value::Name(b"Font".to_vec())),
            (b"Subtype".to_vec(), Value::Name(b"Type1".to_vec())),
            (b"BaseFont".to_vec(), Value::Name(b"Helvetica".to_vec())),
            (
                b"Encoding".to_vec(),
                Value::Name(b"WinAnsiEncoding".to_vec()),
            ),
        ]);
        let fonts = Dict::from([(b"Label".to_vec(), Value::Dict(font))]);
        let res = Dict::from([(b"Font".to_vec(), Value::Dict(fonts))]);
        let letters: Vec<_> = row.text.chars().map(|c| c as u8).collect();
        self.operator(b"BT", &[], &res)?;
        self.operator(
            b"Tf",
            &[Value::Name(b"Label".to_vec()), Value::Num(row.size)],
            &res,
        )?;
        self.operator(b"Td", &[Value::Num(row.x), Value::Num(row.baseline)], &res)?;
        self.operator(b"Tj", &[Value::Bytes(letters)], &res)?;
        self.operator(b"ET", &[], &res)
    }
}
