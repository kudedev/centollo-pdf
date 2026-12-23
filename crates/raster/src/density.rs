//! Aproximación de cobertura para campos densos de contornos subpíxel.
//! Solo se usa cuando las vueltas son coherentes y los demás segmentos se
//! cancelan por pares. Las figuras con huecos necesitan el barrido normal.
use super::*;

// Los trazados con menos puntos siempre usan el barrido exacto.
pub(super) const DENSE: usize = 50_000;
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
        let (mut u, du, sx, mut tx) = axis(x, dx);
        let (mut v, dv, sy, mut ty) = axis(y, dy);
        let mut t = 0.;
        let area = self.area.abs();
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
// Recorrer los cruces de la cuadrícula en orden paramétrico. La anchura
// relativa es 2(1-t), cuya integral en [t,z] es (z-t)(2-t-z). En un vértice
// se avanzan ambos ejes. Devuelve celda, sentido, paso y primer cruce.
fn axis(p: f64, d: f64) -> (isize, isize, f64, f64) {
    let cell = p.floor();
    let step = if d >= 0. { 1 } else { -1 };
    let t = if d == 0. {
        f64::INFINITY
    } else if d > 0. {
        (cell + 1. - p) / d
    } else {
        (p - cell) / -d
    };
    (cell as isize, step, d.abs().recip(), t)
}

// Ocho ejes a la vez. Los saltos del recorrido no son predecibles, así que
// cada paso calcula las dos opciones de todos los carriles.
const LANES: usize = 8;
#[derive(Default)]
struct Walk {
    area: [f64; LANES],
    t: [f64; LANES],
    next: [[f64; LANES]; 2],
    step: [[f64; LANES]; 2],
    cell: [i64; LANES],
    jump: [[i64; LANES]; 2],
    count: [i64; LANES],
}
#[derive(Clone, Copy, Default)]
struct Deposit {
    cells: [u32; LANES],
    values: [f32; LANES],
}
impl Walk {
    fn load(&mut self, i: usize, s: &Sliver, w: usize) {
        let [x, y] = s.from;
        let (u, du, sx, tx) = axis(x, s.to[0] - x);
        let (v, dv, sy, ty) = axis(y, s.to[1] - y);
        self.area[i] = s.area.abs();
        self.t[i] = 0.;
        self.count[i] = 0;
        self.cell[i] = (v * w as isize + u) as i64;
        for (axis, (next, step, jump)) in [(tx, sx, du), (ty, sy, dv * w as isize)]
            .into_iter()
            .enumerate()
        {
            self.next[axis][i] = next;
            self.step[axis][i] = step;
            self.jump[axis][i] = jump as i64;
        }
    }
    // Bucles cortos con máscaras: el compilador los convierte en operaciones
    // vectoriales con el juego de instrucciones básico de cada plataforma.
    #[inline(always)]
    fn advance(&mut self, out: &mut Deposit) {
        let least = |a: f64, b: f64| if a < b { a } else { b };
        let mask = |v: bool| if v { u64::MAX } else { 0 };
        let mut z = [0.; LANES];
        for (i, z) in z.iter_mut().enumerate() {
            *z = least(least(self.next[0][i], self.next[1][i]), 1.);
        }
        let mut values = [0.; LANES];
        for (i, v) in values.iter_mut().enumerate() {
            *v = self.area[i] * (z[i] - self.t[i]) * (2. - self.t[i] - z[i]);
        }
        out.values = values.map(|v| v as f32);
        out.cells = self.cell.map(|v| v as u32);
        // Un carril terminado queda en z = 1 y no vuelve a moverse.
        let live = z.map(|z| mask(z < 1.));
        for ((next, step), jump) in self.next.iter_mut().zip(&self.step).zip(&self.jump) {
            let mut cross = [0; LANES];
            for i in 0..LANES {
                cross[i] = mask(next[i] <= z[i]) & live[i];
            }
            for i in 0..LANES {
                next[i] += f64::from_bits(step[i].to_bits() & cross[i]);
            }
            for i in 0..LANES {
                self.cell[i] += jump[i] & cross[i] as i64;
            }
        }
        for (count, live) in self.count.iter_mut().zip(live) {
            *count -= live as i64;
        }
        self.t = z;
    }
}

