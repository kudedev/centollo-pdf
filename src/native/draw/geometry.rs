//! Dividir solo secuencias de trazados autocontenidos. Una frontera
//! candidata no tiene efecto hasta que se validan los fragmentos anteriores.
use super::*;
use centollo_raster::{GeometryBatch, Projection, Scratch};
use centollo_syntax::space;

/// Avance de un fragmento hasta su último relleno completo.
struct Chunk {
    marks: GeometryBatch,
    count: u64,
    /// Rellenos anteriores al primer color del fragmento. Usan el vigente.
    inherited: usize,
    intent: Option<color::Intent>,
    color: Option<Color>,
    used: usize,
}
// Primer fragmento de un reparto que se ha detenido antes de su final. Los
// posteriores ya no se van a usar y pueden dejar de analizarse.
struct Cut(std::sync::atomic::AtomicUsize);
impl Cut {
    fn before(&self, index: usize) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed) < index
    }
    fn at(&self, index: usize) {
        self.0
            .fetch_min(index, std::sync::atomic::Ordering::Relaxed);
    }
}
fn parse(
    input: &[u8],
    matrix: Matrix,
    view: &Projection,
    budget: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
    (cut, index): (&Cut, usize),
    scratch: Scratch,
) -> Chunk {
    let mut chunk = Chunk {
        marks: view.chunk_from(budget, scratch),
        count: 0,
        inherited: 0,
        intent: None,
        color: None,
        used: 0,
    };
    // Al parar, el intérprete general sigue desde el último relleno.
    read(input, matrix, &mut chunk, cancelled, &|| cut.before(index));
    if chunk.used < input.len() {
        cut.at(index);
    }
    chunk
}
fn read(
    input: &[u8],
    matrix: Matrix,
    chunk: &mut Chunk,
    cancelled: &(dyn Fn() -> bool + Sync),
    useless: &(dyn Fn() -> bool + Sync),
) -> Option<()> {
    let mut cur = Cursor::new(input);
    let mut coords = [0.; 6];
    let mut path = Path::default();
    let mut n = 0;
    let mut count = 0u64;
    let mut device = false;
    let mut hole = Path::default();
    let mut clip = None;
    let mut rule = None;
    let mut ink = None;
    let mut intent = None;
    let mut mode = None;
    loop {
        cur.skip();
        let &c = cur.rest().first()?;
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
                    // El espacio nuevo empieza en negro.
                    ink = Some([0.; 3]);
                }
                (b"ri", false) => intent = Some(color::Intent::parse(&name)),
                (b"BMC", false) | (b"BDC", true) if name != b"OC" && cur.word().ok()? == b"EMC" => {
                    count += 1;
                }
                _ => return None,
            }
            count += 1;
            continue;
        }
        let op = cur.word().ok()?;
        count += 1;
        if count.is_multiple_of(64) && useless() || count.is_multiple_of(1024) && cancelled() {
            return None;
        }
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
            (b"n", 0) if !path.is_empty() => {
                clip = Some(rule.take()?);
                std::mem::swap(&mut path, &mut hole);
                path.clear();
            }
            (b"f" | b"F" | b"f*", 0) if rule.is_none() && !path.is_empty() => {
                if *mode.get_or_insert(clip.is_some()) != clip.is_some() {
                    return None;
                }
                let color = ink.unwrap_or_default();
                chunk
                    .marks
                    .push(
                        &path,
                        color,
                        op == b"f*",
                        clip.take().map(|odd| (&hole, odd)),
                    )
                    .ok()?;
                path.clear();
                if ink.is_none() {
                    chunk.inherited = chunk.marks.len();
                }
                chunk.color = ink;
                chunk.intent = intent;
                chunk.count = count;
                chunk.used = cur.pos;
            }
            _ => return None,
        }
        if !path.short_contour() {
            return None;
        }
        n = 0;
    }
}

