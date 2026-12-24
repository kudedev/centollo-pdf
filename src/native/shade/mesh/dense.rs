//! Rejillas de vértices de 16 bits y color de 8 con tantas caras como píxeles.
//!
//! Se avanza por bloques de caras vecinas, que casi siempre alcanzan los
//! mismos pocos centros de píxel. Las posiciones van en coma fija y las
//! aristas se evalúan respecto al centro: dos caras contiguas obtienen valores
//! opuestos exactos en la arista común, así que no dejan huecos. Cada píxel
//! guarda solo el número de la última cara que lo cubre: los hilos pueden
//! recorrer las filas en cualquier orden, incluso según se descomprimen, y el
//! color se calcula al final, una vez por píxel.
use super::*;
use std::sync::{Mutex, atomic::AtomicU32};

/// Bytes por vértice.
const VERTEX: usize = 7;
/// Bytes de una rejilla desde los que compensa.
pub(super) const DENSE: usize = 1 << 20;
/// Caras de un bloque.
const LANES: usize = 8;
/// Filas que toma un hilo cada vez.
const ROWS: usize = 32;
/// Bits de fracción de una posición.
const FRACTION: u32 = 16;
const ONE: i32 = 1 << FRACTION;
/// Muestras que se comprueban antes de descontarlas del total.
const CHARGE: u64 = 1 << 20;

type Ints = [i32; LANES];
type Shorts = [i16; LANES];

/// Una fila de vértices. Los centros de píxel están en los enteros.
struct Row {
    place: [Vec<i32>; 2],
    /// Primer centro a la derecha de cada vértice y último a su izquierda.
    low: [Vec<i16>; 2],
    high: [Vec<i16>; 2],
}
impl Row {
    /// Con sitio para leer un bloque entero desde cualquier cara.
    fn new(n: usize) -> Self {
        let n = n + LANES + 1;
        Self {
            place: [vec![0; n], vec![0; n]],
            low: [vec![0; n], vec![0; n]],
            high: [vec![0; n], vec![0; n]],
        }
    }
}
/// Coma fija de una coordenada del vértice que empieza por `word`.
#[inline(always)]
fn fixed([a, b, c]: [f64; 3], word: u32) -> i32 {
    // Al sumarlo, los bits bajos de la mantisa son el entero más próximo.
    const ROUND: f64 = (3u64 << 51) as f64;
    let (x, y) = ((word >> 16) as i32, (word & 0xffff) as i32);
    let at = a * f64::from(x) + b * f64::from(y) + c;
    (at + ROUND).to_bits() as i32
}
#[inline(always)]
fn load<T: Copy>(values: &[T], at: usize) -> [T; LANES] {
    *values[at..].first_chunk().unwrap()
}

