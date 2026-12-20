//! Interpretar solo series largas de segmentos y curvas.
//! El trazado y los límites se actualizan en el orden original.
use super::*;
use centollo_syntax::space;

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

impl Draw<'_> {
    pub(super) fn segments(&mut self, bytes: &[u8]) -> Result<usize> {
        let workers = self.canvas.workers().min(10).min(bytes.len() / (64 << 10));
        if workers < 3
            || self.extracting()
            || !self.visible()
            || !self.active.is_empty()
            || self.recording.is_some()
            || self.recorded.is_some()
            || self.pattern_depth != 0
            || self.doc.0.options.surface_bytes < 8 << 20
        {
            return Ok(0);
        }
        let m = self.state.matrix;
        let Some((groups, start)) = partition(
            bytes,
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
            |b| parse(b, m),
        ) else {
            return Ok(0);
        };
        for group in groups {
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            self.stats.operations += group.len() as u64;
            if self.stats.operations > self.doc.0.options.operations {
                return Err(Error::Limit("operaciones"));
            }
            for cmd in group {
                match cmd {
                    Segment::Move(p) => self.path.begin(p)?,
                    Segment::Line(p) => self.path.line(p)?,
                    Segment::Rect(r) => self.path.rect(m, r)?,
                    Segment::Close => self.path.close()?,
                    Segment::Cubic(a, b, c) => self.path.cubic(a, b, c)?,
                    Segment::FromCurrent(b, c) => self.path.cubic(self.path.current()?, b, c)?,
                }
            }
        }
        Ok(start)
    }
}

// La frontera es solo candidata. Todos los fragmentos se analizan
// antes de tocar el estado gráfico. Si alguno falla, el intérprete
// habitual vuelve a leer los mismos bytes desde la posición inicial.
pub(super) fn partition<'a, T: Send>(
    bytes: &'a [u8],
    workers: usize,
    boundary: impl Fn(&[u8]) -> usize,
    parse: impl Fn(&'a [u8]) -> Option<T> + Sync,
) -> Option<(Vec<T>, usize)> {
    let end = bytes.len().min(1 << 20).checked_sub(256)?;
    let mut start = 0;
    let mut parts = Vec::new();
    for n in 1..=workers {
        let at = n * end / workers;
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
        parts.push(piece);
        start = until;
    }
    let parse = &parse;
    std::thread::scope(|s| {
        let mut jobs = Vec::new();
        for &piece in &parts[1..] {
            jobs.push(
                std::thread::Builder::new()
                    .spawn_scoped(s, move || parse(piece))
                    .ok()?,
            );
        }
        let mut chunks = vec![parse(parts[0])?];
        for j in jobs {
            chunks.push(j.join().ok()??)
        }
        Some((chunks, start))
    })
}
