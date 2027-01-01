//! Campos AcroForm por página. Se conservan el documento original y sus apariencias.
//! Cada cambio crea una vista con valores propios. No se interpretan acciones.
use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Checkbox,
    Radio,
    PushButton,
    List,
    Combo,
    Signature,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// Tramo de texto enriquecido de un campo. Es público en `write`.
#[cfg(all(feature = "fonts", feature = "write"))]
#[derive(Clone, Debug, Default)]
pub struct RichRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    /// Índice en Document::annotations para esta página, desde cero.
    pub annotation: usize,
    pub name: String,
    pub kind: FieldKind,
    pub bounds: [f64; 4],
    pub visible: bool,
    pub read_only: bool,
    pub required: bool,
    pub password: bool,
    pub multiline: bool,
    pub multi_select: bool,
    pub rich_text: bool,
    pub max_length: Option<usize>,
    /// Valores de exportación. Se omiten contraseñas y contenidos de firma.
    pub values: Vec<String>,
    pub choices: Vec<Choice>,
    pub checked: bool,
}

#[derive(Clone)]
pub(crate) enum Edit {
    #[cfg(all(feature = "fonts", feature = "write"))]
    Multi {
        widget: Id,
        positions: Vec<usize>,
        values: Vec<String>,
    },
    #[cfg(all(feature = "fonts", feature = "write"))]
    Rich {
        widget: Id,
        value: String,
        runs: Vec<RichRun>,
    },
    Button {
        widget: Id,
        name: Vec<u8>,
    },
    #[cfg(feature = "fonts")]
    Text {
        value: String,
        #[cfg(feature = "write")]
        widget: Id,
    },
}

pub(crate) struct Widget {
    pub field: FormField,
    pub state: Option<Vec<u8>>,
    pub edited: bool,
    pub(crate) key: Option<Id>,
    pub(crate) flags: usize,
    pub(crate) on: Vec<u8>,
}

/// Lo que un control recibe de su cadena de padres.
struct Lineage {
    /// Atributos del campo: los del control o, si no, los del padre más
    /// cercano que los tenga.
    props: Dict,
    /// Nombre completo, de la raíz al control.
    name: String,
    /// El campo que guarda el valor: el control o, si no tiene nombre, su padre.
    key: Option<Id>,
}

fn kind(ty: &[u8], flags: usize) -> FieldKind {
    match ty {
        b"Tx" => FieldKind::Text,
        b"Btn" if flags & (1 << 16) != 0 => FieldKind::PushButton,
        b"Btn" if flags & (1 << 15) != 0 => FieldKind::Radio,
        b"Btn" => FieldKind::Checkbox,
        b"Ch" if flags & (1 << 17) != 0 => FieldKind::Combo,
        b"Ch" => FieldKind::List,
        b"Sig" => FieldKind::Signature,
        _ => FieldKind::Unknown,
    }
}

impl Document {
    /// Widgets AcroForm de la página en orden de anotación, incluidos los ocultos.
    pub fn form_fields(&self, n: usize) -> Result<Vec<FormField>> {
        let page = self.page(n)?;
        if page.annotations.len() > 65536 {
            return Err(Error::Limit("anotaciones"));
        }
        let mut fields = Vec::new();
        let mut budget = limits::FIELDS;
        for (i, item) in page.annotations.iter().enumerate() {
            let v = self.resolve(item)?;
            let d = v.dict()?;
            if d.req("Subtype")?.name()? == b"Widget" {
                let field = self.widget(&page, i, d)?.field;
                let size = field.name.len()
                    + field.values.iter().map(|s| s.len() + 24).sum::<usize>()
                    + field
                        .choices
                        .iter()
                        .map(|c| c.label.len() + c.value.len() + 48)
                        .sum::<usize>();
                budget = budget
                    .checked_sub(size)
                    .ok_or(Error::Limit("valores del formulario"))?;
                fields.push(field)
            }
        }
        Ok(fields)
    }