pub(super) struct Grid {
    /// Vértices de cada fila.
    columns: usize,
    size: [usize; 2],
    /// Triángulo que se ve en cada píxel, desde uno.
    cells: Vec<AtomicU32>,
    budget: AtomicU64,
    /// Posición en coma fija por unidad de cada coordenada, y origen.
    linear: [[f64; 3]; 2],
    /// Color por unidad de cada componente, y origen.
    tones: [[f32; 2]; 3],
}
impl Grid {
    pub(super) fn new(map: &Mapping, columns: usize, [w, h]: [usize; 2]) -> Option<Self> {
        if !(2..=65536).contains(&columns) {
            return None;
        }
        let [x0, x1, y0, y1, colors @ ..] = map.decode;
        let [a, b, c, d, e, f] = map.matrix.0;
        let (dx, dy) = ((x1 - x0) / 65535., (y1 - y0) / 65535.);
        let linear = [
            [a * dx, c * dy, a * x0 + c * y0 + e - 0.5],
            [b * dx, d * dy, b * x0 + d * y0 + f - 0.5],
        ];
        // La distancia entre un vértice y una muestra también cabe en 32 bits.
        let far = linear.map(|[a, b, c]| (a.abs() + b.abs()) * 65535. + c.abs());
        if !far.iter().all(|far| far + w.max(h) as f64 <= 32000.) {
            return None;
        }
        let [r0, r1, g0, g1, b0, b1] = colors;
        let tones = [[r0, r1], [g0, g1], [b0, b1]];
        Some(Self {
            columns,
            size: [w, h],
            cells: std::iter::repeat_with(AtomicU32::default)
                .take(w * h)
                .collect(),
            budget: AtomicU64::new(BUDGET),
            linear: linear.map(|v| v.map(|v| v * f64::from(ONE))),
            tones: tones.map(|[from, to]| [(to - from) as f32, 255. * from as f32]),
        })
    }
    pub(super) fn stride(&self) -> usize {
        self.columns * VERTEX
    }
    fn place(&self, bytes: &[u8], out: &mut Row) {
        let (vertices, _) = bytes.as_chunks::<VERTEX>();
        for (block, part) in vertices.chunks(LANES).enumerate() {
            let mut raw = [0u32; LANES];
            for (raw, v) in raw.iter_mut().zip(part) {
                *raw = u32::from_be_bytes([v[0], v[1], v[2], v[3]]);
            }
            let from = block * LANES;
            for axis in 0..2 {
                let line = self.linear[axis];
                let place: Ints = std::array::from_fn(|i| fixed(line, raw[i]));
                let low: Shorts = place.map(|v| ((v + ONE - 1) >> FRACTION) as i16);
                let high: Shorts = place.map(|v| (v >> FRACTION) as i16);
                out.place[axis][from..from + LANES].copy_from_slice(&place);
                out.low[axis][from..from + LANES].copy_from_slice(&low);
                out.high[axis][from..from + LANES].copy_from_slice(&high);
            }
        }
    }
    fn charge(&self, work: &mut u64, stop: &(dyn Fn() -> bool + Sync)) -> Result<()> {
        if stop() {
            return Err(Error::Cancelled);
        }
        let done = std::mem::take(work);
        self.budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(done)
            })
            .map(|_| ())
            .map_err(|_| Error::Limit("triángulos"))
    }
    /// Pinta las caras entre filas completas consecutivas.
    pub(super) fn rows(
        &self,
        first: usize,
        bytes: &[u8],
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let n = self.columns;
        let mut above = Row::new(n);
        let mut below = Row::new(n);
        let mut lines = bytes.chunks_exact(self.stride());
        let Some(top) = lines.next() else {
            return Ok(());
        };
        // Los números de triángulo ocupan 32 bits.
        if (first + bytes.len() / self.stride()) as u64 * n as u64 >= 1 << 31 {
            return Err(Error::Limit("triángulos"));
        }
        self.place(top, &mut above);
        let mut work = 0;
        for (i, line) in lines.enumerate() {
            self.place(line, &mut below);
            self.charge(&mut work, stop)?;
            let faces = (first + i) * (n - 1);
            for k in (0..n - 1).step_by(LANES) {
                self.block([&above, &below], (k, faces), &mut work, stop)?;
            }
            std::mem::swap(&mut above, &mut below);
        }
        self.charge(&mut work, stop)
    }
    /// Un bloque de caras desde la columna `k`.
    #[inline(always)]
    fn block(
        &self,
        rows: [&Row; 2],
        (k, faces): (usize, usize),
        work: &mut u64,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let count = LANES.min(self.columns - 1 - k);
        let mut from = [[0i16; LANES]; 2];
        let mut to = [[0i16; LANES]; 2];
        let mut span = [0i16; 2];
        for axis in 0..2 {
            let limit = self.size[axis] as i16 - 1;
            let [a, b, c, d] = [(0, 0), (0, 1), (1, 0), (1, 1)]
                .map(|(row, next)| load(&rows[row].low[axis], k + next));
            let [e, f, g, h] = [(0, 0), (0, 1), (1, 0), (1, 1)]
                .map(|(row, next)| load(&rows[row].high[axis], k + next));
            for j in 0..LANES {
                from[axis][j] = a[j].min(b[j]).min(c[j].min(d[j])).max(0);
                to[axis][j] = e[j].max(f[j]).max(g[j].max(h[j])).min(limit);
            }
            // Más allá de la última cara no hay nada.
            to[axis][count..].fill(-1);
            for j in 0..LANES {
                span[axis] = span[axis].max(to[axis][j] - from[axis][j] + 1);
            }
        }
        if span[0] <= 0 || span[1] <= 0 {
            return Ok(());
        }
        let corner =
            |row: usize, next: usize| [0, 1].map(|axis| load(&rows[row].place[axis], k + next));
        let corners = [corner(0, 0), corner(0, 1), corner(1, 0), corner(1, 1)];
        for dy in 0..span[1] {
            *work += span[0] as u64 * LANES as u64;
            if *work >= CHARGE {
                self.charge(work, stop)?;
            }
            for dx in 0..span[0] {
                let center: [Ints; 2] = [(0, dx), (1, dy)].map(|(axis, step)| {
                    std::array::from_fn(|j| {
                        (i32::from(from[axis][j]) + i32::from(step)) << FRACTION
                    })
                });
                let (marks, _) = sample(&corners, &center);
                // Fuera de la caja de su cara, una muestra no cuenta.
                let marks: [u8; LANES] = std::array::from_fn(|j| {
                    let past = (to[0][j] - from[0][j] - dx) | (to[1][j] - from[1][j] - dy);
                    (marks[j] & !(i32::from(past) >> 15)) as u8
                });
                let mut hits = u64::from_le_bytes(marks);
                while hits != 0 {
                    let j = hits.trailing_zeros() as usize / 8;
                    let mark = hits >> (j * 8) & 3;
                    hits &= !(3 << (j * 8));
                    let cell =
                        (from[1][j] + dy) as usize * self.size[0] + (from[0][j] + dx) as usize;
                    // El segundo triángulo queda encima del primero.
                    let second = mark >> 1;
                    let order = ((faces + k + j) * 2) as u32 + second as u32 + 1;
                    let cell = &self.cells[cell];
                    if cell.load(Ordering::Relaxed) < order {
                        cell.fetch_max(order, Ordering::Relaxed);
                    }
                }
            }
        }
        Ok(())
    }
    /// Color de un triángulo en el centro de un píxel que cubre.
    fn shade(&self, order: u32, [x, y]: [usize; 2], source: &mut Source) -> Option<[u8; 4]> {
        let order = order as usize - 1;
        let (face, second) = (order / 2, order % 2 == 1);
        let at = face / (self.columns - 1) * self.columns + face % (self.columns - 1);
        let n = self.columns;
        let mut raw = [[0; VERTEX]; 4];
        for (raw, at) in raw.iter_mut().zip([at, at + 1, at + n, at + n + 1]) {
            *raw = source.vertex(at)?;
        }
        let center = [x, y].map(|v| [(v as i32) << FRACTION; LANES]);
        let corners = raw.map(|v| {
            let word = u32::from_be_bytes([v[0], v[1], v[2], v[3]]);
            self.linear.map(|line| [fixed(line, word); LANES])
        });
        let (_, edges) = sample(&corners, &center);
        let e = edges.map(|e| e[0]);
        let [a, b, c, d] = &raw;
        Some(if second {
            self.color([(d, -e[4]), (b, e[2]), (c, e[1])])
        } else {
            self.color([(a, e[4]), (b, e[3]), (c, e[0])])
        })
    }
    /// Interpola el color con pesos sin normalizar.
    #[inline(always)]
    fn color(&self, corners: [(&[u8; VERTEX], f32); 3]) -> [u8; 4] {
        let unit = 1. / corners.iter().map(|c| c.1).sum::<f32>();
        let mut mix = [0f32; 4];
        for (raw, weight) in corners {
            let raw = [raw[4], raw[5], raw[6], 0].map(f32::from);
            for (mix, raw) in mix.iter_mut().zip(raw) {
                *mix += raw * weight;
            }
        }
        let mut out = [255; 4];
        for k in 0..3 {
            let [scale, base] = self.tones[k];
            out[k] = (mix[k] * unit * scale + base + 0.5) as u8;
        }
        out
    }
    /// Reparte entre los hilos una rejilla ya descomprimida.
    pub(super) fn draw(
        &self,
        bytes: &[u8],
        workers: usize,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let stride = self.stride();
        let pairs = (bytes.len() / stride).saturating_sub(1);
        // De atrás adelante, lo que queda debajo no llega a calcular su color.
        let parts = pairs.div_ceil(ROWS);
        self.share(workers.min(parts), parts, &|i| {
            let from = (parts - 1 - i) * ROWS;
            let to = (from + ROWS).min(pairs) + 1;
            self.rows(from, &bytes[from * stride..to * stride], stop)
        })
    }
    fn share(
        &self,
        workers: usize,
        count: usize,
        run: &(dyn Fn(usize) -> Result<()> + Sync),
    ) -> Result<()> {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || -> Result<()> {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= count {
                    return Ok(());
                }
                if let Err(e) = run(i) {
                    next.store(count, Ordering::Relaxed);
                    return Err(e);
                }
            }
        };
        std::thread::scope(|scope| {
            let mut jobs = Vec::new();
            for _ in 1..workers {
                jobs.push(std::thread::Builder::new().spawn_scoped(scope, work)?);
            }
            let mut result = work();
            for job in jobs {
                result = result.and(job.join().map_err(|_| Error::Render)?);
            }
            result
        })
    }
    /// Colorea la superficie con los vértices, en tramos contiguos.
    pub(super) fn finish(
        &self,
        parts: &[(usize, &[u8])],
        out: &mut [[u8; 4]],
        workers: usize,
    ) -> Result<()> {
        let w = self.size[0];
        let bands = Mutex::new(out.chunks_mut(w * 16).enumerate());
        self.share(workers, workers, &|_| {
            let mut source = Source { parts, last: 0 };
            loop {
                let next = bands.lock().map_err(|_| Error::Render)?.next();
                let Some((band, out)) = next else {
                    return Ok(());
                };
                let top = band * 16;
                let cells = self.cells[top * w..].chunks(w);
                for (y, (out, cells)) in out.chunks_mut(w).zip(cells).enumerate() {
                    for (x, (out, cell)) in out.iter_mut().zip(cells).enumerate() {
                        let order = cell.load(Ordering::Relaxed);
                        if order != 0 {
                            let color = self.shade(order, [x, top + y], &mut source);
                            *out = color.ok_or(Error::Render)?;
                        }
                    }
                }
            }
        })
    }
}

