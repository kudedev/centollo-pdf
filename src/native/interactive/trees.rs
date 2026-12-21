//! Búsquedas puntuales. Los índices de las etiquetas se cuentan desde cero.
use super::*;

impl Document {
    /// Etiqueta visible de una página, o su número decimal si no hay etiquetas.
    pub fn page_label(&self, page: usize) -> Result<String> {
        if page == 0 || page > self.page_count() {
            return Err(Error::Page(page));
        }
        let root = self.object(self.0.index.root)?;
        let Some(tree) = root.value.dict()?.opt("PageLabels") else {
            return Ok(page.to_string());
        };
        let index = page - 1;
        let (base, value) = self
            .tree_entry(tree, "Nums", |key| Ok(key.uint()? <= index))?
            .ok_or(Error::Pdf("inicio de etiquetas"))?;
        let d = value.dict()?;
        let mut label = match d.opt("P") {
            Some(p) => string(&self.resolve(p)?)?,
            None => String::new(),
        };
        if let Some(style) = d.opt("S") {
            let start = match d.opt("St") {
                Some(v) => self.resolve(v)?.uint()?,
                None => 1,
            };
            let n = start
                .checked_add(index - base.uint()?)
                .filter(|_| start > 0)
                .ok_or(Error::Pdf("numeración de página"))?;
            label.push_str(&format_number(self.resolve(style)?.name()?, n)?);
        }
        Ok(label)
    }

    /// Resuelve nombres de destinos locales. Los enlaces externos nunca se siguen.
    pub fn named_destination(&self, name: &str) -> Result<Option<PageRef>> {
        let root = self.object(self.0.index.root)?;
        let catalog = root.value.dict()?;
        if let Some(names) = catalog.opt("Names")
            && let Some(tree) = self.resolve(names)?.dict()?.opt("Dests")
            && let Some((_, entry)) =
                self.tree_entry(tree, "Names", |key| Ok(string(key)? == name))?
        {
            return self.destination_page(&entry).map(Some);
        }
        if let Some(v) = catalog.opt("Dests") {
            let entries = self.resolve(v)?;
            for (key, value) in entries.dict()? {
                if string(&Value::Name(key.clone()))? == name {
                    return self.destination_page(&self.resolve(value)?).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn destination_page(&self, entry: &Value) -> Result<PageRef> {
        let dest = if let Value::Dict(d) = entry {
            d.req("D")?
        } else {
            entry
        };
        if let Some(Destination::Page(page)) = self.destination(dest)? {
            Ok(page)
        } else {
            Err(Error::Pdf("destino local"))
        }
    }

    fn tree_entry(
        &self,
        root: &Value,
        kind: &str,
        accept: impl Fn(&Value) -> Result<bool>,
    ) -> Result<Option<(Value, Value)>> {
        // En orden descendente, la primera entrada numérica <= índice es
        // el comienzo del rango solicitado. Los nombres se comparan ya
        // decodificados y no admiten poda por orden Unicode.
        let mut stack = vec![root.clone()];
        let mut visited = BTreeSet::new();
        let mut budget = self.0.options.objects.min(100_000);
        while let Some(node) = stack.pop() {
            if let Value::Ref(id) = node
                && !visited.insert(id)
            {
                return Err(Error::Pdf("nodo de índice repetido"));
            }
            budget = budget
                .checked_sub(1)
                .ok_or(Error::Limit("índice de navegación"))?;
            let obj = self.resolve(&node)?;
            let d = obj.dict()?;
            if kind == "Nums"
                && let Some(v) = d.opt("Limits")
            {
                let limits = self.resolve(v)?;
                let [low, high] = limits.array()? else {
                    return Err(Error::Pdf("límites de índice"));
                };
                if low.uint()? > high.uint()? {
                    return Err(Error::Pdf("orden de límites"));
                }
                if !accept(low)? {
                    continue;
                }
            }
            if let Some(v) = d.opt("Kids") {
                let children = self.resolve(v)?;
                let kids = children.array()?;
                if kids.len() > budget.saturating_sub(stack.len()) {
                    return Err(Error::Limit("ramas de índice"));
                }
                stack.extend(kids.iter().cloned());
            } else if let Some(v) = d.opt(kind) {
                let items = self.resolve(v)?;
                let (entries, rest) = items.array()?.as_chunks::<2>();
                if !rest.is_empty() {
                    return Err(Error::Pdf("pares de índice"));
                }
                for [key, value] in entries.iter().rev() {
                    let key = self.resolve(key)?;
                    if accept(&key)? {
                        return Ok(Some((key, self.resolve(value)?)));
                    }
                }
            } else if !d.is_empty() {
                return Err(Error::Pdf("hoja de índice"));
            }
        }
        Ok(None)
    }
}

fn format_number(style: &[u8], mut n: usize) -> Result<String> {
    match style {
        b"D" => Ok(n.to_string()),
        b"A" | b"a" => {
            // PDF usa A…Z, AA…ZZ, AAA…ZZZ.
            let repeat = (n - 1) / 26 + 1;
            if repeat > 4096 {
                return Err(Error::Limit("etiqueta alfabética"));
            }
            let letter = char::from(style[0] + ((n - 1) % 26) as u8);
            Ok(std::iter::repeat_n(letter, repeat).collect())
        }
        b"R" | b"r" => {
            if n > 4_000_000 {
                return Err(Error::Limit("etiqueta romana"));
            }
            let mut s = String::new();
            for (v, symbol) in [
                (1000, "M"),
                (900, "CM"),
                (500, "D"),
                (400, "CD"),
                (100, "C"),
                (90, "XC"),
                (50, "L"),
                (40, "XL"),
                (10, "X"),
                (9, "IX"),
                (5, "V"),
                (4, "IV"),
                (1, "I"),
            ] {
                while n >= v {
                    n -= v;
                    s.push_str(symbol);
                }
            }
            if style == b"r" {
                s.make_ascii_lowercase()
            }
            Ok(s)
        }
        _ => Err(Error::Unsupported("estilo de etiqueta")),
    }
}

pub(crate) fn index_entries(
    doc: &Document,
    root: &Value,
    kind: &str,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<(Value, Value)>> {
    let limit = if kind == "Nums" { 1_100_000 } else { 100_000 };
    let mut stack = vec![root.clone()];
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    while let Some(node) = stack.pop() {
        if cancel() {
            return Err(Error::Cancelled);
        }
        if let Value::Ref(id) = node
            && !seen.insert(id)
        {
            return Err(Error::Pdf("ciclo en índice de catálogo"));
        }
        let d = doc.resolve(&node)?;
        if let Some(kids) = d.dict()?.opt("Kids") {
            let children = doc.resolve(kids)?;
            stack.extend(children.array()?.iter().rev().cloned());
        } else if let Some(names) = d.dict()?.opt(kind) {
            let entries = doc.resolve(names)?;
            let (pairs, rest) = entries.array()?.as_chunks::<2>();
            if !rest.is_empty() {
                return Err(Error::Pdf("pares de índice de catálogo"));
            }
            for [key, v] in pairs {
                out.push((doc.resolve(key)?, v.clone()));
            }
        }
        if stack.len() + seen.len() + out.len() > limit {
            return Err(Error::Limit("entradas del índice"));
        }
    }
    Ok(out)
}