    fn on_name(&self, d: &Dict) -> Result<Vec<u8>> {
        if let Some(ap) = d.opt("AP") {
            let ap = self.resolve(ap)?;
            if let Some(normal) = ap.dict()?.opt("N") {
                if let Value::Ref(id) = normal
                    && self.object(*id)?.stream.is_some()
                {
                    return Ok(b"Yes".to_vec());
                }
                let states = self.resolve(normal)?;
                if let Some(name) = states.dict()?.keys().find(|k| k.as_slice() != b"Off") {
                    return Ok(name.clone());
                }
            }
        }
        Ok(b"Yes".to_vec())
    }

    pub(crate) fn widget(&self, page: &Page, index: usize, d: &Dict) -> Result<Widget> {
        self.field_widget(page.annotations[index].id().ok(), index, page.matrix, d)
    }

    /// Sube por los padres de un control. Los atributos heredados se resuelven
    /// desde la hoja. Los nombres se componen desde la raíz y cada cadena de
    /// padres tiene un límite propio.
    fn lineage(&self, id: Option<Id>, d: &Dict) -> Result<Lineage> {
        let mut props = Dict::new();
        let mut names = Vec::new();
        let mut seen = BTreeSet::new();
        let mut key = id;
        let mut current = d;
        let mut parent;
        loop {
            if let Some(v) = current.opt("T") {
                names.push(string(&self.resolve(v)?)?);
            }
            for attr in ["FT", "Ff", "V", "MaxLen", "Opt"] {
                if props.opt(attr).is_none()
                    && let Some(v) = current.opt(attr)
                {
                    props.insert(attr.as_bytes().to_vec(), v.clone());
                }
            }
            let Some(v) = current.opt("Parent") else {
                break;
            };
            let pid = v.id()?;
            if !seen.insert(pid) {
                return Err(Error::Pdf("ciclo de campos"));
            }
            if seen.len() > 32 {
                return Err(Error::Limit("jerarquía del formulario"));
            }
            if seen.len() == 1 && d.opt("T").is_none() {
                key = Some(pid);
            }
            parent = self.object(pid)?;
            current = parent.value.dict()?;
        }
        names.reverse();
        Ok(Lineage {
            props,
            name: names.join("."),
            key,
        })
    }

    /// Un atributo del campo, resuelto. El valor puede estar en un flujo.
    fn inherited(&self, props: &Dict, k: &str) -> Result<Option<Value>> {
        props
            .opt(k)
            .map(|v| {
                if k == "V"
                    && let Value::Ref(id) = v
                {
                    let object = self.object(*id)?;
                    if object.stream.is_some() {
                        let stream = self.stream(*id, &object, "texto del campo")?;
                        let max = self.options().surface_bytes.min(limits::FIELDS);
                        return Ok(Value::Bytes(crate::native::filters::decode(
                            object.value.dict()?,
                            &stream,
                            max,
                        )?));
                    }
                }
                self.resolve(v)
            })
            .transpose()
    }

    /// Las opciones de una lista o de un desplegable: el valor que se exporta
    /// y la etiqueta que se muestra, que son el mismo si la opción es un texto.
    fn choices(&self, opts: &Value) -> Result<Vec<Choice>> {
        let mut choices = Vec::new();
        let opts = opts.array()?;
        if opts.len() > 16384 {
            return Err(Error::Limit("opciones del formulario"));
        }
        for v in opts {
            let v = self.resolve(v)?;
            let (value, label) = match &v {
                Value::Array(a) if a.len() == 2 => (
                    string(&self.resolve(&a[0])?)?,
                    string(&self.resolve(&a[1])?)?,
                ),
                v => {
                    let s = string(v)?;
                    (s.clone(), s)
                }
            };
            choices.push(Choice { value, label });
        }
        Ok(choices)
    }

