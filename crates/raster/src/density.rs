//! Aproximación de cobertura para campos densos de contornos subpíxel.
//! Solo se usa cuando las vueltas son coherentes y los demás segmentos se
//! cancelan por pares. Las figuras con huecos necesitan el barrido normal.
use super::*;

struct Sliver {
    from: Point,
    to: Point,
    area: f64,
}
impl Sliver {
    fn new(p: [Point; 3]) -> Option<Self> {
        let mut length = f64::INFINITY;
        let mut index = 0;
        for i in 0..3 {
            let [x, y] = p[i];
            let [u, v] = p[(i + 1) % 3];
            let d = (x - u).powi(2) + (y - v).powi(2);
            if d < length {
                length = d;
                index = i
            }
        }
        if length > 0.04 {
            return None;
        }
        let [x, y] = p[index];
        let [u, v] = p[(index + 1) % 3];
        let [a, b] = p[(index + 2) % 3];
        let area = ((u - x) * (b - y) - (v - y) * (a - x)) * 0.5;
        Some(Self {
            from: [(x + u) * 0.5, (y + v) * 0.5],
            to: [a, b],
            area,
        })
    }

    // Integrar la sección lineal sobre cada celda atravesada por el eje
    // del triángulo. La suma de los pesos es su área proyectada.
    fn add(&self, dst: &mut [f32], w: usize, h: usize) -> Result<()> {
        let [x, y] = self.from;
        let dx = self.to[0] - x;
        let dy = self.to[1] - y;
        let delta = dx.abs().max(dy.abs());
        if delta > 1e6 {
            return Err(Limit);
        }
        let [a, b] = self.to;
        if x.max(a) < 0. || x.min(a) >= w as f64 || y.max(b) < 0. || y.min(b) >= h as f64 {
            return Ok(());
        }
        // Recorrer los cruces de la cuadrícula en orden paramétrico.
        // La anchura relativa es 2(1-t), cuya integral en [t,z] es
        // (z-t)(2-t-z). En un vértice se avanzan ambos ejes.
        let axis = |p: f64, d: f64| {
            let cell = p.floor();
            let step = if d >= 0. { 1isize } else { -1 };
            let dt = d.abs().recip();
            let t = if d == 0. {
                f64::INFINITY
            } else if d > 0. {
                (cell + 1. - p) / d
            } else {
                (p - cell) / -d
            };
            (cell as isize, step, dt, t)
        };
        let (mut u, du, sx, mut tx) = axis(x, dx);
        let (mut v, dv, sy, mut ty) = axis(y, dy);
        let mut t = 0.;
        let area = self.area.abs();
        // Cuando los extremos están dentro, el segmento completo pertenece
        // a la imagen. Se conserva el orden de los cruces y de las sumas.
        if x.min(a) >= 1. && x.max(a) < w as f64 - 1. && y.min(b) >= 1. && y.max(b) < h as f64 - 1.
        {
            let mut k = v as usize * w + u as usize;
            let dv = dv * w as isize;
            loop {
                let z = tx.min(ty).min(1.);
                let value = (area * (z - t) * (2. - t - z)) as f32;
                if let Some(cell) = dst.get_mut(k) {
                    *cell += value;
                }
                if z >= 1. {
                    return Ok(());
                }
                if tx <= z {
                    tx += sx;
                    k = k.wrapping_add_signed(du);
                }
                if ty <= z {
                    ty += sy;
                    k = k.wrapping_add_signed(dv);
                }
                t = z;
            }
        }
        loop {
            let z = tx.min(ty).min(1.);
            if (u as usize) < w && (v as usize) < h {
                dst[v as usize * w + u as usize] += (area * (z - t) * (2. - t - z)) as f32;
            }
            if z >= 1. {
                break;
            }
            if tx <= z {
                tx += sx;
                u += du;
            }
            if ty <= z {
                ty += sy;
                v += dv;
            }
            t = z;
        }
        Ok(())
    }
}
// Los puentes de ida y vuelta no aportan vueltas. Separar también los
// rectángulos independientes y conservar sus aristas para el barrido exacto.
fn contours(path: &Path) -> Option<(Vec<Sliver>, Path)> {
    if !path.boxes.is_empty() {
        return None;
    }
    let mut solid = Path {
        mixed: true,
        ..Path::default()
    };
    let mut list = Vec::new();
    let mut chain = Vec::new();
    let mut direction = 0.;
    let mut work = 0.;
    for run in path.contours() {
        chain.clear();
        for &p in run.iter().chain(run.first()) {
            let n = chain.len();
            if n > 0 && chain[n - 1] == p {
                continue;
            }
            if n >= 2 && chain[n - 2] == p {
                chain.pop();
                continue;
            }
            if n >= 3 && chain[n - 3] == p {
                let item = Sliver::new([chain[n - 3], chain[n - 2], chain[n - 1]])?;
                if item.area != 0. {
                    if item.area * direction < 0. {
                        return None;
                    }
                    direction = item.area;
                    work += (item.to[0] - item.from[0])
                        .abs()
                        .max((item.to[1] - item.from[1]).abs());
                    if work > 1e9 {
                        return None;
                    }
                    list.push(item)
                }
                chain.truncate(n - 2);
            } else if n >= 4 && chain[n - 4] == p {
                let [a, b, c, d] = [p, chain[n - 3], chain[n - 2], chain[n - 1]];
                let axis = |p: Point, q: Point| (p[0] == q[0]) != (p[1] == q[1]);
                if !axis(a, b)
                    || !axis(b, c)
                    || !axis(c, d)
                    || !axis(d, a)
                    || a[0] == c[0]
                    || a[1] == c[1]
                    || b == d
                    || solid.starts.len() >= 65536
                {
                    return None;
                }
                let area = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
                if area == 0. || area * direction < 0. {
                    return None;
                }
                direction = area;
                solid.begin(a).ok()?;
                for v in [b, c, d] {
                    solid.line(v).ok()?;
                }
                chain.truncate(n - 3);
            } else {
                chain.push(p)
            }
        }
        if chain.len() > 1 {
            return None;
        }
    }
    (list.len() > 1024).then_some((list, solid))
}
impl Canvas {
    pub(super) fn density(&mut self, path: &Path, ink: Ink) -> Result<bool> {
        if path.points.len() < 50_000 {
            return Ok(false);
        }
        let Some((slivers, solid)) = contours(path) else {
            return Ok(false);
        };
        let (w, h) = (self.width, self.height);
        self.materialize();
        let budget = self.limit.saturating_sub(self.pixels.len() * 3);
        // Mantener la partición lógica y el orden de suma al cambiar
        // hilos o memoria. Solo varía cuántos lotes se calculan a la vez.
        let groups = 12.min(slivers.len().div_ceil(1024));
        let stride = slivers.len().div_ceil(groups);
        let capacity = budget / (w * h * 4);
        let jobs = self.threads.min(groups).min(capacity.saturating_sub(1));
        if jobs == 0 {
            return Err(Limit);
        }
        let mut sums = vec![0f32; w * h];
        let mut layers = vec![vec![0f32; w * h]; jobs];
        for batch in slivers.chunks(stride * jobs) {
            let count = batch.len().div_ceil(stride);
            std::thread::scope(|scope| -> Result<()> {
                let mut workers = Vec::new();
                let mut bands = layers.iter_mut().zip(batch.chunks(stride));
                let (head, first) = bands.next().ok_or(Limit)?;
                for (dst, part) in bands {
                    workers.push(
                        std::thread::Builder::new()
                            .spawn_scoped(scope, move || {
                                dst.fill(0.);
                                for tri in part {
                                    tri.add(dst, w, h)?
                                }
                                Ok(())
                            })
                            .map_err(|_| Limit)?,
                    );
                }
                head.fill(0.);
                for tri in first {
                    tri.add(head, w, h)?;
                }
                for worker in workers {
                    worker.join().map_err(|_| Limit)??
                }
                Ok(())
            })?;
            for layer in &layers[..count] {
                for (value, &extra) in sums.iter_mut().zip(layer.iter()) {
                    *value += extra
                }
            }
        }
        // Solapamiento estadístico de marcas sin orden observable a la
        // escala de salida. Conservar los intervalos del recorte vigente.
        for v in sums.iter_mut() {
            *v = -(-*v).exp_m1()
        }
        let mixed = !solid.points.is_empty();
        let mut spans = Vec::new();
        let mut coverage = Vec::new();
        if mixed {
            self.crossings(&solid)?;
            coverage.resize(w, 0f32);
        }
        for (i, (row, clip)) in self
            .pixels
            .chunks_exact_mut(w)
            .zip(self.clip.0.iter())
            .enumerate()
        {
            let start = i / self.samples * w;
            if mixed && self.active.contains(&i) {
                // Unión no nula de polígonos de igual orientación. Aplicar la
                // densidad únicamente a la fracción de la celda que queda libre.
                coverage.fill(0.);
                let exact = self.rows[i].intersect_in(clip, false, &mut spans);
                for (edges, flat) in [(clip.spans(), false), (exact.spans(), true)] {
                    for &[l, r] in edges {
                        for x in l as usize..(r.ceil() as usize).min(w) {
                            let s = sums[start + x];
                            let weight = if flat { 1. - s } else { s };
                            coverage[x] += weight
                                * ((x as f64 + 1.).min(r) - (x as f64).max(l)).max(0.) as f32;
                        }
                    }
                }
                if let Row::Many(buf) = exact {
                    spans = buf
                }
                for (p, &a) in row.iter_mut().zip(&coverage) {
                    if a > 0. {
                        mix(p, ink, a.min(1.));
                    }
                }
                continue;
            }
            for &[l, r] in clip.spans() {
                if l >= r {
                    continue;
                }
                for x in l as usize..(r.ceil() as usize).min(w) {
                    let a = sums[start + x] * ((x as f64 + 1.).min(r) - (x as f64).max(l)) as f32;
                    mix(&mut row[x], ink, a);
                }
            }
        }
        Ok(true)
    }
}

