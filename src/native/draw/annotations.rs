use super::super::interactive::{bounds, visible};
use super::super::{FieldKind, FormField};
use super::*;

impl Draw<'_> {
    pub(super) fn annotations(&mut self, page: &Page) -> Result<()> {
        let annotations = match self.doc.annotation_values(page) {
            Ok(list) => list,
            Err(e) => return self.forgive(Err(e)),
        };
        if annotations.is_empty() {
            return Ok(());
        }
        let need = match self.needs_appearances() {
            Err(Error::Pdf(_)) if self.tolerant() => false,
            need => need?,
        };
        let base = self.base;
        let saved = self.state.clone();
        for (i, value) in annotations.iter().enumerate() {
            self.base = base;
            self.state.matrix = base;
            // Una entrada nula o sin posición no tiene apariencia pintable.
            // Conservar los índices originales para los campos posteriores.
            let Value::Dict(d) = value else { continue };
            let clip = self.canvas.snapshot_clip();
            let drawn = self.annotation(page, i, d, need);
            if drawn.is_err() {
                self.forgive(drawn)?;
                self.canvas.restore_clip(clip)?;
                self.state = saved.clone();
                self.path.clear();
            }
        }
        self.base = base;
        self.state.matrix = base;
        Ok(())
    }
    fn needs_appearances(&self) -> Result<bool> {
        let root = self.doc.object(self.doc.index().root)?.value;
        let Some(form) = root.dict()?.opt("AcroForm") else {
            return Ok(false);
        };
        let form = self.doc.resolve(form)?;
        Ok(form.dict()?.opt("NeedAppearances") == Some(&Value::Bool(true)))
    }
    fn annotation(&mut self, page: &Page, i: usize, d: &Dict, need: bool) -> Result<()> {
        let base = self.base;
        let Some(rect) = d.opt("Rect") else {
            return Ok(());
        };
        if !visible(d)? || !self.doc.object_visible(d)? {
            return Ok(());
        }
        let [x, y, a, b] = bounds(Matrix::default(), self.doc.resolve(rect)?.numbers()?);
        if x >= a || y >= b {
            return Ok(());
        }
        // NoRotate conserva la esquina superior izquierda en el espacio de dispositivo.
        if d.opt("F").map(Value::uint).transpose()?.unwrap_or(0) & 16 != 0 {
            let [u, v] = base.map([x, b]);
            let scale = base.0[0].hypot(base.0[1]);
            self.base = Matrix([scale, 0., 0., -scale, u - scale * x, v + scale * b]);
            self.state.matrix = self.base;
        }
        let is_widget = d.opt("Subtype").and_then(|v| v.name().ok()) == Some(b"Widget");
        let mut widget =
            if is_widget && (need || d.opt("AP").is_none() || !self.doc.edits.is_empty()) {
                Some(self.doc.widget(page, i, d)?)
            } else {
                None
            };
        if let Some(w) = &widget
            && (d.opt("AP").is_none()
                || ((w.edited || need)
                    && matches!(
                        w.field.kind,
                        FieldKind::Text | FieldKind::Combo | FieldKind::List
                    )))
        {
            self.widget_preview(&w.field, [x, y, a, b], d)?;
            return Ok(());
        }
        let Some(ap) = d.opt("AP") else {
            let Some(subtype) = d.opt("Subtype") else {
                return Ok(());
            };
            match subtype.name()? {
                b"Text" => {
                    // La nota emergente no tiene una apariencia obligatoria.
                    // Solo se pinta su icono, nunca el comentario almacenado.
                    let ink = match d.opt("C") {
                        Some(v) => {
                            let v = self.doc.resolve(v)?;
                            match v.array()? {
                                [] => [1., 0.9, 0.3].map(channel),
                                c => color::device(c)?,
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
                    return Ok(());
                }
                kind => self.markup(kind, d, [x, y, a, b])?,
            }
            return Ok(());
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
                return Ok(());
            }
            normal.id()?
        } else {
            let states = self.doc.resolve(normal)?;
            // Solo la elección entre apariencias necesita el valor del
            // campo. Un flujo normal único se pinta sin recorrer padres.
            if is_widget && widget.is_none() && d.opt("AS").is_none() {
                widget = Some(self.doc.widget(page, i, d)?);
            }
            let name = if let Some(state) = widget.as_ref().and_then(|w| w.state.as_deref()) {
                state
            } else {
                let Some(state) = d.opt("AS") else {
                    return Ok(());
                };
                state.name()?
            };
            let Some(Value::Ref(id)) = states.dict()?.get(name) else {
                if let Some(w) = &widget
                    && matches!(w.field.kind, FieldKind::Checkbox | FieldKind::Radio)
                {
                    self.widget_preview(&w.field, [x, y, a, b], d)?;
                    return Ok(());
                }
                return Ok(());
            };
            *id
        };
        let form = self.doc.object(id)?;
        let dict = form.value.dict()?;
        if self.doc.preview() && (form.stream.is_none() || dict.opt("BBox").is_none()) {
            if is_widget && widget.is_none() {
                widget = Some(self.doc.widget(page, i, d)?);
            }
            if let Some(w) = &widget {
                self.widget_preview(&w.field, [x, y, a, b], d)?;
            }
            return Ok(());
        }
        let m = dict
            .opt("Matrix")
            .map(Value::numbers)
            .transpose()?
            .map(Matrix)
            .unwrap_or_default();
        let bbox = dict.req("BBox")?.rectangle()?;
        // Una apariencia recortada a una caja vacía no pinta nada.
        // La anotación sigue disponible para consultar su destino.
        if bbox[0] == bbox[2] || bbox[1] == bbox[3] {
            return Ok(());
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
        Ok(())
    }

    // Apariencia local para controles sin /AP y campos de texto modificados.
    // Los datos de usuario siempre se pasan como valores, nunca como operadores.
    fn widget_preview(
        &mut self,
        field: &FormField,
        [x, y, a, b]: [f64; 4],
        widget: &Dict,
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
        // En MK la ausencia de BC (o un array vacío) significa borde
        // transparente. El valor y la marca del control siguen visibles.
        // La vista editable conserva el marco de las apariencias que
        // genera el escritor, también al cambiar y deshacer un valor.
        let mut border = !self.doc.preview();
        self.state.stroke = [0.; 3];
        self.state.fill = [0.; 3];
        if field.kind != FieldKind::Unknown
            && let Some(mk) = widget.opt("MK")
        {
            let appearance = self.doc.resolve(mk)?;
            for key in ["BG", "BC"] {
                if let Some(ink) = appearance.dict()?.opt(key) {
                    let ink = self.doc.resolve(ink)?;
                    if !ink.array()?.is_empty() {
                        let ink = color::device(ink.array()?)?;
                        if key == "BG" {
                            self.path.rect(self.base, rect)?;
                            self.canvas.fill_ink(&self.path, ink, false)?;
                            self.path.clear();
                        } else {
                            self.state.stroke = ink;
                            border = true;
                        }
                    }
                }
            }
        }
        self.state.width = (w.min(h) * 0.065).min(1.5);
        if border
            && self.doc.preview()
            && let Some(bs) = widget.opt("BS")
        {
            let style = self.doc.resolve(bs)?;
            if let Some(width) = style.dict()?.opt("W") {
                self.state.width = self.doc.resolve(width)?.number()?;
                border = self.state.width > 0.;
            }
        }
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
                    if border {
                        circle(&mut self.path, 0.45)?;
                        self.stroke()?;
                        self.path.clear();
                    }
                    if field.checked {
                        circle(&mut self.path, 0.25)?;
                        self.canvas.fill(&self.path, [0; 3], false)?;
                    }
                } else {
                    if border {
                        self.path.rect(m, [0.05, 0.05, 0.9, 0.9])?;
                        self.stroke()?;
                        self.path.clear();
                    }
                    if field.checked {
                        self.state.width = side * 0.1;
                        self.path.begin(m.map([0.2, 0.5]))?;
                        self.path.line(m.map([0.4, 0.25]))?;
                        self.path.line(m.map([0.82, 0.8]))?;
                        self.stroke()?;
                    }
                }
            }
            // Sin `fonts` el brazo se queda en el borde, y Clippy pide unirlo a la condición.
            #[cfg_attr(not(feature = "fonts"), allow(clippy::collapsible_match))]
            FieldKind::Text | FieldKind::Combo | FieldKind::List if !field.password => {
                if border {
                    self.path.rect(self.base, rect)?;
                    self.stroke()?;
                    self.path.clear();
                }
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
                    let rotation = self.doc.widget_rotation(widget)?;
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
        let res = markup::label_font();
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