    /// Los valores que el documento guarda del campo. En un botón sin estado
    /// de apariencia, el valor dice además si el control es el elegido.
    fn stored(
        &self,
        value: &Value,
        button: bool,
        on: &[u8],
        state: &mut Option<Vec<u8>>,
    ) -> Result<Vec<String>> {
        let mut values = Vec::new();
        match value {
            Value::Null => {}
            Value::Array(a) => {
                if a.len() > 16384 {
                    return Err(Error::Limit("valores del formulario"));
                }
                for v in a {
                    values.push(string(&self.resolve(v)?)?);
                }
            }
            Value::Name(name) if button => {
                if state.is_none() {
                    *state = Some(if name == on {
                        on.to_vec()
                    } else {
                        b"Off".to_vec()
                    });
                }
                values.push(string(value)?);
            }
            _ => values.push(string(value)?),
        }
        Ok(values)
    }

    pub(crate) fn field_widget(
        &self,
        id: Option<Id>,
        index: usize,
        matrix: Matrix,
        d: &Dict,
    ) -> Result<Widget> {
        let line = self.lineage(id, d)?;
        let get = |k| self.inherited(&line.props, k);
        let flags = get("Ff")?
            .as_ref()
            .map(Value::uint)
            .transpose()?
            .unwrap_or(0);
        let kind = kind(
            get("FT")?
                .as_ref()
                .map(Value::name)
                .transpose()?
                .unwrap_or_default(),
            flags,
        );
        let password = kind == FieldKind::Text && flags & (1 << 13) != 0;
        let can_copy = self.access().is_none_or(|a| a.copy);
        let mut choices = Vec::new();
        if can_copy
            && matches!(kind, FieldKind::List | FieldKind::Combo)
            && let Some(opts) = get("Opt")?
        {
            choices = self.choices(&opts)?;
        }
        let edit = line.key.and_then(|key| self.edits.get(&key));
        let button = matches!(kind, FieldKind::Checkbox | FieldKind::Radio);
        let on = if !button {
            Vec::new()
        } else if d.opt("AP").is_none()
            && let Some(Value::Name(name)) = get("V")?
            && name != b"Off"
        {
            name
        } else {
            self.on_name(d)?
        };
        let mut state = d
            .opt("AS")
            .map(|v| {
                self.resolve(v)?
                    .name()
                    .map(|s| s.to_vec())
                    .map_err(Error::from)
            })
            .transpose()?;
        let mut values = Vec::new();
        match edit {
            Some(Edit::Button { widget, name }) => {
                let group = kind != FieldKind::Radio || flags & (1 << 25) != 0;
                let selected = name == &on && (group || id == Some(*widget));
                state = Some(if selected {
                    on.clone()
                } else {
                    b"Off".to_vec()
                });
                values.push(string(&Value::Name(name.clone()))?);
            }
            #[cfg(feature = "fonts")]
            Some(Edit::Text { value: s, .. }) => {
                values.push(s.clone());
            }
            #[cfg(all(feature = "fonts", feature = "write"))]
            Some(Edit::Multi { values: v, .. }) => values.clone_from(v),
            #[cfg(all(feature = "fonts", feature = "write"))]
            Some(Edit::Rich { value, .. }) => values.push(value.clone()),
            None => {
                if !password
                    && kind != FieldKind::Signature
                    && let Some(value) = get("V")?
                {
                    values = self.stored(&value, button, &on, &mut state)?;
                }
            }
        }
        if button && state.is_none() {
            state = Some(b"Off".to_vec());
        }
        let field = FormField {
            annotation: index,
            kind,
            name: line.name,
            bounds: bounds(matrix, self.resolve(d.req("Rect")?)?.numbers()?),
            visible: visible(d)? && self.object_visible(d)?,
            read_only: flags & 1 != 0 || self.access().is_some_and(|a| !a.fill_forms),
            required: flags & 2 != 0,
            password,
            multi_select: kind == FieldKind::List && flags & (1 << 21) != 0,
            rich_text: kind == FieldKind::Text && flags & (1 << 25) != 0,
            multiline: kind == FieldKind::Text && flags & (1 << 12) != 0,
            max_length: get("MaxLen")?.as_ref().map(Value::uint).transpose()?,
            checked: button && state.as_deref().is_some_and(|s| s != b"Off"),
            values: if can_copy && !password && kind != FieldKind::Signature {
                values
            } else {
                Vec::new()
            },
            choices,
        };
        Ok(Widget {
            field,
            state,
            key: line.key,
            flags,
            on,
            edited: edit.is_some(),
        })
    }

