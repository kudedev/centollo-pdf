//! Edición de la estructura de AcroForm. Las anotaciones se identifican
//! siempre en la vista inicial. Los cambios nuevos se materializan al guardar.
mod build;
#[cfg(feature = "fonts")]
use super::super::{Choice, interactive::fields::printable};
use super::super::{
    interactive::{bounds, string as decode},
    pages::Page,
};
use super::*;

type Rect = [f64; 4];

#[derive(Clone, Debug, Default)]
pub struct FieldOptions {
    /// Nombre parcial de un campo raíz. Debe ser único y carecer de puntos.
    pub name: String,
    pub tooltip: Option<String>,
    pub required: bool,
    pub read_only: bool,
}
impl FieldOptions {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// Las cajas usan [izquierda, arriba, ancho, alto] en puntos de la vista inicial.
#[derive(Clone, Debug)]
pub enum Control {
    Checkbox {
        rect: Rect,
        checked: bool,
    },
    /// Cada botón tiene una caja y un valor de exportación propio.
    Radio {
        buttons: Vec<(Rect, String)>,
        selected: Option<usize>,
    },
    #[cfg(feature = "fonts")]
    Text {
        rect: Rect,
        value: String,
        max_length: Option<usize>,
    },
    #[cfg(feature = "fonts")]
    Choice {
        rect: Rect,
        choices: Vec<Choice>,
        selected: usize,
        dropdown: bool,
    },
}

pub(super) enum Design {
    Add {
        page: usize,
        options: FieldOptions,
        control: Control,
    },
    Update(Id, FieldOptions, usize),
    Position(Id, Id, Rect),
    Remove {
        page: usize,
        owner: Id,
        widgets: Vec<Id>,
    },
}

pub(super) fn rect_pdf(page: &Page, [x, y, w, h]: Rect) -> Result<Rect> {
    if !(x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= page.size[0] && y + h <= page.size[1]) {
        return Err(Error::Size);
    }
    let [l, b, r, t] = bounds(
        page.matrix.inverse().ok_or(Error::Size)?,
        [x, y, x + w, y + h],
    );
    if !(l < r && b < t) {
        return Err(Error::Size);
    }
    Ok([l, b, r, t])
}

impl Control {
    // Un grupo ocupa una entrada para el padre y otra por botón.
    fn entries(&self) -> usize {
        match self {
            Self::Radio { buttons, .. } => buttons.len() + 1,
            _ => 1,
        }
    }

    fn check(&self, page: &Page) -> Result<()> {
        match self {
            Self::Checkbox { rect, .. } => {
                rect_pdf(page, *rect)?;
            }
            Self::Radio { buttons, selected } => {
                if !(2..=256).contains(&buttons.len())
                    || selected.is_some_and(|s| s >= buttons.len())
                {
                    return Err(Error::Pdf("grupo de botones"));
                }
                let mut values = BTreeSet::new();
                for (rect, value) in buttons {
                    rect_pdf(page, *rect)?;
                    if value.is_empty()
                        || value == "Off"
                        || value.len() > 127
                        || !value.bytes().all(|c| c.is_ascii_graphic())
                        || !values.insert(value)
                    {
                        return Err(Error::Pdf("valor de botón de opción"));
                    }
                }
            }
            #[cfg(feature = "fonts")]
            Self::Text {
                rect,
                value,
                max_length,
            } => {
                rect_pdf(page, *rect)?;
                if value.len() > 4096 || !value.chars().all(printable) {
                    return Err(Error::Unsupported("texto del campo"));
                }
                if max_length
                    .is_some_and(|max| max == 0 || max > 4096 || value.chars().count() > max)
                {
                    return Err(Error::Limit("MaxLen"));
                }
            }
            #[cfg(feature = "fonts")]
            Self::Choice {
                rect,
                choices,
                selected,
                ..
            } => {
                rect_pdf(page, *rect)?;
                if choices.len() > 16384 || *selected >= choices.len() {
                    return Err(Error::Pdf("selección de campo"));
                }
                let mut values = BTreeSet::new();
                let mut budget = limits::CHOICES;
                for choice in choices {
                    budget = budget
                        .checked_sub(choice.value.len() + choice.label.len())
                        .ok_or(Error::Limit("opciones del control"))?;
                    if choice.value.is_empty()
                        || choice.value.len() > 4096
                        || choice.label.len() > 4096
                        || !choice.label.chars().all(printable)
                        || !values.insert(&choice.value)
                    {
                        return Err(Error::Pdf("opción del control"));
                    }
                }
            }
        }
        Ok(())
    }
}

fn roots(doc: &Document) -> Result<Vec<Value>> {
    let catalog = doc.object(doc.index().root)?;
    if let Some(v) = catalog.value.dict()?.opt("AcroForm")
        && let Some(fields) = doc.resolve(v)?.dict()?.opt("Fields")
    {
        return Ok(doc.resolve(fields)?.array()?.to_vec());
    }
    Ok(vec![])
}

impl Editor {
    pub(super) fn check_active_field(&self, key: Id) -> Result<()> {
        if self.history[..self.cursor]
            .iter()
            .any(|c| matches!(c,Change::Design(Design::Remove{owner,..}) if *owner==key))
        {
            return Err(Error::Pdf("campo eliminado"));
        }
        Ok(())
    }
    fn check_options(&self, options: &FieldOptions, current: Option<Id>) -> Result<()> {
        let text = &options.name;
        if text.trim().is_empty()
            || text.contains('.')
            || text.len() > 1024
            || text.chars().any(char::is_control)
            || options.tooltip.as_ref().is_some_and(|t| t.len() > 4096)
        {
            return Err(Error::Pdf("nombre o descripción del campo"));
        }
        let mut changed = BTreeSet::new();
        for change in self.history[..self.cursor].iter().rev() {
            if let Change::Design(op) = change {
                let other = match op {
                    Design::Remove { owner, .. } => {
                        changed.insert(*owner);
                        continue;
                    }
                    Design::Update(id, info, _) if changed.insert(*id) && Some(*id) != current => {
                        info
                    }
                    Design::Add { options, .. } => options,
                    _ => continue,
                };
                if &other.name == text {
                    return Err(Error::Pdf("nombre de campo duplicado"));
                }
            }
        }
        for item in roots(&self.view)? {
            if let Value::Ref(id) = item
                && (Some(id) == current || changed.contains(&id))
            {
                continue;
            }
            if let Some(name) = self.view.resolve(&item)?.dict()?.opt("T")
                && &decode(&self.view.resolve(name)?)? == text
            {
                return Err(Error::Pdf("nombre de campo duplicado"));
            }
        }
        Ok(())
    }
    fn design(&mut self, op: Design) -> Result<()> {
        self.room()?;
        self.push(Change::Design(op));
        Ok(())
    }
    /// Añade un campo raíz. Los índices de opciones empiezan en cero.
    pub fn add_field(
        &mut self,
        page: usize,
        options: FieldOptions,
        control: Control,
    ) -> Result<()> {
        control.check(&self.view.page(page)?)?;
        let mut count = self.field_count;
        for change in &self.history[..self.cursor] {
            match change {
                Change::Design(Design::Add { control, .. }) => count += control.entries(),
                Change::Design(Design::Remove { owner, widgets, .. }) => {
                    count =
                        count.saturating_sub(widgets.len() + usize::from(!widgets.contains(owner)))
                }
                _ => {}
            }
        }
        if count + control.entries() > 65536 {
            return Err(Error::Limit("campos"));
        }
        self.check_options(&options, None)?;
        self.design(Design::Add {
            page,
            options,
            control,
        })
    }
    fn target_field(&self, page: &Page, annotation: usize) -> Result<(Id, Id, usize)> {
        let doc = &self.view;
        let item = page
            .annotations
            .get(annotation)
            .ok_or(Error::Pdf("índice de control"))?;
        let id = item.id()?;
        let value = doc.resolve(item)?;
        let d = value.dict()?;
        if d.req("Subtype")?.name()? != b"Widget"
            || d.opt("F").map(Value::uint).transpose()?.unwrap_or(0) & (128 | 512) != 0
        {
            return Err(Error::Unsupported("control bloqueado o ausente"));
        }
        let w = doc.widget(page, annotation, d)?;
        let key = w.key.ok_or(Error::Unsupported("campo directo"))?;
        self.check_active_field(key)?;
        if !roots(doc)?.contains(&Value::Ref(key))
            || doc.object(key)?.value.dict()?.opt("Parent").is_some()
        {
            return Err(Error::Unsupported("campo bajo otra rama"));
        }
        Ok((key, id, w.flags))
    }

