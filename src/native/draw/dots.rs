//! Series de puntos de planos vectoriales. Cada trazo debe empezar con
//! su propio moveto y terminar sin modificar el estado gráfico.
use super::*;
use centollo_raster::Point;
use centollo_syntax::space;
use std::sync::Arc;

// Aceptar también segmentos cortos paralelos a los ejes. Una marca
// debe tener todos sus operandos y terminar con un S independiente.
fn next(cur: &mut Cursor, m: Matrix, segments: bool) -> Option<[Point; 2]> {
    fn point(cur: &mut Cursor) -> Option<Point> {
        cur.skip();
        let x = cur.short_number()?;
        cur.skip();
        Some([x, cur.short_number()?])
    }
    let p = point(cur)?;
    if cur.word().ok()? != b"m" {
        return None;
    }
    let q = point(cur)?;
    if p != q && (!segments || p[0] != q[0] && p[1] != q[1]) {
        return None;
    }
    if cur.word().ok()? != b"l" || cur.word().ok()? != b"S" {
        return None;
    }
    let ends = [m.map(p), m.map(q)];
    (ends
        .iter()
        .flatten()
        .all(|x| x.is_finite() && x.abs() <= 1e12)
        && (0..2).all(|i| (ends[0][i] - ends[1][i]).abs() <= 8.))
    .then_some(ends)
}

fn read(
    bytes: &[u8],
    matrix: Matrix,
    whole: bool,
    segments: bool,
) -> Option<(Vec<[Point; 2]>, usize)> {
    let mut cur = Cursor::new(bytes);
    let mut points = Vec::with_capacity(bytes.len() / 28);
    let mut end = 0;
    while let Some(p) = next(&mut cur, matrix, segments) {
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
            || self.doc.options().surface_bytes < limits::DOTS
            || self.recording.is_some()
            || self.recorded.is_some()
            || !self.can_batch()
            || self.pattern_depth != 0
            || !self.visible()
            || self.extracting()
            || self.clip.is_some()
            || !self.path.is_empty()
            || s.stroke_pattern.is_some()
            || s.stroke_space
                .as_ref()
                .is_some_and(color::Space::non_marking)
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
        // En bloques que pueden usar la máscara de marcas, conservar sus
        // límites de agrupación: la máscara redondea una vez por serie.
        let allowed = if self.handoff.form || data.len() < specks::LONG {
            self.canvas.can_stroke_marks(m, s.width, s.cap)
        } else {
            self.canvas.can_stroke_dots(m, s.width, s.cap)
        };
        if !allowed {
            return Ok(0);
        }
        let segments = s.cap == 1 && s.width * m.0[0].abs().max(m.0[3].abs()) <= 2.;
        let bytes = &data[base..];
        let mut check = Cursor::new(bytes);
        for _ in 0..3 {
            if next(&mut check, m, segments).is_none() {
                return Ok(0);
            }
        }
        let workers = self
            .canvas
            .workers()
            .min(8)
            .min(bytes.len() / limits::DENSE_SHARE);
        let batches = if workers > 1 {
            super::segments::partition(
                pool,
                data,
                base,
                workers,
                |w| if w[1] == b'S' && space(w[2]) { 2 } else { 0 },
                move |b| read(b, m, true, segments).map(|p| p.0),
            )
        } else {
            None
        };
        let (groups, used) = if let Some(batch) = batches {
            batch
        } else if let Some((points, n)) = read(bytes, m, false, segments) {
            (vec![points], n)
        } else {
            return Ok(0);
        };
        self.fade()?;
        let s = &self.state;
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
                if self.stats.operations + cost > self.doc.options().operations {
                    return Err(Error::Limit("operaciones"));
                }
                if !self.canvas.stroke_marks(part, s.stroke, &style) {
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
        let (dots, end) = read(bytes, m, false, false).unwrap();
        assert_eq!(dots, [[[1., -2.]; 2]]);
        assert_eq!(&bytes[end..], b" 0 0 m 0 1 l S");
        assert!(read(bytes, m, true, false).is_none());
        assert_eq!(read(bytes, m, true, true).unwrap().0.len(), 2);
        for bytes in [
            b"0 0 m 1 1 l S".as_slice(),
            b"0 0 m 9 0 l S",
            b"0 0 m 0 1 l SC",
        ] {
            assert!(read(bytes, m, true, true).is_none());
        }
        assert!(read(b"1 0 m 1 0 l S", m, false, false).is_none());
        assert!(read(b"1 0 m 1 0 l S", m, true, false).is_some());
        assert!(read(b"1 0 m 1 0 l SC", m, true, false).is_none());
    }
}