    pub(crate) fn change_widget(
        &self,
        n: usize,
        index: usize,
        edit: impl FnOnce(Widget, Id) -> Result<Edit>,
    ) -> Result<Self> {
        let page = self.page(n)?;
        let item = page
            .annotations
            .get(index)
            .ok_or(Error::Pdf("índice de anotación"))?;
        let value = self.resolve(item)?;
        let d = value.dict()?;
        if d.req("Subtype")?.name()? != b"Widget" {
            return Err(Error::Pdf("anotación sin campo"));
        }
        let w = self.widget(&page, index, d)?;
        if w.field.read_only {
            return Err(Error::Unsupported("campo de solo lectura"));
        }
        let key = w
            .key
            .ok_or(Error::Unsupported("campo directo sin identificador"))?;
        let change = edit(w, item.id()?)?;
        let mut result = self.clone();
        let edits = Arc::make_mut(&mut result.edits);
        if edits.len() >= 4096 && !edits.contains_key(&key) {
            return Err(Error::Limit("campos modificados"));
        }
        edits.insert(key, change);
        result.shared = Default::default();
        Ok(result)
    }

    /// Marca o desmarca un botón en otra vista del documento, sin guardar.
    pub fn with_button(&self, page: usize, annotation: usize, checked: bool) -> Result<Self> {
        self.change_widget(page, annotation, |w, widget| {
            if !matches!(w.field.kind, FieldKind::Checkbox | FieldKind::Radio) {
                return Err(Error::Unsupported("tipo de botón"));
            }
            if !checked
                && w.field.kind == FieldKind::Radio
                && (!w.field.checked || w.flags & (1 << 14) != 0)
            {
                return Err(Error::Unsupported("selección de botón de opción"));
            }
            Ok(Edit::Button {
                widget,
                name: if checked { w.on } else { b"Off".to_vec() },
            })
        })
    }

    /// Cambia una opción por su valor de exportación en una vista nueva.
    #[cfg(feature = "fonts")]
    pub fn with_choice(&self, page: usize, annotation: usize, value: &str) -> Result<Self> {
        self.change_widget(page, annotation, |w, _widget| {
            if !matches!(w.field.kind, FieldKind::List | FieldKind::Combo)
                || w.flags & (1 << 21) != 0
            {
                return Err(Error::Unsupported("tipo de selector"));
            }
            let option = w
                .field
                .choices
                .iter()
                .find(|c| c.value == value)
                .ok_or(Error::Pdf("opción del campo"))?;
            if option.label.len() > 4096
                || value.len() > 4096
                || !option.label.chars().all(printable)
            {
                return Err(Error::Unsupported("etiqueta del campo"));
            }
            Ok(Edit::Text {
                value: value.to_owned(),
                #[cfg(feature = "write")]
                widget: _widget,
            })
        })
    }

