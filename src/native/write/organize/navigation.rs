//! Todos los destinos se resuelven en el espacio de páginas de su propio origen.
use super::assembly::{Source, remove};
use super::*;

#[derive(Default)]
pub(super) struct Navigation {
    names: Dict,
    destinations: BTreeMap<Vec<u8>, (bool, Value)>,
    outlines: Vec<Node>,
    opening: Option<Value>,
}

struct Node {
    attrs: Dict,
    children: Vec<Node>,
    open: bool,
}

pub(super) use crate::native::interactive::trees::index_entries;

impl Source<'_> {
    fn destination(&self, value: &Value, copy: usize) -> Result<Option<Value>> {
        // El árbol de destinos admite un diccionario que envuelve el
        // destino explícito. Resolver solo ese nivel también acota los ciclos.
        let value = match self.doc.resolve(value)? {
            Value::Dict(d) => self.doc.resolve(d.req("D")?)?,
            v => v,
        };
        match value {
            Value::Name(k) | Value::Bytes(k) => Ok(self.aliases.get(&k).cloned()),
            Value::Array(mut a) => {
                let first = a.first_mut().ok_or(Error::Pdf("destino vacío"))?;
                let Some(ids) = self.pages.get(&first.id()?) else {
                    return Ok(None);
                };
                *first = Value::Ref(ids.get(copy).copied().unwrap_or(ids[0]));
                // El modo y los parámetros de vista son valores simples.
                for v in a.iter_mut().skip(1) {
                    *v = self.doc.resolve(v)?;
                    if !matches!(v, Value::Null | Value::Num(_) | Value::Name(_)) {
                        return Err(Error::Pdf("parámetro de destino"));
                    }
                }
                Ok(Some(Value::Array(a)))
            }
            _ => Err(Error::Pdf("destino local")),
        }
    }

    pub(super) fn retarget(
        &mut self,
        nav: &mut Dict,
        rev: &mut Revision,
        copy: usize,
    ) -> Result<bool> {
        if let Some(v) = remove(nav, "Dest") {
            let Some(dest) = self.destination(&v, copy)? else {
                return Ok(false);
            };
            put(nav, "Dest", dest);
        }
        if let Some(v) = remove(nav, "A") {
            let mut action = self.doc.resolve(&v)?.dict()?.clone();
            if action.opt("Next").is_some() {
                return Err(Error::Unsupported("acciones encadenadas"));
            }
            if action.req("S")?.name()? == b"GoTo" {
                let Some(dest) = self.destination(action.req("D")?, copy)? else {
                    return Ok(false);
                };
                remove(&mut action, "D");
                self.translate_dict(&mut action, rev)?;
                put(&mut action, "D", dest);
            } else {
                self.translate_dict(&mut action, rev)?;
            }
            put(nav, "A", Value::Dict(action));
        }
        Ok(true)
    }

    fn register(
        &mut self,
        nav: &mut Navigation,
        key: Vec<u8>,
        legacy: bool,
        v: &Value,
    ) -> Result<()> {
        let Some(dest) = self.destination(v, 0)? else {
            return Ok(());
        };
        let mut new = key.clone();
        let mut serial = 2;
        while nav.destinations.contains_key(&new) {
            new = key.clone();
            let suffix = format!("_{serial}");
            if key.starts_with(&[0xfe, 0xff]) {
                new.extend(suffix.encode_utf16().flat_map(u16::to_be_bytes));
            } else {
                new.extend_from_slice(suffix.as_bytes());
            }
            serial += 1;
        }
        let alias = if legacy {
            Value::Name(new.clone())
        } else {
            Value::Bytes(new.clone())
        };
        if self.aliases.insert(key, alias).is_some() {
            return Err(Error::Unsupported("destinos locales ambiguos"));
        }
        nav.destinations.insert(new, (legacy, dest));
        Ok(())
    }

    fn siblings(
        &mut self,
        rev: &mut Revision,
        first: Id,
        seen: &mut BTreeSet<Id>,
        depth: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<Node>> {
        if depth > 64 {
            return Err(Error::Limit("profundidad de marcadores"));
        }
        let mut nodes = vec![];
        let mut next = Some(first);
        while let Some(id) = next {
            if cancel() {
                return Err(Error::Cancelled);
            }
            if !seen.insert(id) || seen.len() > 100_000 {
                return Err(Error::Pdf("árbol de marcadores"));
            }
            let mut d = self.doc.object(id)?.value.dict()?.clone();
            next = d.opt("Next").map(Value::id).transpose()?;
            let children = match d.opt("First") {
                Some(v) => self.siblings(rev, v.id()?, seen, depth + 1, cancel)?,
                None => vec![],
            };
            let open = d.opt("Count").map(Value::number).transpose()?.unwrap_or(0.) >= 0.;
            for k in ["Next", "Prev", "Parent", "First", "Last", "Count"] {
                remove(&mut d, k);
            }
            let mut target = Dict::new();
            for key in ["Dest", "A"] {
                if let Some(v) = remove(&mut d, key) {
                    put(&mut target, key, v);
                }
            }
            if !self.retarget(&mut target, rev, 0)? {
                // Conservar los descendientes válidos del marcador suprimido.
                nodes.extend(children);
                continue;
            }
            d.req("Title")?;
            self.translate_dict(&mut d, rev)?;
            d.extend(target);
            nodes.push(Node {
                attrs: d,
                children,
                open,
            });
        }
        Ok(nodes)
    }

    pub(super) fn navigation(
        &mut self,
        nav: &mut Navigation,
        rev: &mut Revision,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        if let Some(v) = self.catalog.opt("Names") {
            let mut names = self.doc.resolve(v)?.dict()?.clone();
            if let Some(tree) = remove(&mut names, "Dests") {
                for (key, value) in index_entries(self.doc, &tree, "Names", cancel)? {
                    let Value::Bytes(key) = key else {
                        return Err(Error::Pdf("nombre de destino"));
                    };
                    self.register(nav, key, false, &value)?;
                }
            }
            if self.base {
                nav.names = names;
            }
        }
        if let Some(v) = self.catalog.opt("Dests") {
            let entries = self.doc.resolve(v)?;
            for (key, value) in entries.dict()? {
                self.register(nav, key.clone(), true, value)?;
            }
        }
        if let Some(v) = self.catalog.opt("Outlines") {
            let root = self.doc.resolve(v)?;
            if let Some(first) = root.dict()?.opt("First") {
                nav.outlines.extend(self.siblings(
                    rev,
                    first.id()?,
                    &mut BTreeSet::new(),
                    0,
                    cancel,
                )?);
            }
        }
        if self.base
            && let Some(v) = self.catalog.opt("OpenAction")
        {
            let action = self.doc.resolve(v)?;
            nav.opening = if matches!(action, Value::Dict(_)) {
                let mut d = dict([("A", action)]);
                self.retarget(&mut d, rev, 0)?;
                remove(&mut d, "A")
            } else {
                self.destination(&action, 0)?
            };
        }
        Ok(())
    }
}

