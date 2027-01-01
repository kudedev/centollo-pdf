use super::{Document, Error, Result};
use crate::limits;
use centollo_raster::Matrix;
use centollo_syntax::{Dict, Error::Invalid, Id, Keys, Value};
use leaves::{Leaves, Seen};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(feature = "write")]
pub(super) mod content;
mod leaves;

#[derive(Clone, Default)]
struct Inherited {
    media: Option<[f64; 4]>,
    crop: Option<[f64; 4]>,
    rotate: i32,
    resources: Option<Arc<Value>>,
}

struct Layout {
    id: Id,
    value: Value,
    state: Inherited,
    size: [f64; 2],
    matrix: Matrix,
    #[cfg(feature = "write")]
    crop: [f64; 4],
    #[cfg(feature = "write")]
    unit: f64,
}

pub(crate) struct Page {
    #[cfg(feature = "write")]
    pub id: Id,
    #[cfg(feature = "write")]
    pub rotation: i32,
    #[cfg(feature = "write")]
    pub media: [f64; 4],
    #[cfg(feature = "write")]
    pub crop: [f64; 4],
    #[cfg(feature = "write")]
    pub unit: f64,
    #[cfg(feature = "write")]
    pub resource_source: Option<Arc<Value>>,
    pub size: [f64; 2],
    pub matrix: Matrix,
    pub resources: Dict,
    pub contents: Vec<Id>,
    pub annotations: Vec<Value>,
}
/// Geometría y referencia de una hoja. Es pública en `structure`.
#[cfg(feature = "write")]
pub struct PageInfo {
    pub id: Id,
    pub unit: f64,
    pub matrix: [f64; 6],
    pub size: [f64; 2],
    pub rotation: i32,
}
type Node = (Id, Arc<Inherited>);
pub(super) struct Tree {
    pub count: usize,
    todo: Vec<Node>,
    seen: Seen,
    leaves: Leaves,
    // Los atributos de página se heredan por intervalos contiguos. El
    // índice guarda una referencia por cambio, no una por hoja.
    ranges: Vec<(usize, Arc<Inherited>)>,
    failed: bool,
    pub(super) allow_repeated_tail: bool,
    compact: Option<Compact>,
    root: Id,
    /// Hojas de un árbol dañado, solo para mostrarlo.
    survey: Option<Vec<Node>>,
}
impl Tree {
    pub fn new(root: Id, count: usize) -> Self {
        Self {
            count,
            todo: vec![(root, Arc::default())],
            seen: Seen::default(),
            leaves: Leaves::default(),
            ranges: vec![],
            failed: false,
            allow_repeated_tail: false,
            compact: None,
            root,
            survey: None,
        }
    }
    /// Recorre todo el árbol sin contar con sus recuentos y saltando las ramas
    /// que no se entienden. Devuelve el número de hojas.
    pub fn survey(&mut self, doc: &Document) -> Result<usize> {
        let options = doc.options();
        let mut leaves = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![(self.root, Arc::<Inherited>::default())];
        while let Some((id, mut inherited)) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            if seen.len() + todo.len() > options.objects {
                return Err(Error::Limit("hijos de páginas"));
            }
            let value = match doc.object(id) {
                Ok(object) => object.value,
                Err(Error::Pdf(_)) => continue,
                Err(e) => return Err(e),
            };
            let Value::Dict(d) = &value else { continue };
            let kids = match d.opt("Kids").map(|v| doc.resolve(v)) {
                Some(Ok(Value::Array(kids))) => kids,
                _ if d.opt("Type").and_then(|v| v.name().ok()) == Some(b"Pages") => continue,
                _ => {
                    if leaves.len() >= options.pages.min(super::MAX_PAGES) {
                        return Err(Error::Limit("páginas"));
                    }
                    leaves.push((id, inherited));
                    continue;
                }
            };
            inherit(doc, d, &mut inherited)?;
            let kids = kids.iter().rev().filter_map(|kid| kid.id().ok());
            todo.extend(kids.map(|kid| (kid, inherited.clone())));
        }
        if leaves.is_empty() {
            return Err(Invalid("árbol de páginas").into());
        }
        let count = leaves.len();
        self.survey = Some(leaves);
        Ok(count)
    }
    fn leaf(&mut self, id: Id, inherited: Arc<Inherited>) {
        if self
            .ranges
            .last()
            .is_none_or(|(_, state)| !Arc::ptr_eq(state, &inherited))
        {
            self.ranges.push((self.leaves.len(), inherited));
        }
        self.leaves.push(id)
    }
    // Consumir una secuencia de ramas binarias con hoja inicial y
    // atributos constantes. Cada hijo se comprueba antes de seguir.
    fn chain(&mut self, doc: &Document, n: usize) -> Result<()> {
        let Some(map) = &self.compact else {
            return Ok(());
        };
        let todo = self.todo.len();
        let Some((id, inherited)) = self.todo.last_mut() else {
            return Ok(());
        };
        if id.1 != 0 {
            return Ok(());
        }
        let capacity = map.capacity;
        let mut new_range = self
            .ranges
            .last()
            .is_none_or(|(_, state)| !Arc::ptr_eq(state, inherited));
        let mut start = true;
        while self.leaves.len() < n {
            // Un tramo ya recorrido se añade entero. Lo que no quepa en los
            // límites sigue paso a paso, y falla donde siempre.
            if (start || anchor(id.0))
                && let Some(run) = map.runs.get(&id.0)
                && self.leaves.len() + run.steps.len() <= n
                && todo + self.seen.count + 2 * run.steps.len() <= doc.options().objects
            {
                if new_range {
                    self.ranges.push((self.leaves.len(), inherited.clone()));
                    new_range = false;
                }
                self.leaves.queue(id.0, run.steps.len());
                self.seen.count += 2 * run.steps.len();
                *id = Id(run.next, 0);
                start = false;
                continue;
            }
            start = false;
            let Some([first, second]) = map.pair(id.0) else {
                break;
            };
            if todo + self.seen.count + 2 > doc.options().objects {
                return Err(Invalid("hijos de páginas").into());
            }
            let child = Id(first, 0);
            if !self.seen.insert(*id, capacity) || !self.seen.insert(child, capacity) {
                return Err(Invalid("árbol de páginas").into());
            }
            *id = Id(second, 0);
            if new_range {
                self.ranges.push((self.leaves.len(), inherited.clone()));
                new_range = false;
            }
            self.leaves.push(child);
        }
        Ok(())
    }
    // Entregar el diccionario que acabamos de validar al consumidor de la
    // hoja. El índice permanente conserva solo referencias e intervalos.
    fn advance(&mut self, doc: &Document) -> Result<Option<(Id, Value)>> {
        let (id, mut inherited) = self.todo.pop().ok_or(Invalid("recuento de páginas"))?;
        if !self.seen.insert(id, doc.index().capacity()) {
            return Err(Invalid("árbol de páginas").into());
        }
        if id.1 == 0
            && let Some(map) = &self.compact
            && let [start, len] = map.node(id.0)
        {
            if len == u32::MAX {
                if self.leaves.len() >= self.count {
                    return Err(Invalid("recuento de páginas").into());
                }
                self.leaf(id, inherited);
                return Ok(None);
            }
            if len & PAIR != 0 {
                if self.todo.len() + self.seen.count + 2 > doc.options().objects {
                    return Err(Invalid("hijos de páginas").into());
                }
                self.todo.push((Id(len ^ PAIR, 0), inherited.clone()));
                self.todo.push((Id(start, 0), inherited));
                return Ok(None);
            }
            if len > 0 {
                let len = if len & ATTRS != 0 {
                    inherit(doc, &map.inherited[&id.0], &mut inherited)?;
                    len & !ATTRS
                } else {
                    len
                };
                if self.todo.len() + self.seen.count + len as usize > doc.options().objects {
                    return Err(Invalid("hijos de páginas").into());
                }
                for child in map.kids[start as usize..][..len as usize].iter().rev() {
                    self.todo.push((*child, inherited.clone()))
                }
                return Ok(None);
            }
        }
        let object = doc.object(id)?;
        let d = object.value.dict()?;
        match d.req("Type")?.name()? {
            b"Pages" => {
                let indirect;
                let kids = match d.req("Kids")? {
                    Value::Array(children) => children.as_slice(),
                    v => {
                        indirect = doc.resolve(v)?;
                        indirect.array()?
                    }
                };
                if kids.is_empty()
                    || kids.len() + self.seen.count + self.todo.len() > doc.options().objects
                {
                    return Err(Invalid("hijos de páginas").into());
                }
                inherit(doc, d, &mut inherited)?;
                for child in kids.iter().rev() {
                    self.todo.push((child.id()?, inherited.clone()))
                }
            }
            b"Page" => {
                if self.leaves.len() >= self.count {
                    return Err(Invalid("recuento de páginas").into());
                }
                self.leaf(id, inherited);
                return Ok(Some((id, object.value)));
            }
            _ => return Err(Invalid("tipo de página").into()),
        }
        Ok(None)
    }
    pub fn locate(&mut self, doc: &Document, key: Id) -> Result<usize> {
        if let Some(leaves) = &self.survey {
            let found = leaves.iter().position(|(id, _)| *id == key);
            let missing = Invalid("destino ajeno al árbol de páginas");
            return Ok(found.ok_or(missing)? + 1);
        }
        if self.failed {
            return Err(Invalid("árbol de páginas").into());
        }
        if let Some(i) = self.leaves.position(key) {
            return Ok(i + 1);
        }
        while self.leaves.len() < self.count {
            if self.leaves.len() >= 4096 && self.compact.is_none() {
                self.compact = Some(Compact::build(doc)?)
            }
            if let Err(e) = self.advance(doc) {
                self.failed = true;
                return Err(e);
            }
            let count = self.leaves.len();
            if count > 0 && self.leaves.get(count - 1) == key {
                return Ok(count);
            }
        }
        Err(Invalid("destino ajeno al árbol de páginas").into())
    }
    pub(super) fn page_id(&mut self, doc: &Document, n: usize) -> Result<Id> {
        Ok(self.layout(doc, n)?.id)
    }
    fn layout(&mut self, doc: &Document, n: usize) -> Result<Layout> {
        if self.survey.is_none() {
            match self.walk(doc, n) {
                Err(Error::Pdf(_)) if doc.preview() => self.survey(doc)?,
                result => return result,
            };
        }
        let leaves = self.survey.as_deref().unwrap_or(&[]);
        let index = n.checked_sub(1).ok_or(Error::Page(n))?;
        let (id, state) = leaves.get(index).ok_or(Error::Page(n))?;
        Self::leaf_layout(doc, *id, state.as_ref().clone(), None)
    }
    /// Avanza por el árbol, que debe ser correcto, hasta la página `n`.
    fn walk(&mut self, doc: &Document, n: usize) -> Result<Layout> {
        if self.failed {
            return Err(Invalid("árbol de páginas").into());
        }
        if n == 0 || n > self.count {
            return Err(Error::Page(n));
        }
        let mut parsed = None;
        // Saltos intermedios en documentos grandes: si las hojas vecinas
        // comparten flujos, basta resolver lo que toca el recorrido. Pasar al
        // índice compacto si se dispersan. No usar /Count para saltar ramas.
        if self.compact.is_none() && n > self.leaves.len() + 4096 && n <= self.count / 8 {
            let start = doc.index().block_loads();
            let mut probe = 0usize;
            while self.leaves.len() < n && probe < 65536 {
                if probe.is_multiple_of(32) && doc.index().block_loads().saturating_sub(start) >= 64
                {
                    break;
                }
                parsed = self.advance(doc).inspect_err(|_| self.failed = true)?;
                probe += 1;
            }
        }
        // Un salto distante sobre objetos comprimidos dispersos provocaría
        // la relectura de los mismos bloques en cada paso del árbol.
        if self.compact.is_none() && n > self.leaves.len() + 4096 {
            self.leaves.reserve(n);
            self.compact = Some(Compact::build(doc)?)
        }
        while self.leaves.len() < n {
            if let Err(e) = self.chain(doc, n) {
                self.failed = true;
                return Err(e);
            }
            if self.leaves.len() == n {
                break;
            }
            parsed = self.advance(doc).inspect_err(|_| self.failed = true)?;
        }
        if let Some(map) = &self.compact {
            let quota = self
                .leaves
                .many()
                .then(|| crate::workers::Workers::reserve(doc.options().threads.clamp(1, 20)));
            let shape = (map.capacity, quota.map_or(1, |quota| quota.0));
            if !self.leaves.settle(&map.runs, &mut self.seen, shape) {
                self.failed = true;
                return Err(Invalid("árbol de páginas").into());
            }
        }
        if n == self.count && !self.todo.is_empty() {
            if !self.allow_repeated_tail || self.todo.iter().any(|(id, _)| !self.seen.contains(*id))
            {
                return Err(Invalid("recuento de páginas").into());
            }
            self.todo.clear();
        }
        if self.todo.is_empty() && self.leaves.len() == self.count {
            self.compact = None;
            self.seen = Seen::default();
        }
        let id = self.leaves.get(n - 1);
        let index = self.ranges.partition_point(|(start, _)| *start < n);
        let state = self.ranges[index - 1].1.as_ref().clone();
        Self::leaf_layout(doc, id, state, parsed)
    }
    fn leaf_layout(
        doc: &Document,
        id: Id,
        mut state: Inherited,
        parsed: Option<(Id, Value)>,
    ) -> Result<Layout> {
        let value = match parsed {
            // Un salto puede haber terminado a través del índice compacto.
            Some((leaf, value)) if leaf == id => value,
            _ => doc.object(id)?.value,
        };
        let d = value.dict()?;
        boxes(doc, d, &mut state)?;
        let usable = |&[x, y, a, b]: &[f64; 4]| x < a && y < b;
        if doc.preview() && state.media.as_ref().is_none_or(|m| !usable(m)) {
            // Si falta el papel o es nulo, conservar el recorte
            // utilizable. Sin otra pista usar Carta (en puntos PDF).
            state.media = Some(state.crop.filter(usable).unwrap_or([0., 0., 612., 792.]));
        }
        let media = state.media.ok_or(Invalid("MediaBox"))?;
        let [x, y, a, b] = media;
        let mut bounds = media;
        if let Some([l, t, r, h]) = state.crop {
            let intersection = [x.max(l), y.max(t), a.min(r), b.min(h)];
            if !doc.preview() || usable(&intersection) {
                bounds = intersection;
            }
        }
        let scale = d
            .opt("UserUnit")
            .map(|v| doc.resolve(v)?.number().map_err(Error::from))
            .transpose();
        let scale = match scale {
            Err(Error::Pdf(_)) if doc.preview() => None,
            Ok(Some(scale)) if doc.preview() && scale <= 0. => None,
            scale => scale?,
        }
        .unwrap_or(1.);
        let (matrix, size) = geometry(bounds, state.rotate, scale)?;
        Ok(Layout {
            id,
            value,
            state,
            matrix,
            size,
            #[cfg(feature = "write")]
            crop: bounds,
            #[cfg(feature = "write")]
            unit: scale,
        })
    }

    #[cfg(feature = "write")]
    pub(super) fn page_info(&mut self, doc: &Document, n: usize) -> Result<PageInfo> {
        let p = self.layout(doc, n)?;
        Ok(PageInfo {
            id: p.id,
            unit: p.unit,
            matrix: p.matrix.0,
            size: p.size,
            rotation: p.state.rotate.rem_euclid(360),
        })
    }

    pub fn page(&mut self, doc: &Document, n: usize) -> Result<Page> {
        // Al mostrar, lo que no se entiende de una página se deja vacío.
        let tolerant = doc.preview();
        let layout = self.layout(doc, n)?;
        let d = layout.value.dict()?;
        let mut state = layout.state;
        if let Some(v) = d.opt("Resources") {
            state.resources = Some(Arc::new(v.clone()));
        }
        let resources = match state.resources.as_ref().map(|v| doc.resolve(v)) {
            None => Dict::new(),
            Some(Ok(Value::Dict(d))) => d,
            Some(Ok(_) | Err(Error::Pdf(_))) if tolerant => Dict::new(),
            Some(value) => value?.dict()?.clone(),
        };
        let mut contents = Vec::new();
        if let Some(value) = d.opt("Contents") {
            let resolved = match doc.resolve(value) {
                Err(Error::Pdf(_)) if tolerant => Value::Null,
                resolved => resolved?,
            };
            match resolved {
                Value::Array(a) => {
                    for item in a {
                        match item.id() {
                            Ok(id) => contents.push(id),
                            Err(_) if tolerant => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                Value::Dict(_) => contents.push(value.id()?),
                Value::Null => {}
                _ if tolerant => {}
                _ => return Err(Invalid("Contents").into()),
            }
        }
        let annotations = match d.opt("Annots").map(|a| doc.resolve(a)) {
            None => vec![],
            Some(Ok(Value::Array(list))) => list,
            Some(Ok(_) | Err(Error::Pdf(_))) if tolerant => vec![],
            Some(value) => value?.array()?.to_vec(),
        };
        Ok(Page {
            #[cfg(feature = "write")]
            id: layout.id,
            #[cfg(feature = "write")]
            rotation: state.rotate.rem_euclid(360),
            size: layout.size,
            matrix: layout.matrix,
            #[cfg(feature = "write")]
            media: state.media.ok_or(Invalid("MediaBox"))?,
            #[cfg(feature = "write")]
            crop: layout.crop,
            #[cfg(feature = "write")]
            unit: layout.unit,
            #[cfg(feature = "write")]
            resource_source: state.resources.clone(),
            resources,
            contents,
            annotations,
        })
    }
}
pub(super) fn geometry(
    [x, y, a, b]: [f64; 4],
    rotation: i32,
    scale: f64,
) -> Result<(Matrix, [f64; 2])> {
    if x >= a || y >= b || !(0.0..=75000.).contains(&scale) || scale == 0. {
        return Err(Error::Size);
    }
    let w = (a - x) * scale;
    let h = (b - y) * scale;
    let (base, size) = match rotation.rem_euclid(360) {
        0 => ([1., 0., 0., -1., -x, b], [w, h]),
        90 => ([0., 1., 1., 0., -y, -x], [h, w]),
        180 => ([-1., 0., 0., 1., a, -y], [w, h]),
        270 => ([0., -1., -1., 0., b, a], [h, w]),
        _ => return Err(Invalid("rotación").into()),
    };
    if !size.iter().all(|v| *v > 0. && *v <= 1.1e9) {
        return Err(Error::Size);
    }
    Ok((Matrix(base.map(|n| n * scale)), size))
}

fn inherit(doc: &Document, d: &Dict, base: &mut Arc<Inherited>) -> Result<()> {
    if let Some(v) = d.opt("Resources") {
        Arc::make_mut(base).resources = Some(Arc::new(v.clone()));
    }
    if ["MediaBox", "CropBox", "Rotate"]
        .iter()
        .any(|k| d.opt(k).is_some())
    {
        boxes(doc, d, Arc::make_mut(base))?;
    }
    Ok(())
}

fn boxes(doc: &Document, d: &Dict, state: &mut Inherited) -> Result<()> {
    for key in ["MediaBox", "CropBox", "Rotate"] {
        let Some(value) = d.opt(key) else { continue };
        match attribute(doc, key, value, state) {
            // Al mostrar vale lo heredado, o lo habitual si no hay nada.
            Err(Error::Pdf(_)) if doc.preview() => {}
            result => result?,
        }
    }
    Ok(())
}
fn attribute(doc: &Document, key: &str, value: &Value, state: &mut Inherited) -> Result<()> {
    match key {
        "Rotate" => {
            let v = doc.resolve(value)?;
            if v == Value::Null {
                return Ok(());
            }
            let v = v.number()?;
            if v.fract() != 0. || v.abs() > i32::MAX as f64 || doc.preview() && v % 90. != 0. {
                return Err(Invalid("rotación").into());
            }
            state.rotate = v as i32
        }
        _ => {
            let [x, y, a, b] = match value {
                Value::Array(_) => value.numbers()?,
                _ => doc.resolve(value)?.numbers()?,
            };
            let bounds = Some([x.min(a), y.min(b), x.max(a), y.max(b)]);
            if key == "MediaBox" {
                state.media = bounds
            } else {
                state.crop = bounds
            }
        }
    }
    Ok(())
}

// Diccionarios planos frecuentes de un índice de páginas. No se
// materializan nombres, vectores ni mapas. Las variantes con atributos
// heredables, claves escapadas o valores complejos pasan al analizador.
const PAIR: u32 = 1 << 30;
const ATTRS: u32 = 1 << 31;
fn links(object: &[u8]) -> Option<[u32; 2]> {
    use centollo_syntax::delimiter;
    fn skip(r: &mut &[u8]) {
        while let [b' ' | b'\n' | b'\r' | b'\t', rest @ ..] = *r {
            *r = rest;
        }
    }
    // Dejar los enteros largos, los comentarios y la sintaxis no canónica al
    // lector general.
    #[inline]
    fn number(r: &mut &[u8]) -> Option<u32> {
        skip(r);
        let mut value = 0;
        for (i, &byte) in r.iter().take(10).enumerate() {
            let digit = byte.wrapping_sub(b'0');
            if digit > 9 {
                *r = &r[i..];
                return (i > 0 && delimiter(byte)).then_some(value);
            }
            if i == 9 {
                break;
            }
            value = value * 10 + u32::from(digit);
        }
        None
    }
    #[inline]
    fn reference(r: &mut &[u8]) -> Option<u32> {
        let n = number(r)?;
        *r = r.strip_prefix(b" 0 R").filter(|r| ends(r))?;
        Some(n)
    }
    fn ends(r: &[u8]) -> bool {
        r.first().is_some_and(|&b| delimiter(b))
    }
    #[inline(always)]
    fn key<'a>(r: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
        r.strip_prefix(name).filter(|r| ends(r))
    }
    fn open(r: &mut &[u8], byte: u8) -> Option<()> {
        skip(r);
        *r = r.strip_prefix(&[byte])?;
        Some(())
    }
    let mut r = object;
    skip(&mut r);
    r = r.strip_prefix(b"<<")?;
    let mut leaf = None;
    let mut pair = None;
    // La caja propia de una hoja se lee al llegar a ella. La de una rama se
    // hereda, y pasa al analizador.
    let mut boxed = false;
    for _ in 0..12 {
        skip(&mut r);
        if r.starts_with(b">>") {
            return match (leaf?, boxed) {
                (true, _) => Some([0, u32::MAX]),
                (_, false) => pair,
                _ => None,
            };
        }
        r = r.strip_prefix(b"/")?;
        // Pocas claves empiezan igual: el primer byte ahorra las demás.
        let first = *r.first()?;
        let named = |name: &[u8]| (first == name[0]).then(|| key(r, name)).flatten();
        if let Some(rest) = named(b"Type") {
            r = rest;
            open(&mut r, b'/')?;
            if let Some(rest) = key(r, b"Page") {
                (leaf, r) = (Some(true), rest);
            } else {
                (leaf, r) = (Some(false), key(r, b"Pages")?);
            }
        } else if let Some(rest) = named(b"Parent").or_else(|| named(b"Contents")) {
            r = rest;
            reference(&mut r)?;
        } else if let Some(rest) = named(b"Kids") {
            r = rest;
            open(&mut r, b'[')?;
            pair = Some([reference(&mut r)?, PAIR | reference(&mut r)?]);
            open(&mut r, b']')?;
        } else if let Some(rest) = named(b"Count") {
            r = rest;
            number(&mut r)?;
        } else if let Some(rest) = named(b"MediaBox") {
            r = rest;
            open(&mut r, b'[')?;
            let len = r
                .iter()
                .take(128)
                .position(|b| !matches!(b, b'0'..=b'9' | b'.' | b'-' | b' '))?;
            r = r[len..].strip_prefix(b"]")?;
            boxed = true;
        } else if named(b"Title")
            .or_else(|| named(b"Prev"))
            .or_else(|| named(b"Next"))
            .or_else(|| named(b"Dest"))
            .is_some()
        {
            // No construir el diccionario de un posible marcador aquí.
            // Una referencia desde el árbol siempre pasa por doc.object
            // si no tiene una entrada en el índice compacto.
            return Some([0, 0]);
        } else {
            return None;
        }
    }
    None
}
// Índice secundario de enlaces. Las cajas y recursos heredados se
// materializan en el camino real. Nunca se salta un hijo por su /Count.
#[derive(Default)]
struct Compact {
    // Dos enteros por objeto. Cada franja se reserva al escribir en ella, y
    // los hilos la comparten sin esperar.
    nodes: Vec<OnceLock<Vec<AtomicU64>>>,
    capacity: usize,
    runs: HashMap<u32, Run>,
    kids: Vec<Id>,
    // Solo atributos simples en ramas dispersas. El bit alto de la
    // longitud evita otra búsqueda para las ramas sin atributos.
    inherited: HashMap<u32, Dict>,
}
/// Objetos de cada franja del índice compacto.
const STRIPE: usize = 1 << 16;
/// Ramas entre dos cortes de una cadena, de media.
const STRIDE: usize = 1 << 10;
/// Tramo de ramas binarias con una hoja delante.
struct Run {
    steps: Vec<[u32; 2]>,
    next: u32,
}
// Los números de objeto pueden seguir cualquier orden. Mezclar sus bits
// reparte los cortes por toda la cadena.
fn anchor(id: u32) -> bool {
    id.wrapping_mul(0x9e37_79b1) >> (32 - STRIDE.trailing_zeros()) == 0
}
impl Compact {
    fn node(&self, id: u32) -> [u32; 2] {
        let id = id as usize;
        let value = self
            .nodes
            .get(id / STRIPE)
            .and_then(OnceLock::get)
            .map_or(0, |stripe| stripe[id % STRIPE].load(Ordering::Relaxed));
        [value as u32, (value >> 32) as u32]
    }
    fn set(&self, id: u32, [a, b]: [u32; 2]) {
        let id = id as usize;
        if let Some(stripe) = self.nodes.get(id / STRIPE) {
            let stripe = stripe.get_or_init(|| {
                std::iter::repeat_with(AtomicU64::default)
                    .take(STRIPE)
                    .collect()
            });
            stripe[id % STRIPE].store(u64::from(b) << 32 | u64::from(a), Ordering::Relaxed);
        }
    }
    /// Hoja y rama siguiente de una rama binaria sin atributos.
    fn pair(&self, id: u32) -> Option<[u32; 2]> {
        let [first, second] = self.node(id);
        (second & (PAIR | ATTRS) == PAIR && self.node(first)[1] == u32::MAX)
            .then_some([first, second ^ PAIR])
    }
    /// Ramas de la franja siguiente en las que empieza un tramo. Falso si no
    /// quedan franjas.
    fn starts(&self, next: &AtomicUsize, starts: &mut Vec<u32>) -> bool {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(stripe) = self.nodes.get(i) else {
            return false;
        };
        for (j, value) in stripe.get().into_iter().flatten().enumerate() {
            let value = value.load(Ordering::Relaxed);
            let [start, len] = [value as u32, (value >> 32) as u32];
            let id = (i * STRIPE + j) as u32;
            if len == u32::MAX || len == 0 {
                continue;
            }
            if len & PAIR != 0 {
                if anchor(id) {
                    starts.push(id);
                }
            } else if len == ATTRS | 2
                && let Some(&Id(id, 0)) = self.kids.get(start as usize + 1)
                && !anchor(id)
            {
                starts.push(id);
            }
        }
        true
    }
    // Un árbol degenerado es una lista enlazada con un salto de memoria por
    // página. Recorrerla a la vez desde cortes repartidos deja al recorrido
    // ordenado la unión de los tramos y la comprobación de repetidos.
    fn trace(&mut self, tasks: usize) {
        /// Tramos que un hilo recorre a la vez. Cada paso espera a la
        /// memoria, y las esperas de varios se solapan.
        const WALKS: usize = 8;
        let runs = Mutex::new(HashMap::new());
        let next = AtomicUsize::new(0);
        let map = &*self;
        leaves::share(tasks, &|| {
            let mut found = Vec::new();
            let mut starts = Vec::new();
            let mut walks: Vec<(u32, Run)> = Vec::with_capacity(WALKS);
            loop {
                while walks.len() < WALKS {
                    let Some(start) = starts.pop() else {
                        if map.starts(&next, &mut starts) {
                            continue;
                        }
                        break;
                    };
                    let steps = Vec::with_capacity(STRIDE);
                    walks.push((start, Run { steps, next: start }));
                }
                if walks.is_empty() {
                    break;
                }
                let mut i = 0;
                while let Some((_, run)) = walks.get_mut(i) {
                    let pair = map.pair(run.next);
                    if let Some([leaf, second]) = pair {
                        run.steps.push([run.next, leaf]);
                        run.next = second;
                        if !anchor(second) && run.steps.len() < 16 * STRIDE {
                            i += 1;
                            continue;
                        }
                    }
                    let walk = walks.swap_remove(i);
                    if walk.1.steps.len() > 1 {
                        found.push(walk);
                    }
                }
            }
            if let Ok(mut runs) = runs.lock() {
                runs.extend(found);
            }
        });
        self.runs = runs.into_inner().unwrap_or_default();
    }
    fn build(doc: &Document) -> Result<Self> {
        let index = doc.index();
        let quota = crate::workers::Workers::reserve(doc.options().threads.clamp(1, 20));
        let tasks = quota.0;
        let blocks = index.packed_blocks(tasks);
        if blocks.is_empty() {
            return Ok(Self::default());
        }
        let capacity = index.capacity();
        let mut map = Self {
            nodes: std::iter::repeat_with(OnceLock::new)
                .take(capacity.div_ceil(STRIPE))
                .collect(),
            capacity,
            ..Default::default()
        };
        let total = AtomicU64::new(0);
        let pairs = AtomicUsize::new(0);
        let lock = Mutex::new((Vec::new(), HashMap::new()));
        // Los flujos pueden contener cantidades de objetos muy distintas.
        // Cada trabajador pide otro bloque cuando acaba el suyo.
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = vec![];
            let scan = || -> Result<()> {
                let mut nodes = Vec::new();
                let mut scratch = vec![0; limits::NODES];
                let mut children = Vec::new();
                let mut attrs = HashMap::new();
                while let Some(&block) = blocks.get(next.fetch_add(1, Ordering::Relaxed)) {
                    nodes.clear();
                    children.clear();
                    attrs.clear();
                    let result = index.visit_block_at(
                                doc.bytes(),
                                block,
                                &mut scratch,
                                |out, offset| doc.bytes().read_exact_at(out, offset),
                                |id, mut cursor| {
                                    if let Some([a,b])=links(cursor.rest()) {
                                        if b!=0 {
                                            nodes.push((id,a,b));
                                        }
                                        return;
                                    }
                                    let Ok(value)=cursor.value() else{return};
                                    let Ok(d) = value.dict() else { return };
                                    match d.opt("Type").and_then(|v| v.name().ok()) {
                                        Some(b"Page") => nodes.push((id, 0, u32::MAX)),
                                        Some(b"Pages") => {
                                            let Some(Value::Array(kids)) = d.opt("Kids") else {
                                                return;
                                            };
                                            if kids.is_empty() {
                                                return;
                                            }
                                            let start = children.len();
                                            for kid in kids {
                                                let Ok(k) = kid.id() else {
                                                    children.truncate(start);
                                                    return;
                                                };
                                                children.push(k)
                                            }
                                            let mut fields=Dict::new();
                                            for k in ["MediaBox","CropBox","Rotate","Resources"] {
                                                if let Some(v)=d.opt(k) {
                                                    if !matches!(v,Value::Num(_)|Value::Ref(_))
                                                        && !matches!(v,Value::Array(a) if a.len()==4 && a.iter().all(|n| matches!(n,Value::Num(_)))) {
                                                        children.truncate(start);
                                                        return;
                                                    }
                                                    fields.insert(k.as_bytes().to_vec(),v.clone());
                                                }
                                            }
                                            if !fields.is_empty() {
                                                if attrs.len()>=1024 {children.truncate(start);return;}
                                                attrs.insert(id.0,fields);
                                            }
                                            nodes.push((id, start as u32, kids.len() as u32));
                                        }
                                        _ => {}
                                    }
                                },
                            );
                    // Un bloque ajeno al árbol puede usar un filtro opcional.
                    // Si se necesita más tarde, la resolución normal lo valida.
                    let Ok(bytes) = result else { continue };
                    if total.fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64
                        > doc.options().decoded_bytes
                    {
                        return Err(Error::Limit("índice"));
                    }
                    let mut base = 0;
                    if !children.is_empty() {
                        let (kids, inherited) = &mut *lock.lock().map_err(|_| Error::Render)?;
                        base = kids.len();
                        if base + children.len() > doc.options().objects {
                            return Err(Error::Limit("índice de páginas"));
                        }
                        kids.extend_from_slice(&children);
                        // Las ramas con atributos que no quepan se resuelven
                        // al llegar a ellas.
                        nodes.retain_mut(|(id, _, len)| {
                            let Some(d) = attrs.remove(&id.0) else {
                                return true;
                            };
                            *len |= ATTRS;
                            let fits = inherited.len() < 2048;
                            if fits {
                                inherited.insert(id.0, d);
                            }
                            fits
                        });
                    }
                    let mut found = 0;
                    for &(id, start, len) in &nodes {
                        // Una hoja no usa el comienzo.
                        let binary = len != u32::MAX && len & PAIR != 0;
                        found += usize::from(binary);
                        let start = if binary { start } else { base as u32 + start };
                        map.set(id.0, [start, len]);
                    }
                    pairs.fetch_add(found, Ordering::Relaxed);
                }
                Ok(())
            };
            for _ in 1..tasks.min(blocks.len()) {
                workers.push(std::thread::Builder::new().spawn_scoped(scope, scan)?);
            }
            scan()?;
            for w in workers {
                w.join().map_err(|_| Error::Render)??
            }
            Ok(())
        })?;
        (map.kids, map.inherited) = lock.into_inner().map_err(|_| Error::Render)?;
        if tasks > 1 && pairs.into_inner() >= 64 * STRIDE {
            map.trace(tasks);
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_pairs_require_direct_values_and_keep_generation() {
        let read = links;
        assert_eq!(
            read(b"<</Count 2/Kids[17 0 R 11 0 R]/Type/Pages>>"),
            Some([17, PAIR | 11])
        );
        assert_eq!(read(b"<</Type/Page/Parent 7 0 R>>"), Some([0, u32::MAX]));
        assert_eq!(
            read(b" <<\n/MediaBox [0 -1.5 595 842]\r\n/Contents 3 0 R /Type\t/Page\n>>"),
            Some([0, u32::MAX])
        );
        assert_eq!(read(b"<</Title(a)/Parent 1 0 R>>"), Some([0, 0]));
        for s in [
            &b"<</Type/Pages/Kids[1 1 R 2 0 R]>>"[..],
            b"<</Type/Pages/Kids[1 0 R 2 0 R]/Rotate 90>>",
            b"<</Type/Pages/Kids[1 0 R 2 0 R]/MediaBox[0 0 9 9]>>",
            b"<</Type/Page/MediaBox[0 0 9 0 0 R]>>",
            b"<</Type/Pages/Kids[2 0 R]>>",
            b"<</Type/Pages/Kids[2 0 Ref 3 0 R]>>",
            b"<</Type/Pages/Kids[20R 3 0 R]>>",
            b"<</Type/Pages/Kids[9999999999 0 R 3 0 R]>>",
            b"<</Ty#70e/Page>>",
            b"<</ Type/Page>>",
            b"<</Type/ Page>>",
            b"<</Type/Pages/Kids[9 0 R 2 0 R]",
        ] {
            assert_eq!(read(s), None);
        }
    }
}
