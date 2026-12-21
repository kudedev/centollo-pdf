use super::*;
use crate::native::write::fields;

fn properties(d: &mut Dict, info: &FieldOptions, flags: usize) {
    put(d, "T", string(&info.name));
    if let Some(text) = &info.tooltip {
        put(d, "TU", string(text));
    } else {
        d.remove(b"TU".as_slice());
    }
    put(
        d,
        "Ff",
        number((flags & !3) | usize::from(info.read_only) | (usize::from(info.required) << 1)),
    );
}

fn widget(page: &Page, rect: Rect) -> Result<Dict> {
    let mut d = dict([
        ("Type", name("Annot")),
        ("Subtype", name("Widget")),
        ("Rect", numbers(rect_pdf(page, rect)?)),
        ("F", number(4)),
        ("P", Value::Ref(page.id)),
    ]);
    if page.rotation != 0 {
        put(
            &mut d,
            "MK",
            Value::Dict(dict([("R", number(page.rotation as usize))])),
        );
    }
    Ok(d)
}

#[cfg(feature = "fonts")]
fn resources(rev: &mut Revision, form: &mut Dict) -> Result<Value> {
    let doc = rev.document;
    let mut dr = form
        .opt("DR")
        .map(|v| Ok::<_, Error>(doc.resolve(v)?.dict()?.clone()))
        .transpose()?
        .unwrap_or_default();
    let mut fonts = dr
        .opt("Font")
        .map(|v| Ok::<_, Error>(doc.resolve(v)?.dict()?.clone()))
        .transpose()?
        .unwrap_or_default();
    let mut idx = 0;
    let key = loop {
        let k = format!("CenF{idx}");
        if fonts.opt(&k).is_none() {
            break k;
        }
        idx += 1;
    };
    put(&mut fonts, &key, Value::Ref(rev.font()?));
    put(&mut dr, "Font", Value::Dict(fonts));
    put(form, "DR", Value::Dict(dr));
    let da = string(&format!("/{key} 0 Tf 0 g"));
    if form.opt("DA").is_none() {
        put(form, "DA", da.clone());
    }
    Ok(da)
}