fn outlines(rev: &mut Revision, parent: Id, nodes: Vec<Node>) -> Result<usize> {
    let mut last = None;
    let mut count = 0;
    for node in nodes {
        let mut d = node.attrs;
        put(&mut d, "Parent", Value::Ref(parent));
        let id = rev.add(d, None)?;
        if let Some(prev) = last {
            put(rev.update(prev)?, "Next", Value::Ref(id));
            put(rev.update(id)?, "Prev", Value::Ref(prev));
        } else {
            put(rev.update(parent)?, "First", Value::Ref(id));
        }
        last = Some(id);
        count += 1;
        if !node.children.is_empty() {
            let size = outlines(rev, id, node.children)?;
            let signed = if node.open {
                count += size;
                size as f64
            } else {
                -(size as f64)
            };
            put(rev.update(id)?, "Count", Value::Num(signed));
        }
    }
    if let Some(id) = last {
        put(rev.update(parent)?, "Last", Value::Ref(id));
    }
    Ok(count)
}

impl Navigation {
    pub(super) fn finish(mut self, catalog: &mut Dict, rev: &mut Revision) -> Result<()> {
        for k in ["Names", "Dests", "Outlines", "OpenAction"] {
            remove(catalog, k);
        }
        let mut legacy = Dict::new();
        let mut pairs = Vec::new();
        for (key, (old, dest)) in self.destinations {
            if old {
                legacy.insert(key, dest);
            } else {
                pairs.extend([Value::Bytes(key), dest]);
            }
        }
        if !pairs.is_empty() {
            let tree = rev.add(dict([("Names", Value::Array(pairs))]), None)?;
            put(&mut self.names, "Dests", Value::Ref(tree));
        }
        if !legacy.is_empty() {
            let id = rev.add(legacy, None)?;
            put(catalog, "Dests", Value::Ref(id));
        }
        if !self.names.is_empty() {
            put(catalog, "Names", Value::Dict(self.names));
        }
        if let Some(action) = self.opening {
            put(catalog, "OpenAction", action);
        }
        if !self.outlines.is_empty() {
            let id = rev.add(dict([("Type", name("Outlines"))]), None)?;
            let total = outlines(rev, id, self.outlines)?;
            put(rev.update(id)?, "Count", number(total));
            put(catalog, "Outlines", Value::Ref(id));
        }
        Ok(())
    }
}
