//! Conservar las jerarquías de campos seleccionados. Un duplicado recibe
//! controles propios para que cambiar su valor no cambie el original.
use super::super::super::interactive::string as decode_string;
use super::assembly::{Source, remove};
use super::*;

#[derive(Default)]
pub(super) struct Forms {
    fields: Vec<Value>,
    names: BTreeSet<String>,
    suffix: BTreeMap<String, usize>,
    resources: Dict,
    simple: BTreeMap<(Vec<u8>, Vec<u8>), Value>,
    need: bool,
    default: Option<Value>,
    visited: usize,
}

fn direct(v: &Value) -> bool {
    match v {
        Value::Ref(_) => false,
        Value::Array(a) => a.iter().all(direct),
        Value::Dict(d) => d.values().all(direct),
        _ => true,
    }
}

impl Forms {
    fn merge_resources(
        &mut self,
        source: &mut Source,
        rev: &mut Revision,
        resources: &Value,
    ) -> Result<()> {
        let doc = source.doc;
        let values = doc.resolve(resources)?;
        for (kind, items) in values.dict()? {
            if kind == b"ProcSet" {
                continue;
            }
            let category = self
                .resources
                .entry(kind.clone())
                .or_insert_with(|| Value::Dict(Dict::new()));
            let Value::Dict(table) = category else {
                return Err(Error::Pdf("recursos de formulario"));
            };
            for (key, value) in doc.resolve(items)?.dict()? {
                let pair = (kind.clone(), key.clone());
                let resolved = doc.resolve(value)?;
                if table.contains_key(key) {
                    if self.simple.get(&pair) == Some(&resolved) {
                        continue;
                    }
                    return Err(Error::Unsupported(
                        "recursos de formulario homónimos incompatibles",
                    ));
                }
                // Diccionarios simples (p. ej. Helvetica) se pueden comparar
                // entre documentos sin confundir referencias con el mismo número.
                if direct(&resolved)
                    && !matches!(value,Value::Ref(id) if doc.object(*id)?.stream.is_some())
                {
                    self.simple.insert(pair, resolved);
                }
                let mut v = value.clone();
                source.translate(&mut v, rev)?;
                table.insert(key.clone(), v);
            }
        }
        Ok(())
    }

    fn unique_name(&mut self, d: &mut Dict) -> Result<()> {
        let original = d
            .opt("T")
            .map(decode_string)
            .transpose()?
            .unwrap_or_else(|| "Campo".into());
        let mut candidate = original.clone();
        let i = self.suffix.entry(original.clone()).or_insert(2);
        while !self.names.insert(candidate.clone()) {
            candidate = format!("{original}_{i}");
            *i += 1;
        }
        if candidate != original || d.opt("T").is_none() {
            put(d, "T", string(&candidate));
        }
        Ok(())
    }

    pub(super) fn finish(self, catalog: &mut Dict, rev: &mut Revision) -> Result<()> {
        remove(catalog, "AcroForm");
        if self.fields.is_empty() {
            return Ok(());
        }
        let mut d = dict([("Fields", Value::Array(self.fields))]);
        if self.need {
            put(&mut d, "NeedAppearances", Value::Bool(true));
        }
        if let Some(da) = self.default {
            put(&mut d, "DA", da);
        }
        if !self.resources.is_empty() {
            put(&mut d, "DR", Value::Dict(self.resources));
        }
        let id = rev.add(d, None)?;
        put(catalog, "AcroForm", Value::Ref(id));
        Ok(())
    }
}

impl Source<'_> {
    pub(super) fn resolve_field_name(&self, d: &mut Dict) -> Result<()> {
        if let Some(v @ Value::Ref(_)) = d.opt("T") {
            let name = self.doc.resolve(v)?;
            put(d, "T", name);
        }
        Ok(())
    }

    fn field(
        &mut self,
        rev: &mut Revision,
        old: Id,
        widgets: &mut BTreeMap<Id, Id>,
        forms: &mut Forms,
        depth: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Id>> {
        if cancel() {
            return Err(Error::Cancelled);
        }
        forms.visited += 1;
        if depth > 32 || forms.visited > 1_000_000 {
            return Err(Error::Limit("árbol de campos de salida"));
        }
        if let Some(id) = widgets.remove(&old) {
            return Ok(Some(id));
        }
        let mut d = self.doc.object(old)?.value.dict()?.clone();
        let Some(kids) = remove(&mut d, "Kids") else {
            return Ok(None);
        };
        let kids = self.doc.resolve(&kids)?;
        let mut keep = Vec::new();
        for v in kids.array()? {
            if let Some(child) = self.field(rev, v.id()?, widgets, forms, depth + 1, cancel)? {
                keep.push(child);
            }
        }
        if keep.is_empty() {
            return Ok(None);
        }
        if d.opt("AA").is_some() {
            return Err(Error::Unsupported("acciones adicionales de campo"));
        }
        remove(&mut d, "Parent");
        remove(&mut d, "P");
        self.resolve_field_name(&mut d)?;
        self.translate_dict(&mut d, rev)?;
        let id = rev.reserve()?;
        for &child in &keep {
            put(rev.update(child)?, "Parent", Value::Ref(id));
        }
        put(
            &mut d,
            "Kids",
            Value::Array(keep.into_iter().map(Value::Ref).collect()),
        );
        rev.store(id, Value::Dict(d))?;
        Ok(Some(id))
    }

    pub(super) fn fields(
        &mut self,
        forms: &mut Forms,
        rev: &mut Revision,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        if self.widgets.is_empty() {
            return Ok(());
        }
        let doc = self.doc;
        let Some(v) = self.catalog.opt("AcroForm") else {
            return Err(Error::Unsupported("controles sin AcroForm"));
        };
        let raw = doc.resolve(v)?;
        let form = raw.dict()?;
        if let Some(v) = form.opt("CO")
            && !doc.resolve(v)?.array()?.is_empty()
        {
            return Err(Error::Unsupported("orden de cálculo de campos"));
        }
        if let Some(resources) = form.opt("DR") {
            forms.merge_resources(self, rev, resources)?;
        }
        forms.need |= form.opt("NeedAppearances") == Some(&Value::Bool(true));
        let da = form.opt("DA").map(|v| doc.resolve(v)).transpose()?;
        if forms.default.is_none() {
            forms.default = da.clone();
        }
        let roots = doc.resolve(form.req("Fields")?)?;
        for (_, mut widgets) in std::mem::take(&mut self.widgets) {
            for root in roots.array()? {
                let Some(id) = self.field(rev, root.id()?, &mut widgets, forms, 0, cancel)? else {
                    continue;
                };
                let d = rev.update(id)?;
                forms.unique_name(d)?;
                if d.opt("DA").is_none()
                    && let Some(v) = &da
                {
                    put(d, "DA", v.clone());
                }
                if d.opt("Q").is_none()
                    && let Some(v) = form.opt("Q")
                {
                    put(d, "Q", doc.resolve(v)?);
                }
                forms.fields.push(Value::Ref(id));
            }
            if !widgets.is_empty() {
                return Err(Error::Unsupported("control fuera del árbol de campos"));
            }
        }
        Ok(())
    }
}
