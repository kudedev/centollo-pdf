//! Unión de triángulos finos y rectángulos con el mismo sentido de giro.
//! Cada bit representa una muestra. Superponer una pieza, incluso muchas
//! veces, no aumenta su opacidad. Con huecos se usa el barrido normal.
use super::*;

pub(super) const DENSE: usize = 50_000;
pub(super) const BITS: usize = u64::BITS as usize;

// Índice de la primera muestra cuyo centro no precede al borde.
pub(super) fn sample(x: f64, scale: usize) -> usize {
    (x * scale as f64 - 0.5).ceil() as usize
}

// Un tramo semiabierto puede ocupar una parte de palabra o muchas enteras.
pub(super) fn mark(row: &mut [u64], start: usize, end: usize) {
    if start >= end {
        return;
    }
    let first = start / BITS;
    let last = (end - 1) / BITS;
    let left = u64::MAX << (start % BITS);
    let right = u64::MAX >> (BITS - 1 - (end - 1) % BITS);
    if first == last {
        row[first] |= left & right;
    } else {
        row[first] |= left;
        row[first + 1..last].fill(u64::MAX);
        row[last] |= right;
    }
}

pub(super) fn phase(y: usize) -> f64 {
    ((y * 97 % 251) as f64 - 125.) / 251.
}

struct Piece {
    // Bordes entre dos alturas, en unidades de la rejilla.
    rows: std::ops::Range<usize>,
    x: [f64; 2],
    slope: [f64; 2],
}
impl Piece {
    fn draw(&self, first: usize, width: usize, mask: &mut [u64]) {
        let start = self.rows.start.max(first);
        let end = self.rows.end.min(first + mask.len() / width);
        for y in start..end {
            // Calcular desde el origen de la pieza evita redondeos distintos
            // según la banda en la que haya caído.
            let k = (y - self.rows.start) as f64;
            // Escalonar las muestras evita que todas las subfilas se
            // pierdan la misma diagonal de una trama regular.
            let phase = phase(y);
            let x = self.x[0] + k * self.slope[0] + phase;
            let u = self.x[1] + k * self.slope[1] + phase;
            let l = x.min(u).ceil() as usize;
            let r = (x.max(u).ceil() as usize).min(width * BITS);
            if l < r {
                let at = (y - first) * width;
                mark(&mut mask[at..at + width], l, r);
            }
        }
    }
}

