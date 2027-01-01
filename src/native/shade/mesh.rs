//! Mallas libres (4) y regulares (5). Los lotes de filas de entrada
//! conservan su orden de composición incluso en una malla plegada.
use super::*;
use centollo_raster::byte64;
mod dense;
mod patches;
use std::sync::atomic::{AtomicU64, Ordering};

/// Valor interpolado que guarda cada píxel de una malla.
pub(super) trait Sample<const N: usize>: Copy + Send + Sync {
    const EMPTY: Self;
    fn new(value: [f64; N]) -> Self;
    fn painted(&self) -> bool;
}
impl Sample<3> for [u8; 4] {
    const EMPTY: Self = [0; 4];
    #[inline]
    fn new([r, g, b]: [f64; 3]) -> Self {
        [byte64(r), byte64(g), byte64(b), 255]
    }
    fn painted(&self) -> bool {
        self[3] != 0
    }
}
impl<const N: usize> Sample<N> for [f32; N] {
    const EMPTY: Self = [f32::NAN; N];
    #[inline]
    fn new(value: [f64; N]) -> Self {
        value.map(|v| v as f32)
    }
    fn painted(&self) -> bool {
        !self[0].is_nan()
    }
}

#[derive(Clone, Copy)]
struct Vertex<const N: usize> {
    p: Point,
    c: [f64; N],
}
impl<const N: usize> Default for Vertex<N> {
    fn default() -> Self {
        Self {
            p: [0.; 2],
            c: [0.; N],
        }
    }
}
/// Disposición de los datos de cada vértice.
trait Layout<const N: usize>: Sync {
    fn stride(&self) -> usize;
    fn position(&self, raw: &[u8]) -> Point {
        self.vertex(raw).1.p
    }
    fn components(&self, raw: &[u8]) -> [f64; N] {
        self.vertex(raw).1.c
    }
    /// Indicador de arista, si la malla lo lleva, y vértice.
    fn vertex(&self, bytes: &[u8]) -> (u8, Vertex<N>);
}
/// Coordenadas de 16 bits y tres componentes de 8.
struct Mapping {
    matrix: Matrix,
    decode: [f64; 10],
}
impl Layout<3> for Mapping {
    #[inline]
    fn position(&self, raw: &[u8]) -> Point {
        self.point(*raw.first_chunk().unwrap())
    }
    #[inline]
    fn components(&self, raw: &[u8]) -> [f64; 3] {
        self.color(*raw[4..].first_chunk().unwrap())
    }