// Longitud de un relleno que empieza tras un espacio. Un nombre puede ir
// pegado al operador, como en «f/DeviceRGB cs».
fn fill(word: &[u8]) -> Option<usize> {
    let n = match word {
        [b'f', b'*', ..] => 2,
        [b'f' | b'F', ..] => 1,
        _ => return None,
    };
    word.get(n).filter(|&&c| space(c) || c == b'/').map(|_| n)
}

// Finales de los rellenos precedidos por un espacio de un tramo, sin contar los
// escritos en un comentario. La posición inicial de `bytes` está fuera de uno.
// La línea en la que empieza el tramo se recorre una sola vez.
fn ends(bytes: &[u8], from: usize, length: usize) -> impl Iterator<Item = usize> + '_ {
    let before = &bytes[..from];
    let mark = |b: &&u8| matches!(b, b'%' | b'\n' | b'\r');
    // Casi siempre la línea empieza cerca. Si no, buscar un signo suelto en todo
    // el tramo es más rápido que recorrerlo hacia atrás.
    let near = &before[from.saturating_sub(512)..];
    let mut comment = match near.iter().rev().find(mark) {
        Some(b) => *b == b'%',
        None => before.contains(&b'%') && before.iter().rev().find(mark) == Some(&b'%'),
    };
    (from..bytes.len().min(from + length)).filter_map(move |i| {
        match bytes[i] {
            b'\n' | b'\r' => comment = false,
            b'%' => comment = true,
            _ => {}
        }
        if comment || !space(bytes[i]) {
            return None;
        }
        Some(i + 1 + fill(&bytes[i + 1..])?)
    })
}

// Los grupos solo empiezan en una frontera confirmada por el intérprete.
// Se dejan intactos el último token incompleto y cualquier contenido mixto.
fn split(
    bytes: &[u8],
    lanes: usize,
    base: usize,
    minimum: usize,
) -> Option<Vec<std::ops::Range<usize>>> {
    const WINDOW: usize = 2048;
    let mut parts = Vec::with_capacity(lanes);
    let mut start = 0;
    let most = bytes.len();
    let last = ends(bytes, most.saturating_sub(WINDOW), WINDOW).filter(|&end| end <= most);
    let right = last.last().filter(|&end| end >= minimum)?;
    for i in 1..lanes {
        // El tramo anterior puede acabar más allá de este punto.
        let from = (right * i / lanes).max(start);
        let limit = start + ends(&bytes[start..], from - start, WINDOW).next()?;
        if limit >= right {
            return None;
        }
        parts.push(base + start..base + limit);
        start = limit;
    }
    parts.push(base + start..base + right);
    Some(parts)
}

/// Bytes ya aplicados y distancia mínima hasta el próximo intento.
pub(super) struct Batch {
    pub used: usize,
    pub wait: usize,
}
/// Fragmentos de un bloque que analizan los hilos y aún no se han pintado.
pub(super) struct Sheet {
    pub data: std::sync::Arc<Vec<u8>>,
    pub start: usize,
    ranges: Vec<std::ops::Range<usize>>,
    clips: bool,
    share: usize,
    cut: std::sync::Arc<Cut>,
    work: Option<parallel::Work<Chunk>>,
}
impl Sheet {
    /// Bloques que conviene tener adelantados mientras se pinta este.
    pub fn depth(&self) -> usize {
        flow::depth(self.clips)
    }
    /// Posición que sigue a su último relleno.
    pub fn end(&self) -> usize {
        self.ranges.last().map_or(self.start, |range| range.end)
    }
    /// Los hilos dejan de analizar lo que falte.
    pub fn stop(&self) {
        self.cut.at(0);
    }
}

// Las curvas cuestan bastante más que su texto. Un contenido corto lleno de
// ellas aprovecha los tres analizadores que se conservan entre páginas.
const LONG: usize = 160 << 10;
/// Texto por fragmento de un reparto corto.
const SHARE: usize = 8 << 10;
/// Texto mínimo de un reparto largo.
pub(super) const TAIL: usize = 128 << 10;
pub(super) const SHORT: usize = 24 << 10;
fn curved(bytes: &[u8]) -> bool {
    let curves = bytes[..bytes.len().min(2048)]
        .windows(3)
        .filter(|w| space(w[0]) && w[1] == b'c' && space(w[2]));
    curves.count() >= 24
}