/// Vértices repartidos en tramos contiguos y ordenados.
struct Source<'a> {
    parts: &'a [(usize, &'a [u8])],
    last: usize,
}
impl Source<'_> {
    #[inline]
    fn vertex(&mut self, index: usize) -> Option<[u8; VERTEX]> {
        let mut out = [0; VERTEX];
        self.read(index * VERTEX, &mut out)?;
        Some(out)
    }
    #[inline]
    fn read(&mut self, at: usize, out: &mut [u8]) -> Option<()> {
        let (start, bytes) = self.parts.get(self.last)?;
        let near = at.checked_sub(*start).and_then(|at| bytes.get(at..));
        if let Some(bytes) = near.and_then(|b| b.get(..out.len())) {
            out.copy_from_slice(bytes);
            return Some(());
        }
        let mut done = 0;
        while done < out.len() {
            let at = at + done;
            let next = self.parts.partition_point(|(start, _)| *start <= at);
            self.last = next.checked_sub(1)?;
            let (start, bytes) = self.parts[self.last];
            let bytes = bytes.get(at - start..).filter(|b| !b.is_empty())?;
            let count = bytes.len().min(out.len() - done);
            out[done..done + count].copy_from_slice(&bytes[..count]);
            done += count;
        }
        Some(())
    }
}

