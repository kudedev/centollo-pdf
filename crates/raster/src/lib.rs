//! Rasterizador en coordenadas locales de la superficie, sin tipos PDF.
#![forbid(unsafe_code)]
mod batch;
mod blend;
mod stripes;
pub use batch::{GeometryBatch, Projection, Scratch};
mod blit;
pub use blend::{Blend, Composite};
mod boxes;
mod density;
mod monotone;
mod runs;
pub use runs::{Fills, RunStart};
use runs::{Runs, mean};
mod stroke;
use std::sync::Arc;
pub use stroke::Stroke;
pub type Point = [f64; 2];
pub type Color = [u8; 3];
pub type Ink = [f32; 3];
/// `v.round() as u8`, que en x86-64 sin SSE4.1 llama a la biblioteca matemática
/// por cada canal. Con el mayor número menor que ½, la suma solo alcanza el
/// entero siguiente cuando la parte decimal llega a ½.
#[inline]
pub fn byte(v: f32) -> u8 {
    (v + 0.5f32.next_down()) as u8
}
/// Lo mismo con doble precisión.
#[inline]
pub fn byte64(v: f64) -> u8 {
    (v + 0.5f64.next_down()) as u8
}
/// Reparte filas completas entre hilos, incluido el actual. `run` recibe el
/// número de la primera fila de su banda.
pub fn bands<T: Send>(
    threads: usize,
    width: usize,
    data: &mut [T],
    run: impl Fn(usize, &mut [T]) + Sync,
) {
    // Con menos elementos, crear un hilo cuesta más que el trabajo.
    let jobs = threads.min(data.len() / 65536);
    if jobs <= 1 {
        return run(0, data);
    }
    let rows = (data.len() / width).div_ceil(jobs);
    let run = &run;
    std::thread::scope(|scope| {
        let mut bands = data.chunks_mut(rows * width).enumerate();
        let first = bands.next();
        for (i, band) in bands {
            scope.spawn(move || run(i * rows, band));
        }
        if let Some((_, band)) = first {
            run(0, band)
        }
    });
}
fn rounded(c: Ink) -> Color {
    c.map(byte)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f64; 6]);
impl Default for Matrix {
    fn default() -> Self {
        Self([1., 0., 0., 1., 0., 0.])
    }
}
impl Matrix {
    pub fn map(self, [x, y]: Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }
    pub fn concat(self, other: Self) -> Self {
        let [a, b, c, d, _, _] = self.0;
        let [u, v, w, x, y, z] = other.0;
        let [e, f] = self.map([y, z]);
        Self([
            a * u + c * v,
            b * u + d * v,
            a * w + c * x,
            b * w + d * x,
            e,
            f,
        ])
    }
    /// Las transformaciones singulares o con determinante fuera del rango
    /// de f64 no admiten muestreo inverso.
    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det == 0. {
            return None;
        }
        let m = Self([
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ]);
        m.0.iter().all(|n| n.is_finite()).then_some(m)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Limit,
    Geometry,
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Failure>;
use Failure::*;

#[derive(Default, Clone)]
pub struct Path {
    points: Vec<Point>,
    starts: Vec<usize>,
    boxes: Vec<[f64; 4]>,
    // Dirección del eje local de rectángulos girados compactados.
    box_axis: Option<Point>,
    // Índice del extremo y controles de las curvas externas a la vista.
    deferred: Vec<(usize, [Point; 2])>,
    mixed: bool,
}
impl Path {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.boxes.is_empty()
    }
    pub fn clear(&mut self) {
        self.boxes.clear();
        self.box_axis = None;
        self.deferred.clear();
        self.mixed = false;
        self.points.clear();
        self.starts.clear();
    }
    pub fn current(&self) -> Result<Point> {
        self.points.last().copied().ok_or(Geometry)
    }
    pub fn contours(&self) -> impl Iterator<Item = &[Point]> {
        self.starts.iter().enumerate().map(|(i, &s)| {
            &self.points[s..self.starts.get(i + 1).copied().unwrap_or(self.points.len())]
        })
    }
    pub fn begin(&mut self, p: Point) -> Result<()> {
        if self.starts.len() == 4096 && !self.mixed && self.deferred.is_empty() {
            self.compact()?
        }
        if self.starts.len() >= 1_500_000 {
            return Err(Limit);
        }
        self.push(p)?;
        self.starts.push(self.points.len() - 1);
        Ok(())
    }
    fn push(&mut self, p: Point) -> Result<()> {
        if !p.iter().all(|v| v.is_finite() && v.abs() < 1e24) {
            return Err(Geometry);
        }
        if self.points.len() >= 4_000_000 {
            self.compact_rotated()?;
        }
        self.points.push(p);
        Ok(())
    }
    pub fn line(&mut self, p: Point) -> Result<()> {
        self.current()?;
        self.push(p)
    }
    pub fn close(&mut self) -> Result<()> {
        if let Some(&start) = self.starts.last()
            && (start + 1 == self.points.len() || self.points[start] != self.current()?)
        {
            self.push(self.points[start])?
        }
        Ok(())
    }
    pub fn rect(&mut self, m: Matrix, [x, y, w, h]: [f64; 4]) -> Result<()> {
        self.begin(m.map([x, y]))?;
        for p in [[x + w, y], [x + w, y + h], [x, y + h], [x, y]] {
            self.push(m.map(p))?
        }
        Ok(())
    }
    pub fn quad(&mut self, c: Point, z: Point) -> Result<()> {
        let f = |[x, y]: Point| [(x + 2. * c[0]) / 3., (y + 2. * c[1]) / 3.];
        self.cubic(f(self.current()?), f(z), z)
    }
    pub fn cubic(&mut self, b: Point, c: Point, d: Point) -> Result<()> {
        let a = self.current()?;
        if (a == b || b == d) && (c == a || c == d) && !(b == d && c == a) {
            return self.push(d);
        }
        self.flatten(a, b, c, d, 0)
    }
    /// Variante para un trazado que solo se usará en esta vista. La curva y su
    /// cuerda están en la envolvente convexa de los cuatro puntos. Si todos
    /// quedan más allá del mismo borde, el relleno y el recorte conservan
    /// sus vueltas. El trazo sí puede necesitar la longitud y las tangentes.
    pub fn cubic_in(&mut self, view: &Canvas, b: Point, c: Point, d: Point) -> Result<()> {
        let points = [self.current()?, b, c, d];
        if self.boxes.is_empty()
            && self.deferred.len() < 65536
            && points.iter().flatten().any(|v| v.abs() > 16384.)
            && points.iter().flatten().all(|v| v.abs() < 1e24)
            && [view.width, view.height]
                .into_iter()
                .enumerate()
                .any(|(i, n)| {
                    points.iter().all(|p| p[i] < -1.) || points.iter().all(|p| p[i] > n as f64 + 1.)
                })
        {
            self.push(d)?;
            self.deferred.push((self.points.len() - 1, [b, c]));
            return Ok(());
        }
        self.cubic(b, c, d)
    }