    #[inline]
    fn stride(&self) -> usize {
        7
    }
    #[inline]
    fn vertex(&self, bytes: &[u8]) -> (u8, Vertex<3>) {
        (0, self.decode(*bytes.first_chunk().unwrap()))
    }
}
/// La misma disposición precedida de un indicador de 2, 4 u 8 bits.
struct Flagged(Mapping, usize);
impl Layout<3> for Flagged {
    #[inline]
    fn stride(&self) -> usize {
        8
    }
    #[inline]
    fn vertex(&self, bytes: &[u8]) -> (u8, Vertex<3>) {
        let word = u64::from_be_bytes(*bytes.first_chunk().unwrap());
        let flag = (word >> (64 - self.1)) as u8;
        let data = (word << self.1).to_be_bytes();
        (flag, self.0.decode(*data.first_chunk().unwrap()))
    }
}
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}
impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<u32> {
        let end = self.at + count;
        let bytes = self.data.get(self.at / 8..end.div_ceil(8))?;
        let word = bytes.iter().fold(0, |w, &b| w << 8 | u64::from(b));
        let value = word >> (bytes.len() * 8 - self.at % 8 - count);
        self.at = end;
        Some((value & ((1 << count) - 1)) as u32)
    }
}
/// Cualquier precisión y hasta N componentes.
struct General<const N: usize> {
    matrix: Matrix,
    flag: usize,
    coordinate: usize,
    component: usize,
    axes: [[f64; 2]; 2],
    /// Origen y paso de cada componente.
    colors: Vec<[f64; 2]>,
}
impl<const N: usize> General<N> {
    /// `scale` es el valor que representa un componente al máximo.
    fn new(d: &Dict, matrix: Matrix, channels: usize, scale: f64) -> Result<Self> {
        let bits = |key: &str, valid: &[usize]| -> Result<usize> {
            let bits = d.req(key)?.uint()?;
            let known = valid.contains(&bits);
            known.then_some(bits).ok_or(Error::Pdf("bits de malla"))
        };
        let flag = match d.req("ShadingType")?.uint()? {
            5 => 0,
            _ => bits("BitsPerFlag", &[2, 4, 8])?,
        };
        let component = bits("BitsPerComponent", &[1, 2, 4, 8, 12, 16])?;
        let decode = d.req("Decode")?.array()?;
        let decode = decode.iter().map(Value::number);
        let decode = decode.collect::<std::result::Result<Vec<_>, _>>()?;
        let pairs = decode.as_chunks::<2>().0;
        let (Some(axes), Some(colors)) = (pairs.first_chunk(), pairs.get(2..2 + channels)) else {
            return Err(Error::Pdf("Decode de malla"));
        };
        let most = ((1u64 << component) - 1) as f64;
        let step = |&[a, b]: &[f64; 2]| [a * scale, (b * scale - a * scale) / most];
        Ok(Self {
            matrix,
            flag,
            coordinate: bits("BitsPerCoordinate", &[1, 2, 4, 8, 12, 16, 24, 32])?,
            component,
            axes: *axes,
            colors: colors.iter().map(step).collect(),
        })
    }
    fn point(&self, bits: &mut Bits) -> Option<Point> {
        let most = ((1u64 << self.coordinate) - 1) as f64;
        let mut p = [0.; 2];
        for (v, [a, b]) in p.iter_mut().zip(self.axes) {
            *v = a + (b - a) * (f64::from(bits.take(self.coordinate)?) / most);
        }
        Some(self.matrix.map(p))
    }
    fn color(&self, bits: &mut Bits) -> Option<[f64; N]> {
        let mut c = [0.; N];
        for (v, [origin, step]) in c.iter_mut().zip(&self.colors) {
            *v = origin + step * f64::from(bits.take(self.component)?);
        }
        Some(c)
    }
}
impl<const N: usize> Layout<N> for General<N> {
    fn stride(&self) -> usize {
        // Los datos de un vértice ocupan un número entero de bytes.
        (self.flag + 2 * self.coordinate + self.colors.len() * self.component).div_ceil(8)
    }
    fn vertex(&self, bytes: &[u8]) -> (u8, Vertex<N>) {
        let mut bits = Bits { data: bytes, at: 0 };
        let flag = bits.take(self.flag).unwrap_or(0) as u8;
        let p = self.point(&mut bits).unwrap_or_default();
        let c = self.color(&mut bits).unwrap_or([0.; N]);
        (flag, Vertex { p, c })
    }
}
impl Mapping {
    #[inline]
    fn point(&self, [a, b, c, e]: [u8; 4]) -> Point {
        let [x0, x1, y0, y1, ..] = self.decode;
        let u = u16::from_be_bytes([a, b]) as f64 / 65535.;
        let v = u16::from_be_bytes([c, e]) as f64 / 65535.;
        self.matrix.map([x0 + (x1 - x0) * u, y0 + (y1 - y0) * v])
    }
    #[inline]
    fn color(&self, [r, g, b]: [u8; 3]) -> [f64; 3] {
        let [_, _, _, _, r0, r1, g0, g1, b0, b1] = self.decode;
        [
            255. * r0 + (r1 - r0) * r as f64,
            255. * g0 + (g1 - g0) * g as f64,
            255. * b0 + (b1 - b0) * b as f64,
        ]
    }
    #[inline]
    fn decode(&self, [a, b, c, d, rgb @ ..]: [u8; 7]) -> Vertex<3> {
        Vertex {
            p: self.point([a, b, c, d]),
            c: self.color(rgb),
        }
    }
}

