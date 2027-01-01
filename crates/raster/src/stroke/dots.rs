//! Lotes de trazos degenerados. Un disco pequeño cruza pocas filas de
//! muestreo. Para centros de igual ordenada se reutilizan en cada una las
//! aristas del mismo polígono empleado por stroke::disk.
use super::*;

// Diámetro máximo en píxeles. Los discos mayores usan el trazo general.
const LARGEST: f64 = 8.;
// Centros que se calculan a la vez. Los dos bordes caben en la caché.
const BLOCK: usize = 64;

#[derive(Clone, Copy, Default)]
struct Edge {
    offsets: [f64; 2],
    dy: f64,
    h: f64,
    // Subfilas entre la primera de la arista y la de este corte.
    steps: usize,
}
impl Edge {
    /// Cruces de la arista con la subfila para un bloque de centros.
    // El barrido general acumula un incremento por subfila. Repetir las
    // mismas sumas conserva también su redondeo.
    #[inline]
    fn cross(self, centers: &[f64], m: Matrix, samples: f64, out: &mut [f64; BLOCK]) {
        let [a, _, _, _, e, _] = m.0;
        let [u, v] = self.offsets;
        for (out, x) in out.iter_mut().zip(centers) {
            let l = a * (x + u) + e;
            let r = a * (x + v) + e;
            *out = l + self.dy * ((r - l) / self.h);
        }
        if self.steps == 0 {
            return;
        }
        for (out, x) in out.iter_mut().zip(centers) {
            let l = a * (x + u) + e;
            let r = a * (x + v) + e;
            let step = (r - l) / self.h / samples;
            for _ in 0..self.steps {
                *out += step;
            }
        }
    }
}
struct Slice {
    line: usize,
    edges: [Edge; 2],
}
impl Canvas {
    fn dot_slices(&self, y: f64, m: Matrix, r: f64, slices: &mut Vec<Slice>) {
        slices.clear();
        let [_, _, _, d, _, f] = m.0;
        let samples = self.samples as f64;
        let band = self.clip.1.clone();
        let sample = |y: f64| first_sample(y * samples).clamp(band.start, band.end);
        let [lo, hi] = [y - r, y + r].map(|v| sample(d * v + f));
        for line in lo.min(hi)..lo.max(hi) {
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
                let start = sample(a[1]);
                if start <= line && line < sample(b[1]) && count < 2 {
                    edges[count] = Edge {
                        offsets: [a[0], b[0]],
                        dy: (start as f64 + 0.5) / samples - a[1],
                        h: b[1] - a[1],
                        steps: line - start,
                    };
                    count += 1;
                }
            }
            if count == 2 {
                slices.push(Slice { line, edges });
            }
        }
    }

    /// Conserva el orden de las marcas incluso cuando hay huecos en la
    /// subfila. Saltar en bloque los intervalos que terminan antes del trazo.
    #[inline]
    fn mark_span(&mut self, line: usize, [l, r]: Span, clip: &Row, color: Color) {
        let spans = clip.spans();
        let first = spans.partition_point(|s| s[1] <= l);
        for &[a, b] in &spans[first..] {
            if a >= r {
                break;
            }
            let span = [a.max(l), b.min(r)];
            if span[0] < span[1] {
                self.paint_interval(line, span, color);
            }
        }
    }

    /// Comprueba si es posible reutilizar los cortes de un extremo redondo.
    pub fn can_stroke_dots(&self, m: Matrix, width: f64, cap: u8) -> bool {
        self.clip.2 && self.can_stroke_marks(m, width, cap)
    }

    /// Los lotes de trazos admiten varios intervalos en una subfila.
    pub fn can_stroke_marks(&self, m: Matrix, width: f64, cap: u8) -> bool {
        let [a, b, c, d, _, _] = m.0;
        self.simple()
            && b == 0.
            && c == 0.
            && cap <= 2
            && width > 0.
            && d.abs() * width <= LARGEST
            && a.abs() * width <= LARGEST
            && m.0.iter().all(|x| x.is_finite() && x.abs() <= 1e10)
            && m.inverse()
                .is_some_and(|v| v.0.iter().all(|x| x.abs() < 1e12))
    }

    /// Pinta una secuencia de trazos de longitud cero ya proyectados.
    /// Devuelve false sin pintar si hace falta el rasterizador general.
    pub fn stroke_dots(&mut self, points: &[Point], ink: Ink, s: &Stroke<'_>) -> bool {
        self.both(|canvas| canvas.lay_dots(points, ink, s))
    }
    fn lay_dots(&mut self, points: &[Point], ink: Ink, s: &Stroke<'_>) -> bool {
        let (m, width) = (s.matrix, s.width);
        if !self.can_stroke_marks(m, width, s.cap)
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
        if s.cap != 1 {
            return true;
        }
        let samples = self.samples as f64;
        // El trazo general solo consolida el fondo si algún punto llega a la
        // superficie, y eso cambia los bordes que se pinten después. Los discos
        // de una subfila siempre lo han consolidado.
        let [a, _, _, d, ..] = m.0;
        let fine = d.abs() * width * samples <= 1. && a.abs() * width <= 8.;
        let margin = extent(m, width * 0.5, s);
        let away = |p: &Point| outside(&[*p], margin, self.width, self.height);
        if !fine && points.iter().all(away) {
            return true;
        }
        if self.runs.is_none() || self.pending.is_some() {
            self.commit_background();
        }
        let color = rounded(ink);
        let clip = self.clip.clone();
        let mut slices = Vec::new();
        let mut centers = Vec::with_capacity(points.len());
        let mut rest = points;
        while let Some(&first) = rest.first() {
            let [x, y] = inv.map(first);
            centers.clear();
            centers.push(x);
            let same = rest[1..].iter().map(|&p| inv.map(p));
            centers.extend(same.take_while(|p| p[1] == y).map(|p| p[0]));
            rest = &rest[centers.len()..];
            self.dot_slices(y, m, width * 0.5, &mut slices);
            // Cada subfila guarda su propio orden de pintura. Recorrer los
            // puntos dentro de ella no cambia el resultado.
            for &Slice { line, edges } in &slices {
                for block in centers.chunks(BLOCK) {
                    let mut ends = [[0.; BLOCK]; 2];
                    for (edge, out) in edges.iter().zip(&mut ends) {
                        edge.cross(block, m, samples, out);
                    }
                    let [first, second] = &ends;
                    for (l, r) in first.iter().zip(second).take(block.len()) {
                        self.mark_span(line, [l.min(*r), l.max(*r)], &clip.0[line], color);
                    }
                }
            }
        }
        true
    }
}

