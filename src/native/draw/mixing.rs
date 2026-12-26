//! Averigua si dentro de un grupo se usa algún modo de mezcla. Solo entonces
//! hace falta copiar a la capa el color que hay debajo.
use super::*;
use std::collections::HashSet;

/// Objetos que se leen como mucho. Con más se supone que hay mezclas.
const BUDGET: usize = 1024;
const DEPTH: usize = 24;

/// Lo que ya se sabe de los objetos de la página.
#[derive(Default)]
pub(super) struct Mixing {
    plain: HashSet<Id>,
    mixed: HashSet<Id>,
}
impl Mixing {
    /// Si el contenido del objeto `id`, con estos recursos, puede depender del fondo.
    pub(super) fn inside(&mut self, doc: &Document, id: Id, resources: &Dict) -> bool {
        if self.plain.contains(&id) {
            return false;
        }
        if self.mixed.contains(&id) {
            return true;
        }
        let mut search = Search {
            doc,
            plain: &self.plain,
            seen: HashSet::from([id]),
            depth: 0,
        };
        let found = search.resources(resources);
        if found {
            self.mixed.insert(id);
        } else {
            let seen = search.seen;
            self.plain.extend(seen);
        }
        found
    }
}
struct Search<'a> {
    doc: &'a Document,
    plain: &'a HashSet<Id>,
    seen: HashSet<Id>,
    depth: usize,
}
/// Lo que se mira en cada diccionario de un tipo de recurso.
type Look<'a> = fn(&mut Search<'a>, &Dict) -> bool;
impl<'a> Search<'a> {
    fn resources(&mut self, resources: &Dict) -> bool {
        if self.depth == DEPTH {
            return true;
        }
        self.depth += 1;
        let kinds: [(&str, Look<'a>); 4] = [
            ("ExtGState", Self::parameters),
            ("XObject", Self::content),
            ("Pattern", Self::content),
            ("Font", Self::content),
        ];
        let found = kinds.iter().any(|&(key, look)| {
            resources.opt(key).is_some_and(|list| {
                self.visit(list, |search, list| {
                    list.values().any(|entry| search.visit(entry, look))
                })
            })
        });
        self.depth -= 1;
        found
    }
    /// Pasa un diccionario a `look` si no se ha visto antes. Lo que no se
    /// puede leer tampoco se dibujará.
    fn visit(&mut self, value: &Value, look: impl FnOnce(&mut Self, &Dict) -> bool) -> bool {
        let Value::Ref(id) = value else {
            return value.dict().is_ok_and(|dict| look(self, dict));
        };
        if self.plain.contains(id) || !self.seen.insert(*id) {
            return false;
        }
        if self.seen.len() > BUDGET {
            return true;
        }
        match self.doc.object(*id).map(|object| object.value) {
            Ok(Value::Dict(dict)) => look(self, &dict),
            Ok(next @ Value::Ref(_)) => self.visit(&next, look),
            _ => false,
        }
    }
    fn parameters(&mut self, state: &Dict) -> bool {
        let doc = self.doc;
        let mode = |v: &Value| layers::blending(&doc.resolve(v)?);
        // La sobreimpresión en modo 1 se simula multiplicando.
        state
            .opt("BM")
            .is_some_and(|v| !matches!(mode(v), Ok(centollo_raster::Blend::Normal)))
            || state.opt("OPM").is_some_and(|v| *v != Value::Num(0.))
            || state.opt("Font").is_some_and(|v| match v {
                Value::Array(font) => font
                    .first()
                    .is_some_and(|font| self.visit(font, Self::content)),
                _ => true,
            })
    }
    /// Formularios, patrones y fuentes: lo que cada uno lleva dentro.
    fn content(&mut self, dict: &Dict) -> bool {
        dict.opt("ExtGState")
            .is_some_and(|v| self.visit(v, Self::parameters))
            || dict
                .opt("Resources")
                .is_some_and(|v| self.visit(v, Self::resources))
    }
}
