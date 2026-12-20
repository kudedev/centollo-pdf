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
        let steps = (delta * 6.).ceil().max(1.) as usize;
        let dt = (steps as f64).recip();
        let k = self.area.abs() * 2. * dt;
        let [a, b] = self.to;
        if x.max(a) < 0. || x.min(a) >= w as f64 || y.max(b) < 0. || y.min(b) >= h as f64 {
            return Ok(());
        }
        // El límite de longitud garantiza que el número de pasos cabe
        // en u32. Para segmentos interiores no se recorta cada muestra.
        if x.min(a) >= 1. && x.max(a) < w as f64 - 1. && y.min(b) >= 1. && y.max(b) < h as f64 - 1.
        {
            for i in 0..steps as u32 {
                let t = (f64::from(i) + 0.5) * dt;
                let u = (x + dx * t) as u32;
                let v = (y + dy * t) as u32;
                dst[v as usize * w + u as usize] += (k * (1. - t)) as f32;
            }
            return Ok(());
        }
        for i in 0..steps as u32 {
            let t = (i as f64 + 0.5) * dt;
            let u = x + dx * t;
            let v = y + dy * t;
            if u >= 0. && v >= 0. && u < w as f64 && v < h as f64 {
                dst[v as u32 as usize * w + u as u32 as usize] += (k * (1. - t)) as f32;
            }
        }
        Ok(())
    }
}
fn contours(path: &Path) -> Option<Vec<Sliver>> {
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
            } else {
                chain.push(p)
            }
        }
        if chain.len() > 1 {
            return None;
        }
    }
    (list.len() > 1024).then_some(list)
}
impl Canvas {
    pub(super) fn density(&mut self, path: &Path, ink: Ink) -> Result<bool> {
        if path.points.len() < 50_000 {
            return Ok(false);
        }
        let Some(slivers) = contours(path) else {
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
        for (i, (row, clip)) in self
            .pixels
            .chunks_exact_mut(w)
            .zip(self.clip.0.iter())
            .enumerate()
        {
            let start = i / self.samples * w;
            for &[l, r] in clip.spans() {
                if l >= r {
                    continue;
                }
                for x in l as usize..(r.ceil() as usize).min(w) {
                    let a = sums[start + x] * ((x as f64 + 1.).min(r) - (x as f64).max(l)) as f32;
                    let p = &mut row[x];
                    for j in 0..3 {
                        p[j] = (p[j] as f32 + (ink[j] - p[j] as f32) * a).round() as u8
                    }
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