impl Canvas {
    /// Series de segmentos independientes sin guiones. Los horizontales
    /// conservan la integración de grosor. Los verticales de igual altura
    /// comparten los cruces del rectángulo y los dos remates.
    pub fn stroke_marks(&mut self, marks: &[[Point; 2]], ink: Ink, s: &Stroke<'_>) -> bool {
        self.both(|canvas| canvas.lay_marks(marks, ink, s))
    }
    fn lay_marks(&mut self, marks: &[[Point; 2]], ink: Ink, s: &Stroke<'_>) -> bool {
        let m = s.matrix;
        if !self.can_stroke_marks(m, s.width, s.cap)
            || !s.dash.is_empty()
            || marks.iter().any(|[p, q]| {
                p.iter().chain(q).any(|x| !x.is_finite() || x.abs() > 1e12)
                    || p != q
                        && (s.cap != 1
                            || s.width * m.0[0].abs().max(m.0[3].abs()) > 2.
                            || p[0] != q[0] && p[1] != q[1]
                            || (p[0] - q[0]).abs() > 8.
                            || (p[1] - q[1]).abs() > 8.)
            })
        {
            return false;
        }
        let mut rest = marks;
        let mut centers = Vec::new();
        let color = rounded(ink);
        while let Some(&[p, q]) = rest.first() {
            if p == q {
                centers.clear();
                centers.extend(rest.iter().take_while(|[a, b]| a == b).map(|[a, _]| *a));
                if !self.stroke_dots(&centers, ink, s) {
                    return false;
                }
                rest = &rest[centers.len()..];
            } else if p[1] == q[1] && self.clip.2 {
                let count = rest
                    .iter()
                    .take_while(|[a, b]| a != b && a[1] == p[1] && b[1] == p[1])
                    .count();
                if !self.horizontal_row(&rest[..count], m, s.width * 0.5, s.cap, ink) {
                    return false;
                }
                rest = &rest[count..];
            } else {
                // Con varios intervalos el trazo horizontal también usa el
                // contorno, tal como hace stroke_with para un trazo suelto.
                let dx = q[0] - p[0];
                let count = rest
                    .iter()
                    .take_while(|[a, b]| a[1] == p[1] && b[1] == q[1] && b[0] - a[0] == dx)
                    .count();
                let (group, tail) = rest.split_at(count);
                rest = tail;
                // El eje de referencia queda dentro de la superficie aunque
                // los primeros segmentos de la serie estén fuera del recorte.
                let mut path = Path::default();
                if path.begin([0., p[1]]).is_err() || path.line([dx, q[1]]).is_err() {
                    return false;
                }
                let outline = match self.outline(&path, s) {
                    Ok(Some((v, _))) => v,
                    Ok(None) => continue,
                    Err(_) => return false,
                };
                if self.runs.is_none() || self.pending.is_some() {
                    self.commit_background();
                }
                if self.crossings(&outline).is_err() {
                    return false;
                }
                let full = Row::One([f64::NEG_INFINITY, f64::INFINITY]);
                let clip = self.clip.clone();
                for j in self.active.clone() {
                    let row = self.rows[j].intersect(&full, false);
                    for [p, _] in group {
                        for [a, b] in row.spans() {
                            self.mark_span(j, [p[0] + a, p[0] + b], &clip.0[j], color);
                        }
                    }
                }
            }
        }
        true
    }
}
