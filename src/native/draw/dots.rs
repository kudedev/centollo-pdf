//! Series de puntos de planos vectoriales. Cada trazo debe empezar con
//! su propio moveto y terminar sin modificar el estado gráfico.
use super::*;
use centollo_raster::Point;
use centollo_syntax::space;
use std::sync::Arc;

fn next(cur: &mut Cursor, m: Matrix) -> Option<Point> {
    let mut number = || {
        cur.skip();
        cur.short_number()
    };
    let p = [number()?, number()?];
    if cur.word().ok()? != b"m" {
        return None;
    }
    cur.skip();
    if cur.short_number()? != p[0] {
        return None;
    }
    cur.skip();
    if cur.short_number()? != p[1] || cur.word().ok()? != b"l" || cur.word().ok()? != b"S" {
        return None;
    }
    let mapped = m.map(p);
    mapped
        .iter()
        .all(|x| x.is_finite() && x.abs() <= 1e12)
        .then_some(mapped)
}

fn read(bytes: &[u8], matrix: Matrix, whole: bool) -> Option<(Vec<Point>, usize)> {
    let mut cur = Cursor::new(bytes);
    let mut points = Vec::with_capacity(bytes.len() / 28);
    let mut end = 0;
    while let Some(p) = next(&mut cur, matrix) {
        if !whole && cur.rest().is_empty() {
            break;
        }
        end = cur.pos;
        points.push(p);
        if !whole && points.len() == 32768 {
            break;
        }
    }
    if points.is_empty() || whole && end != bytes.len() {
        return None;
    }
    Some((points, end))
}
impl Draw<'_> {
    pub(super) fn dots(
        &mut self,
        pool: &mut parallel::Pool,
        data: &Arc<Vec<u8>>,
        base: usize,
    ) -> Result<usize> {
        let s = &self.state;
        if self.plate.is_some()
            || self.doc.0.options.surface_bytes < 4 << 20
            || self.recording.is_some()
            || self.recorded.is_some()
            || !self.active.is_empty()
            || self.pattern_depth != 0
            || !self.visible()
            || self.extracting()
            || self.clip.is_some()
            || !self.path.is_empty()
            || s.stroke_space.is_some()
            || !s.dash.is_empty()
            || s.join > 2
            || s.cap > 2
            || s.width <= 0.
            || s.stroke_opacity != 1.
            || s.composite != centollo_raster::Composite::default()
            || s.overprint != layers::Overprint::default()
        {
            return Ok(0);
        }
        let m = s.matrix;
        if !self.canvas.can_stroke_dots(m, s.width, s.cap) {
            return Ok(0);
        }
        let bytes = &data[base..];
        let mut check = Cursor::new(bytes);
        for _ in 0..3 {
            if next(&mut check, m).is_none() {
                return Ok(0);
            }
        }
        let workers = self.canvas.workers().min(8).min(bytes.len() / (48 << 10));
        let batches = if workers > 1 {
            super::segments::partition(
                pool,
                data,
                base,
                workers,
                |w| if w[1] == b'S' && space(w[2]) { 2 } else { 0 },
                move |b| read(b, m, true).map(|p| p.0),
            )
        } else {
            None
        };
        let (groups, used) = if let Some(batch) = batches {
            batch
        } else if let Some((points, n)) = read(bytes, m, false) {
            (vec![points], n)
        } else {
            return Ok(0);
        };
        let _stage = stage(Stage::Stroke);
        let style = centollo_raster::Stroke {
            matrix: m,
            width: s.width,
            cap: s.cap,
            join: s.join,
            miter: s.miter,
            dash: &[],
            phase: 0.,
        };
        for group in &groups {
            for part in group.chunks(2048) {
                if (self.cancelled)() {
                    return Err(Error::Cancelled);
                }
                let cost = 3 * part.len() as u64;
                if self.stats.operations + cost > self.doc.0.options.operations {
                    return Err(Error::Limit("operaciones"));
                }
                if !self.canvas.stroke_dots(part, s.stroke, &style) {
                    return Err(Error::Pdf("punto de trazo"));
                }
                self.stats.operations += cost;
            }
        }
        Ok(used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_only_complete_independent_strokes() {
        let m = Matrix::default();
        let bytes = b"1.0 -2 m 1 -2.0 l S 0 0 m 0 1 l S";
        let (dots, end) = read(bytes, m, false).unwrap();
        assert_eq!(dots, [[1., -2.]]);
        assert_eq!(&bytes[end..], b" 0 0 m 0 1 l S");
        assert!(read(bytes, m, true).is_none());
        assert!(read(b"1 0 m 1 0 l S", m, false).is_none());
        assert!(read(b"1 0 m 1 0 l S", m, true).is_some());
        assert!(read(b"1 0 m 1 0 l SC", m, true).is_none());
    }
}