// En una rejilla, cada vértice se reutiliza hasta seis veces. Las
// muestras están en k + 0,5. Conservar ambos extremos al caer justo
// en el centro para respetar el orden de las caras solapadas. En una rejilla
// densa casi ninguna cara toca una muestra, así que el color queda sin convertir.
#[derive(Clone, Copy, Default)]
struct GridVertex<'a> {
    p: Point,
    raw: &'a [u8],
    low: [u32; 2],
    high: [u32; 2],
}
impl<'a> GridVertex<'a> {
    #[inline]
    fn new(p: Point, raw: &'a [u8]) -> Self {
        let low = p.map(|x| {
            let at = x - 0.5;
            let col = at as i32;
            (col.max(0) as u32) + u32::from(at > col as f64)
        });
        Self {
            p,
            raw,
            low,
            high: p.map(|x| (x + 0.5) as u32),
        }
    }
}

/// Muestras cuyo centro cae en la caja de un triángulo, dentro de la vista.
#[inline]
fn covered([[x, y], [u, v], [i, j]]: [Point; 3], [w, h]: [usize; 2]) -> Option<[usize; 4]> {
    // El centro de la primera muestra está en k + 0,5. Al acotar
    // antes del incremento evitamos desbordamientos incluso fuera de la vista.
    let first = |v: f64, limit: usize| {
        let at = v - 0.5;
        let col = (at as usize).min(limit);
        col + usize::from(col < limit && at > col as f64)
    };
    let l = first(x.min(u).min(i), w);
    let r = ((x.max(u).max(i) + 0.5) as usize).min(w);
    if l >= r {
        return None;
    }
    let t = first(y.min(v).min(j), h);
    let bottom = ((y.max(v).max(j) + 0.5) as usize).min(h);
    (t < bottom).then_some([l, r, t, bottom])
}
/// Llama a `sample` con los pesos de cada muestra que cubre un triángulo.
#[inline]
fn inside(
    [[x, y], [u, v], [i, j]]: [Point; 3],
    [l, r, t, bottom]: [usize; 4],
    mut sample: impl FnMut(usize, usize, [f64; 3]),
) {
    let (u, v, i, j) = (u - x, v - y, i - x, j - y);
    let det = u * j - v * i;
    if det.abs() < 1e-15 {
        return;
    }
    // Con el determinante positivo, cada peso tiene el signo de su
    // numerador, y casi todas las muestras exteriores se descartan sin
    // dividir. Los márgenes superan la tolerancia y el error de redondeo,
    // así que la comparación exacta también las rechazaría.
    let sign = 1f64.copysign(det);
    let [u, v, i, j, det] = [u, v, i, j, det].map(|n| n * sign);
    let (low, high) = (-1e-9 * det, (1. + 1e-8) * det);
    for yy in t..bottom {
        let dy = yy as f64 + 0.5 - y;
        for xx in l..r {
            let dx = xx as f64 + 0.5 - x;
            let (b, c) = (dx * j - dy * i, dy * u - dx * v);
            if (b < low) | (c < low) | (b + c > high) {
                continue;
            }
            let (wb, wc) = (b / det, c / det);
            let wa = 1. - wb - wc;
            if wa.min(wb).min(wc) >= -1e-10 {
                sample(xx, yy, [wa, wb, wc]);
            }
        }
    }
}
#[inline]
fn blend([wa, wb, wc]: [f64; 3], [a, b, c]: [f64; 3]) -> f64 {
    a * wa + b * wb + c * wc
}