    fn expanded(&self) -> Result<Self> {
        let mut path = Self {
            mixed: true,
            ..Self::default()
        };
        let mut starts = self.starts.iter().copied().peekable();
        let mut curves = self.deferred.iter().copied().peekable();
        for (i, &p) in self.points.iter().enumerate() {
            if starts.next_if_eq(&i).is_some() {
                path.begin(p)?;
            } else if let Some((_, [a, b])) = curves.next_if(|(end, _)| *end == i) {
                path.cubic(a, b, p)?;
            } else {
                path.line(p)?;
            }
        }
        Ok(path)
    }
    fn flatten(&mut self, a: Point, b: Point, c: Point, d: Point, depth: u8) -> Result<()> {
        fn mid(a: Point, b: Point) -> Point {
            [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
        }
        let error = |u: Point, v: Point, w: Point| {
            (u[0] - 2. * v[0] + w[0])
                .abs()
                .max((u[1] - 2. * v[1] + w[1]).abs())
        };
        let left = error(a, b, c);
        let right = error(b, c, d);
        let bound = left.max(right);
        if bound <= 0.009 {
            return self.push(d);
        }
        if depth >= 24 {
            return Err(Limit);
        }
        let (ab, bc, cd) = (mid(a, b), mid(b, c), mid(c, d));
        let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
        let p = mid(abc, bcd);
        // Al partir por la mitad, las segundas diferencias son combinaciones
        // convexas de las anteriores divididas por cuatro. Reservar margen
        // de redondeo y mantener el camino recursivo en coordenadas grandes.
        if bound < 0.1439 && [a, b, c, d].iter().flatten().all(|v| v.abs() < 1e8) {
            if bound < 0.03599 {
                self.push(p)?;
                return self.push(d);
            }
            // Cada mitad hereda una diferencia extrema dividida por
            // cuatro. Si ambas superan la tolerancia y sus mitades ya
            // caben, emitir los cuatro extremos en el mismo orden.
            if left > 0.0361 && right > 0.0361 && depth < 23 {
                let half = |u, v, w, z| {
                    let center = mid(v, w);
                    mid(mid(mid(u, v), center), mid(center, mid(w, z)))
                };
                if self.points.len() > 4_000_000 - 4 {
                    return Err(Limit);
                }
                self.points
                    .extend_from_slice(&[half(a, ab, abc, p), p, half(p, bcd, cd, d), d]);
                return Ok(());
            }
        }
        self.flatten(a, ab, abc, p, depth + 1)?;
        self.flatten(p, bcd, cd, d, depth + 1)
    }
    fn rectangle(&self) -> Option<([f64; 2], [f64; 2])> {
        let p = &self.points;
        if self.starts.len() != 1 || !(p.len() == 4 || (p.len() == 5 && p[4] == p[0])) {
            return None;
        }
        let [x, y] = p[0];
        let [u, v] = p[2];
        if !(p[1] == [x, v] && p[3] == [u, y] || p[1] == [u, y] && p[3] == [x, v]) {
            return None;
        }
        Some(([x.min(u), x.max(u)], [y.min(v), y.max(v)]))
    }
}
type Span = [f64; 2];
#[derive(Clone, PartialEq)]
enum Row {
    One(Span),
    Many(Vec<Span>),
}
impl Row {
    // Solo al componer: dos intervalos que caen en la misma columna
    // suman coberturas. Pintarlos por separado oscurece dos veces el fondo.
    fn covered(&self) -> impl Iterator<Item = Span> + '_ {
        let mut it = self.spans().iter().copied().filter(|s| s[0] < s[1]);
        let mut current = it.next();
        std::iter::from_fn(move || {
            loop {
                let [a, b] = current.take()?;
                current = it.next();
                if let Some([c, d]) = current
                    && b.floor() == c.floor()
                {
                    let split = b.floor();
                    current = Some([c - (b - a.max(split)), d]);
                    if a < split {
                        return Some([a, split]);
                    }
                } else {
                    return Some([a, b]);
                }
            }
        })
    }
    fn spans(&self) -> &[Span] {
        match self {
            Self::One(s) => std::slice::from_ref(s),
            Self::Many(s) => s,
        }
    }
}
#[derive(Clone)]
pub struct Clip(Arc<Vec<Row>>, std::ops::Range<usize>, bool);

