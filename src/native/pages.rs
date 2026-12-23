use super::{Document, Error, Result};
use centollo_raster::Matrix;
use centollo_syntax::{Dict, Error::Invalid, Id, Keys, Value};
use std::collections::HashSet;
use std::sync::Arc;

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
// Un bit por objeto de generación cero. Para otras generaciones se
// conserva la identidad completa, sin fiarse del número de página anunciado.
#[derive(Default)]
struct Seen {
    bits: Vec<u64>,
    other: HashSet<Id>,
    count: usize,
}
impl Seen {
    fn contains(&self, id: Id) -> bool {
        let i = id.0 as usize;
        (id.1 == 0
            && self
                .bits
                .get(i / 64)
                .is_some_and(|word| word & (1u64 << (i % 64)) != 0))
            || self.other.contains(&id)
    }
    fn insert(&mut self, id: Id, capacity: usize) -> bool {
        let i = id.0 as usize;
        let fresh = if id.1 == 0 && i < capacity {
            if self.bits.is_empty() {
                self.bits.resize(capacity.div_ceil(64), 0);
            }
            let word = &mut self.bits[i / 64];
            let flag = 1u64 << (i % 64);
            let fresh = *word & flag == 0;
            *word |= flag;
            fresh
        } else {
            self.other.insert(id)
        };
        self.count += usize::from(fresh);
        fresh
    }
}
type Node = (Id, Arc<Inherited>);
pub(super) struct Tree {
    pub count: usize,
    todo: Vec<Node>,
    seen: Seen,
    leaves: Vec<Id>,
    // Los atributos de página se heredan por intervalos contiguos. El
    // índice guarda una referencia por cambio, no una por hoja.
    ranges: Vec<(usize, Arc<Inherited>)>,
    failed: bool,
    pub(super) allow_repeated_tail: bool,
    compact: Option<Compact>,
}
impl Tree {
    pub fn new(root: Id, count: usize) -> Self {
        Self {
            count,
            todo: vec![(root, Arc::default())],
            seen: Seen::default(),
            leaves: vec![],
            ranges: vec![],
            failed: false,
            allow_repeated_tail: false,
            compact: None,
        }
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
        let capacity = map.nodes.len();
        let mut new_range = self
            .ranges
            .last()
            .is_none_or(|(_, state)| !Arc::ptr_eq(state, inherited));
        while self.leaves.len() < n {
            let Some(&[first, second]) = map.nodes.get(id.0 as usize) else {
                break;
            };
            if second & (PAIR | ATTRS) != PAIR
                || !matches!(map.nodes.get(first as usize), Some([_, u32::MAX]))
            {
                break;
            }
            if todo + self.seen.count + 2 > doc.0.options.objects {
                return Err(Invalid("hijos de páginas").into());
            }
            let child = Id(first, 0);
            if !self.seen.insert(*id, capacity) || !self.seen.insert(child, capacity) {
                return Err(Invalid("árbol de páginas").into());
            }
            *id = Id(second ^ PAIR, 0);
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
        if !self.seen.insert(id, doc.0.index.capacity()) {
            return Err(Invalid("árbol de páginas").into());
        }
        if id.1 == 0
            && let Some(map) = &self.compact
            && let Some(&[start, len]) = map.nodes.get(id.0 as usize)
        {
            if len == u32::MAX {
                if self.leaves.len() >= self.count {
                    return Err(Invalid("recuento de páginas").into());
                }
                self.leaf(id, inherited);
                return Ok(None);
            }
            if len & PAIR != 0 {
                if self.todo.len() + self.seen.count + 2 > doc.0.options.objects {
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
                if self.todo.len() + self.seen.count + len as usize > doc.0.options.objects {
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
                    || kids.len() + self.seen.count + self.todo.len() > doc.0.options.objects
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
        if self.failed {
            return Err(Invalid("árbol de páginas").into());
        }
        if let Some(i) = self.leaves.iter().position(|id| *id == key) {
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
            if self.leaves.last().is_some_and(|id| *id == key) {
                return Ok(self.leaves.len());
            }
        }
        Err(Invalid("destino ajeno al árbol de páginas").into())
    }
    pub(super) fn page_id(&mut self, doc: &Document, n: usize) -> Result<Id> {
        Ok(self.layout(doc, n)?.id)
    }
    fn layout(&mut self, doc: &Document, n: usize) -> Result<Layout> {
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
            let start = doc.0.index.block_loads();
            let mut probe = 0usize;
            while self.leaves.len() < n && probe < 65536 {
                if probe.is_multiple_of(32) && doc.0.index.block_loads().saturating_sub(start) >= 64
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
            self.leaves
                .try_reserve_exact(n - self.leaves.len())
                .map_err(|_| Error::Limit("páginas"))?;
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
        let id = self.leaves[n - 1];
        let index = self.ranges.partition_point(|(start, _)| *start < n);
        let mut state = self.ranges[index - 1].1.as_ref().clone();
        let value = match parsed {
            // Un salto puede haber terminado a través del índice compacto.
            Some((leaf, value)) if leaf == id => value,
            _ => doc.object(id)?.value,
        };
        let d = value.dict()?;
        boxes(doc, d, &mut state)?;
        let usable = |&[x, y, a, b]: &[f64; 4]| x < a && y < b;
        if doc.0.preview
            && (state.media.is_some()
                || d.opt("Contents").is_some()
                || state.crop.as_ref().is_some_and(usable))
            && state.media.as_ref().is_none_or(|m| !usable(m))
        {
            // Si falta el papel o es nulo, conservar el recorte
            // utilizable. Sin otra pista usar Carta (en puntos PDF).
            state.media = Some(state.crop.filter(usable).unwrap_or([0., 0., 612., 792.]));
        }
        let media = state.media.ok_or(Invalid("MediaBox"))?;
        let [x, y, a, b] = media;
        let mut bounds = media;
        if let Some([l, t, r, h]) = state.crop {
            let intersection = [x.max(l), y.max(t), a.min(r), b.min(h)];
            if !doc.0.preview || usable(&intersection) {
                bounds = intersection;
            }
        }
        let scale = d
            .opt("UserUnit")
            .map(|v| doc.resolve(v)?.number().map_err(Error::from))
            .transpose()?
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
    pub(super) fn page_info(
        &mut self,
        doc: &Document,
        n: usize,
    ) -> Result<super::structure::PageInfo> {
        let p = self.layout(doc, n)?;
        Ok(super::structure::PageInfo {
            id: p.id,
            unit: p.unit,
            matrix: p.matrix.0,
            size: p.size,
            rotation: p.state.rotate.rem_euclid(360),
        })
    }

    pub fn page(&mut self, doc: &Document, n: usize) -> Result<Page> {
        let layout = self.layout(doc, n)?;
        let d = layout.value.dict()?;
        let mut state = layout.state;
        if let Some(v) = d.opt("Resources") {
            state.resources = Some(Arc::new(v.clone()));
        }
        let resources = if let Some(v) = state.resources.as_ref() {
            doc.resolve(v)?.dict()?.clone()
        } else {
            Dict::new()
        };
        let mut contents = Vec::new();
        if let Some(value) = d.opt("Contents") {
            let resolved = doc.resolve(value)?;
            match resolved {
                Value::Array(a) => {
                    for item in a {
                        contents.push(item.id()?)
                    }
                }
                Value::Dict(_) => contents.push(value.id()?),
                Value::Null => {}
                _ => return Err(Invalid("Contents").into()),
            }
        }
        let annotations = if let Some(a) = d.opt("Annots") {
            doc.resolve(a)?.array()?.to_vec()
        } else {
            vec![]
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
        match key {
            "Rotate" => {
                let v = doc.resolve(value)?;
                if v == Value::Null {
                    continue;
                }
                let v = v.number()?;
                if v.fract() != 0. || v.abs() > i32::MAX as f64 {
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
    }
    Ok(())
}

// Diccionarios planos frecuentes de un índice de páginas. No se
// materializan nombres, vectores ni mapas. Las variantes con atributos
// heredables, claves escapadas o valores complejos pasan al analizador.
const PAIR: u32 = 1 << 30;
const ATTRS: u32 = 1 << 31;
fn links(mut c: centollo_syntax::Cursor<'_>) -> Option<[u32; 2]> {
    // Consumir el entero y validar su terminador en una pasada. Dejar
    // referencias y sintaxis no canónicas al lector general.
    #[inline]
    fn number(c: &mut centollo_syntax::Cursor<'_>) -> Option<u32> {
        c.skip();
        let mut value = 0;
        for (i, &byte) in c.rest().iter().take(10).enumerate() {
            let digit = byte.wrapping_sub(b'0');
            if digit > 9 {
                if i == 0 || !centollo_syntax::delimiter(byte) {
                    return None;
                }
                c.pos += i;
                return Some(value);
            }
            if i == 9 {
                return None;
            }
            value = value * 10 + u32::from(digit);
        }
        None
    }
    fn reference(c: &mut centollo_syntax::Cursor<'_>) -> Option<u32> {
        let n = number(c)?;
        if let [b' ', b'0', b' ', b'R', end, ..] = c.rest()
            && centollo_syntax::delimiter(*end)
        {
            c.pos += 4;
        } else if c.word().ok()? != b"0" || c.word().ok()? != b"R" {
            return None;
        }
        Some(n)
    }
    c.skip();
    if !c.rest().starts_with(b"<<") {
        return None;
    }
    c.pos += 2;
    let mut leaf = None;
    let mut pair = None;
    for _ in 0..12 {
        c.skip();
        if c.rest().starts_with(b">>") {
            return if leaf? { Some([0, u32::MAX]) } else { pair };
        }
        if c.byte().ok()? != b'/' || centollo_syntax::delimiter(*c.rest().first()?) {
            return None;
        }
        match c.word().ok()? {
            b"Type" => {
                c.skip();
                if c.byte().ok()? != b'/' || centollo_syntax::delimiter(*c.rest().first()?) {
                    return None;
                }
                leaf = Some(match c.word().ok()? {
                    b"Page" => true,
                    b"Pages" => false,
                    _ => return None,
                });
            }
            b"Contents" | b"Parent" => {
                reference(&mut c)?;
            }
            b"Kids" => {
                c.skip();
                if c.byte().ok()? != b'[' {
                    return None;
                }
                pair = Some([reference(&mut c)?, PAIR | reference(&mut c)?]);
                c.skip();
                if c.byte().ok()? != b']' {
                    return None;
                }
            }
            b"Count" => {
                number(&mut c)?;
            }
            // No construir el diccionario de un posible marcador aquí.
            // Una referencia desde el árbol siempre pasa por doc.object
            // si no tiene una entrada en el índice compacto.
            b"Title" | b"Prev" | b"Next" | b"Dest" => return Some([0, 0]),
            _ => return None,
        }
    }
    None
}
// Índice secundario de enlaces. Las cajas y recursos heredados se
// materializan en el camino real. Nunca se salta un hijo por su /Count.
#[derive(Default)]
struct Compact {
    nodes: Vec<[u32; 2]>,
    kids: Vec<Id>,
    // Solo atributos simples en ramas dispersas. El bit alto de la
    // longitud evita otra búsqueda para las ramas sin atributos.
    inherited: std::collections::HashMap<u32, Dict>,
}
impl Compact {
    fn build(doc: &Document) -> Result<Self> {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicU64, Ordering};
        let index = &doc.0.index;
        let blocks = index.packed_blocks();
        if blocks.is_empty() {
            return Ok(Self::default());
        }
        let mut map = Self {
            nodes: vec![[0, 0]; index.capacity()],
            ..Default::default()
        };
        let total = AtomicU64::new(0);
        let lock = Mutex::new(&mut map);
        let quota = crate::workers::Workers::reserve(doc.0.options.threads.clamp(1, 20));
        let tasks = quota.0;
        // Los flujos pueden contener cantidades de objetos muy distintas.
        // Cada trabajador pide otro bloque cuando acaba el suyo.
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = vec![];
            let scan = || -> Result<()> {
                let mut nodes = Vec::new();
                let mut scratch = vec![0; 64 << 10];
                let mut children = Vec::new();
                let mut attrs = std::collections::HashMap::new();
                while let Some(&block) = blocks.get(next.fetch_add(1, Ordering::Relaxed)) {
                    nodes.clear();
                    children.clear();
                    attrs.clear();
                    let result = index.visit_block_at(
                                &doc.0.bytes,
                                block,
                                &mut scratch,
                                |out, offset| doc.0.bytes.read_exact_at(out, offset),
                                |id, mut cursor| {
                                    if let Some([a,b])=links(cursor) {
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
                        > doc.0.options.decoded_bytes
                    {
                        return Err(Error::Limit("índice"));
                    }
                    let mut out = lock.lock().map_err(|_| Error::Render)?;
                    let base = out.kids.len();
                    if base + children.len() > doc.0.options.objects {
                        return Err(Error::Limit("índice de páginas"));
                    }
                    out.kids.extend_from_slice(&children);
                    for &(id, start, len) in &nodes {
                        if len & PAIR != 0 {
                            out.nodes[id.0 as usize] = [start, len];
                            continue;
                        }
                        let flag = if let Some(d) = attrs.remove(&id.0) {
                            if out.inherited.len() >= 2048 {
                                continue;
                            }
                            out.inherited.insert(id.0, d);
                            ATTRS
                        } else {
                            0
                        };
                        out.nodes[id.0 as usize] = [base as u32 + start, len | flag]
                    }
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
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_pairs_require_direct_values_and_keep_generation() {
        let read = |b: &[u8]| links(centollo_syntax::Cursor::new(b));
        assert_eq!(
            read(b"<</Count 2/Kids[17 0 R 11 0 R]/Type/Pages>>"),
            Some([17, PAIR | 11])
        );
        assert_eq!(read(b"<</Type/Page/Parent 7 0 R>>"), Some([0, u32::MAX]));
        for s in [
            &b"<</Type/Pages/Kids[1 1 R 2 0 R]>>"[..],
            b"<</Type/Pages/Kids[1 0 R 2 0 R]/Rotate 90>>",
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
