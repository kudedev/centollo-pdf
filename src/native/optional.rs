//! Grupos de contenido opcional. Cada vista conserva su propia configuración.
//! El catálogo y el índice de páginas se comparten entre todas las vistas.
use super::{Document, Error, Id, Keys, Result, Value, interactive::string};
use centollo_syntax::Dict;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerId(Id);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
}

pub(super) type Groups = BTreeMap<Id, Layer>;

fn intents(doc: &Document, d: &Dict) -> Result<Vec<Vec<u8>>> {
    match d.opt("Intent").map(|v| doc.resolve(v)).transpose()? {
        None => Ok(vec![b"View".to_vec()]),
        Some(Value::Array(a)) if a.len() > 256 => Err(Error::Limit("propósitos de capa")),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| Ok(doc.resolve(v)?.name()?.to_vec()))
            .collect(),
        Some(v) => Ok(vec![v.name()?.to_vec()]),
    }
}
impl Document {
    /// Grupos de la configuración de visualización predeterminada, con los
    /// cambios de la vista actual. No modifica el contenido del documento.
    pub fn layers(&self) -> Result<Vec<Layer>> {
        Ok(self
            .groups()?
            .values()
            .map(|layer| Layer {
                visible: self
                    .visible
                    .get(&layer.id.0)
                    .copied()
                    .unwrap_or(layer.visible),
                ..layer.clone()
            })
            .collect())
    }

    /// Devuelve otra vista. Las sesiones de la vista anterior conservan
    /// sus cachés y no pueden entregar teselas a la nueva.
    pub fn with_layer(&self, layer: LayerId, visible: bool) -> Result<Self> {
        if !self.groups()?.contains_key(&layer.0) {
            return Err(Error::Pdf("grupo de otra revisión"));
        }
        let mut view = self.clone();
        view.shared = Default::default();
        std::sync::Arc::make_mut(&mut view.visible).insert(layer.0, visible);
        Ok(view)
    }

    fn groups(&self) -> Result<&Groups> {
        let cell = &self.inner.groups;
        if let Some(groups) = cell.get() {
            return Ok(groups);
        }
        let mut groups = Groups::new();
        let root = self.object(self.index().root)?;
        if let Some(value) = root.value.dict()?.opt("OCProperties") {
            let properties = self.resolve(value)?;
            let properties = properties.dict()?;
            let config = self.resolve(properties.req("D")?)?;
            let config = config.dict()?;
            let visible = match config.opt("BaseState").map(Value::name).transpose()? {
                None | Some(b"ON" | b"Unchanged") => true,
                Some(b"OFF") => false,
                _ => return Err(Error::Pdf("BaseState de capas")),
            };
            let ids = self.resolve(properties.req("OCGs")?)?;
            if ids.array()?.len() > self.options().objects.min(16_384) {
                return Err(Error::Limit("capas"));
            }
            for value in ids.array()? {
                let id = value.id()?;
                let group = self.object(id)?;
                let group = group.value.dict()?;
                if group.req("Type")?.name()? != b"OCG" {
                    return Err(Error::Pdf("tipo de capa"));
                }
                let name = string(&self.resolve(group.req("Name")?)?)?;
                groups.insert(
                    id,
                    Layer {
                        id: LayerId(id),
                        name,
                        visible,
                    },
                );
            }
            for (key, visible) in [("ON", true), ("OFF", false)] {
                if let Some(ids) = config.opt(key) {
                    for id in self.resolve(ids)?.array()? {
                        groups
                            .get_mut(&id.id()?)
                            .ok_or(Error::Pdf("grupo ausente"))?
                            .visible = visible;
                    }
                }
            }
            let mut view = std::collections::HashSet::new();
            let mut all = false;
            if let Some(as_list) = config.opt("AS") {
                let mut left = self.options().objects;
                for setting in self.resolve(as_list)?.array()? {
                    let setting = self.resolve(setting)?;
                    let setting = setting.dict()?;
                    if self.resolve(setting.req("Event")?)?.name()? != b"View"
                        || !self
                            .resolve(setting.req("Category")?)?
                            .array()?
                            .iter()
                            .any(|v| {
                                self.resolve(v)
                                    .is_ok_and(|v| v.name().ok() == Some(b"View"))
                            })
                    {
                        continue;
                    }
                    if let Some(list) = setting.opt("OCGs") {
                        let list = self.resolve(list)?;
                        let items = list.array()?;
                        left = left
                            .checked_sub(items.len())
                            .ok_or(Error::Limit("uso de capas"))?;
                        for item in items {
                            view.insert(item.id()?);
                        }
                    } else {
                        all = true;
                        break;
                    }
                }
            }
            let mut active = intents(self, config)?
                .into_iter()
                .collect::<std::collections::HashSet<_>>();
            // La configuración predeterminada D debe incluir View (tabla 99).
            // Se conserva la semántica explícita de la lista vacía de 8.11.2.3.
            if !active.is_empty() {
                active.insert(b"View".to_vec());
            }
            for (id, layer) in &mut groups {
                let obj = self.object(*id)?;
                let group = obj.value.dict()?;
                if !active.contains(b"All".as_slice())
                    && !intents(self, group)?.iter().any(|key| active.contains(key))
                {
                    layer.visible = true;
                } else if all || view.contains(id) {
                    // Algunos productores escriben View directamente en el grupo.
                    let usage = group.opt("Usage").map(|v| self.resolve(v)).transpose()?;
                    let usage = usage
                        .as_ref()
                        .map(Value::dict)
                        .transpose()?
                        .unwrap_or(group);
                    if let Some(view) = usage.opt("View")
                        && let Some(state) = self.resolve(view)?.dict()?.opt("ViewState")
                    {
                        layer.visible = self.resolve(state)?.name()? != b"OFF";
                    }
                }
            }
        }
        Ok(cell.get_or_init(|| groups))
    }

