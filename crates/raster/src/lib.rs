//! Rasterizador en coordenadas locales de la superficie, sin tipos PDF.
#![forbid(unsafe_code)]
mod batch;
mod blend;
mod specks;
mod stripes;
pub use batch::{GeometryBatch, Projection, Scratch};
pub use specks::{Speck, Specks};
mod blit;
pub use blend::{Blend, Composite};
pub use clip::Clip;
mod boxes;
mod clip;
mod density;
mod monotone;
mod mosaic;
mod queue;
mod runs;
pub use mosaic::{Piece, Texture, Veil, Window, mosaic};
pub use runs::{Fills, RunStart};
use runs::{Runs, mean};
mod stroke;
mod texture;
mod twin;
mod winding;
use std::sync::Arc;
pub use stroke::{Faint, Stroke};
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
/// Búfer de ceros. El sistema entrega esa memoria ya limpia y cada hilo
/// estrena la de su banda. Rellenarla aquí la recorrería entera en uno solo.
pub fn zeroed<T: Copy + Default>(count: usize) -> Result<Vec<T>> {
    Vec::<T>::new()
        .try_reserve_exact(count)
        .map_err(|_| Limit)?;
    Ok(vec![T::default(); count])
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
/// Reparte elementos entre hilos, incluido el actual. Cada uno pide el
/// siguiente cuando termina, así que admite núcleos y trabajos desiguales.
pub(crate) fn share<I: Iterator + Send>(
    threads: usize,
    items: I,
    run: impl Fn(&mut dyn FnMut() -> Option<I::Item>) + Sync,
) {
    share_with(threads, None, items, run);
}

/// Recordar la primera cancelación, aunque la señal no sea permanente.
fn share_cancellable<I: Iterator + Send>(
    threads: usize,
    items: I,
    stop: &(dyn Fn() -> bool + Sync),
    run: impl Fn(&mut dyn FnMut() -> Option<I::Item>) + Sync,
) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let cancelled = AtomicBool::new(false);
    share(threads, items, |next| {
        run(&mut || {
            if cancelled.load(Relaxed) || stop() {
                cancelled.store(true, Relaxed);
                None
            } else {
                next()
            }
        });
    });
    if cancelled.into_inner() {
        Err(Cancelled)
    } else {
        Ok(())
    }
}
/// Puestos que un reparto comparte con otros trabajos.
pub trait Crew: Sync {
    /// Ejecuta `work` en cuanto haya un puesto libre. Deja de esperar si
    /// `left` indica que ya no queda nada.
    fn join(&self, left: &dyn Fn() -> bool, work: &mut dyn FnMut());
    /// Ya han pedido puesto todos los hilos del reparto.
    fn ready(&self);
    /// Quienes esperan deben volver a consultar `left`.
    fn done(&self);
}
/// Como `share`, pero los demás hilos piden puesto. El actual ya tiene el suyo.
pub(crate) fn share_with<I: Iterator + Send>(
    threads: usize,
    crew: Option<&dyn Crew>,
    items: I,
    run: impl Fn(&mut dyn FnMut() -> Option<I::Item>) + Sync,
) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let items = std::sync::Mutex::new(items);
    let left = AtomicBool::new(true);
    let work = || {
        run(&mut || {
            let item = items.lock().ok()?.next();
            if item.is_none() {
                left.store(false, Relaxed);
            }
            item
        })
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(|| match crew {
                Some(crew) => crew.join(&|| left.load(Relaxed), &mut || work()),
                None => work(),
            });
        }
        if let Some(crew) = crew {
            crew.ready();
        }
        work();
        if let Some(crew) = crew {
            crew.done();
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

/// Contorno aplanado que se repite a la misma escala. Se comprueba una
/// sola vez el margen de coordenadas para trasladarlo sin desbordamientos.
pub struct Outline {
    points: Box<[Point]>,
    starts: Box<[usize]>,
}
impl Outline {
    pub fn new(path: Path) -> Option<Self> {
        if !path.boxes.is_empty()
            || !path.deferred.is_empty()
            || !path.points.iter().flatten().all(|v| v.abs() <= 1e12)
        {
            return None;
        }
        Some(Self {
            points: path.points.into_boxed_slice(),
            starts: path.starts.into_boxed_slice(),
        })
    }
    pub fn bytes(&self) -> usize {
        size_of_val(&self.points[..]) + size_of_val(&self.starts[..])
    }
    /// Un fallo deja el trazado de destino intacto.
    pub fn append(&self, path: &mut Path, [x, y]: Point) -> bool {
        if !(x.abs() <= 1e12 && y.abs() <= 1e12)
            || path.starts.len() + self.starts.len() >= 4096
            || path.points.len() + self.points.len() >= 4_000_000
        {
            return false;
        }
        let offset = path.points.len();
        path.starts.extend(self.starts.iter().map(|&i| i + offset));
        path.points
            .extend(self.points.iter().map(|&[a, b]| [a + x, b + y]));
        true
    }
}

#[derive(Default, Clone, PartialEq)]
pub struct Path {
    points: Vec<Point>,
    starts: Vec<usize>,
    boxes: Vec<[f64; 4]>,
    // Los límites de una caja no conservan el sentido de su contorno.
    box_turns: Vec<i8>,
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
        self.box_turns.clear();
        self.box_axis = None;
        self.deferred.clear();
        self.mixed = false;
        self.points.clear();
        self.starts.clear();
    }
    pub fn current(&self) -> Result<Point> {
        self.points.last().copied().ok_or(Geometry)
    }
    /// Caja que lo contiene, o nada si está vacío.
    fn reach(&self) -> Option<[f64; 4]> {
        let mut out = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        let mut add = |[x, y]: Point| {
            out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
        };
        self.points.iter().copied().for_each(&mut add);
        // Una curva pendiente queda dentro de sus puntos de control.
        let controls = self.deferred.iter().flat_map(|(_, controls)| controls);
        controls.copied().for_each(&mut add);
        for &[l, t, r, b] in &self.boxes {
            match self.box_axis {
                Some([c, s]) => [[l, t], [r, t], [r, b], [l, b]]
                    .map(|[x, y]| [c * x - s * y, s * x + c * y])
                    .into_iter()
                    .for_each(&mut add),
                None => [[l, t], [r, b]].into_iter().for_each(&mut add),
            }
        }
        (out[0] <= out[2]).then_some(out)
    }
    pub fn contours(&self) -> impl Iterator<Item = &[Point]> {
        self.contours_in(0..self.starts.len())
    }
    fn contours_in(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = &[Point]> {
        range.map(|i| {
            let end = self.starts.get(i + 1).copied();
            &self.points[self.starts[i]..end.unwrap_or(self.points.len())]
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
    /// Solo para letras rellenas. La distancia a la cuerda en cada eje
    /// se acota por 3/4 de la segunda diferencia, menos de 0,0181 píxeles.
    /// Trazos y recortes conservan la tolerancia geométrica habitual.
    pub fn glyph_curve(&mut self, b: Point, c: Point, d: Point) -> Result<()> {
        let a = self.current()?;
        let points = [a, b, c, d];
        if points.iter().flatten().all(|v| v.abs() < 1e6) {
            let error = |i: usize| {
                (a[i] - 2. * b[i] + c[i])
                    .abs()
                    .max((b[i] - 2. * c[i] + d[i]).abs())
            };
            let bound = error(0).max(error(1));
            if bound < 256. {
                if bound <= 0.024 {
                    return self.push(d);
                }
                return self.divide(points, (bound / 0.024).sqrt().ceil() as usize);
            }
        }
        self.cubic(b, c, d)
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
        if bound <= FLAT {
            return self.push(d);
        }
        // Partir por la mitad redondea el número de lados a una potencia de dos.
        // Una curva larga que se dobla por igual en los dos extremos necesita
        // menos si se divide en partes iguales.
        if depth == 0
            && bound > EVEN
            && bound < 1e4
            && left.min(right) * 2. >= bound
            && (0..2).any(|i| (a[i] - b[i] - c[i] + d[i]).abs() >= bound)
            && [a, b, c, d].iter().flatten().all(|v| v.abs() < 1e8)
        {
            return self.divide([a, b, c, d], (bound / FLAT).sqrt().ceil() as usize);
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
    /// Divide la curva en `n` partes iguales. Las segundas diferencias de cada
    /// una son las de la curva entre `n²`.
    fn divide(&mut self, [a, b, c, d]: [Point; 4], n: usize) -> Result<()> {
        if self.points.len() + n > 4_000_000 {
            return Err(Limit);
        }
        let step = 1. / n as f64;
        let k = [0, 1].map(|i| {
            let (u, v) = (3. * (b[i] - a[i]), 3. * (c[i] - b[i]));
            [d[i] - a[i] - v, v - u, u]
        });
        self.points.extend((1..n as u32).map(|i| {
            let t = f64::from(i) * step;
            [0, 1].map(|i| ((k[i][0] * t + k[i][1]) * t + k[i][2]) * t + a[i])
        }));
        self.points.push(d);
        Ok(())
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
/// Segunda diferencia que admite una cuerda. La separa de la curva menos de
/// siete milésimas de píxel en cada eje.
const FLAT: f64 = 0.009;
/// Segunda diferencia de una curva con doce lados. Las letras quedan por debajo.
const EVEN: f64 = 144. * FLAT;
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
    fn sorted(&mut self, len: usize) -> &[(f64, i32)] {
        let edges = if len <= 2 {
            &mut self.first[..len]
        } else {
            &mut self.extra[..]
        };
        order(edges);
        edges
    }
    fn intersect_many(&mut self, row: &Row, odd: bool, spans: &mut Vec<Span>, len: usize) -> Row {
        let edges = self.sorted(len);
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

/// Ordena los cruces de una fila. Los de un texto o un trazo llegan casi en
/// orden y a cada uno le bastan unos pocos pasos. Los demás, como siempre.
fn order(edges: &mut [(f64, i32)]) {
    let mut left = 64 + 2 * edges.len();
    for i in 1..edges.len() {
        let edge = edges[i];
        let mut place = i;
        while place > 0 && edges[place - 1].0 > edge.0 {
            edges[place] = edges[place - 1];
            place -= 1;
        }
        edges[place] = edge;
        match left.checked_sub(i - place) {
            Some(rest) => left = rest,
            None => return edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0)),
        }
    }
}

/// Cobertura horizontal continua, con varias muestras verticales por píxel.
/// Forma cuya caja es menor que un píxel, reducida a su centro y su área.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dab {
    x: f64,
    row: u32,
    area: f32,
}
impl Dab {
    /// Una marca menor no puede cambiar ningún canal de la superficie opaca.
    pub const MIN_AREA: f64 = FAINT;

    /// `None` si queda fuera de la superficie o no puede cambiar ningún canal.
    pub fn new([x, y]: Point, area: f64, [width, height]: [usize; 2]) -> Option<Self> {
        let inside = x >= 0. && y >= 0. && x < width as f64 && y < height as f64;
        (inside && area >= Self::MIN_AREA).then(|| Self {
            x,
            row: y as u32,
            area: area.min(1.) as f32,
        })
    }
}
/// Área por debajo de la cual una marca opaca no varía media unidad en ningún
/// canal.
const FAINT: f64 = 0.00195;

pub struct Canvas {
    threads: usize,
    width: usize,
    height: usize,
    samples: usize,
    pixels: Vec<Color>,
    /// Una fila por píxel: todas sus subfilas son iguales. Una capa sin pintar
    /// todavía no tiene ninguna.
    flat: bool,
    runs: Option<Runs>,
    alpha: Option<Vec<u8>>,
    composite: Composite,
    clip: Clip,
    rows: Vec<Crossings>,
    edges: Vec<Span>,
    pending: Option<Ink>,
    active: std::ops::Range<usize>,
    /// Rellenos opacos que todavía no se han pintado.
    queue: queue::Queue,
    integrated: Vec<Ink>,
    limit: usize,
    /// Color inicial de una superficie opaca.
    paper: Color,
    /// El mismo dibujo sobre papel negro, para saber qué parte es opaca.
    twin: Option<Box<twin::Twin>>,
    /// Trabajo acumulado con opacidades por muestra.
    strain: usize,
    /// Recorte inicial, si fuera de él no se pinta nada.
    frame: Option<Clip>,
    /// Un relleno opaco ha cubierto ya todo `frame`.
    solid: bool,
}
impl Canvas {
    /// Muestras de una superficie de tamaño admitido.
    fn area(width: usize, height: usize, samples: usize, limit: usize) -> Result<usize> {
        let sides = 1..=16384;
        if !sides.contains(&width) || !sides.contains(&height) || !(1..=64).contains(&samples) {
            return Err(Limit);
        }
        let n = (width * height).checked_mul(samples);
        n.filter(|&n| n <= limit).ok_or(Limit)
    }
    pub fn new(width: usize, height: usize, samples: usize, limit: usize) -> Result<Self> {
        let n = Self::area(width, height, samples, limit / 3)?;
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
            pixels,
            runs,
            ..Self::bare(width, height, samples, limit)
        })
    }
    /// Superficie sin memoria para sus píxeles.
    fn bare(width: usize, height: usize, samples: usize, limit: usize) -> Self {
        Self {
            threads: 1,
            width,
            height,
            samples,
            pixels: Vec::new(),
            flat: false,
            runs: None,
            alpha: None,
            composite: Default::default(),
            clip: Clip::full(width, height * samples),
            edges: vec![],
            // Las texturas, los rectángulos y la cola por bandas no usan
            // el barrido de página completa.
            rows: Vec::new(),
            pending: None,
            active: 0..0,
            queue: Default::default(),
            integrated: Vec::new(),
            limit,
            paper: [255; 3],
            twin: None,
            strain: 0,
            frame: None,
            solid: false,
        }
    }
    pub fn set_threads(&mut self, n: usize) {
        self.both(|canvas| canvas.threads = n.clamp(1, 32));
    }
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    /// Subfilas de cada píxel.
    pub fn samples(&self) -> usize {
        self.samples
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
        self.clip.is_empty()
    }
    /// Caja de píxeles que toca el recorte, con los extremos derecho e inferior
    /// excluidos. Se incluyen las columnas y filas con cobertura parcial.
    pub fn clip_bounds(&self) -> Option<[usize; 4]> {
        let band = &self.clip.1;
        let (mut left, mut right) = (self.width, 0);
        for row in self.clip.distinct_rows() {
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
        self.both(|canvas| {
            if canvas.pending.is_some() {
                canvas.commit_background();
            }
        });
        self.snapshot_clip()
    }
    /// Copia lógica para guardar el estado gráfico sin cerrar el relleno en curso.
    pub fn snapshot_clip(&self) -> Clip {
        // El recorte usa copia en escritura. Guardarlo no cambia la cobertura
        // y no requiere redondear prematuramente el fondo pendiente.
        self.clip.clone()
    }
    pub fn restore_clip(&mut self, clip: Clip) -> Result<()> {
        self.both(|canvas| canvas.reopen(clip.clone()))
    }
    fn reopen(&mut self, clip: Clip) -> Result<()> {
        if clip.same(&self.clip) {
            return Ok(());
        }
        if clip.0.len() != self.height * self.samples {
            return Err(Geometry);
        }
        if self.pending.is_some() {
            self.commit_background();
        }
        self.clip = clip;
        Ok(())
    }
    fn crossings(&mut self, path: &Path) -> Result<()> {
        self.crossings_in(path, self.clip.1.clone())
    }
    fn crossings_in(&mut self, path: &Path, band: std::ops::Range<usize>) -> Result<()> {
        if self.rows.is_empty() {
            self.rows
                .resize_with(self.height * self.samples, Crossings::default);
        }
        self.active = batch::scan(
            path,
            self.samples,
            self.samples,
            self.height,
            &band,
            0,
            batch::CROSSINGS,
            &mut self.rows,
        )?;
        Ok(())
    }
    /// Relleno opaco de piezas pequeñas sin construir un trayecto. El
    /// llamador conserva la ruta general para recortes no rectangulares.
    pub fn fill_small_rect(&mut self, sides: [f64; 4], ink: Ink) -> bool {
        self.both(|canvas| canvas.fill_piece(sides, ink))
    }
    fn fill_piece(&mut self, [x, y, u, v]: [f64; 4], ink: Ink) -> bool {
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
        self.fill_ink_with_cancel(path, color, odd, &|| false)
    }
    /// Relleno con comprobación de cancelación entre franjas de trazados densos.
    pub fn fill_ink_with_cancel(
        &mut self,
        path: &Path,
        color: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        self.settle(path);
        self.strain(1 + path.points.len() / 32 + path.boxes.len() / 8);
        self.compose(
            |canvas| canvas.touched(path),
            |canvas| canvas.fill_with(path, color, odd, stop),
        )
    }
    fn fill_with(
        &mut self,
        path: &Path,
        color: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        if !self.simple() {
            if self.can_multiply() && self.postpone(path, rounded(color), odd) {
                return Ok(());
            }
            return self.fill_blended(path, color, odd, stop);
        }
        // Una trama densa tiene su propia ruta, si le sirve.
        let dense = path.points.len() >= density::DENSE;
        if !dense && self.postpone(path, rounded(color), odd) {
            return Ok(());
        }
        let plain = path.boxes.is_empty();
        if plain && path.covers(self.width, self.height) {
            self.drain();
            self.background(color);
            return Ok(());
        }
        if self.runs.is_none() || self.pending.is_some() {
            self.commit_background();
        }
        if plain && !odd && self.density(path, color, stop)? {
            return Ok(());
        }
        if dense && self.postpone(path, rounded(color), odd) {
            return Ok(());
        }
        self.drain();
        if plain && self.runs.is_some() && self.initial_strip(path, rounded(color)) {
            return Ok(());
        }
        let bands = match batch::fill_bands(path, self.samples, self.clip.1.clone()) {
            Ok(bands) => bands,
            Err(Limit) => return self.fill_winding(path, color, odd, stop),
            Err(e) => return Err(e),
        };
        let color = rounded(color);
        if bands.is_empty() {
            self.crossings(path)?;
            self.paint_crossings(color, odd, Self::paint_interval);
        } else {
            for band in bands {
                if stop() {
                    return Err(Cancelled);
                }
                self.crossings_in(path, band)?;
                self.paint_crossings(color, odd, Self::paint_interval);
                // Las reservas de una franja no se acumulan en las siguientes.
                for row in &mut self.rows[self.active.clone()] {
                    *row = Crossings::default();
                }
            }
        }
        Ok(())
    }
    /// Relleno que se mezcla con lo que hay, sin tocar el recorte ni las filas
    /// que el trazado no alcanza. Cada muestra se compone una sola vez.
    fn fill_blended(
        &mut self,
        path: &Path,
        ink: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let color = rounded(ink);
        // Un rectángulo puede conservar una capa con una fila por píxel.
        if self.flat && path.boxes.is_empty() && path.rectangle().is_some() {
            let clip = self.save_clip();
            self.clip(path, odd)?;
            let [r, g, b] = color;
            self.shade_lines(
                [0, 0, self.width, self.height],
                |_| (),
                |_, _| Some([r, g, b, 255]),
            );
            return self.restore_clip(clip);
        }
        let mut bands = match batch::fill_bands(path, self.samples, self.clip.1.clone()) {
            Ok(bands) => bands,
            Err(Limit) => return self.fill_winding(path, ink, odd, stop),
            Err(e) => return Err(e),
        };
        let c = &self.composite;
        let defer = self.runs.is_some()
            && self.is_settled()
            && self.alpha.is_none()
            && c.uniform_opacity()
            && c.opacity < 1.;
        if defer {
            self.drain();
        } else {
            self.flush();
        }
        let [left, _, right, _] = self.touched(path);
        let single = bands.is_empty();
        if single {
            bands.push(self.clip.1.clone());
        }
        for band in bands {
            if stop() {
                return Err(Cancelled);
            }
            self.crossings_in(path, band)?;
            if defer {
                self.paint_crossings(color, odd, Self::translucent_interval);
            } else {
                self.blend_crossings(color, odd, right - left);
            }
            if !single {
                for row in &mut self.rows[self.active.clone()] {
                    *row = Crossings::default();
                }
            }
        }
        Ok(())
    }
    /// Compone los cruces reunidos, en un trazado de `span` columnas.
    fn blend_crossings(&mut self, color: Color, odd: bool, span: usize) {
        const LINES: usize = 64;
        let active = self.active.clone();
        let (width, samples) = (self.width, self.samples);
        let threads = self.threads.min(active.len() * span / 131072).max(1);
        let area = active.start * width..active.end * width;
        let (clips, composite) = (&self.clip.0, &self.composite);
        let plain = composite.replacement(color, self.alpha.is_some());
        // En modo normal sin máscara toda la fila comparte la opacidad.
        // Solo los dos bordes necesitan calcular su cobertura.
        let uniform = composite.uniform_opacity();
        let mut covers = self
            .alpha
            .as_mut()
            .map(|alpha| alpha[area.clone()].chunks_mut(LINES * width));
        let parts = self.rows[active.clone()]
            .chunks_mut(LINES)
            .zip(self.pixels[area].chunks_mut(LINES * width))
            .map(|part| (part, covers.as_mut().and_then(Iterator::next)))
            .enumerate();
        share(threads, parts, |next| {
            let mut spans = Vec::new();
            while let Some((k, ((rows, pixels), mut cover))) = next() {
                let lines = rows.iter_mut().enumerate();
                for ((j, row), pixels) in lines.zip(pixels.chunks_exact_mut(width)) {
                    if row.len == 0 {
                        continue;
                    }
                    let line = active.start + k * LINES + j;
                    let (place, clip) = (line / samples * width, &clips[line]);
                    let mut cover = cover
                        .as_deref_mut()
                        .map(|cover| &mut cover[j * width..(j + 1) * width]);
                    let row = row.intersect_in(clip, odd, &mut spans);
                    for [l, r] in row.covered() {
                        let a = l as usize;
                        let b = (r.ceil() as usize).min(width);
                        // Lo opaco sustituye a lo que hubiera.
                        let inner = if plain.is_some() || uniform {
                            (l.ceil() as usize).min(b)..(r as usize).min(b)
                        } else {
                            b..b
                        };
                        let inner = inner.start..inner.end.max(inner.start);
                        if let Some((ink, opacity)) = plain {
                            pixels[inner.clone()].fill(ink);
                            if let Some(cover) = cover.as_deref_mut() {
                                cover[inner.clone()].fill(opacity);
                            }
                        } else if uniform {
                            let opacity = composite.opacity;
                            let dst = &mut pixels[inner.clone()];
                            if let Some(alpha) = cover.as_deref_mut() {
                                let alpha = &mut alpha[inner.clone()];
                                if alpha.iter().all(|&a| a == 255) {
                                    blend::uniform(dst, color, opacity);
                                } else if alpha.iter().all(|&a| a == 0) {
                                    dst.fill(color);
                                    alpha.fill(byte(opacity * 255.));
                                } else {
                                    for (pixel, a) in dst.iter_mut().zip(alpha) {
                                        let total = opacity + f32::from(*a) / 255. * (1. - opacity);
                                        if *a == 0 {
                                            *pixel = color;
                                        } else {
                                            for (d, s) in pixel.iter_mut().zip(color) {
                                                let v = f32::from(*d);
                                                *d = byte(v + (f32::from(s) - v) * opacity / total);
                                            }
                                        }
                                        *a = byte(total * 255.);
                                    }
                                }
                            } else {
                                blend::uniform(dst, color, opacity);
                            }
                        }
                        for i in (a..inner.start).chain(inner.end..b) {
                            let x = i as f64;
                            let weight = ((x + 1.).min(r) - x.max(l)) as f32;
                            let cover = cover.as_deref_mut().map(|cover| &mut cover[i]);
                            composite.write(&mut pixels[i], cover, place + i, color, weight);
                        }
                    }
                    if let Row::Many(buffer) = row {
                        spans = buffer
                    }
                }
            }
        });
    }
    fn paint_crossings(
        &mut self,
        color: Color,
        odd: bool,
        paint: impl Fn(&mut Self, usize, Span, Color),
    ) {
        let mut spans = Vec::new();
        for i in self.active.clone() {
            let line = &mut self.rows[i];
            let clip = &self.clip.0[i];
            let row = line.intersect_in(clip, odd, &mut spans);
            match row {
                Row::One([a, b]) => {
                    if a < b {
                        paint(self, i, [a, b], color);
                    }
                }
                Row::Many(_) => {
                    for span in row.covered() {
                        paint(self, i, span, color);
                    }
                    if let Row::Many(buffer) = row {
                        spans = buffer;
                    }
                }
            }
        }
    }
    /// Área por debajo de la cual `speck` no puede tocar píxeles ni
    /// cambiar el estado de una superficie ya materializada.
    pub fn speck_threshold(&self) -> f64 {
        if self.pending.is_none() && self.runs.is_none() && !self.flat && self.simple() {
            FAINT
        } else {
            0.
        }
    }
    /// Depositar tinta de una forma cuya caja es menor que un píxel.
    pub fn speck(&mut self, [x, y]: Point, area: f64, ink: Ink) {
        if x < 0. || y < 0. || x >= self.width as f64 || y >= self.height as f64 || area <= 0. {
            return;
        }
        let (u, v) = (x as usize, y as usize);
        self.strain(1);
        self.compose(
            |_| [u, v, u + 1, v + 1],
            |canvas| canvas.drop_ink([x, y], area, ink),
        );
    }
    fn drop_ink(&mut self, [x, y]: Point, area: f64, ink: Ink) {
        // En una superficie opaca ningún canal puede variar media unidad.
        // Mantener flush para conservar las transiciones de recorte diferido.
        self.flush();
        if self.simple() && area < FAINT {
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
    /// Deposita en orden muchas formas menores que un píxel del mismo color.
    /// Devuelve `false` si la superficie no es opaca.
    pub fn dabs(&mut self, lists: &[Vec<Dab>], ink: Ink) -> bool {
        self.both(|canvas| canvas.drop_dabs(lists, ink))
    }
    fn drop_dabs(&mut self, lists: &[Vec<Dab>], ink: Ink) -> bool {
        // Con menos marcas cuesta más despertar a los hilos.
        const FEW: usize = 1 << 14;
        if !self.simple() {
            return false;
        }
        let count: usize = lists.iter().map(Vec::len).sum();
        if count == 0 {
            return true;
        }
        self.flush();
        let color = rounded(ink);
        let (width, samples) = (self.width, self.samples);
        let threads = self.threads.min(count.div_ceil(FEW));
        let rows = self.height.div_ceil(threads);
        let bands = self.pixels.chunks_mut(rows * samples * width).enumerate();
        let (clip, composite) = (&self.clip.0, &self.composite);
        share(threads, bands, |next| {
            while let Some((band, pixels)) = next() {
                let lines = band * rows..(band + 1) * rows;
                for dab in lists.iter().flatten() {
                    let y = dab.row as usize;
                    if !lines.contains(&y) {
                        continue;
                    }
                    for i in y * samples..(y + 1) * samples {
                        let mut spans = clip[i].spans().iter();
                        if spans.any(|&[a, b]| dab.x >= a && dab.x < b) {
                            let at = (i - lines.start * samples) * width + dab.x as usize;
                            composite.write(&mut pixels[at], None, 0, color, dab.area);
                        }
                    }
                }
            }
        });
        true
    }
    fn integrate(&mut self) -> Result<()> {
        self.drain();
        // Una lista de rellenos vacía conserva el fondo blanco inicial.
        let blank = self.runs.as_ref().is_some_and(Runs::is_empty);
        let paper = self.paper.map(f32::from);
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
        self.integrated = vec![[0.; 3]; n];
        let (width, samples, pixels) = (self.width, self.samples, &self.pixels);
        bands(self.threads, width, &mut self.integrated, |first, band| {
            if blank {
                return band.fill(paper);
            }
            if samples == 4 {
                // Sumar los cuatro canales homólogos antes de convertirlos.
                // La división por cuatro es exacta también en coma flotante.
                let rows = pixels[first * 4 * width..].chunks_exact(4 * width);
                for (target, rows) in band.chunks_exact_mut(width).zip(rows) {
                    let line = |j| rows[j * width..][..width].as_flattened();
                    let (a, b, c, d) = (line(0), line(1), line(2), line(3));
                    for (i, dst) in target.as_flattened_mut().iter_mut().enumerate() {
                        let sum =
                            u16::from(a[i]) + u16::from(b[i]) + u16::from(c[i]) + u16::from(d[i]);
                        *dst = f32::from(sum) * 0.25;
                    }
                }
                return;
            }
            let rows = pixels[first * samples * width..].chunks_exact(samples * width);
            for (target, rows) in band.chunks_exact_mut(width).zip(rows) {
                for row in rows.chunks_exact(width) {
                    for (dest, src) in target.iter_mut().zip(row) {
                        for k in 0..3 {
                            dest[k] += src[k] as f32 / samples as f32
                        }
                    }
                }
            }
        });
        Ok(())
    }
    fn flush_pending(&mut self) {
        self.materialize();
        self.expand();
        if let Some(color) = self.pending.take() {
            let (width, band) = (self.width, self.clip.1.clone());
            let rows = self.pixels[band.start * width..band.end * width].chunks_exact_mut(width);
            for (i, (p, r)) in band.zip(rows.zip(self.clip.visible())) {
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
            let (width, stride) = (self.width, self.width * self.samples);
            let integrated = &self.integrated;
            bands(self.threads, stride, &mut self.pixels, |first, band| {
                let rows = integrated[first * width..].chunks_exact(width);
                for (target, colors) in band.chunks_exact_mut(stride).zip(rows) {
                    let (row, rest) = target.split_at_mut(width);
                    for (dst, src) in row.iter_mut().zip(colors) {
                        *dst = rounded(*src)
                    }
                    for copy in rest.chunks_exact_mut(width) {
                        copy.copy_from_slice(row)
                    }
                }
            });
            self.integrated.clear()
        }
    }
    fn final_band(&self) -> Option<(usize, usize)> {
        let runs = self.runs.as_ref()?;
        if self.pending.is_some() || self.twin.is_some() || self.alpha.is_some() {
            return None;
        }
        let (rows, work) = self.queue.final_band(self.width, self.height)?;
        // El espacio de las cuatro subfilas por banda sale del reservado
        // para las muestras completas, descontando la salida RGB.
        let jobs = runs
            .split(self.width, self.height)
            .1
            .max(work / 16384)
            .min(self.height * 3 / (4 * rows))
            .min(16);
        (jobs > 0).then_some((rows, jobs))
    }
    /// Hilos que puede aprovechar `finish`.
    pub fn finish_lanes(&mut self) -> usize {
        if let Some((_, jobs)) = self.final_band() {
            return jobs;
        }
        self.drain();
        match &self.runs {
            Some(runs) if self.pending.is_none() => runs.split(self.width, self.height).1,
            None if !self.flat && self.samples == 4 && self.pixels.len() >= 1 << 20 => {
                (self.width * self.height / 65536).min(self.height)
            }
            _ => 1,
        }
    }
    pub fn finish(self) -> Vec<Color> {
        self.finish_into(Vec::new())
    }
    /// Puede reutilizar el almacenamiento de una imagen RGB ya expulsada.
    /// El contenido anterior se sustituye por completo.
    pub fn finish_into(mut self, recycled: Vec<Color>) -> Vec<Color> {
        if recycled.len() == self.width * self.height
            && self.pending.is_none()
            && self.runs.is_some()
        {
            self.pixels = recycled;
        } else {
            drop(recycled);
        }
        if let Some((rows, jobs)) = self.final_band() {
            let runs = self.runs.take().unwrap();
            return runs.finish_queue(
                self.pixels,
                &self.queue,
                self.width,
                self.height,
                rows,
                jobs.min(self.threads),
            );
        }
        self.drain();
        // Sobre papel blanco ya está lo que se ve.
        self.twin = None;
        self.lay_on_paper();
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
        let width = self.width;
        if !self.integrated.is_empty() {
            self.pixels.truncate(width * self.height);
            let integrated = &self.integrated;
            bands(self.threads, width, &mut self.pixels, |first, band| {
                for (dst, &ink) in band.iter_mut().zip(&integrated[first * width..]) {
                    *dst = rounded(ink);
                }
            });
            return self.pixels;
        }
        if self.samples == 4 && self.threads > 1 && self.pixels.len() >= 1 << 20 {
            let mut out = vec![[0; 3]; width * self.height];
            let pixels = &self.pixels;
            bands(self.threads, width, &mut out, |first, band| {
                let rows = pixels[4 * first * width..].chunks_exact(4 * width);
                for (target, rows) in band.chunks_exact_mut(width).zip(rows) {
                    let row = |i: usize| rows[i * width..][..width].as_flattened();
                    runs::reduce(target.as_flattened_mut(), row(0), row(1), row(2), row(3));
                }
            });
            return out;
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
    reveal(acc, base, [a, b], ink, samples);
}
#[inline(always)]
fn reveal(acc: &mut [Ink], base: &[Color], [a, b]: [usize; 2], ink: Ink, samples: usize) {
    if a >= b {
        return;
    }
    // Con cuatro muestras el compilador evita las divisiones.
    if samples == 4 {
        add(acc, base, [a, b], ink, 4);
    } else {
        add(acc, base, [a, b], ink, samples);
    }
}
#[inline(always)]
fn add(acc: &mut [Ink], base: &[Color], [a, b]: [usize; 2], ink: Ink, samples: usize) {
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
    let channel = |d: u8, s: u8| {
        let v = f64::from(d);
        (v + (f64::from(s) - v) * a + half) as u8
    };
    // En tinta y papel neutros el redondeo de los tres canales coincide.
    if c == [c[0]; 3] && *p == [p[0]; 3] {
        *p = [channel(p[0], c[0]); 3];
    } else {
        for i in 0..3 {
            p[i] = channel(p[i], c[i]);
        }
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
    if end - start >= 16 && c == [c[0]; 3] {
        p[start..end].as_flattened_mut().fill(c[0]);
    } else {
        p[start..end].fill(c);
    }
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
        for radius in [0.009, 0.036, 0.144, 0.3] {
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
    fn long_curves_need_fewer_sides_with_the_same_error() {
        let circle = |r: f64| [[r, 0.], [r, r * 0.55228], [r * 0.55228, r], [0., r]];
        let bent = |r: f64| [[0., 0.], [r, 0.03], [-r, 0.7 * r], [21., 17.]];
        for (n, points) in [30., 46., 470., 800., 9000.]
            .into_iter()
            .flat_map(|r| [circle(r), bent(r)])
            .enumerate()
        {
            let [a, b, c, d] = points.map(|p| [p[0] + 9e3, p[1] - 4.75]);
            let mut path = Path::default();
            path.begin(a).unwrap();
            path.cubic(b, c, d).unwrap();
            let sides = path.points.len() - 1;
            assert_eq!(path.points[sides], d);
            let mut halves = Path::default();
            halves.begin(a).unwrap();
            // Desde el primer nivel vuelve a la división por mitades.
            halves.flatten(a, b, c, d, 1).unwrap();
            if n % 2 == 1 {
                // Se dobla en los dos sentidos y su centro es casi recto.
                assert_eq!(path.points, halves.points);
                continue;
            }
            assert!(sides < halves.points.len());
            // Cada cuerda se separa lo previsto de su parte de la curva.
            let at = |t: f64, i: usize| {
                let u = 1. - t;
                a[i] * u * u * u + 3. * (b[i] * u * u * t + c[i] * u * t * t) + d[i] * t * t * t
            };
            for (k, ends) in path.points.windows(2).enumerate() {
                for step in 0..=8 {
                    let f = f64::from(step) / 8.;
                    let t = (k as f64 + f) / sides as f64;
                    for i in [0, 1] {
                        let chord = ends[0][i] + (ends[1][i] - ends[0][i]) * f;
                        assert!((chord - at(t, i)).abs() < 0.75 * FLAT + 1e-9);
                    }
                }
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