struct Target<'a, P> {
    out: &'a mut [P],
    width: usize,
    // Intervalo absoluto de las filas de salida de este hilo.
    rows: std::ops::Range<usize>,
    budget: &'a AtomicU64,
    work: u64,
    touched: std::ops::Range<usize>,
}
impl<'a, P> Target<'a, P> {
    fn new(out: &'a mut [P], width: usize, budget: &'a AtomicU64) -> Self {
        Self {
            touched: out.len()..0,
            rows: 0..out.len() / width,
            width,
            out,
            budget,
            work: 0,
        }
    }
    fn account(&mut self) -> Result<()> {
        let amount = std::mem::take(&mut self.work);
        self.budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
                b.checked_sub(amount)
            })
            .map_err(|_| Error::Limit("triángulos"))?;
        Ok(())
    }
    #[inline]
    fn triangle<const N: usize>(&mut self, [a, b, c]: [Vertex<N>; 3]) -> Result<()>
    where
        P: Sample<N>,
    {
        let points = [a.p, b.p, c.p];
        match covered(points, [self.width, self.rows.end]) {
            Some([l, r, t, bottom]) if bottom > self.rows.start => {
                self.paint(points, [l, r, t.max(self.rows.start), bottom], || {
                    [a.c, b.c, c.c]
                })
            }
            _ => Ok(()),
        }
    }
    #[inline]
    fn cell<const N: usize>(
        &mut self,
        map: &impl Layout<N>,
        [a, b, c]: [&GridVertex<'_>; 3],
    ) -> Result<()>
    where
        P: Sample<N>,
    {
        let l = a.low[0].min(b.low[0]).min(c.low[0]) as usize;
        let r = (a.high[0].max(b.high[0]).max(c.high[0]) as usize).min(self.width);
        if l >= r {
            return Ok(());
        }
        let t = a.low[1].min(b.low[1]).min(c.low[1]) as usize;
        let bottom = (a.high[1].max(b.high[1]).max(c.high[1]) as usize).min(self.rows.end);
        if t >= bottom {
            return Ok(());
        }
        self.paint([a.p, b.p, c.p], [l, r, t, bottom], || {
            [a, b, c].map(|v| map.components(v.raw))
        })
    }
    /// `colors` solo se llama si el triángulo cubre alguna muestra.
    #[inline]
    fn paint<const N: usize>(
        &mut self,
        points: [Point; 3],
        [l, r, t, bottom]: [usize; 4],
        colors: impl Fn() -> [[f64; N]; 3],
    ) -> Result<()>
    where
        P: Sample<N>,
    {
        let w = self.width;
        self.touched.start = self.touched.start.min((t - self.rows.start) * w);
        self.touched.end = self.touched.end.max((bottom - self.rows.start) * w);
        self.work += ((r - l) * (bottom - t)) as u64;
        if self.work >= 65536 {
            self.account()?
        }
        let mut known = None;
        inside(points, [l, r, t, bottom], |x, y, weights| {
            let [a, b, c] = *known.get_or_insert_with(&colors);
            self.out[(y - self.rows.start) * w + x] =
                P::new(std::array::from_fn(|k| blend(weights, [a[k], b[k], c[k]])));
        });
        Ok(())
    }
    fn grid<const N: usize>(
        &mut self,
        m: &impl Layout<N>,
        n: usize,
        bytes: &[u8],
        stop: &dyn Fn() -> bool,
    ) -> Result<()>
    where
        P: Sample<N>,
    {
        let stride = m.stride();
        let mut prev = vec![GridVertex::default(); n];
        let mut row = prev.clone();
        for (line, stripe) in bytes.chunks_exact(stride * n).enumerate() {
            if stop() {
                return Err(Error::Cancelled);
            }
            for (dest, coords) in row.iter_mut().zip(stripe.chunks_exact(stride)) {
                *dest = GridVertex::new(m.position(coords), coords);
            }
            if line > 0 {
                for k in 1..n {
                    // Ambas caras comparten la diagonal. Si el cuadrilátero
                    // entero queda entre dos centros de muestra, ninguna
                    // cara contribuye, aunque la rejilla esté plegada.
                    let (a, b, c, d) = (&prev[k - 1], &prev[k], &row[k - 1], &row[k]);
                    let empty = |axis: usize| {
                        a.low[axis]
                            .min(b.low[axis])
                            .min(c.low[axis])
                            .min(d.low[axis])
                            >= a.high[axis]
                                .max(b.high[axis])
                                .max(c.high[axis])
                                .max(d.high[axis])
                    };
                    if empty(1) || empty(0) {
                        continue;
                    }
                    self.cell(m, [a, b, c])?;
                    self.cell(m, [b, d, c])?;
                }
            }
            std::mem::swap(&mut row, &mut prev);
        }
        self.account()
    }
    fn free<const N: usize>(
        &mut self,
        m: &impl Layout<N>,
        bytes: &[u8],
        stop: &dyn Fn() -> bool,
    ) -> Result<()>
    where
        P: Sample<N>,
    {
        let stride = m.stride();
        if !bytes.len().is_multiple_of(stride) || bytes.len() < 3 * stride {
            return Err(Error::Pdf("malla libre incompleta"));
        }
        let mut points = bytes.chunks_exact(stride);
        let mut prev: Option<[Vertex<N>; 3]> = None;
        while let Some(p) = points.next() {
            if stop() {
                return Err(Error::Cancelled);
            }
            // Solo cuentan los dos bits inferiores del indicador.
            let (flag, v) = m.vertex(p);
            let tri = match (flag & 3, prev) {
                (0, _) => {
                    let b = points.next().ok_or(Error::Pdf("vértice B"))?;
                    let c = points.next().ok_or(Error::Pdf("vértice C"))?;
                    [v, m.vertex(b).1, m.vertex(c).1]
                }
                (1, Some([_, b, c])) => [b, c, v],
                (2, Some([a, _, c])) => [a, c, v],
                _ => return Err(Error::Pdf("continuación de malla")),
            };
            self.triangle(tri)?;
            prev = Some(tri);
        }
        self.account()
    }
}

