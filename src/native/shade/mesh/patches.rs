//! Parches de Coons y tensoriales. El orden del flujo recorre primero el
//! perímetro y después los cuatro puntos interiores de la malla bicúbica.
use super::*;

const MAX_CELLS: usize = 4_000_000;
const INDEX: [usize; 16] = [0, 1, 2, 3, 7, 11, 15, 14, 13, 12, 8, 4, 5, 6, 10, 9];

#[derive(Clone)]
struct Patch<const N: usize> {
    pts: [Point; 16],
    colors: [[f64; N]; 4],
}
const SHORT: Error = Error::Pdf("parche incompleto");

fn mix<const N: usize>(a: [f64; N], b: [f64; N], t: f64) -> [f64; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

impl<const N: usize> Patch<N> {
    fn read(data: &mut &[u8], map: &General<N>, tensor: bool, prev: Option<&Self>) -> Result<Self> {
        let mut bits = Bits { data, at: 0 };
        // Solo cuentan los dos bits inferiores del indicador.
        let flag = bits.take(map.flag).ok_or(SHORT)? & 3;
        let mut p = Self {
            pts: [[0.; 2]; 16],
            colors: [[0.; N]; 4],
        };
        let mut shared = 0;
        if flag != 0 {
            let last = prev.ok_or(Error::Pdf("continuación de parche"))?;
            let edge = flag as usize;
            for j in 0..4 {
                p.pts[j] = last.pts[INDEX[(edge * 3 + j) % 12]];
            }
            p.colors[0] = last.colors[edge];
            p.colors[1] = last.colors[(edge + 1) % 4];
            shared = 4;
        }
        let count = if tensor { 16 } else { 12 };
        for &idx in &INDEX[shared..count] {
            p.pts[idx] = map.point(&mut bits).ok_or(SHORT)?;
        }
        for color in &mut p.colors[shared / 2..] {
            *color = map.color(&mut bits).ok_or(SHORT)?;
        }
        *data = &data[bits.at.div_ceil(8)..];
        if !tensor {
            // Superficies regladas entre curvas opuestas menos el término
            // bilineal de las esquinas, en la misma base de Bernstein.
            for i in 1..=2 {
                for j in 1..=2 {
                    let u = i as f64 / 3.;
                    let v = j as f64 / 3.;
                    let a = mix(p.pts[j], p.pts[12 + j], u);
                    let b = mix(p.pts[4 * i], p.pts[4 * i + 3], v);
                    let cross = mix(mix(p.pts[0], p.pts[12], u), mix(p.pts[3], p.pts[15], u), v);
                    p.pts[4 * i + j] = std::array::from_fn(|k| a[k] + b[k] - cross[k]);
                }
            }
        }
        if !p
            .pts
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() < 1e24)
        {
            return Err(Error::Pdf("coordenadas de parche"));
        }
        Ok(p)
    }

    fn detail(&self, minimum: usize) -> usize {
        // El color varía bilinealmente. Incluso un parche plano puede
        // necesitar subdivisiones si las esquinas tienen colores distintos.
        let n = if self.colors.windows(2).all(|p| p[0] == p[1]) {
            minimum
        } else {
            minimum.max(16)
        };
        // Cuando todos los controles caben en un cuadrado de lado n²/32,
        // su diagonal es inferior a (n/4)². La resolución ya es suficiente.
        let side = (n * n) as f64 / 32.;
        let [x, y] = self.pts[0];
        if self
            .pts
            .iter()
            .all(|p| (p[0] - x).abs() <= side * 0.5 && (p[1] - y).abs() <= side * 0.5)
        {
            return n;
        }
        // La diferencia entre controles y la interpolación de las esquinas
        // da una escala en píxeles para la subdivisión.
        let mut delta = 0_f64;
        for i in 0..4 {
            let t = i as f64 / 3.;
            let l = mix(self.pts[0], self.pts[12], t);
            let r = mix(self.pts[3], self.pts[15], t);
            for j in 0..4 {
                let b = mix(l, r, j as f64 / 3.);
                let a = self.pts[i * 4 + j];
                delta = delta.max((a[0] - b[0]).hypot(a[1] - b[1]));
            }
        }
        (4. * delta.sqrt()).ceil().clamp(n as f64, 128.) as usize
    }

    /// Las bases de Bernstein son no negativas y suman uno. Incluimos
    /// el error de redondeo de los productos y de las 16 sumas, incluso
    /// cuando se cancelan coordenadas grandes de signos opuestos.
    fn rows(&self, size: [usize; 2]) -> Option<std::ops::Range<usize>> {
        let mut lo = self.pts[0];
        let mut hi = lo;
        for p in &self.pts[1..] {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(p[axis]);
                hi[axis] = hi[axis].max(p[axis]);
            }
        }
        for axis in 0..2 {
            let pad = 64. * f64::EPSILON * lo[axis].abs().max(hi[axis].abs()).max(1.);
            lo[axis] -= pad;
            hi[axis] += pad;
        }
        covered([lo, hi, lo], size).map(|[_, _, top, bottom]| top..bottom)
    }

    fn at(&self, u: f64, v: f64, bu: [f64; 4], bv: [f64; 4]) -> Vertex<N> {
        let mut p = [0.; 2];
        let (rows, _) = self.pts.as_chunks::<4>();
        for (row, w) in rows.iter().zip(bu) {
            for (q, t) in row.iter().zip(bv) {
                p[0] += q[0] * w * t;
                p[1] += q[1] * w * t;
            }
        }
        let [a, b, c, d] = self.colors;
        Vertex {
            p,
            c: mix(mix(a, d, u), mix(b, c, u), v),
        }
    }
}