    /// Estado de un grupo. `None` si no es una referencia a uno declarado.
    fn enabled(&self, value: &Value) -> Result<Option<bool>> {
        let Value::Ref(id) = value else {
            return Ok(None);
        };
        let group = self.groups()?.get(id);
        Ok(group.map(|g| self.visible.get(id).copied().unwrap_or(g.visible)))
    }

    pub(super) fn object_visible(&self, d: &Dict) -> Result<bool> {
        match d.opt("OC") {
            None | Some(Value::Null) => Ok(true),
            Some(v) => self.property_visible(v),
        }
    }

    /// Solo es contenido opcional el que pertenece a un grupo declarado en el
    /// catálogo o a un OCMD válido. El resto se ve siempre (ISO 32000-2, 8.11.3.2).
    pub(super) fn property_visible(&self, value: &Value) -> Result<bool> {
        if let Some(visible) = self.enabled(value)? {
            return Ok(visible);
        }
        let membership = self.resolve(value)?;
        let Ok(d) = membership.dict() else {
            return Ok(true);
        };
        if d.opt("Type").and_then(|v| v.name().ok()) != Some(b"OCMD") {
            return Ok(true);
        }
        if let Some(v) = d.opt("VE") {
            return Ok(self.expression(v, 0, &mut 16_384)?.unwrap_or(true));
        }
        let Some(members) = d.opt("OCGs") else {
            return Ok(true);
        };
        let resolved = self.resolve(members)?;
        let entries = if let Value::Array(a) = &resolved {
            a.as_slice()
        } else {
            std::slice::from_ref(members)
        };
        if entries.len() > 16_384 {
            return Err(Error::Limit("grupos de visibilidad"));
        }
        // Los nulos y los objetos borrados no cuentan.
        let (mut enabled, mut total) = (0, 0);
        for v in entries {
            if let Some(visible) = self.enabled(v)? {
                enabled += usize::from(visible);
                total += 1;
            }
        }
        if total == 0 {
            return Ok(true);
        }
        Ok(match d.opt("P").and_then(|v| v.name().ok()) {
            Some(b"AllOn") => enabled == total,
            Some(b"AnyOff") => enabled < total,
            Some(b"AllOff") => enabled == 0,
            _ => enabled > 0,
        })
    }

    /// Expresión de visibilidad, `None` si no es válida (8.11.2.2).
    fn expression(&self, v: &Value, depth: usize, remaining: &mut usize) -> Result<Option<bool>> {
        if depth > 32 || *remaining == 0 {
            return Err(Error::Limit("expresión de visibilidad"));
        }
        *remaining -= 1;
        if let Some(visible) = self.enabled(v)? {
            return Ok(Some(visible));
        }
        let v = self.resolve(v)?;
        let Value::Array(items) = &v else {
            return Ok(None);
        };
        let Some((Value::Name(operator), terms)) = items.split_first() else {
            return Ok(None);
        };
        let mut values = Vec::with_capacity(terms.len().min(*remaining));
        for term in terms {
            let Some(value) = self.expression(term, depth + 1, remaining)? else {
                return Ok(None);
            };
            values.push(value);
        }
        Ok(match (operator.as_slice(), values.as_slice()) {
            (b"Not", [value]) => Some(!value),
            (b"And", [_, ..]) => Some(values.iter().all(|v| *v)),
            (b"Or", [_, ..]) => Some(values.iter().any(|v| *v)),
            _ => None,
        })
    }
}
