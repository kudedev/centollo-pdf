//! Conservar prefijo, estilo y contador de cada etiqueta. Se crea un rango
//! nuevo solo cuando la secuencia de números deja de ser consecutiva.
use super::navigation::index_entries;
use super::*;

#[derive(Clone, PartialEq)]
struct Rule {
    prefix: Option<Vec<u8>>,
    style: Option<Vec<u8>>,
    start: usize,
}
impl Rule {
    fn value(&self) -> Value {
        let mut d = Dict::new();
        if let Some(prefix) = &self.prefix {
            put(&mut d, "P", Value::Bytes(prefix.clone()));
        }
        if let Some(style) = &self.style {
            put(&mut d, "S", Value::Name(style.clone()));
            put(&mut d, "St", number(self.start));
        }
        Value::Dict(d)
    }
}

pub(super) struct Labels(BTreeMap<usize, Rule>);
impl Labels {
    pub fn read(doc: &Document, root: &Dict, cancel: &dyn Fn() -> bool) -> Result<Self> {
        let mut rules = BTreeMap::new();
        if let Some(v) = root.opt("PageLabels") {
            for (key, value) in index_entries(doc, v, "Nums", cancel)? {
                let base = key.uint()?;
                let value = doc.resolve(&value)?;
                let attrs = value.dict()?;
                let prefix = match attrs.opt("P").map(|v| doc.resolve(v)).transpose()? {
                    Some(Value::Bytes(b)) if b.len() <= 4096 => Some(b),
                    None => None,
                    _ => return Err(Error::Pdf("prefijo de etiqueta")),
                };
                let style = match attrs.opt("S").map(|v| doc.resolve(v)).transpose()? {
                    Some(Value::Name(b))
                        if matches!(b.as_slice(), b"D" | b"A" | b"a" | b"r" | b"R") =>
                    {
                        Some(b)
                    }
                    None => None,
                    _ => return Err(Error::Pdf("estilo de etiqueta")),
                };
                let start = match attrs.opt("St") {
                    Some(v) => doc.resolve(v)?.uint()?,
                    None => 1,
                };
                if start == 0
                    || rules
                        .insert(
                            base,
                            Rule {
                                prefix,
                                style,
                                start,
                            },
                        )
                        .is_some()
                {
                    return Err(Error::Pdf("rango de etiquetas"));
                }
            }
        }
        Ok(Self(rules))
    }
    fn at(&self, index: usize, pos: usize) -> Result<Rule> {
        if self.0.is_empty() {
            return Ok(Rule {
                prefix: None,
                style: Some(b"D".to_vec()),
                start: pos + 1,
            });
        }
        let (&first, r) = self
            .0
            .range(..=index)
            .next_back()
            .ok_or(Error::Pdf("inicio de numeración"))?;
        let mut rule = r.clone();
        if r.style.is_some() {
            rule.start = r.start.checked_add(index - first).ok_or(Error::Size)?;
        }
        Ok(rule)
    }
}

#[derive(Default)]
pub(super) struct OutputLabels {
    last: Option<Rule>,
    entries: Vec<(usize, Value)>,
    explicit: bool,
    bytes: usize,
}
impl OutputLabels {
    pub fn push(&mut self, source: &Labels, index: usize, pos: usize, limit: usize) -> Result<()> {
        self.explicit |= !source.0.is_empty();
        let rule = source.at(index, pos)?;
        if let Some(last) = &mut self.last
            && last.style.is_some()
        {
            last.start = last.start.checked_add(1).ok_or(Error::Size)?;
        }
        if self.last.as_ref() != Some(&rule) {
            self.bytes = self
                .bytes
                .saturating_add(128 + rule.prefix.as_ref().map_or(0, Vec::len));
            if self.bytes > limit && self.explicit {
                return Err(Error::Limit("etiquetas de página"));
            }
            self.entries.push((pos, rule.value()));
        }
        self.last = Some(rule);
        Ok(())
    }
    pub fn finish(
        self,
        catalog: &mut Dict,
        rev: &mut Revision,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        if !self.explicit {
            return Ok(());
        }
        let mut level = vec![];
        for chunk in self.entries.chunks(64) {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let first = chunk[0].0;
            let last = chunk[chunk.len() - 1].0;
            let mut pairs = Vec::with_capacity(chunk.len() * 2);
            for (k, v) in chunk {
                pairs.extend([number(*k), v.clone()]);
            }
            let mut d = dict([("Nums", Value::Array(pairs))]);
            if self.entries.len() > 64 {
                put(
                    &mut d,
                    "Limits",
                    Value::Array(vec![number(first), number(last)]),
                );
            }
            level.push((first, last, rev.add(d, None)?));
        }
        while level.len() > 1 {
            let mut next = Vec::new();
            for chunk in level.chunks(64) {
                if cancel() {
                    return Err(Error::Cancelled);
                }
                let first = chunk[0].0;
                let last = chunk[chunk.len() - 1].1;
                let kids = chunk.iter().map(|&(_, _, id)| Value::Ref(id)).collect();
                let mut d = dict([("Kids", Value::Array(kids))]);
                if level.len() > 64 {
                    put(
                        &mut d,
                        "Limits",
                        Value::Array(vec![number(first), number(last)]),
                    );
                }
                next.push((first, last, rev.add(d, None)?));
            }
            level = next;
        }
        put(catalog, "PageLabels", Value::Ref(level[0].2));
        Ok(())
    }
}
