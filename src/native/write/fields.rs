//! Los valores pertenecen al campo. Cada widget conserva su propio rectángulo
//! y sus apariencias de pulsación y de paso del puntero.
#[cfg(feature = "fonts")]
use super::super::Choice;
use super::*;

pub(super) fn form(w: f64, h: f64, resources: Dict) -> Dict {
    dict([
        ("Type", name("XObject")),
        ("Subtype", name("Form")),
        ("BBox", numbers([0., 0., w, h])),
        ("Resources", Value::Dict(resources)),
    ])
}

pub(super) fn appearance(w: f64, h: f64, resources: Dict, rotation: i32) -> Dict {
    let mut d = form(w, h, resources);
    if rotation != 0 {
        put(
            &mut d,
            "Matrix",
            numbers(super::super::interactive::fields::appearance_matrix(w, h, rotation).0),
        );
    }
    d
}

#[cfg(feature = "fonts")]
pub(super) fn text_commands(text: &str, size: f64, x: f64, y: f64) -> Result<Vec<u8>> {
    if text.is_empty() {
        return Ok(vec![]);
    }
    if !text
        .chars()
        .all(super::super::interactive::fields::printable)
    {
        return Err(Error::Unsupported("texto fuera del alfabeto latino"));
    }
    let mut ops = format!("BT /F0 {size} Tf {x} {y} Td ").into_bytes();
    encode::value(
        &mut ops,
        &Value::Bytes(text.chars().map(|c| c as u8).collect()),
    )?;
    ops.extend_from_slice(b" Tj ET\n");
    Ok(ops)
}