#[derive(Default)]
struct Crossings {
    first: [(f64, i32); 2],
    len: usize,
    extra: Vec<(f64, i32)>,
}
impl Crossings {
    fn push(&mut self, x: f64, sign: i32) {
        if self.len < 2 {
            self.first[self.len] = (x, sign)
        } else {
            if self.len == 2 {
                self.extra.extend_from_slice(&self.first)
            }
            self.extra.push((x, sign))
        }
        self.len += 1;
    }
    #[inline]
    fn intersect(&mut self, row: &Row, odd: bool) -> Row {
        self.intersect_in(row, odd, &mut Vec::new())
    }
    #[inline]
    fn intersect_in(&mut self, row: &Row, odd: bool, spans: &mut Vec<Span>) -> Row {
        let len = std::mem::take(&mut self.len);
        if len == 0 {
            return Row::One([0.; 2]);
        }
        if len == 2 && odd && self.first[0].1 & 1 == 0 && self.first[1].1 & 1 == 0 {
            return Row::One([0.; 2]);
        }
        if len == 2
            && let Row::One([l, r]) = *row
        {
            let a = self.first[0].0;
            let b = self.first[1].0;
            return Row::One([l.max(a.min(b)), r.min(a.max(b))]);
        }
        self.intersect_many(row, odd, spans, len)
    }
    fn intersect_many(&mut self, row: &Row, odd: bool, spans: &mut Vec<Span>, len: usize) -> Row {
        let edges = if len <= 2 {
            &mut self.first[..len]
        } else {
            &mut self.extra[..]
        };
        edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let (mut winding, mut start, mut index) = (0i32, 0f64, 0usize);
        spans.clear();
        let clip = row.spans();
        for &(x, n) in edges.iter() {
            let before = winding;
            winding = if odd { winding ^ (n & 1) } else { winding + n };
            if before == 0 {
                start = x
            }
            if winding == 0 && start < x {
                while index < clip.len() && clip[index][1] <= start {
                    index += 1
                }
                for &[lo, hi] in &clip[index..] {
                    if lo >= x {
                        break;
                    }
                    let a = start.max(lo);
                    let b = x.min(hi);
                    if a < b {
                        spans.push([a, b])
                    }
                }
            }
        }
        self.extra.clear();
        match spans.as_slice() {
            [] => Row::One([0.; 2]),
            [s] => Row::One(*s),
            _ => Row::Many(std::mem::take(spans)),
        }
    }
}