    /// Previsualiza texto latino. En campos multilínea se admiten hasta 64 líneas explícitas.
    #[cfg(feature = "fonts")]
    pub fn with_text_field(&self, page: usize, annotation: usize, text: &str) -> Result<Self> {
        if text.len() > 4096 {
            return Err(Error::Limit("texto del campo"));
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if !text.chars().all(|c| printable(c) || c == '\n') || text.split('\n').count() > 64 {
            return Err(Error::Unsupported("texto del campo"));
        }
        self.change_widget(page, annotation, |w, _widget| {
            if w.field.kind != FieldKind::Text
                || w.field.password
                || (!w.field.multiline && text.contains('\n'))
                || w.flags & ((1 << 20) | (1 << 24) | (1 << 25)) != 0
                || self.access().is_some_and(|a| !a.copy)
            {
                return Err(Error::Unsupported("tipo de campo de texto"));
            }
            if w.field
                .max_length
                .is_some_and(|max| text.chars().count() > max)
            {
                return Err(Error::Limit("MaxLen"));
            }
            Ok(Edit::Text {
                value: text,
                #[cfg(feature = "write")]
                widget: _widget,
            })
        })
    }
}

#[cfg(feature = "fonts")]
pub(crate) fn printable(c: char) -> bool {
    !c.is_control() && (c as u32) <= 255
}

#[cfg(any(feature = "fonts", feature = "write"))]
pub(crate) fn appearance_matrix(w: f64, h: f64, rotation: i32) -> Matrix {
    Matrix(match rotation.rem_euclid(360) {
        90 => [0., 1., -1., 0., h, 0.],
        180 => [-1., 0., 0., -1., w, h],
        270 => [0., -1., 1., 0., 0., w],
        _ => return Matrix::default(),
    })
}

#[cfg(any(feature = "fonts", feature = "signatures"))]
impl Document {
    pub(crate) fn widget_rotation(&self, widget: &Dict) -> Result<i32> {
        if let Some(mk) = widget.opt("MK")
            && let Some(v) = self.resolve(mk)?.dict()?.opt("R")
        {
            let angle = self.resolve(v)?.number()?;
            if angle % 90. != 0. {
                return Err(Error::Unsupported("giro de control"));
            }
            return Ok(angle.rem_euclid(360.) as i32);
        }
        Ok(0)
    }
}

#[cfg(feature = "fonts")]
pub(crate) struct LabelRow<'a> {
    pub text: &'a str,
    pub highlight: Option<[f64; 4]>,
    pub x: f64,
    pub baseline: f64,
    pub size: f64,
}

#[cfg(feature = "fonts")]
pub(crate) fn label_rows<'a>(
    w: f64,
    h: f64,
    label: &'a str,
    list: Option<(&'a [Choice], &[usize])>,
) -> Vec<LabelRow<'a>> {
    let mut rows = Vec::new();
    let mut row = |text: &'a str, y: f64, height: f64, selected: bool| {
        let text = text.lines().next().unwrap_or_default();
        if text.len() > 4096 || !text.chars().all(printable) {
            return;
        }
        let x = (0.12 * height).min(0.1 * w);
        let size = (0.62 * height).min((w - 2. * x) / text.chars().count().max(1) as f64);
        rows.push(LabelRow {
            text,
            highlight: selected.then_some([0., y, w, height]),
            x,
            baseline: y + 0.5 * height - 0.34 * size,
            size,
        });
    };
    if let Some((items, selected)) = list
        && !items.is_empty()
    {
        let count = items.len().min(8);
        let first = (selected.first().copied().unwrap_or(0) + 1)
            .saturating_sub(count)
            .min(items.len() - count);
        let height = h / count as f64;
        for (i, c) in items[first..first + count].iter().enumerate() {
            row(
                &c.label,
                h - (i + 1) as f64 * height,
                height,
                selected.contains(&(first + i)),
            );
        }
    } else if label.contains(['\n', '\r']) {
        let lines: Vec<_> = label
            .split('\n')
            .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
            .take(64)
            .collect();
        let height = h / lines.len() as f64;
        for (i, text) in lines.into_iter().enumerate() {
            row(text, h - (i + 1) as f64 * height, height, false);
        }
    } else {
        row(label, 0., h, false);
    }
    rows
}
