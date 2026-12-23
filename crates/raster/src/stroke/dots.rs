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
    clip: Span,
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
            let Row::One(clip) = self.clip.0[line] else {
                continue;
            };
            if clip[0] >= clip[1] {
                continue;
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
                slices.push(Slice { line, clip, edges });
            }
        }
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
            && d.abs() * width <= LARGEST
            && a.abs() * width <= LARGEST
            && m.0.iter().all(|x| x.is_finite() && x.abs() <= 1e10)
            && m.inverse()
                .is_some_and(|v| v.0.iter().all(|x| x.abs() < 1e12))
    }

    /// Pinta una secuencia de trazos de longitud cero ya proyectados.
    /// Devuelve false sin pintar si hace falta el rasterizador general.
    pub fn stroke_dots(&mut self, points: &[Point], ink: Ink, s: &Stroke<'_>) -> bool {
        let (m, width) = (s.matrix, s.width);
        if !self.can_stroke_dots(m, width, s.cap)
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
            for &Slice { line, edges, clip } in &slices {
                for block in centers.chunks(BLOCK) {
                    let mut ends = [[0.; BLOCK]; 2];
                    for (edge, out) in edges.iter().zip(&mut ends) {
                        edge.cross(block, m, samples, out);
                    }
                    let [first, second] = &ends;
                    for (l, r) in first.iter().zip(second).take(block.len()) {
                        let span = [clip[0].max(l.min(*r)), clip[1].min(l.max(*r))];
                        if span[0] < span[1] {
                            self.paint_interval(line, span, color);
                        }
                    }
                }
            }
        }
        true
    }
}
