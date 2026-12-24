//! Recorrido del formulario que comparten la firma y la verificación.
use super::super::super::interactive::string as decode;
use super::*;

/// Nodo del árbol con nombre propio. Los hijos sin nombre son sus apariciones.
#[derive(Clone)]
pub(super) struct Field {
    /// Objeto que contiene el campo. Un campo directo usa el de su padre.
    pub id: Option<Id>,
    pub direct: bool,
    /// Nombre completo, con los de sus padres separados por puntos.
    pub name: String,
    #[cfg(feature = "verification")]
    pub root: bool,
    pub leaf: bool,
    pub signs: bool,
    /// Solo se conserva en los campos de firma.
    pub dict: Dict,
    pub widgets: Vec<Id>,
}

pub(super) fn form(doc: &Document) -> Result<Option<Dict>> {
    let root = doc.object(doc.0.index.root)?;
    match root.value.dict()?.opt("AcroForm") {
        Some(form) => Ok(Some(doc.resolve(form)?.dict()?.clone())),
        None => Ok(None),
    }
}

pub(super) fn read(doc: &Document, form: &Dict) -> Result<Vec<Field>> {
    let mut walk = Walk {
        doc,
        out: vec![],
        seen: BTreeSet::new(),
        count: 0,
    };
    if let Some(list) = form.opt("Fields") {
        walk.visit(list, None, "", false, 0)?;
    }
    Ok(walk.out)
}

struct Walk<'a> {
    doc: &'a Document,
    out: Vec<Field>,
    seen: BTreeSet<Id>,
    count: usize,
}
impl Walk<'_> {
    /// Devuelve si la lista contiene campos y las apariciones sin nombre.
    fn visit(
        &mut self,
        list: &Value,
        owner: Option<Id>,
        prefix: &str,
        signs: bool,
        depth: usize,
    ) -> Result<(bool, Vec<Id>)> {
        if depth > 32 {
            return Err(Error::Limit("jerarquía del formulario"));
        }
        let mut found = false;
        let mut widgets = Vec::new();
        for item in self.doc.resolve(list)?.array()? {
            self.count += 1;
            if self.count > 65536 {
                return Err(Error::Limit("campos"));
            }
            let own = item.id().ok();
            if let Some(id) = own
                && !self.seen.insert(id)
            {
                return Err(Error::Pdf("campo repetido"));
            }
            let value = self.doc.resolve(item)?;
            // Un campo borrado deja su referencia en la lista.
            if value == Value::Null {
                continue;
            }
            let d = value.dict()?;
            let name = d.opt("T").map(|v| self.doc.resolve(v)).transpose()?;
            if depth > 0 && name.is_none() {
                widgets.extend(own);
                continue;
            }
            found = true;
            let mut full = prefix.to_owned();
            if let Some(name) = name {
                if !full.is_empty() {
                    full.push('.');
                }
                full.push_str(&decode(&name)?);
            }
            if full.len() > 65536 {
                return Err(Error::Limit("nombre de campo"));
            }
            let signs = match d.opt("FT") {
                Some(kind) => self.doc.resolve(kind)?.name()? == b"Sig",
                None => signs,
            };
            let at = self.out.len();
            self.out.push(Field {
                id: own.or(owner),
                direct: own.is_none(),
                name: full.clone(),
                #[cfg(feature = "verification")]
                root: depth == 0,
                leaf: true,
                signs,
                dict: if signs { d.clone() } else { Dict::new() },
                widgets: own.into_iter().collect(),
            });
            if let Some(kids) = d.opt("Kids") {
                let (parent, kids) = self.visit(kids, own.or(owner), &full, signs, depth + 1)?;
                self.out[at].leaf = !parent;
                self.out[at].widgets.extend(kids);
            }
        }
        Ok((found, widgets))
    }
}

/// Permisos y bloqueos que declaran las firmas del documento.
#[derive(Clone, Debug, Default)]
pub(super) struct Rules {
    /// 1 no admite cambios, 2 formularios y firmas, 3 también anotaciones.
    pub level: Option<usize>,
    pub locks: Vec<Lock>,
}
/// Campos cuyo valor no puede cambiar (ISO 32000-2, tabla 236).
#[derive(Clone, Debug)]
pub(super) struct Lock {
    /// Con false, todos los campos salvo los indicados.
    include: bool,
    names: Vec<String>,
}
impl Lock {
    pub fn read(doc: &Document, d: &Dict) -> Result<Self> {
        let include = match d.req("Action")?.name()? {
            b"Include" => true,
            b"All" | b"Exclude" => false,
            _ => return Err(Error::Pdf("bloqueo de campos")),
        };
        let mut names = Vec::new();
        if d.req("Action")?.name()? != b"All" {
            for name in doc.resolve(d.req("Fields")?)?.array()? {
                names.push(decode(&doc.resolve(name)?)?);
            }
        }
        Ok(Self { include, names })
    }
    /// Nombrar un campo abarca los que cuelgan de él.
    pub fn covers(&self, field: &str) -> bool {
        let named = self.names.iter().any(|name| {
            field
                .strip_prefix(name.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        });
        named == self.include
    }
}
impl Rules {
    pub fn locked(&self, field: &str) -> bool {
        self.locks.iter().any(|lock| lock.covers(field))
    }
    fn restrict(&mut self, level: usize) {
        self.level = Some(self.level.map_or(level, |old| old.min(level)));
    }
    /// Condiciones de una firma y de su campo sobre los cambios posteriores.
    pub fn add(&mut self, doc: &Document, field: &Dict, signature: &Dict) -> Result<()> {
        if let Some(list) = signature.opt("Reference") {
            for reference in doc.resolve(list)?.array()? {
                let reference = doc.resolve(reference)?;
                let reference = reference.dict()?;
                let method = reference
                    .opt("TransformMethod")
                    .map(|v| doc.resolve(v))
                    .transpose()?;
                let parameters = match reference.opt("TransformParams") {
                    Some(v) => doc.resolve(v)?.dict()?.clone(),
                    None => Dict::new(),
                };
                match method.as_ref().map(Value::name).transpose()? {
                    Some(b"DocMDP") => self.restrict(match parameters.opt("P") {
                        Some(level) => permission(&doc.resolve(level)?)?,
                        None => 2,
                    }),
                    Some(b"FieldMDP") => self.locks.push(Lock::read(doc, &parameters)?),
                    _ => {}
                }
            }
        }
        if let Some(lock) = field.opt("Lock") {
            let lock = doc.resolve(lock)?;
            let lock = lock.dict()?;
            // Rige aunque la firma no lo repita en su FieldMDP (12.7.5.5).
            if lock.opt("Action").is_some() {
                self.locks.push(Lock::read(doc, lock)?);
            }
            if let Some(level) = lock.opt("P") {
                self.restrict(permission(&doc.resolve(level)?)?);
            }
        }
        Ok(())
    }
}
fn permission(v: &Value) -> Result<usize> {
    v.uint()
        .ok()
        .filter(|n| (1..=3).contains(n))
        .ok_or(Error::Pdf("permisos de la firma"))
}

/// Un rectángulo sin superficie o un indicador de oculto (12.7.5.5).
pub(super) fn visible(doc: &Document, widget: &Dict) -> Result<bool> {
    let flags = match widget.opt("F") {
        Some(flags) => doc.resolve(flags)?.uint()?,
        None => 0,
    };
    let Some(rect) = widget.opt("Rect") else {
        return Ok(false);
    };
    let [x, y, a, b] = doc.resolve(rect)?.rectangle()?;
    Ok(x < a && y < b && flags & 34 == 0)
}
