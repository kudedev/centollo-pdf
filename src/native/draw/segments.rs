//! Interpretar solo series largas de segmentos y curvas.
//! El trazado y los límites se actualizan en el orden original.
use super::*;
use centollo_syntax::space;

// En una serie de curvas, validar todos los operandos antes de consumirlos.
// Un operador incompleto o distinto lo vuelve a leer el intérprete general.
pub(super) fn cubic(input: &mut Cursor<'_>) -> Option<[f64; 6]> {
    let mut c = Cursor::new(input.rest());
    let mut values = [0.; 6];
    for v in &mut values {
        c.skip();
        *v = c.short_number()?;
    }
    c.skip();
    if c.byte().ok()? != b'c' || !centollo_syntax::delimiter(*c.rest().first()?) {
        return None;
    }
    input.pos += c.pos;
    Some(values)
}
enum Segment {
    Move([f64; 2]),
    Line([f64; 2]),
    Close,
    Rect([f64; 4]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    FromCurrent([f64; 2], [f64; 2]),
}

fn parse(bytes: &[u8], m: Matrix) -> Option<Vec<Segment>> {
    let mut ops = Vec::with_capacity(bytes.len() / 16);
    let mut cur = Cursor::new(bytes);
    let mut nums = [0.; 6];
    let mut n = 0;
    loop {
        cur.skip();
        let Some(&v) = cur.rest().first() else { break };
        if matches!(v, b'0'..=b'9' | b'.' | b'+' | b'-') {
            *nums.get_mut(n)? = cur.short_number()?;
            n += 1;
            continue;
        }
        let pt = |i: usize| m.map([nums[i], nums[i + 1]]);
        let item = match (cur.word().ok()?, n) {
            (b"m", 2) => Segment::Move(pt(0)),
            (b"l", 2) => Segment::Line(pt(0)),
            (b"re", 4) => Segment::Rect([nums[0], nums[1], nums[2], nums[3]]),
            (b"c", 6) => Segment::Cubic(pt(0), pt(2), pt(4)),
            (b"v", 4) => Segment::FromCurrent(pt(0), pt(2)),
            (b"y", 4) => Segment::Cubic(pt(0), pt(2), pt(2)),
            (b"h", 0) => Segment::Close,
            _ => return None,
        };
        if ops.len() >= bytes.len() / 8 {
            return None;
        }
        ops.push(item);
        n = 0;
    }
    (n == 0).then_some(ops)
}

/// Fragmento de un trazado con contornos completos.
struct Piece {
    path: Path,
    count: u64,
    used: usize,
}
/// Puntos de un trazo que merece todos los puestos.
const HEAVY: usize = 1 << 20;
/// Coordenada desde la que una curva puede quedar sin dividir.
const FAR: f64 = 16384.;

// El fragmento empieza en un contorno nuevo. Se detiene en el primer operador
// que no sea de construcción y descarta el contorno que quede a medias.
fn piece(bytes: &[u8], m: Matrix, cancelled: &(dyn Fn() -> bool + Sync)) -> Piece {
    let mut piece = Piece {
        path: Path::default(),
        count: 0,
        used: 0,
    };
    let mut open = false;
    if contours(bytes, m, &mut piece, &mut open, cancelled).is_none() && open {
        piece.path.split_last();
    }
    piece
}
fn contours(
    bytes: &[u8],
    m: Matrix,
    piece: &mut Piece,
    open: &mut bool,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<()> {
    let mut cur = Cursor::new(bytes);
    let mut nums = [0.; 6];
    let mut n = 0;
    let mut count = 0u64;
    let path = &mut piece.path;
    loop {
        cur.skip();
        let Some(&c) = cur.rest().first() else {
            return (n == 0 && !*open).then_some(());
        };
        if matches!(c, b'0'..=b'9' | b'.' | b'+' | b'-') {
            *nums.get_mut(n)? = cur.short_number()?;
            n += 1;
            continue;
        }
        let word = cur.word().ok()?;
        count += 1;
        if count.is_multiple_of(4096) && cancelled() {
            return None;
        }
        let pt = |i: usize| m.map([nums[i], nums[i + 1]]);
        let near = |last: usize| {
            nums[..last]
                .as_chunks::<2>()
                .0
                .iter()
                .all(|&p| m.map(p).iter().all(|v| v.abs() < FAR))
        };
        match (word, n) {
            // Un contorno que no se cierra lo termina el intérprete.
            (b"m", 2) if !*open => {
                path.begin(pt(0)).ok()?;
                *open = true;
            }
            (b"l", 2) if *open => path.line(pt(0)).ok()?,
            (b"re", 4) if !*open => {
                path.rect(m, [nums[0], nums[1], nums[2], nums[3]]).ok()?;
            }
            (b"c", 6) if *open && near(6) => path.cubic(pt(0), pt(2), pt(4)).ok()?,
            (b"v", 4) if *open && near(4) => {
                path.cubic(path.current().ok()?, pt(0), pt(2)).ok()?;
            }
            (b"y", 4) if *open && near(4) => path.cubic(pt(0), pt(2), pt(2)).ok()?,
            (b"h", 0) if *open => {
                path.close().ok()?;
                *open = false;
            }
            _ => return None,
        }
        n = 0;
        if !*open {
            piece.count = count;
            piece.used = cur.pos;
        }
    }
}

impl Draw<'_> {
    /// Lee contornos completos por fragmentos, sin volver a unirlos. Si acaban
    /// en un trazo fino, se pinta directamente desde ellos.
    pub(super) fn pieces(
        &mut self,
        pool: &mut super::parallel::Pool,
        data: &std::sync::Arc<Vec<u8>>,
        start: usize,
    ) -> Result<usize> {
        /// Puntos y rectángulos que se conservan en fragmentos.
        const HELD: usize = 128 << 20;
        let bytes = &data[start..];
        let workers = self.lanes().min(bytes.len() / limits::SHARE);
        if workers < 3 || !self.plain_path() || self.clip.is_some() {
            return Ok(0);
        }
        let mut check = Cursor::new(bytes);
        check.skip();
        if !matches!(check.rest().first(), Some(b'0'..=b'9' | b'-' | b'+' | b'.')) {
            return Ok(0);
        }
        let parts = prefix(bytes, start, workers, |w| {
            if w[1] == b'h' && space(w[2]) {
                2
            } else if &w[1..3] == b"re" && space(w[3]) {
                3
            } else {
                0
            }
        });
        if parts.len() < 3 {
            return Ok(0);
        }
        let m = self.state.matrix;
        let ranges = parts.clone();
        let stop = self.cancelled.clone();
        let found = pool.parse(data, parts, workers, move |_, part| {
            Some(piece(part, m, stop.as_ref()))
        });
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        let mut used = 0;
        for (piece, range) in found.into_iter().flatten().zip(ranges) {
            if piece.used == 0 {
                break;
            }
            self.stats.operations += piece.count;
            if self.stats.operations > self.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            // El contorno anterior ya no se puede prolongar.
            let mut path = piece.path;
            let last = path.split_last();
            let previous = std::mem::replace(&mut self.path, last);
            self.handoff
                .pieces
                .extend([previous, path].into_iter().filter(|p| !p.is_empty()));
            used = range.start - start + piece.used;
            if piece.used < range.len() {
                break;
            }
        }
        if self.handoff.pieces.iter().map(Path::bytes).sum::<usize>() > HELD {
            self.join_pieces()?;
        }
        Ok(used)
    }
    /// Une los fragmentos y el contorno actual en un solo trazado.
    pub(super) fn join_pieces(&mut self) -> Result<()> {
        if self.handoff.pieces.is_empty() {
            return Ok(());
        }
        let last = std::mem::take(&mut self.path);
        for piece in self.handoff.pieces.drain(..).chain([last]) {
            self.path.append(&piece)?;
        }
        Ok(())
    }
    /// Pinta un trazo fino desde sus fragmentos. Si hace falta el trazado
    /// entero, los une y devuelve `false`.
    pub(super) fn stroke_pieces(&mut self) -> Result<bool> {
        let state = &self.state;
        let marking = !state
            .stroke_space
            .as_ref()
            .is_some_and(color::Space::non_marking);
        if marking && state.stroke_pattern.is_none() {
            let _stage = stage(Stage::Stroke);
            self.handoff.pieces.push(std::mem::take(&mut self.path));
            self.stroke_composite()?;
            let s = &self.state;
            let ink = s.overprint.ink(s.stroke, s.composite.blend, true);
            // Un trazo así tarda más que varios bloques, y el descompresor no
            // puede adelantar tantos.
            let size: usize = self.handoff.pieces.iter().map(Path::bytes).sum();
            let share = self
                .handoff
                .share
                .as_ref()
                .filter(|share| share.shared() && size >= HEAVY);
            let workers = self.canvas.workers();
            let seat = share.map(|share| share.pause());
            if let Some(seat) = &seat {
                self.canvas.set_threads((1 + seat.1).max(workers));
            }
            let style = s.stroke_style();
            let done = self.canvas.stroke_pieces(&self.handoff.pieces, ink, &style);
            if seat.is_some() {
                self.canvas.set_threads(workers);
            }
            drop(seat);
            if done? {
                self.handoff.pieces.clear();
                return Ok(true);
            }
        }
        self.join_pieces()?;
        Ok(false)
    }
    /// Si el contenido se dibuja tal cual, sin grabarlo ni extraerlo.
    fn plain_path(&self) -> bool {
        !self.extracting()
            && self.visible()
            && self.active.is_empty()
            && self.recording.is_none()
            && self.recorded.is_none()
            && self.pattern_depth == 0
            && self.doc.options().surface_bytes >= limits::PARSERS
    }
    pub(super) fn segments(
        &mut self,
        pool: &mut super::parallel::Pool,
        data: &std::sync::Arc<Vec<u8>>,
        start: usize,
    ) -> Result<usize> {
        let bytes = &data[start..];
        let workers = self.lanes().min(10).min(bytes.len() / limits::SHARE);
        if workers < 3 || !self.plain_path() {
            return Ok(0);
        }
        let mut check = Cursor::new(bytes);
        check.skip();
        if !matches!(
            check.rest().first(),
            Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'h')
        ) {
            return Ok(0);
        }
        let m = self.state.matrix;
        let Some((groups, start)) = partition(
            pool,
            data,
            start,
            workers,
            |w| {
                if matches!(w[1], b'l' | b'm' | b'h' | b'c' | b'v' | b'y') && space(w[2]) {
                    2
                } else if &w[1..3] == b"re" && space(w[3]) {
                    3
                } else {
                    0
                }
            },
            move |b| parse(b, m),
        ) else {
            return Ok(0);
        };
        for group in groups {
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            self.stats.operations += group.len() as u64;
            if self.stats.operations > self.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            for cmd in group {
                match cmd {
                    Segment::Move(p) => self.path.begin(p)?,
                    Segment::Line(p) => self.path.line(p)?,
                    Segment::Rect(r) => self.path.rect(m, r)?,
                    Segment::Close => self.path.close()?,
                    Segment::Cubic(a, b, c) => self.cubic(a, b, c)?,
                    Segment::FromCurrent(b, c) => self.cubic(self.path.current()?, b, c)?,
                }
            }
        }
        Ok(start)
    }
}

