//! Dividir solo secuencias de trazados autocontenidos. Una frontera
//! candidata no tiene efecto hasta que se validan todos los fragmentos.
use super::*;
use centollo_raster::{GeometryBatch, Projection};
use centollo_syntax::space;
struct Chunk {
    marks: GeometryBatch,
    count: u64,
    color: Color,
}
fn parse(
    input: &[u8],
    matrix: Matrix,
    view: &Projection,
    budget: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<Chunk> {
    let mut batch = view.chunk(budget);
    let mut cur = Cursor::new(input);
    let mut coords = [0.; 6];
    let mut path = Path::default();
    let mut n = 0;
    let mut count = 0u64;
    let mut device = false;
    let mut clip = None;
    let mut rule = None;
    let mut ink = None;
    let mut closed = false;
    let mut mode = None;
    if input.contains(&b'%') {
        return None;
    }
    loop {
        cur.skip();
        let Some(&c) = cur.rest().first() else { break };
        if matches!(c, b'0'..=b'9' | b'-' | b'+' | b'.') {
            *coords.get_mut(n)? = cur.short_number()?;
            n += 1;
            continue;
        }
        if c == b'/' {
            if n != 0 {
                return None;
            }
            let name = cur.name().ok()?;
            cur.skip();
            // Las marcas vacías se consumen completas. Evitar propiedades
            // opcionales, referencias y cualquier cambio de visibilidad.
            let props = cur.rest().starts_with(b"<<");
            if props && !matches!(cur.operand().ok()?, Value::Dict(_)) {
                return None;
            }
            match (cur.word().ok()?, props) {
                (b"cs", false) if name == b"DeviceRGB" => {
                    device = true;
                    ink = None;
                }
                (b"ri", false) => {}
                (b"BMC", false) | (b"BDC", true) if name != b"OC" && cur.word().ok()? == b"EMC" => {
                    count += 1;
                }
                _ => return None,
            }
            count += 1;
            closed = false;
            continue;
        }
        let op = cur.word().ok()?;
        count += 1;
        if count.is_multiple_of(1024) && cancelled() {
            return None;
        }
        closed = false;
        let pt = |i: usize| matrix.map([coords[i], coords[i + 1]]);
        match (op, n) {
            (b"q", 0) if cur.word().ok()? == b"Q" => count += 1,
            (b"cm", 6) if coords == [1., 0., 0., 1., 0., 0.] => {}
            (b"m", 2) => path.begin(pt(0)).ok()?,
            (b"l", 2) => path.line(pt(0)).ok()?,
            (b"v", 4) => path.cubic(path.current().ok()?, pt(0), pt(2)).ok()?,
            (b"y", 4) => path.cubic(pt(0), pt(2), pt(2)).ok()?,
            (b"c", 6) => path.cubic(pt(0), pt(2), pt(4)).ok()?,
            (b"h", 0) => path.close().ok()?,
            (b"re", 4) => path
                .rect(matrix, [coords[0], coords[1], coords[2], coords[3]])
                .ok()?,
            (b"rg" | b"sc" | b"scn", 3) if op == b"rg" || device => {
                device = true;
                ink = Some([channel(coords[0]), channel(coords[1]), channel(coords[2])]);
            }
            (b"W" | b"W*", 0) if rule.is_none() && clip.is_none() => rule = Some(op == b"W*"),
            (b"n", 0) if !path.is_empty() => clip = Some((std::mem::take(&mut path), rule.take()?)),
            (b"f" | b"F" | b"f*", 0) if rule.is_none() && !path.is_empty() => {
                if *mode.get_or_insert(clip.is_some()) != clip.is_some() {
                    return None;
                }
                batch.push(&path, ink?, op == b"f*", clip.take()).ok()?;
                path.clear();
                closed = true;
            }
            _ => return None,
        }
        if !path.short_contour() {
            return None;
        }
        n = 0;
    }
    if !closed || n != 0 {
        return None;
    }
    Some(Chunk {
        marks: batch,
        count,
        color: ink?,
    })
}

// Los grupos solo empiezan en una frontera confirmada por el intérprete.
// Se dejan intactos el último token incompleto y cualquier contenido mixto.
fn split(bytes: &[u8], lanes: usize, base: usize) -> Option<Vec<std::ops::Range<usize>>> {
    let mut parts = Vec::with_capacity(lanes);
    let mut start = 0;
    let mut right = bytes.len().min(2 << 20);
    while right > 0 {
        if ((right >= 2 && matches!(bytes[right - 1], b'f' | b'F') && space(bytes[right - 2]))
            || (right >= 3 && &bytes[right - 2..right] == b"f*" && space(bytes[right - 3])))
            && bytes.get(right).copied().is_some_and(space)
        {
            break;
        }
        right -= 1;
        if bytes.len().min(2 << 20) - right > 2048 {
            return None;
        }
    }
    if right < 128 << 10 {
        return None;
    }
    for i in 1..lanes {
        let n = right * i / lanes;
        let index = bytes
            .get(n..n + 2048)?
            .windows(4)
            .enumerate()
            .find_map(|(i, w)| {
                if !space(w[0]) {
                    return None;
                }
                if matches!(w[1], b'f' | b'F') && space(w[2]) {
                    Some(i + 2)
                } else if &w[1..3] == b"f*" && space(w[3]) {
                    Some(i + 3)
                } else {
                    None
                }
            })?;
        let limit = n + index;
        if limit >= right || limit <= start {
            return None;
        }
        parts.push(base + start..base + limit);
        start = limit;
    }
    parts.push(base + start..base + right);
    Some(parts)
}

impl Draw<'_> {
    pub(super) fn geometry(
        &mut self,
        pool: &mut super::parallel::Pool,
        data: &std::sync::Arc<Vec<u8>>,
        start: usize,
    ) -> Result<usize> {
        let bytes = &data[start..];
        if self.canvas.workers() < 4
            || self.stack.len() >= 512
            || self.visibility.len() >= 256
            || self.extracting()
            || !self.visible()
            || !self.active.is_empty()
            || self.recording.is_some()
            || self.recorded.is_some()
            || self.pattern_depth != 0
            || self.clip.is_some()
            || !self.path.is_empty()
            || self.state.composite != Default::default()
            || self.state.overprint != Default::default()
            || self.state.pattern.is_some()
        {
            return Ok(0);
        }
        // El indicio solo determina el reparto. parse valida todos los
        // operadores antes de permitir que el lote cambie el recorte.
        let clips = bytes[..bytes.len().min(2048)].contains(&b'W');
        // El intérprete analiza el primer fragmento. Los otros puestos
        // ya excluyen los reservados a la descompresión del flujo.
        let threads = self
            .canvas
            .workers()
            .min(if clips { 12 } else { 10 })
            .min(bytes.len() / (48 << 10))
            .max(1);
        let Some(parts) = split(bytes, threads, start) else {
            return Ok(0);
        };
        let Some(view) = self.canvas.projection() else {
            return Ok(0);
        };
        let matrix = self.state.matrix;
        let cancel = self.cancelled.as_ref();
        let budget = self.doc.0.options.surface_bytes.min(48 << 20) / threads;
        let size = parts.iter().map(|p| p.len()).sum();
        let stop = self.cancelled.clone();
        let chunks = pool.parse(data, parts, move |p| {
            parse(p, matrix, &view, budget, stop.as_ref())
        });
        if cancel() {
            return Err(Error::Cancelled);
        }
        let Some(chunks) = chunks else { return Ok(0) };
        let clipped = chunks[0].marks.clipped();
        if chunks.iter().any(|c| c.marks.clipped() != clipped) {
            return Ok(0);
        }
        self.canvas.set_composite(self.state.composite.clone())?;
        for chunk in &chunks {
            self.stats.operations += chunk.count;
            if self.stats.operations > self.doc.0.options.operations {
                return Err(Error::Limit("operaciones"));
            }
            if cancel() {
                return Err(Error::Cancelled);
            }

            self.state.fill_space = None;
            self.state.fill = chunk.color;
        }
        if clipped && self.canvas.workers() - pool.len() < 12 {
            pool.clear();
        }
        self.with_spare_workers(pool.len(), |draw| {
            draw.canvas
                .emit(chunks.into_iter().map(|g| g.marks).collect())?;
            Ok(())
        })?;
        self.stats.geometry_batches += 1;
        Ok(size)
    }
}