fn visit<const N: usize>(
    data: &[u8],
    map: &General<N>,
    tensor: bool,
    stop: &dyn Fn() -> bool,
    mut f: impl FnMut(&Patch<N>) -> Result<()>,
) -> Result<()> {
    let mut data = data;
    let mut prev = None;
    while !data.is_empty() {
        if stop() {
            return Err(Error::Cancelled);
        }
        let patch = Patch::read(&mut data, map, tensor, prev.as_ref())?;
        f(&patch)?;
        prev = Some(patch);
    }
    Ok(())
}

struct Visible<const N: usize> {
    patch: Patch<N>,
    rows: std::ops::Range<usize>,
}

struct Grid<const N: usize> {
    knots: Vec<(f64, [f64; 4])>,
    row: Vec<Vertex<N>>,
    prev: Vec<Vertex<N>>,
}

impl<const N: usize> Grid<N> {
    fn new(n: usize) -> Self {
        let basis = |x: f64| {
            let a = 1. - x;
            [a * a * a, 3. * a * a * x, 3. * a * x * x, x * x * x]
        };
        let knots = (0..=n)
            .map(|i| {
                let t = i as f64 / n as f64;
                (t, basis(t))
            })
            .collect();
        let row = vec![Vertex::default(); n + 1];
        Self {
            knots,
            prev: row.clone(),
            row,
        }
    }

    fn paint<P: Sample<N>>(
        &mut self,
        dst: &mut Target<'_, P>,
        patch: &Patch<N>,
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        let Self { row, prev, knots } = self;
        // Donde el parche se pliega queda el punto con mayor v y, si coincide,
        // con mayor u (ISO 32000-2, 8.7.4.5.7).
        for (i, &(v, bv)) in knots.iter().enumerate() {
            if stop() {
                return Err(Error::Cancelled);
            }
            for (dest, &(u, bu)) in row.iter_mut().zip(knots.iter()) {
                *dest = patch.at(u, v, bu, bv);
            }
            if i > 0 {
                for j in 1..row.len() {
                    let [a, b, c, d] = [prev[j - 1].p, prev[j].p, row[j - 1].p, row[j].p];
                    // Si ni siquiera la caja de la celda alcanza un centro,
                    // sus dos triángulos están vacíos. Incluir la igualdad.
                    let gap = |axis: usize| {
                        let lo = a[axis].min(b[axis]).min(c[axis]).min(d[axis]);
                        let hi = a[axis].max(b[axis]).max(c[axis]).max(d[axis]);
                        ((hi + 0.5) as usize) as f64 - 0.5 < lo
                    };
                    if gap(0) || gap(1) {
                        continue;
                    }
                    dst.triangle([prev[j - 1], prev[j], row[j - 1]])?;
                    dst.triangle([prev[j], row[j], row[j - 1]])?;
                }
            }
            std::mem::swap(row, prev);
        }
        Ok(())
    }
}