impl Revision<'_> {
    pub fn fields(&mut self, cancel: &dyn Fn() -> bool) -> Result<()> {
        let doc = self.document;
        if doc.edits.is_empty() {
            return Ok(());
        }
        for (&key, change) in doc.edits.iter() {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let target = match change {
                Edit::Button { widget, .. } => *widget,
                #[cfg(feature = "fonts")]
                Edit::Text { widget, .. }
                | Edit::Multi { widget, .. }
                | Edit::Rich { widget, .. } => *widget,
            };
            let owner = doc.object(key)?;
            let d = owner.value.dict()?;
            let mut ids = BTreeSet::from([target]);
            if let Some(kids) = d.opt("Kids") {
                let kids = doc.resolve(kids)?;
                if kids.array()?.len() > 65536 {
                    return Err(Error::Limit("controles de campo"));
                }
                for child in kids.array()? {
                    ids.insert(child.id()?);
                }
            }
            let value = match change {
                Edit::Button { name, .. } => Value::Name(name.clone()),
                #[cfg(feature = "fonts")]
                Edit::Text { value, .. } | Edit::Rich { value, .. } => string(value),
                #[cfg(feature = "fonts")]
                Edit::Multi { values, .. } => {
                    Value::Array(values.iter().map(|s| string(s)).collect())
                }
            };
            put(self.update(key)?, "V", value.clone());
            for id in ids {
                if cancel() {
                    return Err(Error::Cancelled);
                }
                let original = doc.object(id)?;
                let widget = original.value.dict()?;
                if widget.req("Subtype")?.name()? != b"Widget" {
                    return Err(Error::Unsupported("hijo de campo sin control"));
                }
                let w = doc.field_widget(Some(id), 0, Matrix::default(), widget)?;
                if w.key != Some(key) || w.field.read_only {
                    return Err(Error::Unsupported("campo compartido incompatible"));
                }
                if id != key && widget.opt("V").is_some() {
                    put(self.update(id)?, "V", value.clone());
                }
                let [x, y, a, b] = w.field.bounds;
                let (width, height) = (a - x, b - y);
                if width <= 0. || height <= 0. {
                    return Err(Error::Pdf("rectángulo del control"));
                }
                let mut ap = if let Some(v) = widget.opt("AP") {
                    doc.resolve(v)?.dict()?.clone()
                } else {
                    Dict::new()
                };
                match change {
                    Edit::Button { .. } => {
                        let state = w.state.as_ref().ok_or(Error::Pdf("estado de botón"))?;
                        // Un flujo único no define los dos estados del botón.
                        let mut normal = match ap.opt("N") {
                            None => Dict::new(),
                            Some(Value::Ref(n)) if doc.object(*n)?.stream.is_some() => Dict::new(),
                            Some(v) => doc.resolve(v)?.dict()?.clone(),
                        };
                        for (label, checked) in
                            [(b"Off".as_slice(), false), (w.on.as_slice(), true)]
                        {
                            if !normal.contains_key(label) {
                                let data = button(
                                    width,
                                    height,
                                    w.field.kind == FieldKind::Radio,
                                    checked,
                                );
                                let appearance =
                                    self.add(form(width, height, Dict::new()), Some(data))?;
                                normal.insert(label.to_vec(), Value::Ref(appearance));
                            }
                        }
                        put(&mut ap, "N", Value::Dict(normal));
                        put(self.update(id)?, "AS", Value::Name(state.clone()));
                    }
                    #[cfg(feature = "fonts")]
                    Edit::Multi {
                        positions, values, ..
                    } => {
                        if w.field.kind != FieldKind::List
                            || w.flags & (1 << 21) == 0
                            || positions
                                .iter()
                                .zip(values)
                                .any(|(&n, v)| w.field.choices.get(n).is_none_or(|c| &c.value != v))
                        {
                            return Err(Error::Unsupported("opciones incompatibles"));
                        }
                        let indices = Value::Array(positions.iter().copied().map(number).collect());
                        put(self.update(key)?, "I", indices.clone());
                        if id != key && widget.opt("I").is_some() {
                            put(self.update(id)?, "I", indices)
                        }
                        let rotation = doc.widget_rotation(widget)?;
                        let (width, height) = if rotation % 180 == 0 {
                            (width, height)
                        } else {
                            (height, width)
                        };
                        let appearance = self.label(
                            width,
                            height,
                            "",
                            rotation,
                            Some((&w.field.choices, positions)),
                        )?;
                        put(&mut ap, "N", Value::Ref(appearance));
                    }
                    #[cfg(feature = "fonts")]
                    Edit::Rich { runs, .. } => {
                        let rich = styled::xhtml(runs);
                        put(self.update(key)?, "RV", string(&rich));
                        if id != key && widget.opt("RV").is_some() {
                            put(self.update(id)?, "RV", string(&rich))
                        }
                        let rotation = doc.widget_rotation(widget)?;
                        let (width, height) = if rotation % 180 == 0 {
                            (width, height)
                        } else {
                            (height, width)
                        };
                        let appearance =
                            self.rich_label(width, height, rotation, runs, w.field.multiline)?;
                        put(&mut ap, "N", Value::Ref(appearance));
                    }
                    #[cfg(feature = "fonts")]
                    Edit::Text { value, .. } => {
                        if w.field.password || (!w.field.multiline && value.contains('\n')) {
                            return Err(Error::Unsupported("apariencia de campo"));
                        }
                        let indices;
                        let mut list = None;
                        let label = if matches!(w.field.kind, FieldKind::List | FieldKind::Combo) {
                            let (pos, choice) = w
                                .field
                                .choices
                                .iter()
                                .enumerate()
                                .find(|(_, c)| &c.value == value)
                                .ok_or(Error::Pdf("opción desconocida"))?;
                            put(self.update(key)?, "I", Value::Array(vec![number(pos)]));
                            if w.field.kind == FieldKind::List {
                                indices = [pos];
                                list = Some((w.field.choices.as_slice(), indices.as_slice()));
                            }
                            &choice.label
                        } else {
                            value
                        };
                        let rotation = doc.widget_rotation(widget)?;
                        let (width, height) = if rotation % 180 == 0 {
                            (width, height)
                        } else {
                            (height, width)
                        };
                        let appearance = self.label(width, height, label, rotation, list)?;
                        put(&mut ap, "N", Value::Ref(appearance));
                    }
                }
                put(self.update(id)?, "AP", Value::Dict(ap));
            }
        }
        let root = doc.index().root;
        let catalog = doc.object(root)?;
        if let Some(ac) = catalog.value.dict()?.opt("AcroForm") {
            let mut form = doc.resolve(ac)?.dict()?.clone();
            if form.opt("NeedAppearances") == Some(&Value::Bool(true))
                && let Some(fields) = form.opt("Fields")
                && self.appearances_ready(fields, cancel)?
            {
                put(&mut form, "NeedAppearances", Value::Bool(false));
                if let Value::Ref(id) = ac {
                    *self.update(*id)? = form;
                } else {
                    put(self.update(root)?, "AcroForm", Value::Dict(form));
                }
            }
        }
        Ok(())
    }

    // La jerarquía original ya se acotó y comprobó en check_source.
    // No ocultar campos sin apariencia que la aplicación aún no ha editado.
    fn appearances_ready(&self, fields: &Value, cancel: &dyn Fn() -> bool) -> Result<bool> {
        let doc = self.document;
        for child in doc.resolve(fields)?.array()? {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let original;
            let v = if let Value::Ref(id) = child
                && let Some(entry) = self.objects.get(id)
            {
                &entry.value
            } else {
                original = doc.resolve(child)?;
                &original
            };
            let field = v.dict()?;
            if let Some(kids) = field.opt("Kids") {
                if !self.appearances_ready(kids, cancel)? {
                    return Ok(false);
                }
            } else if let Some(ap) = field.opt("AP") {
                if doc.resolve(ap)?.dict()?.opt("N").is_none() {
                    return Ok(false);
                }
            } else {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[cfg(feature = "fonts")]
    pub fn font_resources(&mut self) -> Result<Value> {
        Ok(Value::Dict(dict([("F0", Value::Ref(self.font()?))])))
    }

    #[cfg(feature = "fonts")]
    pub(super) fn label(
        &mut self,
        w: f64,
        h: f64,
        label: &str,
        rotation: i32,
        list: Option<(&[Choice], &[usize])>,
    ) -> Result<Id> {
        let line = (w.min(h) * 0.065).min(1.5);
        let mut data = format!("q 0 G 0 g {line} w 0 0 {w} {h} re S\n").into_bytes();
        for row in super::super::interactive::fields::label_rows(w, h, label, list) {
            if let Some([x, y, width, height]) = row.highlight {
                data.extend(
                    format!("q 0.78 0.88 1 rg {x} {y} {width} {height} re f Q\n").as_bytes(),
                );
            }
            data.extend(text_commands(row.text, row.size, row.x, row.baseline)?);
        }
        data.extend_from_slice(b"Q\n");
        let resources = dict([("Font", self.font_resources()?)]);
        self.add(appearance(w, h, resources, rotation), Some(data))
    }
}

pub(super) fn button(w: f64, h: f64, radio: bool, checked: bool) -> Vec<u8> {
    let s = w.min(h);
    let (x, y) = ((w - s) * 0.5, (h - s) * 0.5);
    let width = (s * 0.065).min(1.5) / s;
    let mut ops = format!("q {s} 0 0 {s} {x} {y} cm 0 G 0 g {width} w\n");
    if radio {
        for (r, paint) in [(0.45, "S"), (0.25, "f")] {
            if !checked && paint == "f" {
                break;
            }
            for i in 0..48 {
                let (sin, cos) = (f64::from(i) * std::f64::consts::TAU / 48.).sin_cos();
                ops += &format!(
                    "{} {} {}\n",
                    0.5 + r * cos,
                    0.5 + r * sin,
                    if i == 0 { "m" } else { "l" }
                );
            }
            ops += &format!("h {paint}\n");
        }
    } else {
        ops += "0.05 0.05 0.9 0.9 re S\n";
        if checked {
            ops += "0.1 w 0.2 0.5 m 0.4 0.25 l 0.82 0.8 l S\n";
        }
    }
    ops += "Q\n";
    ops.into_bytes()
}