// En planos es frecuente que una serie corta de rectángulos del
// mismo color se intercale entre trazos. Consumir solo figuras completas.
fn rectangle(cur: &mut Cursor, matrix: Matrix) -> Option<([f64; 4], u64)> {
    fn point(cur: &mut Cursor) -> Option<[f64; 2]> {
        cur.skip();
        let x = cur.short_number()?;
        cur.skip();
        Some([x, cur.short_number()?])
    }
    let [x, y] = point(cur)?;
    cur.skip();
    let (other, ops) = if cur.rest().starts_with(b"m") {
        cur.expect(b"m").ok()?;
        let mut line = || {
            let p = point(cur)?;
            cur.expect(b"l").ok()?;
            Some(p)
        };
        let a = line()?;
        let [u, v] = line()?;
        let b = line()?;
        if !((a == [x, v] && b == [u, y]) || (a == [u, y] && b == [x, v])) {
            return None;
        }
        cur.skip();
        let close = cur.rest().starts_with(b"h");
        if close {
            cur.expect(b"h").ok()?;
        }
        ([u, v], 5 + u64::from(close))
    } else {
        let [w, h] = point(cur)?;
        cur.expect(b"re").ok()?;
        ([x + w, y + h], 2)
    };
    if !matches!(cur.word().ok()?, b"f" | b"F" | b"f*") || cur.rest().is_empty() {
        return None;
    }
    let [l, t] = matrix.map([x, y]);
    let [r, b] = matrix.map(other);
    Some(([l, t, r, b], ops))
}