/// Malla de tres componentes, que quedan de 0 a 255 en la superficie.
pub(super) fn draw(
    out: &mut [[u8; 4]],
    w: usize,
    d: &Dict,
    matrix: Matrix,
    bytes: &[u8],
    limits: (usize, usize),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<()> {
    let kind = d.req("ShadingType")?.uint()?;
    let bits = [
        d.req("BitsPerCoordinate")?.uint()?,
        d.req("BitsPerComponent")?.uint()?,
    ];
    if bits != [16, 8] || !matches!(kind, 4 | 5) {
        return values::<3, _>(out, w, d, (matrix, 3, 255.), bytes, limits, stop);
    }
    let map = Mapping {
        matrix,
        decode: d.req("Decode")?.numbers()?,
    };
    if kind == 5 {
        let n = d.req("VerticesPerRow")?.uint()?;
        let size = [w, out.len() / w];
        if bytes.len() >= dense::DENSE
            && bytes.len().is_multiple_of(7 * n.max(2))
            && size_of_val(out) <= limits.1.saturating_sub(bytes.len())
            && let Some(grid) = dense::Grid::new(&map, n, size)
        {
            grid.draw(bytes, limits.0, stop)?;
            grid.finish(&[(0, bytes)], out, limits.0)?;
            return Ok(());
        }
        return lattice(out, w, d, &map, bytes, limits, stop);
    }
    let flag = d.req("BitsPerFlag")?.uint()?;
    if !matches!(flag, 2 | 4 | 8) {
        return Err(Error::Pdf("bits de malla"));
    }
    let budget = AtomicU64::new(BUDGET);
    Target::new(out, w, &budget).free(&Flagged(map, flag), bytes, stop)
}
/// Dibuja una rejilla grande mientras se descomprime, sin guardarla entera.
/// Devuelve los bytes descomprimidos, o nada si hay que usar el otro camino.
#[cfg(feature = "flate")]
pub(super) fn streamed(
    (out, w): (&mut [[u8; 4]], usize),
    d: &Dict,
    matrix: Matrix,
    (encoded, budget): (&[u8], usize),
    (workers, limit): (usize, usize),
    read: scan_inflate::ReadAt<'_>,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Option<usize>> {
    if d.req("BitsPerCoordinate")?.uint()? != 16
        || d.req("BitsPerComponent")?.uint()? != 8
        || size_of_val(out) > limit / 2
    {
        return Ok(None);
    }
    let map = Mapping {
        matrix,
        decode: d.req("Decode")?.numbers()?,
    };
    let n = d.req("VerticesPerRow")?.uint()?;
    let Some(grid) = dense::Grid::new(&map, n, [w, out.len() / w]) else {
        return Ok(None);
    };
    let mut tiled = dense::Tiled::new(grid);
    let finish = |offset: usize, bytes: &mut [u8]| {
        (offset + bytes.len() <= budget)
            .then(|| tiled.part(offset, bytes, stop))
            .flatten()
    };
    let done = scan_inflate::dense_fold_at(encoded, workers, read, &finish);
    if let Some(e) = tiled.failure.get_mut().ok().and_then(Option::take) {
        return Err(e);
    }
    if stop() {
        return Err(Error::Cancelled);
    }
    if done.is_none() {
        return Ok(None);
    }
    tiled.finish(out, workers, stop).map(Some)
}
/// Malla de hasta N componentes con cualquier precisión.
pub(super) fn values<const N: usize, P: Sample<N>>(
    out: &mut [P],
    w: usize,
    d: &Dict,
    (matrix, channels, scale): (Matrix, usize, f64),
    bytes: &[u8],
    limits: (usize, usize),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<()> {
    let map = General::<N>::new(d, matrix, channels, scale)?;
    let budget = AtomicU64::new(BUDGET);
    match d.req("ShadingType")?.uint()? {
        4 => Target::new(out, w, &budget).free(&map, bytes, stop),
        5 => lattice(out, w, d, &map, bytes, limits, stop),
        kind => {
            let mut target = Target::new(out, w, &budget);
            patches::draw(&mut target, &map, bytes, kind == 7, limits, stop)
        }
    }
}
const BUDGET: u64 = 500_000_000;

fn lattice<const N: usize, P: Sample<N>>(
    out: &mut [P],
    w: usize,
    d: &Dict,
    map: &impl Layout<N>,
    bytes: &[u8],
    (workers, limit): (usize, usize),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<()> {
    let budget = AtomicU64::new(BUDGET);
    let n = d.req("VerticesPerRow")?.uint()?;
    if !(2..=65536).contains(&n) {
        return Err(Error::Pdf("rejilla de malla"));
    }
    let stride = map.stride() * n;
    if bytes.len() < 2 * stride || !bytes.len().is_multiple_of(stride) {
        return Err(Error::Pdf("rejilla de malla"));
    }
    let pairs = bytes.len() / stride - 1;
    let scratch = 2 * n * size_of::<GridVertex<'_>>();
    let cost = size_of_val(out) + scratch;
    let available = limit.saturating_sub(bytes.len()) / cost;
    if available == 0 {
        return Err(Error::Limit("malla"));
    }
    // Cada tarea necesita su propia superficie completa.
    let jobs = workers
        .min(12)
        .min(available)
        .min(bytes.len().div_ceil(limits::MESH))
        .min(pairs)
        .max(1);
    if jobs == 1 {
        return Target::new(out, w, &budget).grid(map, n, bytes, stop);
    }
    let rows = pairs.div_ceil(jobs);
    let len = out.len();
    let budget = &budget;
    std::thread::scope(|scope| -> Result<()> {
        let mut parts = vec![];
        // Cada lote necesita una fila de solape de entrada para el primer
        // par de triángulos. El último triángulo que cubre un píxel gana.
        for start in (rows..pairs).step_by(rows) {
            let data = &bytes[stride * start..stride * ((start + rows).min(pairs) + 1)];
            parts.push(
                std::thread::Builder::new().spawn_scoped(scope, move || -> Result<_> {
                    let mut local = vec![P::EMPTY; len];
                    let mut target = Target::new(&mut local, w, budget);
                    target.grid(map, n, data, stop)?;
                    let touched = target.touched;
                    Ok((local, touched))
                })?,
            );
        }
        Target::new(out, w, budget).grid(map, n, &bytes[..(rows + 1) * stride], stop)?;
        let mut layers = vec![];
        for part in parts {
            layers.push(part.join().map_err(|_| Error::Render)??);
        }
        if stop() {
            return Err(Error::Cancelled);
        }
        // Cada banda superpone las capas en el orden de los lotes.
        centollo_raster::bands(jobs, w, out, |first, band| {
            let base = first * w;
            for (layer, touched) in &layers {
                let from = touched.start.max(base);
                let to = touched.end.min(base + band.len());
                if from >= to {
                    continue;
                }
                for (dst, src) in band[from - base..to - base]
                    .iter_mut()
                    .zip(&layer[from..to])
                {
                    if src.painted() {
                        *dst = *src
                    }
                }
            }
        });
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipped_bounds_include_centres_on_and_around_half_pixels() {
        let coords = [
            -4.,
            -0.5,
            0.,
            0.5f64.next_down(),
            0.5,
            0.5f64.next_up(),
            1.5,
            2.1,
            3.5,
            4.,
            5.,
        ];
        let vertex = |x, y| Vertex {
            p: [x, y],
            c: [255.; 3],
        };
        for x in coords {
            for y in coords {
                let mut out = [[0; 4]; 16];
                let budget = AtomicU64::new(1024);
                let mut target = Target::new(&mut out, 4, &budget);
                target
                    .triangle([vertex(x, y), vertex(5., y), vertex(x, 5.)])
                    .unwrap();
                let width = 4 - ((x - 0.5).ceil() as usize).min(4);
                let height = 4 - ((y - 0.5).ceil() as usize).min(4);
                assert_eq!(target.work, (width * height) as u64);
            }
        }
    }

    #[test]
    fn quick_rejection_matches_the_exact_rule() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut covered = 0;
        for case in 0..60_000 {
            // Triángulos menores que una muestra, medianos, casi degenerados
            // y con vértices muy lejanos o fuera del rango de los reales.
            let size = [0.8, 3., 9., 1e4, 1e9, 1e200][case % 6];
            let center = [random() * 12., random() * 12.];
            let mut p: [Point; 3] =
                std::array::from_fn(|_| center.map(|c| c + (random() - 0.5) * size));
            match case % 7 {
                // Alineados con un centro o entre sí.
                0 => p = p.map(|q| q.map(|v| (v * 2.).round() / 2.)),
                1 => p[2] = [0, 1].map(|k| p[0][k] + (p[1][k] - p[0][k]) * 0.37),
                2 if case % 5 == 0 => p[1][0] = f64::INFINITY,
                // Un lado pasa por un centro y su peso queda cerca de cero, a
                // un lado o al otro según el redondeo.
                3 | 4 => {
                    let sample = center.map(|c| c.floor() + 0.5);
                    let step = [(random() - 0.5) * size, (random() - 0.5) * size];
                    let (back, ahead) = (random(), random());
                    p[0] = [0, 1].map(|k| sample[k] - step[k] * back);
                    p[1] = [0, 1].map(|k| sample[k] + step[k] * ahead);
                    p.rotate_left(case % 3);
                }
                _ => {}
            }
            let c: [[f64; 3]; 3] =
                std::array::from_fn(|_| std::array::from_fn(|_| random() * 300. - 20.));
            let mut out = [[0; 4]; 144];
            let budget = AtomicU64::new(u64::MAX);
            let tri = [0, 1, 2].map(|k| Vertex { p: p[k], c: c[k] });
            Target::new(&mut out, 12, &budget).triangle(tri).unwrap();
            // La definición, sobre las muestras de la misma caja.
            let [[x, y], [u, v], [i, j]] = p;
            let side = |a: f64, b: f64, c: f64| {
                let first = ((a.min(b).min(c) - 0.5).ceil().max(0.) as usize).min(12);
                first..((a.max(b).max(c) + 0.5).max(0.) as usize).min(12)
            };
            let (u, v, i, j) = (u - x, v - y, i - x, j - y);
            let det = u * j - v * i;
            let mut expected = [[0; 4]; 144];
            if det.abs() < 1e-15 {
                assert_eq!(out, expected);
                continue;
            }
            for yy in side(p[0][1], p[1][1], p[2][1]) {
                for xx in side(p[0][0], p[1][0], p[2][0]) {
                    let (dx, dy) = (xx as f64 + 0.5 - x, yy as f64 + 0.5 - y);
                    let wb = (dx * j - dy * i) / det;
                    let wc = (dy * u - dx * v) / det;
                    let wa = 1. - wb - wc;
                    if wa.min(wb).min(wc) >= -1e-10 {
                        let mix = |k: usize| c[0][k] * wa + c[1][k] * wb + c[2][k] * wc;
                        let [r, g, b] = [0, 1, 2].map(|k| mix(k).round() as u8);
                        expected[yy * 12 + xx] = [r, g, b, 255];
                        covered += 1;
                    }
                }
            }
            assert_eq!(out, expected, "{p:?}");
        }
        assert!(covered > 100_000, "{covered}");
    }

    #[test]
    fn folded_grid_preserves_order_and_checks_cancel() {
        let n = 512;
        let mut bytes = Vec::new();
        for row in 0..1800usize {
            for x in 0..n {
                let v = ((x * 65535) / (n - 1)) as u16;
                bytes.extend(v.to_be_bytes());
                bytes.extend(if row % 2 == 0 { [0; 2] } else { [255; 2] });
                bytes.extend([row as u8, x as u8, 17]);
            }
        }
        let d = Dict::from([
            (b"ShadingType".to_vec(), Value::Num(5.)),
            (b"VerticesPerRow".to_vec(), Value::Num(n as f64)),
            (b"BitsPerCoordinate".to_vec(), Value::Num(16.)),
            (b"BitsPerComponent".to_vec(), Value::Num(8.)),
            (
                b"Decode".to_vec(),
                Value::Array(
                    [0., 16., 0., 16., 0., 1., 0., 1., 0., 1.]
                        .map(Value::Num)
                        .to_vec(),
                ),
            ),
        ]);
        let render = |side: usize, rows: usize, threads, stop| {
            let mut out = vec![[0; 4]; side * side];
            let scale = side as f64 / 16.;
            draw(
                &mut out,
                side,
                &d,
                Matrix([scale, 0., 0., scale, 0., 0.]),
                &bytes[..rows * 7 * n],
                (threads, 32 << 20),
                stop,
            )?;
            Ok::<_, Error>(out)
        };
        // La mezcla de los lotes solo se reparte en superficies grandes.
        for (side, rows) in [(16, 1800), (400, 700)] {
            let single = render(side, rows, 1, &|| false).unwrap();
            assert!(single.iter().all(|v| v[3] == 255));
            assert!(single == render(side, rows, 4, &|| false).unwrap());
        }
        assert!(matches!(
            render(16, 1800, 4, &|| true),
            Err(Error::Cancelled)
        ));
    }
}