/// Rejilla que llega en tramos de cualquier tamaño y en cualquier orden.
#[cfg(feature = "flate")]
pub(super) struct Tiled {
    grid: Grid,
    parts: Mutex<Vec<(usize, Vec<u8>)>>,
    pub(super) failure: Mutex<Option<Error>>,
}
#[cfg(feature = "flate")]
impl Tiled {
    pub(super) fn new(grid: Grid) -> Self {
        Self {
            grid,
            parts: Mutex::default(),
            failure: Mutex::default(),
        }
    }
    /// Filas completas de un tramo.
    fn whole(&self, offset: usize, len: usize) -> std::ops::Range<usize> {
        let stride = self.grid.stride();
        offset.div_ceil(stride)..(offset + len) / stride
    }
    pub(super) fn part(
        &self,
        offset: usize,
        bytes: &[u8],
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Option<()> {
        let stride = self.grid.stride();
        let rows = self.whole(offset, bytes.len());
        if rows.len() > 1 {
            let range = rows.start * stride - offset..rows.end * stride - offset;
            if let Err(e) = self.grid.rows(rows.start, &bytes[range], stop) {
                *self.failure.lock().ok()? = Some(e);
                return None;
            }
        }
        let bytes = bytes.to_vec();
        self.parts.lock().ok()?.push((offset, bytes));
        Some(())
    }
    /// Pinta lo que quedó entre los tramos y los colores. Devuelve los bytes
    /// recibidos.
    pub(super) fn finish(
        mut self,
        out: &mut [[u8; 4]],
        workers: usize,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<usize> {
        let mut parts = std::mem::take(self.parts.get_mut().map_err(|_| Error::Render)?);
        parts.sort_unstable_by_key(|part| part.0);
        let parts: Vec<(usize, &[u8])> = parts.iter().map(|(at, b)| (*at, &b[..])).collect();
        let mut total = 0;
        let mut seams = Vec::new();
        // Última fila que ya está unida con las anteriores.
        let mut row = 0;
        for &(offset, bytes) in &parts {
            if offset != total {
                return Err(Error::Render);
            }
            total += bytes.len();
            let rows = self.whole(offset, bytes.len());
            if rows.len() > 1 {
                seams.push((row, rows.start));
                row = rows.end - 1;
            }
        }
        let stride = self.grid.stride();
        if total < 2 * stride || !total.is_multiple_of(stride) {
            return Err(Error::Pdf("rejilla de malla"));
        }
        seams.push((row, total / stride - 1));
        seams.retain(|(from, to)| from < to);
        let count = seams.len();
        self.grid.share(workers.min(count), count, &|i| {
            let (from, to) = seams[i];
            let mut bytes = vec![0; (to - from + 1) * stride];
            Source {
                parts: &parts,
                last: 0,
            }
            .read(from * stride, &mut bytes)
            .ok_or(Error::Render)?;
            self.grid.rows(from, &bytes, stop)
        })?;
        self.grid.finish(&parts, out, workers)?;
        Ok(total)
    }
}

type Floats = [f32; LANES];
/// Vector de cada muestra a un vértice.
#[inline(always)]
fn near(corner: &[Ints; 2], center: &[Ints; 2]) -> [Floats; 2] {
    [0, 1].map(|axis| std::array::from_fn(|j| (corner[axis][j] - center[axis][j]) as f32))
}
#[inline(always)]
fn cross(p: &[Floats; 2], q: &[Floats; 2]) -> Floats {
    std::array::from_fn(|j| p[0][j] * q[1][j] - p[1][j] * q[0][j])
}
/// Triángulos de cada cara, `012` y `132`, que cubren una muestra: el bit 0
/// para el primero y el 1 para el segundo. Devuelve también las aristas
/// `01`, `13`, `32`, `20` y `12`: cada una pesa el vértice opuesto.
#[inline(always)]
fn sample(corners: &[[Ints; 2]; 4], center: &[Ints; 2]) -> (Ints, [Floats; 5]) {
    let a = near(&corners[0], center);
    let b = near(&corners[1], center);
    let c = near(&corners[2], center);
    let d = near(&corners[3], center);
    let ab = cross(&a, &b);
    let bd = cross(&b, &d);
    let dc = cross(&d, &c);
    let ca = cross(&c, &a);
    let bc = cross(&b, &c);
    // Los signos, en enteros: cualquier giro vale, con los bordes dentro. Los
    // ceros quedan positivos en los dos sentidos y sin área no se pinta.
    let left = |v: f32| (v + 0.).to_bits() as i32;
    let right = |v: f32| (0. - v).to_bits() as i32;
    let hits = std::array::from_fn(|j| {
        let one = left(ab[j]) | left(ca[j]) | left(bc[j]);
        let back = right(ab[j]) | right(ca[j]) | right(bc[j]);
        let two = left(bd[j]) | left(dc[j]) | right(bc[j]);
        let turn = right(bd[j]) | right(dc[j]) | left(bc[j]);
        let area = |v: i32| v | v.wrapping_neg();
        let one = !(one & back) & area(one);
        let two = !(two & turn) & area(two);
        (one >> 31 & 1) | (two >> 31 & 2)
    });
    (hits, [ab, bd, dc, ca, bc])
}