/// Cobertura horizontal continua, con varias muestras verticales por píxel.
pub struct Canvas {
    threads: usize,
    width: usize,
    height: usize,
    samples: usize,
    pixels: Vec<Color>,
    flat: bool,
    runs: Option<Runs>,
    alpha: Option<Vec<u8>>,
    composite: Composite,
    clip: Clip,
    rows: Vec<Crossings>,
    edges: Vec<Span>,
    pending: Option<Ink>,
    active: std::ops::Range<usize>,
    integrated: Vec<Ink>,
    limit: usize,
}
impl Canvas {
    pub fn new(width: usize, height: usize, samples: usize, limit: usize) -> Result<Self> {
        let n = width
            .checked_mul(height)
            .and_then(|v| v.checked_mul(samples))
            .ok_or(Limit)?;
        if width == 0
            || height == 0
            || samples == 0
            || samples > 64
            || n > limit / 3
            || height > 16384
            || width > 16384
        {
            return Err(Limit);
        }
        let runs = Runs::new(width, height, samples, limit - n * 3);
        // En modo diferido se resuelven todas las subfilas de una línea
        // en el mismo espacio temporal. La salida solo necesita una copia.
        // Si hay composición, materialize amplía al tamaño ya presupuestado.
        let mut pixels = Vec::new();
        let initial = if runs.is_some() { width * height } else { n };
        pixels.try_reserve_exact(initial).map_err(|_| Limit)?;
        if runs.is_none() {
            pixels.resize(n, [255; 3]);
        }
        Ok(Self {
            threads: 1,
            width,
            height,
            samples,
            pixels,
            flat: false,
            runs,
            alpha: None,
            composite: Default::default(),
            clip: Clip(
                Arc::new(vec![Row::One([0., width as f64]); height * samples]),
                0..height * samples,
                true,
            ),
            edges: vec![],
            rows: (0..height * samples)
                .map(|_| Crossings::default())
                .collect(),
            pending: None,
            active: 0..0,
            integrated: Vec::new(),
            limit,
        })
    }
    pub fn set_threads(&mut self, n: usize) {
        self.threads = n.clamp(1, 32)
    }
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    /// Descarte conservador con margen de un píxel para los bordes.
    pub fn outside(&self, m: Matrix, bounds: [f64; 4]) -> bool {
        self.outside_margin(m, bounds, [0.; 2])
    }
    /// Comprueba la caja en coordenadas de superficie, con márgenes por eje.
    pub fn outside_margin(&self, m: Matrix, [x, y, r, b]: [f64; 4], [dx, dy]: Point) -> bool {
        if !(dx >= 0. && dy >= 0.) {
            return false;
        }
        let corners = [[x, y], [x, b], [r, y], [r, b]].map(|p| m.map(p));
        if !corners
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() < 1e24)
        {
            return false;
        }
        let (w, h) = (self.width as f64, self.height as f64);
        corners.iter().all(|p| p[0] < -1. - dx)
            || corners.iter().all(|p| p[0] > w + 1. + dx)
            || corners.iter().all(|p| p[1] < -1. - dy)
            || corners.iter().all(|p| p[1] > h + 1. + dy)
    }
    pub fn clip_is_empty(&self) -> bool {
        self.clip
            .0
            .iter()
            .all(|row| row.spans().iter().all(|&[l, r]| l >= r))
    }
    /// Caja de píxeles que toca el recorte, con los extremos derecho e inferior
    /// excluidos. Se incluyen las columnas y filas con cobertura parcial.
    pub fn clip_bounds(&self) -> Option<[usize; 4]> {
        let Clip(rows, band, _) = &self.clip;
        let (mut left, mut right) = (self.width, 0);
        for row in &rows[band.clone()] {
            for &[l, r] in row.spans() {
                if l < r {
                    left = left.min(l as usize);
                    right = right.max(r.ceil() as usize);
                }
            }
            if left == 0 && right == self.width {
                break;
            }
        }
        let right = right.min(self.width);
        (left < right).then_some([
            left,
            band.start / self.samples,
            right,
            band.end.div_ceil(self.samples),
        ])
    }
    pub fn save_clip(&mut self) -> Clip {
        // Materializar antes de capturar los intervalos de un formulario.
        if self.pending.is_some() {
            self.commit_background();
        }
        self.snapshot_clip()
    }
    /// Copia lógica para guardar el estado gráfico sin cerrar el relleno en curso.
    pub fn snapshot_clip(&self) -> Clip {
        // El recorte usa copia en escritura. Guardarlo no cambia la cobertura
        // y no requiere redondear prematuramente el fondo pendiente.
        self.clip.clone()
    }
    pub fn restore_clip(&mut self, clip: Clip) -> Result<()> {
        if Arc::ptr_eq(&clip.0, &self.clip.0) && clip.1 == self.clip.1 && clip.2 == self.clip.2 {
            return Ok(());
        }
        if clip.0.len() != self.rows.len() {
            return Err(Geometry);
        }
        if self.pending.is_some() {
            self.commit_background();
        }
        self.clip = clip;
        Ok(())
    }
    fn crossings(&mut self, path: &Path) -> Result<()> {
        self.crossings_at(path, self.samples)
    }
    fn crossings_at(&mut self, path: &Path, samples: usize) -> Result<()> {
        self.active = batch::scan(
            path,
            samples,
            self.samples,
            self.height,
            &self.clip.1,
            0,
            batch::CROSSINGS,
            &mut self.rows,
        )?;
        Ok(())
    }
    pub fn clip(&mut self, path: &Path, odd: bool) -> Result<()> {
        // Un recorte rectangular de altura completa es frecuente en los
        // límites de página y de formularios. Evitar el barrido y la copia
        // del recorte guardado si se conserva el intervalo visible.
        if self.pending.is_none()
            && self.runs.is_some()
            && self.clip.2
            && path.boxes.is_empty()
            && let Some(([x, r], [y, b])) = path.rectangle()
            && first_sample(y * self.samples as f64) <= self.clip.1.start
            && first_sample(b * self.samples as f64) >= self.clip.1.end
            && let Some(Row::One(span)) = self.clip.0[self.clip.1.clone()].first()
            && self.clip.0[self.clip.1.clone()]
                .iter()
                .all(|row| matches!(row,Row::One(v) if v==span))
        {
            let new = [x.max(span[0]), r.min(span[1])];
            if new[0] < new[1] {
                if new != *span {
                    Arc::make_mut(&mut self.clip.0)[self.clip.1.clone()].fill(Row::One(new));
                }
                return Ok(());
            }
        }
        if let Some(color) = self.pending
            && self.clip_band(path, color)?
        {
            return Ok(());
        }
        self.crossings(path)?;
        if self.pending.is_some() {
            self.integrate()?
        } else if self.runs.is_none() {
            self.flush()
        }
        let rows = Arc::make_mut(&mut self.clip.0);
        // Cada recorte solo reduce la banda de filas visibles. Guardar la
        // banda con el clip permite recuperarla también al restaurar Q.
        let mut band = self.clip.1.clone();
        let indices = band.clone();
        for (i, (old, events)) in rows[indices.clone()]
            .iter_mut()
            .zip(&mut self.rows[indices])
            .enumerate()
        {
            let i = i + self.clip.1.start;
            let new = events.intersect(old, odd);
            self.clip.2 &= matches!(new, Row::One(_));
            if matches!(new,Row::One([a,b]) if a>=b) {
                if i == band.start {
                    band.start += 1
                }
            } else {
                band.end = i + 1;
            }
            if *old == new {
                continue;
            }
            if let Some(col) = self.pending {
                // El siguiente relleno opaco solo puede sustituir el interior.
                // Consolidar los intervalos que salen del recorte acumulado.
                let pixels = &self.pixels[i * self.width..(i + 1) * self.width];
                let start = i / self.samples * self.width;
                let sums = &mut self.integrated[start..start + self.width];
                if let (Row::One([a, b]), Row::One([l, r])) = (&*old, &new) {
                    if a < b {
                        if l >= r {
                            expose(sums, pixels, *a, *b, col, self.samples)
                        } else {
                            if l > a {
                                expose(sums, pixels, *a, *l, col, self.samples)
                            }
                            if r < b {
                                expose(sums, pixels, *r, *b, col, self.samples)
                            }
                        }
                    }
                    *old = new;
                    continue;
                }
                for &[a, b] in old.spans() {
                    let mut x = a;
                    for &[lo, hi] in new.spans() {
                        if hi <= x || lo >= hi {
                            continue;
                        }
                        if lo >= b {
                            break;
                        }
                        expose(sums, pixels, x, lo.min(b), col, self.samples);
                        x = x.max(hi);
                    }
                    expose(sums, pixels, x, b, col, self.samples);
                }
            }
            *old = new;
        }
        band.end = band.end.max(band.start);
        self.clip.1 = band;
        Ok(())
    }
    /// Relleno opaco de piezas pequeñas sin construir un trayecto. El
    /// llamador conserva la ruta general para recortes no rectangulares.
    pub fn fill_small_rect(&mut self, [x, y, u, v]: [f64; 4], ink: Ink) -> bool {
        let small = (x - u).abs() <= 8. && (y - v).abs() <= 8.;
        if !self.simple()
            || !self.clip.2
            || self.pending.is_some()
            || self.flat
            || !self.integrated.is_empty()
            || !small
            || [x, y, u, v].iter().any(|a| a.abs() >= 1e24)
            || self.width <= 8
            || self.height <= 8
        {
            return false;
        }
        let at =
            |y| first_sample(y * self.samples as f64).clamp(self.clip.1.start, self.clip.1.end);
        let color = rounded(ink);
        for j in at(y.min(v))..at(y.max(v)) {
            let Row::One([a, b]) = self.clip.0[j] else {
                unreachable!()
            };
            let span = [x.min(u).max(a), x.max(u).min(b)];
            if span[0] < span[1] {
                self.paint_interval(j, span, color);
            }
        }
        true
    }
    pub fn fill(&mut self, path: &Path, color: Color, odd: bool) -> Result<()> {
        self.fill_ink(path, color.map(f32::from), odd)
    }
    pub fn fill_ink(&mut self, path: &Path, color: Ink, odd: bool) -> Result<()> {
        if !self.simple() {
            let clip = self.save_clip();
            self.clip(path, odd)?;
            let [r, g, b] = rounded(color);
            self.shade(|_| Some([r, g, b, 255]));
            return self.restore_clip(clip);
        }
        if path.covers(self.width, self.height) {
            self.background(color);
            return Ok(());
        }
        if self.runs.is_none() || self.pending.is_some() {
            self.commit_background();
        }
        if !odd && self.density(path, color)? {
            return Ok(());
        }
        let color = rounded(color);
        if self.runs.is_some() && self.initial_strip(path, color) {
            return Ok(());
        }
        self.crossings(path)?;
        let mut spans = Vec::new();
        for i in self.active.clone() {
            let line = &mut self.rows[i];
            let clip = &self.clip.0[i];
            let row = line.intersect_in(clip, odd, &mut spans);
            match row {
                Row::One([a, b]) => {
                    if a < b {
                        self.paint_interval(i, [a, b], color);
                    }
                }
                Row::Many(_) => {
                    for span in row.covered() {
                        self.paint_interval(i, span, color);
                    }
                    if let Row::Many(buffer) = row {
                        spans = buffer;
                    }
                }
            }
        }
        Ok(())
    }
    /// Área por debajo de la cual `speck` no puede tocar píxeles ni
    /// cambiar el estado de una superficie ya materializada.
    pub fn speck_threshold(&self) -> f64 {
        if self.pending.is_none() && self.runs.is_none() && !self.flat && self.simple() {
            0.00195
        } else {
            0.
        }
    }
    /// Depositar tinta de una forma cuya caja es menor que un píxel.
    pub fn speck(&mut self, [x, y]: Point, area: f64, ink: Ink) {
        if x < 0. || y < 0. || x >= self.width as f64 || y >= self.height as f64 || area <= 0. {
            return;
        }
        // En una superficie opaca ningún canal puede variar media unidad.
        // Mantener flush para conservar las transiciones de recorte diferido.
        self.flush();
        if self.simple() && area < 0.00195 {
            return;
        }
        let col = rounded(ink);
        for i in y as usize * self.samples..(y as usize + 1) * self.samples {
            if self.clip.0[i].spans().iter().any(|&[a, b]| x >= a && x < b) {
                let ix = i * self.width + x as usize;
                self.composite.write(
                    &mut self.pixels[ix],
                    self.alpha.as_mut().map(|a| &mut a[ix]),
                    i / self.samples * self.width + x as usize,
                    col,
                    area.min(1.) as f32,
                );
            }
        }
    }
    pub fn shade(&mut self, color: impl Fn(Point) -> Option<[u8; 4]> + Sync) {
        self.shade_rows(|y| y, |&y, x| color([x, y]));
    }

    /// Calcula una vez por subfila las coordenadas independientes de X.
    /// Cada trabajador conserva solo los datos de la fila en curso.
    pub fn shade_rows<T>(
        &mut self,
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    ) {
        self.shade_region([0, 0, self.width, self.height], prepare, color);
    }

    /// Limita el muestreo a una caja en coordenadas de la superficie.
    /// El recorte siempre se conserva con la precisión de las subfilas.
    pub fn shade_region<T>(
        &mut self,
        region: [usize; 4],
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    ) {
        self.sample(region, prepare, color, |_, _| false);
    }

    /// Como `shade_region`, para un color que solo depende de X y de lo que
    /// devuelve `prepare`. Las subfilas de un píxel que parten del mismo valor,
    /// recorte y fondo se calculan una vez y se copian.
    pub fn shade_lines<T: PartialEq>(
        &mut self,
        region: [usize; 4],
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    ) {
        self.sample(region, prepare, color, T::eq);
    }

    /// Pinta sin interpolar una textura con filas de `stride` píxeles.
    /// `column` y `row` convierten cada coordenada, ya transformada por
    /// `inverse`, en un índice. Devuelven `None` donde la textura no llega.
    pub fn shade_nearest(
        &mut self,
        region: [usize; 4],
        inverse: Matrix,
        (data, stride): (&[[u8; 4]], usize),
        column: impl Fn(f64) -> Option<usize> + Sync,
        row: impl Fn(f64) -> Option<usize> + Sync,
    ) {
        let [a, b, c, d, e, f] = inverse.0;
        if b != 0. || c != 0. {
            return self.shade_region(
                region,
                |y| y,
                |&y, x| {
                    let [u, v] = inverse.map([x, y]);
                    Some(data[row(v)? * stride + column(u)?])
                },
            );
        }
        // Sin giro, cada fila y cada columna eligen la misma muestra en toda
        // la superficie.
        let columns: Vec<_> = (0..self.width)
            .map(|x| column(a * (x as f64 + 0.5) + e))
            .collect();
        self.shade_lines(
            region,
            |y| row(d * y + f).map(|row| row * stride),
            |&start, x| Some(data[start? + columns[x as usize]?]),
        );
    }

    fn sample<T>(
        &mut self,
        [left, top, right, bottom]: [usize; 4],
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
        same: impl Fn(&T, &T) -> bool + Sync,
    ) {
        self.flush();
        // Las filas que el recorte deja fuera no se visitan. Una página puede
        // tener miles de imágenes pequeñas, cada una con el suyo.
        let top = top.max(self.clip.1.start / self.samples);
        let bottom = bottom
            .min(self.height)
            .min(self.clip.1.end.div_ceil(self.samples));
        let right = right.min(self.width);
        if left >= right || top >= bottom {
            return;
        }
        let Self {
            pixels,
            alpha,
            clip,
            width,
            samples,
            composite,
            ..
        } = self;
        let (width, samples) = (*width, *samples);
        let start = top * samples;
        let region = start * width..bottom * samples * width;
        let pixels = &mut pixels[region.clone()];
        let alpha = alpha.as_deref_mut().map(|a| &mut a[region]);
        let bands = self
            .threads
            .min((((bottom - top) * samples * (right - left)) / 131072).max(1));
        let stride = (bottom - top).div_ceil(bands) * samples * width;
        let line = |j: usize, state: &T, row: &mut [Color], mut opacity: Option<&mut [u8]>| {
            for [l, r] in clip.0[j].covered() {
                if l >= r {
                    continue;
                }
                let a = (l as usize).max(left);
                let b = (r.ceil() as usize).min(right).min(row.len());
                if a >= b {
                    continue;
                }
                for (i, d) in row[a..b].iter_mut().enumerate() {
                    let x = (a + i) as f64;
                    if let Some([red, g, b, alpha]) = color(state, x + 0.5) {
                        let weight = ((x + 1.).min(r) - x.max(l)) * alpha as f64 / 255.;
                        if opacity.is_none() && composite.simple() {
                            mix(d, [red, g, b], weight)
                        } else {
                            composite.write(
                                d,
                                opacity.as_deref_mut().map(|v| &mut v[a + i]),
                                j / samples * width + a + i,
                                [red, g, b],
                                weight as f32,
                            )
                        }
                    }
                }
            }
        };
        let paint = |base: usize, pixels: &mut [Color], mut opacity: Option<&mut [u8]>| {
            let mut states = Vec::with_capacity(samples);
            for at in (0..pixels.len()).step_by(samples * width) {
                let first = start + base + at / width;
                // Solo se comparan y copian las columnas que cubre el recorte.
                let (mut from, mut to) = (right, left);
                for row in &clip.0[first..first + samples] {
                    for [l, r] in row.covered() {
                        from = from.min(l as usize);
                        to = to.max(r.ceil() as usize);
                    }
                }
                let (from, to) = (from.max(left), to.min(right));
                if from >= to {
                    continue;
                }
                states.clear();
                states.extend(
                    (first..first + samples).map(|j| prepare((j as f64 + 0.5) / samples as f64)),
                );
                let span = at + from..at + to;
                let mut copies = 0u64;
                for k in 1..samples {
                    let other = span.start + k * width..span.end + k * width;
                    if same(&states[0], &states[k])
                        && clip.0[first] == clip.0[first + k]
                        && pixels[span.clone()] == pixels[other.clone()]
                        && opacity
                            .as_deref()
                            .is_none_or(|a| a[span.clone()] == a[other])
                    {
                        copies |= 1 << k
                    }
                }
                for (k, state) in states.iter().enumerate() {
                    let place = at + k * width;
                    if copies >> k & 1 == 1 {
                        pixels.copy_within(span.clone(), place + from);
                        if let Some(alpha) = &mut opacity {
                            alpha.copy_within(span.clone(), place + from);
                        }
                        continue;
                    }
                    let row = place..place + width;
                    let alpha = opacity.as_deref_mut().map(|a| &mut a[row.clone()]);
                    line(first + k, state, &mut pixels[row], alpha);
                }
            }
        };
        if bands == 1 {
            paint(0, pixels, alpha);
            return;
        }
        let paint = &paint;
        std::thread::scope(|scope| {
            let mut a = alpha.map(|v| v.chunks_mut(stride));
            let mut it = pixels.chunks_mut(stride);
            let first = it.next().unwrap();
            let head = a.as_mut().and_then(Iterator::next);
            let mut jobs = Vec::new();
            for (index, chunk) in it.enumerate() {
                let aux = a.as_mut().and_then(Iterator::next);
                jobs.push(scope.spawn(move || paint((index + 1) * stride / width, chunk, aux)));
            }
            paint(0, first, head);
            for job in jobs {
                if let Err(e) = job.join() {
                    std::panic::resume_unwind(e);
                }
            }
        });
    }
    fn integrate(&mut self) -> Result<()> {
        // Una lista de rellenos vacía conserva el fondo blanco inicial.
        let blank = self.runs.as_ref().is_some_and(Runs::is_empty);
        self.materialize();
        // El fondo de una imagen opaca puede estar a una fila por píxel.
        self.expand();
        if !self.integrated.is_empty() {
            return Ok(());
        }
        let n = self.width * self.height;
        if n * 12 + self.pixels.len() * 3 > self.limit {
            return Err(Limit);
        }
        self.integrated.try_reserve_exact(n).map_err(|_| Limit)?;
        if blank {
            self.integrated.resize(n, [255.; 3]);
            return Ok(());
        }
        self.integrated.resize(n, [0.; 3]);
        for (i, p) in self.pixels.chunks_exact(self.width).enumerate() {
            let y = i / self.samples;
            let target = &mut self.integrated[y * self.width..(y + 1) * self.width];
            for (dest, src) in target.iter_mut().zip(p) {
                for k in 0..3 {
                    dest[k] += src[k] as f32 / self.samples as f32
                }
            }
        }
        Ok(())
    }
    fn flush_pending(&mut self) {
        self.materialize();
        self.expand();
        if let Some(color) = self.pending.take() {
            for (i, (p, r)) in self
                .pixels
                .chunks_exact_mut(self.width)
                .zip(self.clip.0.iter())
                .enumerate()
            {
                if self.integrated.is_empty() {
                    for [a, b] in r.covered() {
                        paint(p, a, b, rounded(color))
                    }
                } else {
                    for &[a, b] in r.spans() {
                        let start = i / self.samples * self.width;
                        expose(
                            &mut self.integrated[start..start + self.width],
                            p,
                            a,
                            b,
                            color,
                            self.samples,
                        )
                    }
                }
            }
        }
    }
    fn flush(&mut self) {
        self.flush_pending();
        if !self.integrated.is_empty() {
            for (y, colors) in self.integrated.chunks_exact(self.width).enumerate() {
                for j in 0..self.samples {
                    let start = (y * self.samples + j) * self.width;
                    for (dst, src) in self.pixels[start..start + self.width]
                        .iter_mut()
                        .zip(colors)
                    {
                        *dst = rounded(*src)
                    }
                }
            }
            self.integrated.clear()
        }
    }
    /// Hilos que puede aprovechar `finish`.
    pub fn finish_lanes(&self) -> usize {
        match &self.runs {
            Some(runs) if self.pending.is_none() => runs.split(self.width, self.height).1,
            _ => 1,
        }
    }
    pub fn finish(mut self) -> Vec<Color> {
        if self.pending.is_none()
            && let Some(runs) = self.runs.take()
        {
            return runs.finish(self.pixels, self.width, self.height, self.threads);
        }
        if self.flat {
            self.pixels.truncate(self.width * self.height);
            return self.pixels;
        }
        self.flush_pending();
        // Cada entrada ya contiene el promedio de todas las subfilas.
        // Al finalizar basta redondear una vez en la salida definitiva.
        if !self.integrated.is_empty() {
            self.pixels.truncate(self.width * self.height);
            for (dst, &ink) in self.pixels.iter_mut().zip(&self.integrated) {
                *dst = rounded(ink);
            }
            return self.pixels;
        }
        if self.samples == 4 {
            // Trabajar por canales contiguos permite vectorizar la reducción.
            // La primera fila se resuelve en su propio lugar.
            let stride = self.width * 3;
            let data = self.pixels.as_flattened_mut();
            for y in 0..self.height {
                let (done, input) = data.split_at_mut(y * 4 * stride);
                let (a, rest) = input.split_at_mut(stride);
                let (b, rest) = rest.split_at(stride);
                let (c, rest) = rest.split_at(stride);
                let d = &rest[..stride];
                if y == 0 {
                    for i in 0..stride {
                        a[i] = mean(a[i], b[i], c[i], d[i]);
                    }
                } else {
                    let dst = &mut done[y * stride..(y + 1) * stride];
                    runs::reduce(dst, a, b, c, d);
                }
            }
            self.pixels.truncate(self.width * self.height);
            return self.pixels;
        }
        let mut out = 0;
        for y in 0..self.height {
            for x in 0..self.width {
                let mut sums = [0usize; 3];
                for dy in 0..self.samples {
                    let p = self.pixels[(y * self.samples + dy) * self.width + x];
                    for i in 0..3 {
                        sums[i] += p[i] as usize
                    }
                }
                self.pixels[out] = sums.map(|v| ((v + self.samples / 2) / self.samples) as u8);
                out += 1;
            }
        }
        self.pixels.truncate(out);
        self.pixels
    }
}
// Índice del primer centro de muestra a la derecha del borde. La
// superficie admite como máximo 16384*64 muestras en cada dimensión.
#[inline]
fn first_sample(x: f64) -> usize {
    let edge = x - 0.5;
    let whole = edge as i32;
    whole.max(0) as usize + usize::from(edge > whole as f64)
}
// Al encoger un recorte cada muestra queda expuesta una sola vez. Acumular
// la diferencia respecto al fondo evita redondear en cada intersección.
#[inline(always)]
fn expose(acc: &mut [Ink], base: &[Color], l: f64, r: f64, ink: Ink, samples: usize) {
    let a = first_sample(l * samples as f64);
    let b = first_sample(r * samples as f64).min(samples * base.len());
    if a >= b {
        return;
    }
    for x in a / samples..b.div_ceil(samples) {
        let n = b.min((x + 1) * samples) - a.max(x * samples);
        let f = n as f32 / (samples * samples) as f32;
        for k in 0..3 {
            acc[x][k] += (ink[k] - base[x][k] as f32) * f
        }
    }
}
fn mix(p: &mut Color, c: Color, a: f64) {
    if a >= 1. {
        *p = c;
        return;
    }
    // Trasladar el origen a la tesela cambia unas ulp de las intersecciones.
    // Conservar el mismo desempate al cuantizar un canal en el punto medio.
    let half = 0.5 + 1e-9;
    for i in 0..3 {
        p[i] = (p[i] as f64 + (c[i] as f64 - p[i] as f64) * a + half) as u8
    }
}
fn paint(p: &mut [Color], l: f64, r: f64, c: Color) {
    let r = r.min(p.len() as f64);
    if l >= r {
        return;
    }
    let first = l as usize;
    let end = r as usize;
    if first == end {
        mix(&mut p[first], c, r - l);
        return;
    }
    let start = first + usize::from(l > first as f64);
    if start != first {
        mix(&mut p[first], c, start as f64 - l)
    }
    p[start..end].fill(c);
    if end < p.len() && r > end as f64 {
        mix(&mut p[end], c, r - end as f64)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn bytes_round_like_the_library() {
        let near = |center: f64| {
            let (mut low, mut high) = (center, center);
            let (mut below, mut above) = (center as f32, center as f32);
            for _ in 0..40 {
                for v in [low, high, -low] {
                    assert_eq!(super::byte64(v), v.round() as u8, "{v:e}");
                }
                for v in [below, above, -below] {
                    assert_eq!(super::byte(v), v.round() as u8, "{v:e}");
                }
                (low, high) = (low.next_down(), high.next_up());
                (below, above) = (below.next_down(), above.next_up());
            }
        };
        // Alrededor de cada entero y de cada mitad.
        for k in 0..=520 {
            near(f64::from(k) / 2.);
        }
        for v in [
            f64::NAN,
            f64::INFINITY,
            1e300,
            f64::MIN_POSITIVE,
            8.4e6,
            1e10,
        ] {
            near(v);
        }
        for i in 0..200_000 {
            let v = f64::from(i) * 255. / 199_999.;
            assert_eq!(super::byte64(v), v.round() as u8, "{v:e}");
            assert_eq!(super::byte(v as f32), (v as f32).round() as u8, "{v:e}");
        }
    }
    #[test]
    fn bands_cover_every_row_once() {
        for (width, height) in [(1, 200_000), (613, 331), (70_000, 3), (7, 9), (5, 0)] {
            for threads in [1, 3, 8] {
                let mut data = vec![usize::MAX; width * height];
                super::bands(threads, width, &mut data, |first, band| {
                    assert_eq!(band.len() % width, 0);
                    for (i, v) in band.iter_mut().enumerate() {
                        assert_eq!(*v, usize::MAX);
                        *v = first * width + i
                    }
                });
                assert!(data.iter().copied().eq(0..width * height));
            }
        }
    }
    #[test]
    fn clip_bounds_include_partial_pixels_and_restore_after_empty_intersections() {
        use super::{Canvas, Matrix, Path};
        let mut canvas = Canvas::new(32, 16, 4, 1 << 20).unwrap();
        assert_eq!(canvas.clip_bounds(), Some([0, 0, 32, 16]));
        let mut path = Path::default();
        path.rect(Matrix::default(), [5.75, 4.75, 0.5, 0.5])
            .unwrap();
        path.rect(Matrix::default(), [11., 4., 1.25, 2.]).unwrap();
        canvas.clip(&path, false).unwrap();
        assert_eq!(canvas.clip_bounds(), Some([5, 4, 13, 6]));
        let saved = canvas.save_clip();
        let mut gap = Path::default();
        gap.rect(Matrix::default(), [8., 4., 1., 1.]).unwrap();
        canvas.clip(&gap, false).unwrap();
        assert_eq!(canvas.clip_bounds(), None);
        canvas.restore_clip(saved).unwrap();
        assert_eq!(canvas.clip_bounds(), Some([5, 4, 13, 6]));
    }

    #[test]
    fn shade_rows_prepares_once_per_subrow_across_bands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = AtomicUsize::new(0);
        let mut actual = super::Canvas::new(512, 192, 3, 1 << 22).unwrap();
        actual.set_threads(4);
        actual.shade_rows(
            |y| {
                count.fetch_add(1, Ordering::Relaxed);
                y.floor() as u8
            },
            |&red, x| Some([red, (x as usize % 251) as u8, 17, 255]),
        );
        let pixels = actual.finish();
        assert_eq!(count.load(Ordering::Relaxed), 192 * 3);
        for (i, pixel) in pixels.iter().enumerate() {
            assert_eq!(*pixel, [(i / 512) as u8, (i % 512 % 251) as u8, 17]);
        }
    }

    use super::*;
    #[test]
    fn sampling_only_visits_the_rows_that_the_clip_keeps() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for (y, height, rows) in [(20., 8., 8), (0., 3.5, 4), (590.25, 40., 10), (300., 0., 0)] {
            for threads in [1, 5] {
                let mut canvas = Canvas::new(500, 600, 4, 16 << 20).unwrap();
                canvas.set_threads(threads);
                let mut path = Path::default();
                path.rect(Matrix::default(), [100., y, 9., height]).unwrap();
                canvas.clip(&path, false).unwrap();
                let calls = AtomicUsize::new(0);
                canvas.shade_lines(
                    [0, 0, 500, 600],
                    |y| {
                        calls.fetch_add(1, Ordering::Relaxed);
                        y as u8
                    },
                    |&v, x| Some([v, x as u8, 0, 255]),
                );
                assert_eq!(calls.into_inner(), rows * 4, "{y} {height} {threads}");
                let painted = canvas.finish().iter().filter(|c| c[2] == 0).count();
                assert!(painted <= rows * 9, "{painted}");
            }
        }
    }
    #[test]
    fn regional_sampling_preserves_absolute_coordinates_and_clip() {
        let run = |limited| {
            let mut canvas = Canvas::new(515, 513, 3, 1 << 25).unwrap();
            canvas.set_threads(4);
            let mut path = Path::default();
            path.rect(Matrix::default(), [7.6, 20.8, 380.4, 425.7])
                .unwrap();
            canvas.clip(&path, false).unwrap();
            let color = |x: f64, y: f64| [(x * 0.4) as u8, (y * 0.3) as u8, 188, 144];
            if limited {
                canvas.shade_region([21, 31, usize::MAX, 381], |y| y, |&y, x| Some(color(x, y)));
                canvas.shade_region([0, 513, 10, usize::MAX], |_| panic!(), |_, _| None);
            } else {
                canvas
                    .shade(|[x, y]| (x >= 21. && (31.0..381.0).contains(&y)).then(|| color(x, y)));
            }
            canvas.finish()
        };
        assert_eq!(run(true), run(false));
    }
    #[test]
    fn sample_centres_keep_exact_ties_and_limits() {
        let cap = 16384 * 64;
        for i in [0, 1, 7, 128, 1000, 65535, cap] {
            let x = i as f64 + 0.5;
            for x in [x, x.next_up(), x.next_down(), -x, 1e24, -1e24] {
                assert_eq!(
                    first_sample(x).min(cap),
                    ((x - 0.5).ceil() as usize).min(cap)
                );
            }
        }
    }

    #[test]
    fn two_level_subdivision_preserves_every_vertex() {
        fn split([a, b, c, d]: [Point; 4], out: &mut Vec<Point>) {
            let err = |i: usize| {
                (a[i] - 2. * b[i] + c[i])
                    .abs()
                    .max((b[i] - 2. * c[i] + d[i]).abs())
            };
            if err(0).max(err(1)) <= 0.009 {
                out.push(d);
                return;
            }
            let mid = |p: Point, q: Point| [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5];
            let u = mid(a, b);
            let v = mid(b, c);
            let w = mid(c, d);
            let l = mid(u, v);
            let r = mid(v, w);
            let center = mid(l, r);
            split([a, u, l, center], out);
            split([center, r, w, d], out);
        }
        for radius in [0.009, 0.036, 0.144, 0.7, 3.8, 46., 800.] {
            for origin in [0., 1.5, -4.75, 9.95e7] {
                let pts = [
                    [origin, 0.],
                    [origin + radius, 0.03],
                    [origin - radius, 0.7 * radius],
                    [origin + 21., 17.],
                ];
                let [a, b, c, d] = pts;
                let mut reference = vec![a];
                split(pts, &mut reference);
                let mut path = Path::default();
                path.begin(a).unwrap();
                path.cubic(b, c, d).unwrap();
                assert_eq!(path.points, reference);
            }
        }
    }
    #[test]
    fn covers_holes_and_winding() {
        let mut path = Path::default();
        for r in [[0., 0., 4., 4.], [1., 1., 2., 2.]] {
            path.rect(Matrix::default(), r).unwrap()
        }
        for odd in [false, true] {
            let mut c = Canvas::new(4, 4, 16, 4096).unwrap();
            c.fill(&path, [0; 3], odd).unwrap();
            let out = c.finish();
            assert_eq!(
                out.iter().filter(|&&c| c == [0; 3]).count(),
                if odd { 12 } else { 16 }
            );
        }
    }
    #[test]
    fn transforms() {
        let m = Matrix([0., -2., 3., 0., -20., 80.]);
        assert_eq!(m.inverse().unwrap().map(m.map([50., 20.])), [50., 20.]);
        assert!(Matrix([0.; 6]).inverse().is_none());
    }
}