/// Cortes por número de parches, no por altura de página. Si muchos
/// atraviesan los cortes se evita repetir la subdivisión en varios hilos.
fn cuts<const N: usize>(visible: &[Visible<N>], jobs: usize, n: usize) -> Vec<usize> {
    if jobs <= 1 {
        return Vec::new();
    }
    let mut starts: Vec<_> = visible.iter().map(|p| p.rows.start).collect();
    starts.sort_unstable();
    let mut cuts = Vec::new();
    // Contar incluso la subdivisión repetida de los parches de frontera.
    let allowed = (MAX_CELLS / (n * n) - visible.len()).min(visible.len() / 4);
    let mut extra = 0;
    for i in 1..jobs {
        let y = starts[i * starts.len() / jobs];
        if y == starts[0] || cuts.last() == Some(&y) {
            continue;
        }
        let cost = visible
            .iter()
            .filter(|p| p.rows.start < y && y < p.rows.end)
            .count();
        if extra + cost <= allowed {
            cuts.push(y);
            extra += cost;
        }
    }
    cuts
}

pub(super) fn draw<const N: usize, P: Sample<N>>(
    dst: &mut Target<'_, P>,
    map: &General<N>,
    data: &[u8],
    tensor: bool,
    (workers, limit): (usize, usize),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<()> {
    if data.is_empty() {
        return Err(Error::Pdf("malla vacía"));
    }
    // El registro más corto reutiliza una arista y sus dos colores.
    let points = if tensor { 12 } else { 8 };
    let stride =
        (map.flag + 2 * (points * map.coordinate + map.colors.len() * map.component)).div_ceil(8);
    let capacity = data.len() / stride;
    let size = [dst.width, dst.rows.end];
    let spare = limit
        .saturating_sub(data.len())
        .saturating_sub(size_of_val(dst.out));
    let entry = size_of::<Visible<N>>() + size_of::<usize>();
    let per_knot = 2 * size_of::<Vertex<N>>() + size_of::<(f64, [f64; 4])>();
    // Con poco espacio se mantiene la segunda lectura en serie.
    let index_limit = spare.saturating_sub(129 * per_knot).min(limits::PATCHES);
    let mut visible = Vec::new();
    let keep = capacity <= index_limit / entry && visible.try_reserve_exact(capacity).is_ok();
    // Una sola resolución mantiene idénticas las divisiones de aristas
    // compartidas. Contar también los parches fuera de la vista.
    let mut n = 1;
    let mut count = 0usize;
    visit(data, map, tensor, stop, |p| {
        count += 1;
        n = p.detail(n);
        // El último parche puede elevar de golpe la resolución de todos.
        // Comprobar antes del producto también en plataformas de 32 bits.
        if count > MAX_CELLS / (n * n) {
            return Err(Error::Limit("subdivisiones de malla"));
        }
        if keep && let Some(rows) = p.rows(size) {
            visible.push(Visible {
                patch: p.clone(),
                rows,
            });
        }
        Ok(())
    })?;
    if !keep {
        let mut grid = Grid::new(n);
        visit(data, map, tensor, stop, |p| {
            if p.rows(size).is_some() {
                grid.paint(dst, p, stop)?;
            }
            Ok(())
        })?;
        return dst.account();
    }
    let scratch = (n + 1) * per_knot;
    let jobs = workers
        .min(12)
        .min((visible.len() * n * n).div_ceil(65536))
        .min(spare.saturating_sub(capacity * entry) / scratch);
    let cuts = cuts(&visible, jobs, n);
    let budget = dst.budget;
    let width = dst.width;
    let run = |top: usize, out: &mut [P]| {
        let mut dst = Target::new(out, width, budget);
        // Usar las coordenadas originales mantiene el redondeo en las
        // costuras. Cada centro de muestra y su coste pertenecen a una banda.
        dst.rows.start = top;
        dst.rows.end += top;
        let mut grid = Grid::new(n);
        for p in &visible {
            if p.rows.start < dst.rows.end && p.rows.end > top {
                grid.paint(&mut dst, &p.patch, stop)?;
            }
        }
        dst.account()
    };
    if cuts.is_empty() {
        return run(0, dst.out);
    }
    std::thread::scope(|scope| {
        let mut jobs = Vec::new();
        let run = &run;
        let mut rest = &mut *dst.out;
        let mut top = 0;
        for end in cuts {
            let (band, tail) = rest.split_at_mut((end - top) * width);
            jobs.push(std::thread::Builder::new().spawn_scoped(scope, move || run(top, band))?);
            rest = tail;
            top = end;
        }
        run(top, rest)?;
        for job in jobs {
            job.join().map_err(|_| Error::Render)??;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn mapping() -> General<3> {
        General {
            matrix: Matrix([1., 0., 0., 1., 0.5, 0.5]),
            flag: 8,
            coordinate: 8,
            component: 8,
            axes: [[0., 255.]; 2],
            colors: vec![[0., 1.]; 3],
        }
    }

    fn patches(count: usize, tensor: bool) -> Vec<u8> {
        let mut bytes = vec![];
        for i in 0..count {
            let x = (i * 43 % 29) as u8;
            let y = (i * 73 % 137) as u8;
            bytes.push(0);
            for &idx in &INDEX[..if tensor { 16 } else { 12 }] {
                bytes.extend([x + (idx % 4) as u8, y + (idx / 4) as u8]);
            }
            for color in 0..4 {
                bytes.extend([i as u8, color * 62, y]);
            }
        }
        bytes
    }

    #[test]
    fn bands_keep_overlaps_and_cost_at_half_pixels() {
        let map = mapping();
        for tensor in [false, true] {
            let data = patches(1024, tensor);
            let budget = AtomicU64::new(BUDGET);
            let mut reference = vec![[0; 4]; 24 * 122];
            let mut dst = Target::new(&mut reference, 24, &budget);
            // Referencia sin descartes ni divisiones en franjas.
            let knots = Grid::<3>::new(16).knots;
            visit(&data, &map, tensor, &|| false, |patch| {
                for v in knots.windows(2) {
                    for u in knots.windows(2) {
                        let at = |i: usize, j: usize| patch.at(u[i].0, v[j].0, u[i].1, v[j].1);
                        let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                        dst.triangle([a, b, c])?;
                        dst.triangle([b, d, c])?;
                    }
                }
                Ok(())
            })
            .unwrap();
            dst.account().unwrap();
            assert!(reference.iter().any(|p| p[3] != 0));
            for limits in [(1, 0), (1, 8 << 20), (8, 8 << 20)] {
                let left = AtomicU64::new(BUDGET);
                let mut out = vec![[0; 4]; reference.len()];
                let mut target = Target::new(&mut out, 24, &left);
                draw(&mut target, &map, &data, tensor, limits, &|| false).unwrap();
                assert!(out == reference, "{tensor} {limits:?}");
                assert_eq!(left.load(Ordering::Relaxed), budget.load(Ordering::Relaxed));
            }
        }
    }

    #[test]
    fn invisible_patches_are_still_validated_and_counted() {
        let mut map = mapping();
        map.matrix.0[5] = 1000.;
        let data = patches(MAX_CELLS / 256 + 1, true);
        let budget = AtomicU64::new(BUDGET);
        let mut out = [[0; 4]; 4];
        let mut dst = Target::new(&mut out, 2, &budget);
        let mut run = |slice: &[u8]| draw(&mut dst, &map, slice, true, (8, 8 << 20), &|| false);
        assert!(matches!(
            run(&data),
            Err(Error::Limit("subdivisiones de malla"))
        ));
        assert!(matches!(
            run(&data[..44]),
            Err(Error::Pdf("parche incompleto"))
        ));
        let calls = AtomicUsize::new(0);
        let data = patches(1024, true);
        let stop = || calls.fetch_add(1, Ordering::Relaxed) >= 1024;
        assert!(matches!(
            draw(&mut dst, &mapping(), &data, true, (8, 8 << 20), &stop),
            Err(Error::Cancelled)
        ));
    }
}