// Deposita las astillas en su orden. Los ejes interiores van en grupos y los
// demás usan el recorrido con recorte. Ambos hacen las mismas operaciones.
fn accumulate(slivers: &[Sliver], dst: &mut [f32], w: usize, h: usize) -> Result<()> {
    dst.fill(0.);
    let inside =
        |p: Point| p[0] >= 1. && p[0] < w as f64 - 1. && p[1] >= 1. && p[1] < h as f64 - 1.;
    let mut walk = Walk::default();
    let mut trail: Vec<Deposit> = Vec::new();
    for group in slivers.chunks(LANES) {
        let short = |s: &Sliver| inside(s.from) && inside(s.to);
        if group.len() < LANES || !group.iter().all(short) {
            for item in group {
                item.add(dst, w, h)?;
            }
            continue;
        }
        for (i, item) in group.iter().enumerate() {
            walk.load(i, item, w);
        }
        trail.clear();
        while walk.t.iter().any(|&t| t < 1.) {
            let start = trail.len();
            trail.resize(start + 16, Deposit::default());
            for out in &mut trail[start..] {
                walk.advance(out);
            }
        }
        for i in 0..LANES {
            for step in &trail[..=walk.count[i] as usize] {
                if let Some(cell) = dst.get_mut(step.cells[i] as usize) {
                    *cell += step.values[i];
                }
            }
        }
    }
    Ok(())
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
        if path.points.len() < DENSE {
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
        // Si basta una ronda, el primer lote se acumula en el propio resultado.
        let direct = usize::from(jobs == groups);
        let mut layers = vec![vec![0f32; w * h]; jobs - direct];
        for batch in slivers.chunks(stride * jobs) {
            let count = batch.len().div_ceil(stride);
            std::thread::scope(|scope| -> Result<()> {
                let mut workers = Vec::new();
                let first = [&mut sums].into_iter().take(direct);
                let mut bands = first.chain(&mut layers).zip(batch.chunks(stride));
                let (head, first) = bands.next().ok_or(Limit)?;
                for (dst, part) in bands {
                    workers.push(
                        std::thread::Builder::new()
                            .spawn_scoped(scope, move || accumulate(part, dst, w, h))
                            .map_err(|_| Limit)?,
                    );
                }
                accumulate(first, head, w, h)?;
                for worker in workers {
                    worker.join().map_err(|_| Limit)??
                }
                Ok(())
            })?;
            // Cada píxel suma sus capas siempre en el mismo orden.
            bands(self.threads, w, &mut sums, |row, sums| {
                for layer in &layers[..count - direct] {
                    for (value, &extra) in sums.iter_mut().zip(&layer[row * w..]) {
                        *value += extra
                    }
                }
            });
        }
        // Solapamiento estadístico de marcas sin orden observable a la
        // escala de salida. Conservar los intervalos del recorte vigente.
        bands(self.threads, w, &mut sums, |_, sums| {
            for v in sums {
                *v = -(-*v).exp_m1()
            }
        });
        let mixed = !solid.points.is_empty();
        if mixed {
            self.crossings(&solid)?;
        }
        let (samples, clip) = (self.samples, &self.clip.0);
        let blend = |i: usize, row: &mut [Color]| {
            let sums = &sums[i / samples * w..];
            for &[l, r] in clip[i].spans() {
                if l >= r {
                    continue;
                }
                for x in l as usize..(r.ceil() as usize).min(w) {
                    let a = sums[x] * ((x as f64 + 1.).min(r) - (x as f64).max(l)) as f32;
                    mix(&mut row[x], ink, a);
                }
            }
        };
        if !mixed {
            bands(self.threads, w, &mut self.pixels, |first, rows| {
                for (i, row) in rows.chunks_exact_mut(w).enumerate() {
                    blend(first + i, row)
                }
            });
            return Ok(true);
        }
        let mut spans = Vec::new();
        let mut coverage = vec![0f32; w];
        for (i, row) in self.pixels.chunks_exact_mut(w).enumerate() {
            if !self.active.contains(&i) {
                blend(i, row);
                continue;
            }
            // Unión no nula de polígonos de igual orientación. Aplicar la
            // densidad únicamente a la fracción de la celda que queda libre.
            coverage.fill(0.);
            let sums = &sums[i / samples * w..];
            let clip = &clip[i];
            let exact = self.rows[i].intersect_in(clip, false, &mut spans);
            for (edges, flat) in [(clip.spans(), false), (exact.spans(), true)] {
                for &[l, r] in edges {
                    for x in l as usize..(r.ceil() as usize).min(w) {
                        let s = sums[x];
                        let weight = if flat { 1. - s } else { s };
                        coverage[x] +=
                            weight * ((x as f64 + 1.).min(r) - (x as f64).max(l)).max(0.) as f32;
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
        }
        Ok(true)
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
    fn grouped_axes_match_each_single_walk() {
        let (w, h) = (61, 47);
        let mut seed = 7u32;
        let mut random = |scale: f64| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(seed >> 8) / f64::from(1 << 24) * scale
        };
        let mut slivers = Vec::new();
        for n in 0..4000 {
            let [x, y] = [random(55.) + 2., random(41.) + 2.];
            let to = match n % 8 {
                0 => [x, random(41.) + 2.],
                1 => [random(55.) + 2., y],
                2 => [x.floor() + 1., y.floor() + 1.],
                3 => [x + 0.1, y - 0.1],
                4 => [x, y],
                _ => [random(55.) + 2., random(41.) + 2.],
            };
            let from = if n % 8 == 2 {
                [x.floor(), y.floor()]
            } else {
                [x, y]
            };
            slivers.push(Sliver {
                from,
                to,
                area: random(0.03) - 0.015,
            });
            // Cada tanto, un grupo con extremos fuera de la imagen.
            if n % 97 == 0 {
                slivers.push(Sliver {
                    from: [-3., y],
                    to: [x + 70., y + 9.],
                    area: 0.01,
                });
            }
        }
        for count in [0, 1, 7, 8, 9, 800, slivers.len()] {
            let mut single = vec![0f32; w * h];
            for item in &slivers[..count] {
                item.add(&mut single, w, h).unwrap();
            }
            let mut grouped = vec![1f32; w * h];
            accumulate(&slivers[..count], &mut grouped, w, h).unwrap();
            assert_eq!(single, grouped, "{count}");
        }
        assert!(
            accumulate(
                &[Sliver {
                    from: [0.; 2],
                    to: [2e6, 0.],
                    area: 1.
                }],
                &mut [0.; 4],
                2,
                2
            )
            .is_err()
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