#[derive(Default)]
struct Shapes {
    pieces: Vec<Piece>,
    direction: f64,
    work: f64,
    thin: usize,
    boxes: usize,
}
impl Shapes {
    fn accept(&mut self, area: f64, cost: f64) -> Option<()> {
        self.work += cost;
        if self.work > 1e9 || area * self.direction < 0. {
            return None;
        }
        self.direction = area;
        Some(())
    }
    fn triangle(&mut self, [a, b, c]: [Point; 3], scale: usize) -> Option<()> {
        let distance = |p: Point, q: Point| (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2);
        if distance(a, b).min(distance(b, c)).min(distance(c, a)) > 0.04 {
            return None;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if area == 0. {
            return Some(());
        }
        let mut points = [a, b, c];
        points.sort_unstable_by(|a, b| a[1].total_cmp(&b[1]));
        let [lo, mid, hi] = points;
        let first = sample(lo[1], scale);
        let last = sample(hi[1], scale);
        let dx = a[0].max(b[0]).max(c[0]) - a[0].min(b[0]).min(c[0]);
        // Ignorar únicamente piezas sin muestras y más pequeñas que una
        // celda de la rejilla en ambos ejes. El redondeo puede invertirlas.
        if first == last && dx < 1. / BITS as f64 && hi[1] - lo[1] < 1. / scale as f64 {
            return Some(());
        }
        let span = dx.max(hi[1] - lo[1]);
        if span > 1e6 {
            return None;
        }
        self.accept(area, span)?;
        self.thin += 1;
        let middle = sample(mid[1], scale);
        for (rows, p, q) in [(first..middle, lo, mid), (middle..last, mid, hi)] {
            if rows.is_empty() {
                continue;
            }
            let y = (rows.start as f64 + 0.5) / scale as f64;
            let edge = |from: Point, to: Point| {
                let slope = (to[0] - from[0]) / (to[1] - from[1]);
                let x = from[0] + (y - from[1]) * slope;
                (x * BITS as f64 - 0.5, slope * BITS as f64 / scale as f64)
            };
            let (x, sx) = edge(lo, hi);
            let (u, su) = edge(p, q);
            self.pieces.push(Piece {
                rows,
                x: [x, u],
                slope: [sx, su],
            });
        }
        Some(())
    }
    fn rectangle(&mut self, [a, b, c, d]: [Point; 4], scale: usize) -> Option<()> {
        let axis = |p: Point, q: Point| (p[0] == q[0]) != (p[1] == q[1]);
        if !axis(a, b)
            || !axis(b, c)
            || !axis(c, d)
            || !axis(d, a)
            || a[0] == c[0]
            || a[1] == c[1]
            || b == d
            || self.boxes >= 65536
        {
            return None;
        }
        let area = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
        if area == 0. {
            return None;
        }
        let [l, r] = [a[0].min(c[0]), a[0].max(c[0])];
        let [t, u] = [a[1].min(c[1]), a[1].max(c[1])];
        self.accept(area, (u - t + 1.) * (r - l + 1.))?;
        self.boxes += 1;
        self.pieces.push(Piece {
            rows: sample(t, scale)..sample(u, scale),
            x: [l, r].map(|x| x * BITS as f64 - 0.5),
            slope: [0.; 2],
        });
        Some(())
    }
}

// Al recorrer un puente de ida y vuelta, sus dos aristas se cancelan.
fn contours(path: &Path, scale: usize) -> Option<Vec<Piece>> {
    if !path.boxes.is_empty() {
        return None;
    }
    let mut shapes = Shapes::default();
    let mut chain = Vec::new();
    for run in path.contours() {
        chain.clear();
        for &p in run.iter().chain(run.first()) {
            let n = chain.len();
            if n > 0 && chain[n - 1] == p {
                continue;
            }
            if n >= 2 && chain[n - 2] == p {
                chain.pop();
            } else if n >= 3 && chain[n - 3] == p {
                shapes.triangle([p, chain[n - 2], chain[n - 1]], scale)?;
                chain.truncate(n - 2);
            } else if n >= 4 && chain[n - 4] == p {
                shapes.rectangle([p, chain[n - 3], chain[n - 2], chain[n - 1]], scale)?;
                chain.truncate(n - 3);
            } else {
                chain.push(p)
            }
        }
        if chain.len() > 1 {
            return None;
        }
    }
    (shapes.thin > 1024).then_some(shapes.pieces)
}
impl Canvas {
    pub(super) fn density(&mut self, path: &Path, ink: Ink) -> Result<bool> {
        if path.points.len() < DENSE {
            return Ok(false);
        }
        let samples = self.samples;
        let sub = 8usize.div_ceil(samples);
        let scale = sub * samples;
        let Some(pieces) = contours(path, scale) else {
            return Ok(false);
        };
        self.materialize();
        let w = self.width;
        let budget = self.limit.saturating_sub(self.pixels.len() * 3);
        // Cada trabajador mantiene solo una banda de máscaras.
        let line = w * sub * size_of::<u64>();
        let jobs = self.threads.min(budget / line);
        if jobs == 0 {
            return Err(Limit);
        }
        let height = (budget.min(jobs * (512 << 10)) / jobs / line).max(1);
        let clip = &self.clip.0;
        bands(jobs, w, &mut self.pixels, |first, rows| {
            let mut mask = vec![0u64; w * sub * height.min(rows.len() / w)];
            for (i, dst) in rows.chunks_mut(w * height).enumerate() {
                let start = first + i * height;
                let bits = &mut mask[..dst.len() * sub];
                bits.fill(0);
                for piece in &pieces {
                    piece.draw(start * sub, w, bits);
                }
                for (j, row) in dst.chunks_exact_mut(w).enumerate() {
                    let bits = &bits[j * sub * w..];
                    paint_row(row, &clip[start + j], bits, sub, ink);
                }
            }
        });
        Ok(true)
    }
}
pub(super) fn paint_row(row: &mut [Color], clip: &Row, bits: &[u64], sub: usize, ink: Ink) {
    let w = row.len();
    let mut spans = clip.spans().iter().peekable();
    for (x, pixel) in row.iter_mut().enumerate() {
        let mut visible = 0u64;
        while let Some(&&[l, r]) = spans.peek() {
            if l >= (x + 1) as f64 {
                break;
            }
            let lo = sample(l, BITS).saturating_sub(x * BITS);
            let hi = sample(r, BITS).saturating_sub(x * BITS).min(BITS);
            if lo < hi {
                visible |= (u64::MAX << lo) & (u64::MAX >> (BITS - hi));
            }
            if r > (x + 1) as f64 {
                break;
            }
            spans.next();
        }
        let count = (0..sub)
            .map(|k| (bits[k * w + x] & visible).count_ones())
            .sum::<u32>();
        if count > 0 {
            mix(pixel, ink, count as f32 / (BITS * sub) as f32);
        }
    }
}

fn mix(p: &mut Color, ink: Ink, a: f32) {
    for j in 0..3 {
        p[j] = byte(p[j] as f32 + (ink[j] - p[j] as f32) * a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_match_half_open_intervals_across_word_boundaries() {
        for start in [0, 1, 62, 63, 64, 65, 127, 128, 191, 192] {
            for end in start..=192 {
                let mut row = [0; 3];
                mark(&mut row, start, end);
                for i in 0..192 {
                    assert_eq!(
                        row[i / 64] >> (i % 64) & 1,
                        u64::from((start..end).contains(&i))
                    );
                }
            }
        }
    }

    #[test]
    fn coincident_triangles_cover_once_even_with_disjoint_clip_spans() {
        // Dos triángulos por tira cubren un cuadrado. Superponer el conjunto
        // no puede oscurecerlo ni dejar grietas en las diagonales.
        let render = |copies, limit| {
            let mut path = Path::default();
            for _ in 0..copies {
                for i in 0..8 {
                    let x = 1. + i as f64 / 8.;
                    let u = x + 0.125;
                    for [a, b, c] in [[[x, 0.], [u, 0.], [x, 1.]], [[u, 1.], [x, 1.], [u, 0.]]] {
                        path.begin(a).unwrap();
                        path.line(b).unwrap();
                        path.line(c).unwrap();
                        path.close().unwrap();
                    }
                }
            }
            let mut c = Canvas::new(3, 2, 4, limit).unwrap();
            let mut clip = Path::default();
            for x in [1., 1.75] {
                clip.rect(Matrix::default(), [x, 0., 0.25, 2.]).unwrap();
            }
            c.clip(&clip, false).unwrap();
            assert!(c.density(&path, [0.; 3]).unwrap());
            c.finish()
        };
        let a = render(800, 1 << 20);
        assert_eq!(a, render(1600, 128));
        assert_eq!(
            a,
            [[255; 3], [128; 3], [255; 3], [255; 3], [255; 3], [255; 3]]
        );
    }

    #[test]
    fn subpixel_accumulation_is_independent_of_workers() {
        // La segunda superficie basta para repartir también la suma y la mezcla.
        for (width, height, scale) in [(24, 16, 1.), (512, 300, 24.)] {
            let mut p = Path::default();
            for n in 0..13000 {
                let x = (n % 127) as f64 / 8. * scale;
                let y = (n % 83) as f64 / 8. * scale;
                p.begin([x, y]).unwrap();
                p.line([x + 0.001, y]).unwrap();
                p.line([x + scale, y + 0.6 * scale]).unwrap();
                p.close().unwrap();
            }
            let mut rhombus = Path::default();
            let [w, h] = [width as f64, height as f64];
            rhombus.begin([w / 2., 0.3]).unwrap();
            for v in [[w - 0.4, h / 2.], [w / 2., h - 1.6], [0.7, h / 2.]] {
                rhombus.line(v).unwrap()
            }
            let render = |threads, solid| {
                let mut path = p.clone();
                if solid {
                    let all = [0.6 * w, 0.2 * h, 0.3 * w, 0.4 * h];
                    path.begin([all[0], all[1]]).unwrap();
                    path.line([all[0] + all[2], all[1]]).unwrap();
                    path.line([all[0] + all[2], all[1] + all[3]]).unwrap();
                    path.line([all[0], all[1] + all[3]]).unwrap();
                    path.close().unwrap();
                }
                let mut canvas = Canvas::new(width, height, 4, 64 << 20).unwrap();
                canvas.set_threads(threads);
                canvas.clip(&rhombus, false).unwrap();
                assert!(canvas.density(&path, [90., 20., 0.]).unwrap());
                canvas.finish()
            };
            for solid in [false, true] {
                let expected = render(1, solid);
                assert!(expected.iter().any(|c| *c != [255; 3]));
                for n in [2, 3, 7, 10, 12, 16] {
                    assert!(render(n, solid) == expected, "{n} {solid}")
                }
            }
        }
    }

    #[test]
    fn mixed_contours_keep_fractional_width_and_reject_holes() {
        let mut path = Path::default();
        for _ in 0..13000 {
            path.begin([8., 1.]).unwrap();
            path.line([9., 1.]).unwrap();
            path.line([8., 1.001]).unwrap();
            path.close().unwrap();
        }
        let mut reverse = path.clone();
        reverse.rect(Matrix::default(), [5., 0., -3., 6.]).unwrap();
        assert!(contours(&reverse, 8).is_none());
        path.begin([1.5, 0.]).unwrap();
        for p in [
            [3., 0.],
            [3., 5.],
            [1.5, 5.],
            [1.5, 0.],
            [4., 0.],
            [5., 0.],
            [5., 5.],
            [4., 5.],
            [4., 0.],
            [1.5, 0.],
        ] {
            path.line(p).unwrap();
        }
        let mut c = Canvas::new(12, 6, 4, 1 << 20).unwrap();
        assert!(c.density(&path, [0.; 3]).unwrap());
        let img = c.finish();
        assert_eq!(
            &img[13..18],
            &[[128; 3], [0; 3], [255; 3], [0; 3], [255; 3]]
        );
    }
}