impl Revision<'_> {
    fn button_control(
        &mut self,
        page: &Page,
        rect: Rect,
        on: &str,
        checked: bool,
        radio: bool,
    ) -> Result<Dict> {
        let mut d = widget(page, rect)?;
        let w = rect[2] / page.unit;
        let h = rect[3] / page.unit;
        let mut states = Dict::new();
        for (key, marked) in [("Off", false), (on, true)] {
            let ap = fields::appearance(w, h, Dict::new(), page.rotation);
            let id = self.add(ap, Some(fields::button(w, h, radio, marked)))?;
            put(&mut states, key, Value::Ref(id));
        }
        put(
            &mut d,
            "AP",
            Value::Dict(dict([("N", Value::Dict(states))])),
        );
        put(&mut d, "AS", name(if checked { on } else { "Off" }));
        Ok(d)
    }

    fn add_control(
        &mut self,
        page: &Page,
        info: &FieldOptions,
        control: &Control,
        annotations: &mut Vec<Value>,
        _da: Option<&Value>,
    ) -> Result<Id> {
        let (mut d, flags) = match control {
            Control::Checkbox { checked, rect } => {
                let mut d = self.button_control(page, *rect, "Yes", *checked, false)?;
                put(&mut d, "FT", name("Btn"));
                put(&mut d, "V", name(if *checked { "Yes" } else { "Off" }));
                (d, 0)
            }
            Control::Radio { buttons, selected } => {
                let group = self.reserve()?;
                let mut children = Vec::new();
                for (i, (rect, on)) in buttons.iter().enumerate() {
                    let mut d = self.button_control(page, *rect, on, *selected == Some(i), true)?;
                    put(&mut d, "Parent", Value::Ref(group));
                    children.push(Value::Ref(self.add(d, None)?));
                }
                annotations.extend_from_slice(&children);
                let state = name(selected.map_or("Off", |n| buttons[n].1.as_str()));
                let mut d = dict([
                    ("FT", name("Btn")),
                    ("V", state.clone()),
                    ("DV", state),
                    ("Kids", Value::Array(children)),
                ]);
                properties(&mut d, info, 1 << 15);
                self.store(group, Value::Dict(d))?;
                return Ok(group);
            }
            #[cfg(feature = "fonts")]
            Control::Text {
                rect,
                value,
                max_length,
            } => {
                let mut d = widget(page, *rect)?;
                put(&mut d, "FT", name("Tx"));
                put(&mut d, "V", string(value));
                if let Some(max) = max_length {
                    put(&mut d, "MaxLen", number(*max));
                }
                let id = self.label(
                    rect[2] / page.unit,
                    rect[3] / page.unit,
                    value,
                    page.rotation,
                    None,
                )?;
                put(&mut d, "AP", Value::Dict(dict([("N", Value::Ref(id))])));
                (d, 0)
            }
            #[cfg(feature = "fonts")]
            Control::Choice {
                rect,
                choices,
                selected,
                dropdown,
            } => {
                let mut d = widget(page, *rect)?;
                let opts = choices
                    .iter()
                    .map(|c| Value::Array(vec![string(&c.value), string(&c.label)]))
                    .collect();
                let picked = &choices[*selected];
                put(&mut d, "FT", name("Ch"));
                put(&mut d, "Opt", Value::Array(opts));
                put(&mut d, "V", string(&picked.value));
                put(&mut d, "I", Value::Array(vec![number(*selected)]));
                let list =
                    (!dropdown).then_some((choices.as_slice(), std::slice::from_ref(selected)));
                let id = self.label(
                    rect[2] / page.unit,
                    rect[3] / page.unit,
                    &picked.label,
                    page.rotation,
                    list,
                )?;
                put(&mut d, "AP", Value::Dict(dict([("N", Value::Ref(id))])));
                (d, if *dropdown { 1 << 17 } else { 0 })
            }
        };
        #[cfg(feature = "fonts")]
        if matches!(control, Control::Text { .. } | Control::Choice { .. }) {
            put(
                &mut d,
                "DA",
                _da.ok_or(Error::Pdf("fuente del formulario"))?.clone(),
            );
        }
        let value = d.req("V")?.clone();
        put(&mut d, "DV", value);
        properties(&mut d, info, flags);
        let id = self.add(d, None)?;
        annotations.push(Value::Ref(id));
        Ok(id)
    }

    pub(in crate::native::write) fn design(
        &mut self,
        changes: &[Change],
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        let edits: Vec<_> = changes
            .iter()
            .filter_map(|c| {
                if let Change::Design(op) = c {
                    Some(op)
                } else {
                    None
                }
            })
            .collect();
        if edits.is_empty() {
            return Ok(());
        }
        let doc = self.document;
        let root = doc.0.index.root;
        let ac = self.update(root)?.opt("AcroForm").cloned();
        let mut form = match ac.as_ref() {
            Some(Value::Ref(id)) => self.update(*id)?.clone(),
            Some(v) => v.dict()?.clone(),
            None => Dict::new(),
        };
        let mut fields = roots(doc)?;
        let mut remove = BTreeSet::new();
        let mut pages = BTreeMap::<usize, Vec<&Design>>::new();
        for op in &edits {
            match op {
                Design::Remove { page, owner, .. } => {
                    remove.insert(*owner);
                    pages.entry(*page).or_default().push(op);
                }
                Design::Add { page, .. } => pages.entry(*page).or_default().push(op),
                _ => {}
            }
        }
        fields.retain(|v| !matches!(v,Value::Ref(id) if remove.contains(id)));
        for op in edits {
            if cancel() {
                return Err(Error::Cancelled);
            }
            match op {
                Design::Update(key, props, flags) if !remove.contains(key) => {
                    properties(self.update(*key)?, props, *flags)
                }
                Design::Position(key, id, rect) if !remove.contains(key) => {
                    put(self.update(*id)?, "Rect", numbers(*rect))
                }
                _ => {}
            }
        }
        #[cfg(feature = "fonts")]
        let mut da = None;
        #[cfg(not(feature = "fonts"))]
        let da: Option<Value> = None;
        for (n, ops) in pages {
            let page = doc.page(n)?;
            let mut annotations = match self.update(page.id)?.opt("Annots") {
                Some(v) => doc.resolve(v)?.array()?.to_vec(),
                None => vec![],
            };
            let mut deleted = BTreeSet::new();
            for op in ops {
                if cancel() {
                    return Err(Error::Cancelled);
                }
                match op {
                    Design::Remove { widgets, .. } => deleted.extend(widgets.iter().copied()),
                    Design::Add {
                        options, control, ..
                    } => {
                        #[cfg(feature = "fonts")]
                        if da.is_none()
                            && matches!(control, Control::Text { .. } | Control::Choice { .. })
                        {
                            da = Some(resources(self, &mut form)?);
                        }
                        let id = self.add_control(
                            &page,
                            options,
                            control,
                            &mut annotations,
                            da.as_ref(),
                        )?;
                        fields.push(Value::Ref(id));
                    }
                    _ => unreachable!(),
                }
            }
            annotations.retain(|v| !matches!(v,Value::Ref(id) if deleted.contains(id)));
            if annotations.len() > 65536 || fields.len() > 65536 {
                return Err(Error::Limit("controles de formulario"));
            }
            put(self.update(page.id)?, "Annots", Value::Array(annotations));
            self.pages.insert(n);
        }
        put(&mut form, "Fields", Value::Array(fields));
        if let Some(Value::Ref(id)) = ac {
            *self.update(id)? = form;
        } else {
            put(self.update(root)?, "AcroForm", Value::Dict(form));
        }
        Ok(())
    }
}