    /// Actualiza el nombre, la ayuda y los indicadores de un campo raíz.
    pub fn update_field(
        &mut self,
        page: usize,
        annotation: usize,
        options: FieldOptions,
    ) -> Result<()> {
        let (key, _, flags) = self.target_field(&self.view.page(page)?, annotation)?;
        self.check_options(&options, Some(key))?;
        self.design(Design::Update(key, options, flags))
    }
    /// Cambia la posición y tamaño de una sola aparición del campo.
    pub fn set_field_rect(&mut self, page: usize, annotation: usize, rect: Rect) -> Result<()> {
        let page = self.view.page(page)?;
        let (key, id, _) = self.target_field(&page, annotation)?;
        self.design(Design::Position(key, id, rect_pdf(&page, rect)?))
    }
    /// Elimina un campo raíz y sus controles si todos pertenecen a la página.
    pub fn remove_field(&mut self, page: usize, annotation: usize) -> Result<()> {
        let doc = &self.view;
        let p = doc.page(page)?;
        let (owner, id, _) = self.target_field(&p, annotation)?;
        let root = doc.object(doc.index().root)?;
        let form = doc.resolve(root.value.dict()?.req("AcroForm")?)?;
        if doc.edits.contains_key(&owner)
            || form.dict()?.opt("CO").is_some()
            || root.value.dict()?.opt("StructTreeRoot").is_some()
        {
            return Err(Error::Unsupported(
                "campo modificado, calculado o etiquetado",
            ));
        }
        let owner_obj = doc.object(owner)?;
        let widgets = if let Some(kids) = owner_obj.value.dict()?.opt("Kids") {
            doc.resolve(kids)?
                .array()?
                .iter()
                .map(Value::id)
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            vec![owner]
        };
        if !widgets.contains(&id) {
            return Err(Error::Pdf("control sin relación con su campo"));
        }
        let local: BTreeSet<_> = p.annotations.iter().filter_map(|v| v.id().ok()).collect();
        for &widget in &widgets {
            let item = doc.object(widget)?;
            let d = item.value.dict()?;
            if !local.contains(&widget)
                || d.req("Subtype")?.name()? != b"Widget"
                || (widget != owner && d.opt("Parent") != Some(&Value::Ref(owner)))
                || d.opt("P").is_some_and(|parent| parent != &Value::Ref(p.id))
                || d.opt("F").map(Value::uint).transpose()?.unwrap_or(0) & (128 | 512) != 0
            {
                return Err(Error::Unsupported(
                    "controles bloqueados o repartidos entre páginas",
                ));
            }
        }
        self.design(Design::Remove {
            page,
            owner,
            widgets,
        })
    }
}