/// Divide el principio de un bloque en fragmentos que acaban donde indica
/// `boundary`, hasta el primer punto en el que no hay ninguno cerca. Un final
/// puede caer en un comentario: el análisis lo nota porque no llega a él.
pub(super) fn prefix(
    bytes: &[u8],
    base: usize,
    workers: usize,
    boundary: impl Fn(&[u8]) -> usize,
) -> Vec<std::ops::Range<usize>> {
    const WINDOW: usize = 512;
    let end = bytes.len().min(limits::SPREAD).saturating_sub(WINDOW);
    // Más fragmentos que hilos, para que uno lento no retrase a los demás.
    let count = (3 * workers).min(end >> 15).max(workers);
    let mut parts = Vec::with_capacity(count);
    let mut start = 0;
    for n in 1..=count {
        let at = (n * end / count).max(start);
        let window = &bytes[at..(at + WINDOW).min(bytes.len())];
        let found = window.windows(4).enumerate().find_map(|(k, w)| {
            let len = if space(w[0]) { boundary(w) } else { 0 };
            (len != 0).then_some(at + k + len)
        });
        let Some(until) = found else { break };
        parts.push(base + start..base + until);
        start = until;
    }
    parts
}

// La frontera es solo candidata. Todos los fragmentos se analizan
// antes de tocar el estado gráfico. Si alguno falla, el intérprete
// habitual vuelve a leer los mismos bytes desde la posición inicial.
pub(super) fn partition<T: Send + 'static>(
    pool: &mut super::parallel::Pool,
    data: &std::sync::Arc<Vec<u8>>,
    base: usize,
    workers: usize,
    boundary: impl Fn(&[u8]) -> usize,
    parse: impl Fn(&[u8]) -> Option<T> + Send + Clone + 'static,
) -> Option<(Vec<T>, usize)> {
    let bytes = &data[base..];
    let end = bytes.len().min(limits::SPREAD).checked_sub(256)?;
    let mut start = 0;
    // Más fragmentos que hilos, para que uno lento no retrase a los demás.
    let count = (3 * workers).min(end >> 15).max(workers);
    let mut parts = Vec::with_capacity(count);
    for n in 1..=count {
        let at = n * end / count;
        let until = bytes[at..at + 256]
            .windows(4)
            .enumerate()
            .find_map(|(k, w)| {
                if !space(w[0]) {
                    return None;
                }
                let len = boundary(w);
                (len != 0).then_some(at + k + len)
            })?;
        let piece = &bytes[start..until];
        if piece.contains(&b'%') {
            return None;
        }
        parts.push(base + start..base + until);
        start = until;
    }
    let groups = pool.parse(data, parts, workers, move |_, part| parse(part))?;
    Some((groups, start))
}
