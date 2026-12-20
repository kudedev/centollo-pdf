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

impl Document {
    /// Grupos de la configuración de visualización predeterminada, con los
    /// cambios de la vista actual. No modifica el contenido del documento.
    pub fn layers(&self) -> Result<Vec<Layer>> {
        Ok(self
            .groups()?
            .values()
            .map(|layer| Layer {
                visible: self.1.get(&layer.id.0).copied().unwrap_or(layer.visible),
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
        view.2 = Default::default();
        std::sync::Arc::make_mut(&mut view.1).insert(layer.0, visible);
        Ok(view)
    }

    fn groups(&self) -> Result<&Groups> {
        let cell = &self.0.groups;
        if let Some(groups) = cell.get() {
            return Ok(groups);
        }
        let mut groups = Groups::new();
        let root = self.object(self.0.index.root)?;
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
            if ids.array()?.len() > self.0.options.objects.min(16_384) {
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
        }
        Ok(cell.get_or_init(|| groups))
    }

    fn enabled(&self, value: &Value) -> Result<bool> {
        let id = value.id()?;
        if let Some(&v) = self.1.get(&id) {
            return Ok(v);
        }
        self.groups()?
            .get(&id)
            .map(|g| g.visible)
            .ok_or(Error::Pdf("grupo de contenido ausente"))
    }

    pub(super) fn object_visible(&self, d: &Dict) -> Result<bool> {
        match d.opt("OC") {
            None | Some(Value::Null) => Ok(true),
            Some(v) => self.property_visible(v),
        }
    }

    pub(super) fn property_visible(&self, value: &Value) -> Result<bool> {
        if let Value::Ref(id) = value
            && self.groups()?.contains_key(id)
        {
            return self.enabled(value);
        }
        let membership = self.resolve(value)?;
        let d = membership.dict()?;
        if d.req("Type")?.name()? != b"OCMD" {
            return Err(Error::Pdf("grupo no declarado"));
        }
        if d.opt("VE").is_some() {
            return Err(Error::Unsupported("expresión de visibilidad"));
        }
        let members = d.req("OCGs")?;
        let resolved = self.resolve(members)?;
        let entries = if let Value::Array(a) = &resolved {
            a.as_slice()
        } else {
            std::slice::from_ref(members)
        };
        if entries.len() > 16_384 {
            return Err(Error::Limit("grupos de visibilidad"));
        }
        let mut enabled = 0;
        for v in entries {
            enabled += usize::from(self.enabled(v)?);
        }
        Ok(
            match d.opt("P").map(Value::name).transpose()?.unwrap_or(b"AnyOn") {
                b"AnyOn" => enabled > 0,
                b"AllOn" => enabled == entries.len(),
                b"AnyOff" => enabled < entries.len(),
                b"AllOff" => enabled == 0,
                _ => return Err(Error::Unsupported("política de visibilidad")),
            },
        )
    }
}
