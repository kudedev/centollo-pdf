//! Unión de segmentos con extremos redondos. Una unión redonda equivale
//! a superponer los dos extremos. No hace falta construir un polígono
//! de decenas de vértices por cada punto de una polilínea.
use super::*;
use crate::density::{BITS, mark, paint_row, phase, sample};

struct Mask {
    width: usize,
    scale: usize,
    bits: Vec<u64>,
    work: usize,
}

impl Mask {
    fn segment(&mut self, mut p: Point, mut q: Point, r: f64) -> Result<()> {
        if p[1] > q[1] || (p[1] == q[1] && p[0] > q[0]) {
            std::mem::swap(&mut p, &mut q);
        }
        let width = self.width;
        let first = sample(p[1] - r, self.scale);
        let last = sample(q[1] + r, self.scale).min(self.bits.len() / width);
        if first >= last || p[0].max(q[0]) + r <= 0. || p[0].min(q[0]) - r >= width as f64 {
            return Ok(());
        }
        let dx = q[0] - p[0];
        let dy = q[1] - p[1];
        let len = dx.hypot(dy);
        let rise = if len == 0. { 0. } else { r * dx / len };
        for i in first..last {
            let y = (i as f64 + 0.5) / self.scale as f64;
            // Intersección con el borde paralelo o con el semicírculo
            // correspondiente cuando la tangencia cae fuera del segmento.
            let edge = |sign: f64| {
                let v = y + sign * rise;
                let [x, cy] = if v <= p[1] {
                    p
                } else if v >= q[1] {
                    q
                } else {
                    return p[0] + ((y - p[1]) * dx + sign * r * len) / dy;
                };
                x + sign * (r * r - (y - cy).powi(2)).max(0.).sqrt()
            };
            let index =
                |x: f64| ((x * BITS as f64 - 0.5 + phase(i)).ceil() as usize).min(width * BITS);
            let start = index(edge(-1.));
            let end = index(edge(1.));
            self.work += 1 + end.saturating_sub(start) / BITS;
            if self.work > 128_000_000 {
                return Err(Limit);
            }
            mark(&mut self.bits[i * width..(i + 1) * width], start, end);
        }
        Ok(())
    }
}

impl Canvas {
    pub(super) fn thin_stroke(&mut self, path: &Path, ink: Ink, s: &Stroke<'_>) -> Result<bool> {
        if path.box_axis.is_none() && (!path.boxes.is_empty() || path.points.len() < 100_000) {
            return Ok(false);
        }
        let [a, b, c, d, ..] = s.matrix.0;
        let scale = a.hypot(b);
        let radius = scale * s.width * 0.5;
        // La pluma tiene que ser circular también en coordenadas de pantalla.
        if !(radius > 0. && radius <= 0.125)
            || (scale - c.hypot(d)).abs() > 1e-10 * scale
            || (a * c + b * d).abs() > 1e-10 * scale * scale
            || s.join != 1
            || !s.dash.is_empty()
            || (s.cap != 1 && path.contours().any(|p| p.first() != p.last()))
        {
            return Ok(false);
        }
        let sub = 8usize.div_ceil(self.samples);
        let count = self.width * self.height * self.samples;
        let spare = self.limit.saturating_sub(count * size_of::<Color>());
        if count > spare / (sub * size_of::<u64>()) {
            return Ok(false);
        }
        let mut bits = Vec::new();
        bits.try_reserve_exact(count * sub).map_err(|_| Limit)?;
        bits.resize(count * sub, 0);
        let mut mask = Mask {
            width: self.width,
            scale: sub * self.samples,
            bits,
            work: 0,
        };
        if let Some([a, b]) = path.box_axis {
            let point = |x, y| [a * x - b * y, b * x + a * y];
            for &[x, y, u, v] in &path.boxes {
                let corners = [
                    point(x, y),
                    point(u, y),
                    point(u, v),
                    point(x, v),
                    point(x, y),
                ];
                for pair in corners.windows(2) {
                    mask.segment(pair[0], pair[1], radius)?;
                }
            }
        }
        for points in path.contours() {
            for pair in points.windows(2) {
                mask.segment(pair[0], pair[1], radius)?;
            }
        }
        self.materialize();
        let width = self.width;
        let clip = &self.clip.0;
        bands(self.threads, width, &mut self.pixels, |first, rows| {
            for (j, row) in rows.chunks_exact_mut(width).enumerate() {
                let i = first + j;
                paint_row(row, &clip[i], &mask.bits[i * width * sub..], sub, ink);
            }
        });
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capsule_matches_distance_to_segment() {
        let scale = 8;
        let width = 4;
        for (p, q) in [
            ([0.75, 1.], [2.5, 1.]),
            ([2., 3.], [2., -1.]),
            ([3., 0.1], [1., 2.8]),
            ([0., 0.45], [3.75, 0.7]),
            ([0.75, 1.], [0.75, 1.]),
        ] {
            let r = 0.119;
            let mut mask = Mask {
                width,
                scale,
                bits: vec![0; 4 * width * scale],
                work: 0,
            };
            mask.segment(p, q, r).unwrap();
            let [u, v] = [q[0] - p[0], q[1] - p[1]];
            for i in 0..4 * scale {
                let y = (i as f64 + 0.5) / scale as f64;
                for j in 0..width * BITS {
                    let x = (j as f64 + 0.5 - phase(i)) / BITS as f64;
                    let t = if p == q {
                        0.
                    } else {
                        (((x - p[0]) * u + (y - p[1]) * v) / (u * u + v * v)).clamp(0., 1.)
                    };
                    let inside = (x - p[0] - u * t).hypot(y - p[1] - v * t) < r;
                    assert_eq!(
                        mask.bits[i * width + j / BITS] >> (j % BITS) & 1,
                        u64::from(inside)
                    );
                }
            }
        }
    }
}