fn mix(p: &mut Color, ink: Ink, a: f32) {
    for j in 0..3 {
        p[j] = (p[j] as f32 + (ink[j] - p[j] as f32) * a).round() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integrated_area_on_axes_corners_and_crop() {
        let deposit = |from, to| {
            let mut cells = [0.; 4];
            Sliver {
                from,
                to,
                area: -1.,
            }
            .add(&mut cells, 2, 2)
            .unwrap();
            cells
        };
        // La primera mitad del eje aloja 3/4 del área.
        assert_eq!(deposit([0., 0.], [2., 2.]), [0.75, 0., 0., 0.25]);
        assert_eq!(deposit([2., 2.], [0., 0.]), [0.25, 0., 0., 0.75]);
        assert_eq!(deposit([1., 2.], [1., 0.]), [0., 0.25, 0., 0.75]);
        assert_eq!(deposit([-1., 0.5], [1., 0.5]), [0.25, 0., 0., 0.]);
        assert_eq!(deposit([2., 1.5], [0., 1.5]), [0., 0., 0.25, 0.75]);
        assert_eq!(deposit([3., 0.], [3., 1.]), [0.; 4]);
        for n in 1..128 {
            let t = n as f64 / 128.;
            let sum = deposit([t, 2. - t], [2. - t, t * 0.5])
                .into_iter()
                .sum::<f32>();
            assert!((sum - 1.).abs() < 1e-6);
        }
    }

    #[test]
    fn subpixel_accumulation_is_independent_of_workers() {
        let mut p = Path::default();
        for n in 0..13000 {
            let x = (n % 127) as f64 / 8.;
            let y = (n % 83) as f64 / 8.;
            p.begin([x, y]).unwrap();
            p.line([x + 0.001, y]).unwrap();
            p.line([x + 1., y + 0.6]).unwrap();
            p.close().unwrap();
        }
        let render = |threads| {
            let mut canvas = Canvas::new(24, 16, 2, 1 << 20).unwrap();
            canvas.set_threads(threads);
            assert!(canvas.density(&p, [0.; 3]).unwrap());
            canvas.finish()
        };
        let expected = render(1);
        for n in [2, 3, 7, 10, 12] {
            assert_eq!(render(n), expected)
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
        assert!(contours(&reverse).is_none());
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