impl Draw<'_> {
    pub(super) fn geometry(
        &mut self,
        pool: &mut super::parallel::Pool,
        data: &std::sync::Arc<Vec<u8>>,
        start: usize,
    ) -> Result<Batch> {
        let bytes = &data[start..];
        let long = bytes.len() >= LONG;
        let none = Batch {
            used: 0,
            wait: if long { TAIL } else { SHARE },
        };
        if !self.plain_fills() {
            return Ok(none);
        }
        let matrix = self.state.matrix;
        if matrix.0[1] == 0. && matrix.0[2] == 0. {
            let mut cur = Cursor::new(bytes);
            let mut used = 0;
            let mut count = 0u64;
            while let Some((rect, ops)) = rectangle(&mut cur, matrix) {
                if !self.canvas.fill_small_rect(rect, self.state.fill) {
                    break;
                }
                count += ops;
                if count
                    > self
                        .doc
                        .options()
                        .operations
                        .saturating_sub(self.stats.operations)
                {
                    return Err(Error::Limit("operaciones"));
                }
                if (count - ops) / 256 != count / 256 && (self.cancelled)() {
                    return Err(Error::Cancelled);
                }
                used = cur.pos;
            }
            if used != 0 {
                // Como el operador f escalar, un relleno ligero termina la
                // serie de contornos pesados sin liberar el grupo de hilos.
                self.end_row(pool)?;
                self.stats.operations += count;
                return Ok(Batch { used, wait: 0 });
            }
        }
        match self.sheet(pool, data, start, false) {
            Some(mut sheet) => self.paint_sheet(pool, &mut sheet),
            None => Ok(none),
        }
    }
    /// Si el estado permite repartir una serie de rellenos.
    fn plain_fills(&self) -> bool {
        // Basta con un segundo puesto. Los equipos pequeños tienen dos o tres
        // libres mientras otro hilo descomprime, y también cada tesela de un
        // editor que dibuja varias a la vez.
        !(self.canvas.workers() < 2
            || self.stack.len() >= 512
            || self.visibility.len() >= 256
            || self.extracting()
            || !self.visible()
            || !self.can_batch()
            || self.recording.is_some()
            || self.recorded.is_some()
            || self.pattern_depth != 0
            || self.clip.is_some()
            || !self.path.is_empty()
            || self.state.composite != Default::default()
            || self.state.overprint != Default::default()
            || self.state.pattern.is_some()
            || self.state.fill_space.is_some())
    }
    /// Reparte un bloque de rellenos entre los hilos, sin esperarlos. `ahead`
    /// indica que se analiza por adelantado y que se quiere entero.
    pub(super) fn sheet(
        &mut self,
        pool: &mut super::parallel::Pool,
        data: &std::sync::Arc<Vec<u8>>,
        start: usize,
        ahead: bool,
    ) -> Option<Sheet> {
        let bytes = &data[start..];
        let long = bytes.len() >= LONG;
        let share = if long { limits::DENSE_SHARE } else { SHARE };
        // El padre aún conserva su lote mientras se ejecuta un formulario.
        // Limitar las colas secundarias al lote en curso.
        if ahead && (self.handoff.form || !long || !self.plain_fills()) || !long && !curved(bytes) {
            return None;
        }
        // El indicio solo determina el reparto. parse valida todos los
        // operadores antes de permitir que el lote cambie el recorte.
        let clips = bytes[..bytes.len().min(2048)].contains(&b'W');
        // El intérprete analiza el primer fragmento. Los otros puestos
        // ya excluyen los reservados a la descompresión del flujo.
        let threads = self
            .lanes()
            .min(match (long, clips) {
                _ if self.handoff.form => 2,
                (false, _) => 4,
                (true, true) => 12,
                (true, false) => 10,
            })
            .min(bytes.len() / share)
            .max(1);
        let minimum = if long { TAIL } else { SHORT - 2048 };
        // Los recortes conservan todos sus puntos hasta que se aplica el lote, y
        // ocupan muchas veces su texto. El lote anterior indica cuántas.
        let options = self.doc.options();
        let budget = options
            .surface_bytes
            .min(if clips { limits::CLIPS } else { limits::APART });
        let budget = if self.handoff.form {
            budget.min(limits::FORM_BATCH)
        } else {
            budget
        };
        let budget = if ahead {
            budget / (flow::depth(clips) + 1)
        } else {
            budget
        };
        // Pintar recortes ocupa a todos los hilos. Solo se adelantan otros si
        // cada uno pide su puesto.
        if clips
            && ahead
            && !self
                .handoff
                .share
                .as_ref()
                .is_some_and(|share| share.shared())
        {
            return None;
        }
        let most = if clips {
            (budget as f64 * 0.8 / self.handoff.spread) as usize
        } else if ahead {
            usize::MAX
        } else {
            limits::FILLS
        };
        // Los planos pueden alternar series largas de rellenos con trazos.
        // Si un corte cae en una zona sin rellenos, intentar repartir solo
        // el prefijo. Cada intento reduce a la mitad los bytes candidatos.
        let mut size = bytes.len().min(most.max(minimum)).min(limits::SERIES);
        let parts = loop {
            // Más fragmentos que hilos, para que uno lento no retrase al resto.
            let lanes = (3 * threads).min(size * 2 / share).max(1);
            if let Some(parts) = split(&bytes[..size], lanes, start, minimum) {
                break parts;
            }
            if !long || ahead || size / 2 < minimum {
                return None;
            }
            size /= 2;
        };
        let count = parts.len();
        let view = self.canvas.projection()?;
        let matrix = self.state.matrix;
        let budget = budget / count;
        let stop = self.cancelled.clone();
        let cut = std::sync::Arc::new(Cut(usize::MAX.into()));
        let shared = pool.scratch();
        let limit = cut.clone();
        let turn = match &self.handoff.share {
            Some(share) if ahead && self.handoff.flow.clipping() => share.hold(),
            _ => 0,
        };
        let work = pool.start_at(data, parts.clone(), threads, turn, move |i, p| {
            let scratch = shared.lock().ok().and_then(|mut list| list.pop());
            let scratch = scratch.unwrap_or_default();
            let place = (&*limit, i);
            Some(parse(
                p,
                matrix,
                &view,
                budget,
                stop.as_ref(),
                place,
                scratch,
            ))
        });
        Some(Sheet {
            data: data.clone(),
            start,
            ranges: parts,
            clips,
            share,
            cut,
            work,
        })
    }
    /// Espera a los hilos y pinta sus fragmentos en orden.
    pub(super) fn paint_sheet(
        &mut self,
        pool: &mut super::parallel::Pool,
        sheet: &mut Sheet,
    ) -> Result<Batch> {
        let Sheet {
            start,
            clips,
            share,
            ref ranges,
            ..
        } = *sheet;
        let count = ranges.len();
        let chunks = sheet.work.take().and_then(parallel::Work::finish);
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        // Un fragmento interrumpido no invalida los anteriores ni sus propios
        // rellenos completos. El intérprete sigue desde el último de ellos.
        let mut batch = Batch {
            used: 0,
            wait: if share == SHARE { SHARE } else { TAIL },
        };
        let mut widest = 1f64;
        let mut groups: Vec<GeometryBatch> = Vec::with_capacity(ranges.len());
        self.canvas.set_composite(self.state.composite.clone())?;
        for (mut chunk, range) in chunks.into_iter().flatten().zip(ranges) {
            // La tinta invisible sigue vigente hasta el primer color, aunque los
            // rellenos anteriores hayan caído fuera de la página.
            let hidden = chunk.inherited > 0
                && self
                    .state
                    .fill_space
                    .as_ref()
                    .is_some_and(color::Space::non_marking);
            if chunk.used == 0
                || hidden
                || groups
                    .first()
                    .is_some_and(|g| g.clipped() != chunk.marks.clipped())
            {
                break;
            }
            self.stats.operations += chunk.count;
            if self.stats.operations > self.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            chunk.marks.tint(chunk.inherited, self.state.fill);
            if let Some(color) = chunk.color {
                self.state.fill_space = None;
                self.state.fill = color;
            }
            if let Some(intent) = chunk.intent {
                self.state.change_intent(intent)?;
            }
            let full = chunk.marks.full();
            let spread = chunk.marks.clip_bytes() as f64 / chunk.used as f64;
            widest = widest.max(spread);
            groups.push(chunk.marks);
            batch.used = range.start - start + chunk.used;
            if chunk.used < range.len() {
                // Con la reserva agotada sigue el mismo contenido.
                if full {
                    batch.wait = 0;
                }
                break;
            }
            if range.end == start + batch.used && groups.len() == count {
                batch.wait = 0;
            }
        }
        if clips {
            self.handoff.spread = widest;
        }
        // El primer fragmento lo analiza el propio intérprete. Si no se llega al
        // segundo, el reparto solo ha costado tiempo: espaciar los siguientes.
        self.handoff.lost = match groups.len() {
            0 | 1 => (self.handoff.lost + 1).min(6),
            _ => 0,
        };
        if batch.wait != 0 {
            batch.wait = share << self.handoff.lost;
        }
        if groups.is_empty() {
            return Ok(batch);
        }
        // Los analizadores duermen mientras se pinta, así que sus puestos valen
        // para el barrido.
        {
            let _stage = stage(Stage::Fill);
            let share = self.handoff.share.as_ref().filter(|share| share.shared());
            let workers = self.canvas.workers();
            // Los hilos de unos recortes toman puesto según queda libre.
            let (seat, crew) = match share {
                Some(share) if clips => {
                    self.canvas.set_threads(share.all);
                    (None, Some(&**share as &dyn centollo_raster::Crew))
                }
                share => (share.map(|share| share.claim()), None),
            };
            if let Some(seat) = &seat {
                self.canvas.set_threads(1 + seat.1);
            }
            let free = self.canvas.emit_with(groups, crew);
            self.canvas.set_threads(workers);
            drop(seat);
            let free = free?;
            if let Ok(mut list) = pool.scratch().lock() {
                list.extend(free);
                list.truncate(count * (1 + usize::from(clips)));
            }
        }
        self.stats.geometry_batches += 1;
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragments_end_after_a_fill_even_with_a_glued_name() {
        for (word, length) in [
            (&b"f "[..], Some(1)),
            (b"F\n", Some(1)),
            (b"f*\r", Some(2)),
            (b"f/DeviceRGB cs", Some(1)),
            (b"f*/N", Some(2)),
            (b"f", None),
            (b"f*", None),
            (b"fx ", None),
            (b"f(", None),
            (b"g ", None),
        ] {
            assert_eq!(fill(word), length, "{}", String::from_utf8_lossy(word));
        }
        for tail in ["f ", "f\n", "f/DeviceRGB cs ", "f*/DeviceRGB cs "] {
            let line = format!("1 0 0 rg 0 0 9 9 re {tail}");
            let bytes = line.repeat((200 << 10) / line.len());
            let parts = split(bytes.as_bytes(), 4, 100, 128 << 10).unwrap();
            assert_eq!(parts.len(), 4);
            assert_eq!(parts[0].start, 100);
            for (part, next) in parts.iter().zip(&parts[1..]) {
                assert_eq!(part.end, next.start);
            }
            for part in &parts {
                let text = &bytes[part.start - 100..part.end - 100];
                assert!(text.ends_with(" f") || text.ends_with(" f*"), "{text}");
            }
        }
        // Los rellenos escritos en un comentario no separan fragmentos.
        let line = "0 0 9 9 re f % 0 0 1 1 re f f* f\n";
        let bytes = line.repeat((40 << 10) / line.len());
        for lanes in 2..12 {
            let parts = split(bytes.as_bytes(), lanes, 0, 1024).unwrap();
            assert_eq!(parts.len(), lanes);
            for part in &parts {
                assert!(bytes[..part.end].ends_with("\n0 0 9 9 re f"));
            }
        }
        // Un comentario abierto muy atrás oculta todo lo que sigue en su línea.
        let long = format!("0 0 9 9 re f %{}", " f".repeat(60 << 10));
        for (end, open) in [("", true), ("\n", true), ("\n1 0 0 9 re f \n", false)] {
            let bytes = format!("{long}{end}");
            let from = bytes.len() - 2048;
            let found: Vec<_> = ends(bytes.as_bytes(), from, 4096).collect();
            assert_eq!(found.is_empty(), open, "{found:?}");
            assert!(found.iter().all(|&i| bytes[..i].ends_with("9 re f")));
        }
        assert!(split(&[b'1'; 200 << 10], 4, 0, 1024).is_none());
        assert!(split(&b"0 f ".repeat(100), 4, 0, 1024).is_none());
    }
    /// Dibuja un contenido que llega en un solo bloque y cuenta los repartos.
    fn draw_block(content: &str, threads: usize) -> (Vec<centollo_raster::Color>, u64) {
        mod support {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
        }
        let doc = Document::from_bytes(support::scene(&[support::PAINT], false)).unwrap();
        let cancelled: crate::native::Cancel = std::sync::Arc::new(|| false);
        let (mut stats, memory) = Default::default();
        let mut canvas = Canvas::new(320, 160, 4, 16 << 20).unwrap();
        canvas.set_threads(threads);
        let matrix = Matrix([20., 0., 0., -20., 0., 160.]);
        let mut draw = setup(&doc, matrix, &mut canvas, &cancelled, &mut stats, &memory);
        let data = std::sync::Arc::new(content.as_bytes().to_vec());
        let (mut args, mut pool) = Default::default();
        let resources = Dict::new();
        let read = draw.feed(&data, 0, &mut args, &resources, true, &mut pool);
        assert_eq!(read.unwrap(), data.len());
        draw.end_row(&mut pool).unwrap();
        (canvas.finish(), stats.geometry_batches)
    }
    #[test]
    fn a_run_of_strokes_after_fills_keeps_the_prefix_parallel() {
        let fills = "0 0 1 rg 0 0 .25 .25 re f\n".repeat(9000);
        let strokes = "0 0 m .25 .25 l S\n".repeat(6500);
        let mixed = fills + "1 0 0 RG .1 w\n" + &strokes;
        let (expected, _) = draw_block(&mixed, 1);
        let (image, batches) = draw_block(&mixed, 4);
        assert!(batches > 0);
        assert_eq!(image, expected);
    }

    #[test]
    fn batches_become_rare_while_no_other_thread_helps() {
        let content = |every: usize| -> String {
            (0..36_000)
                .map(|i| {
                    let [x, y] = [i % 16, i / 16 % 8];
                    let gray = if i % every == every - 1 { " .5 g" } else { "" };
                    format!("0 .{} 1 rg {x} {y} .5 .5 re f{gray}\n", i % 10)
                })
                .collect()
        };
        // El gris corta cada fragmento mucho antes del primer reparto. Cada
        // nuevo intento espera el doble que el anterior.
        let often = content(40);
        assert!(often.len() > 800 << 10);
        let (expected, none) = draw_block(&often, 1);
        assert_eq!(none, 0);
        for threads in [2, 3, 4, 9] {
            let (image, batches) = draw_block(&often, threads);
            assert!(image == expected);
            assert_eq!(batches, 4, "{threads}");
        }
        // Cada gris corta un lote, y el siguiente vuelve a ser largo.
        let seldom = content(9000);
        let (expected, _) = draw_block(&seldom, 1);
        let (image, batches) = draw_block(&seldom, 9);
        assert!(image == expected);
        assert_eq!(batches, 5);
    }
    #[test]
    fn clips_that_fit_are_read_in_one_batch() {
        // Cada rombo cabe en el anterior y todos pintan la página entera.
        let mut content = String::from("1 1 1 rg 0 0 16 8 re f\n");
        for i in 0..14_000 {
            let r = 7. - i as f64 / 2_200.;
            let [left, right, low, high] = [8. - 2. * r, 8. + 2. * r, 4. - r, 4. + r];
            content += &format!(
                "8 {low:.4} m {right:.4} 4 l 8 {high:.4} l {left:.4} 4 l h W n 0 .{} 1 rg 0 0 16 8 re f\n",
                i % 10
            );
        }
        assert!((1_000_000..1_180_000).contains(&content.len()));
        let (expected, none) = draw_block(&content, 1);
        assert_eq!(none, 0);
        // Mientras quepan en memoria, un solo lote lee todos los recortes.
        for threads in [2, 3, 4, 12] {
            let (image, batches) = draw_block(&content, threads);
            assert!(image == expected);
            assert_eq!(batches, 1, "{threads}");
        }
        // Los rellenos sueltos solo guardan sus intervalos y no tienen ese límite.
        let fills = "0 .5 1 rg 3 2 .1 .1 re f\n".repeat(40_000);
        assert!(fills.len() > 900 << 10);
        assert_eq!(draw_block(&fills, 3).1, 1);
    }
    #[test]
    fn a_fragment_stops_once_an_earlier_one_has_ended() {
        let canvas = Canvas::new(64, 64, 4, 1 << 20).unwrap();
        let view = canvas.projection().unwrap();
        let cut = Cut(usize::MAX.into());
        let read = |bytes: &[u8], index| {
            let matrix = Matrix([1., 0., 0., 1., 0., 0.]);
            parse(
                bytes,
                matrix,
                &view,
                48 << 20,
                &|| false,
                (&cut, index),
                Scratch::default(),
            )
            .used
        };
        let long = "0 0 1 rg 0 0 9 9 re f ".repeat(4000);
        let long = long.trim_end().as_bytes();
        // Un fragmento completo no afecta a los demás.
        assert_eq!(read(long, 3), long.len());
        assert_eq!(read(b"0 0 1 rg 0 0 9 9 re f .5 g 0 0 1 1 re f", 2), 21);
        assert!(read(long, 3) < long.len() / 8);
        assert_eq!(read(long, 1), long.len());
        assert_eq!(read(long, 2), long.len());
    }
}
