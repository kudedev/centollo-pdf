//! Lotes de trazos degenerados. Un disco más bajo que el paso vertical
//! solo cruza una fila de muestreo. Para centros de igual ordenada se
//! reutilizan las aristas del mismo polígono empleado por stroke::disk.
use super::*;

#[derive(Clone, Copy, Default)]
struct Edge {
    offsets: [f64; 2],
    dy: f64,
    h: f64,
}
impl Edge {
    #[inline]
    fn x(self, x: f64, m: Matrix) -> f64 {
        let [a, _, _, _, e, _] = m.0;
        let [l, r] = self.offsets.map(|v| a * (x + v) + e);
        l + self.dy * ((r - l) / self.h)
    }
}
struct Slice {
    line: usize,
    clip: Span,
    edges: [Edge; 2],
}
impl Canvas {
    fn dot_slice(&self, y: f64, m: Matrix, r: f64) -> Option<Slice> {
        let [_, _, _, d, _, f] = m.0;
        let samples = self.samples as f64;
        let [lo, hi] = [y - r, y + r].map(|v| first_sample((d * v + f) * samples));
        let line = lo.min(hi);
        if lo == hi || !self.clip.1.contains(&line) {
            return None;
        }
        let Row::One(clip) = self.clip.0[line] else {
            return None;
        };
        if clip[0] >= clip[1] {
            return None;
        }
        let mut edges = [Edge::default(); 2];
        let mut count = 0;
        let point = |[u, v]: Point| [r * u, d * (y + r * v) + f];
        let mut last = point(UNIT[31]);
        for &unit in UNIT.iter() {
            let p = point(unit);
            let (a, b) = if last[1] <= p[1] {
                (last, p)
            } else {
                (p, last)
            };
            last = p;
            if first_sample(a[1] * samples) <= line && line < first_sample(b[1] * samples) {
                edges[count] = Edge {
                    offsets: [a[0], b[0]],
                    dy: (line as f64 + 0.5) / samples - a[1],
                    h: b[1] - a[1],
                };
                count += 1;
            }
        }
        (count == 2).then_some(Slice { line, clip, edges })
    }

    /// Comprueba si es posible reutilizar los cortes de un extremo redondo.
    pub fn can_stroke_dots(&self, m: Matrix, width: f64, cap: u8) -> bool {
        let [a, b, c, d, _, _] = m.0;
        self.simple()
            && self.clip.2
            && b == 0.
            && c == 0.
            && cap <= 2
            && width > 0.
            && d.abs() * width * self.samples as f64 <= 1.
            && a.abs() * width <= 8.
            && m.0.iter().all(|x| x.is_finite() && x.abs() <= 1e10)
            && m.inverse()
                .is_some_and(|v| v.0.iter().all(|x| x.abs() < 1e12))
    }

    /// Pinta una secuencia de trazos de longitud cero ya proyectados.
    /// Devuelve false sin pintar si hace falta el rasterizador general.
    pub fn stroke_dots(
        &mut self,
        points: &[Point],
        m: Matrix,
        width: f64,
        cap: u8,
        ink: Ink,
    ) -> bool {
        if !self.can_stroke_dots(m, width, cap)
            || points
                .iter()
                .flatten()
                .any(|x| !x.is_finite() || x.abs() > 1e12)
        {
            return false;
        }
        let Some(inv) = m.inverse() else {
            return false;
        };
        if cap != 1 {
            return true;
        }
        if self.runs.is_none() || self.pending.is_some() {
            self.commit_background();
        }
        let color = rounded(ink);
        let mut prev = f64::NAN;
        let mut slice = None;
        for &pt in points {
            let [x, y] = inv.map(pt);
            if y != prev {
                prev = y;
                slice = self.dot_slice(y, m, width * 0.5);
            }
            if let Some(Slice { line, edges, clip }) = &slice {
                let [l, r] = edges.map(|e| e.x(x, m));
                let span = [clip[0].max(l.min(r)), clip[1].min(l.max(r))];
                if span[0] < span[1] {
                    self.paint_interval(*line, span, color);
                }
            }
        }
        true
    }
}
