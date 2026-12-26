//! Unión de segmentos con extremos redondos. Una unión redonda equivale
//! a superponer los dos extremos. No hace falta construir un polígono
//! de decenas de vértices por cada punto de una polilínea.
//!
//! Los segmentos se clasifican por bandas de pocas filas. Cada hilo reúne las
//! muestras de una banda en una máscara que cabe en su caché y la pinta. Marcar
//! una muestra es una unión, así que no importa el orden.
use super::*;
use crate::density::{BITS, mix, phase, visible};
use crate::share;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Puntos desde los que compensa. Con menos, el contorno del trazo es exacto.
const FEW: usize = 1024;
/// Segmentos que toma un hilo cada vez.
const PART: usize = 4096;
/// Píxeles de altura de una banda.
const BAND: usize = 8;
const WORK: usize = 128_000_000;
/// Referencias por segmento. Una parte con segmentos más altos no se clasifica:
/// cada banda la recorre entera.
const COPIES: usize = 4;
// Entre los extremos, los dos bordes avanzan en coma fija.
const FRACTION: u32 = 32;
const UNIT: f64 = (1u64 << FRACTION) as f64;
/// Lo que se suma a una posición para que su parte entera sea la primera
/// muestra que no la precede.
const BIAS: i64 = (UNIT * 0.5) as i64 - 1;
/// Coordenadas que admite la coma fija.
const FAR: f64 = (1 << 20) as f64;

/// Columnas de una máscara vacía. La primera marca fija los dos extremos.
const NOTHING: std::ops::Range<usize> = std::ops::Range {
    start: usize::MAX,
    end: 0,
};

/// Filas de la rejilla y desplazamiento de sus muestras.
struct Grid {
    width: usize,
    /// Filas por píxel.
    scale: usize,
    phases: Vec<i64>,
    /// Primera palabra de cada fila de una banda.
    lines: Vec<usize>,
}
impl Grid {
    fn new(width: usize, height: usize, scale: usize) -> Self {
        let phases = 0..height * scale;
        Self {
            width,
            scale,
            phases: phases.map(|y| (phase(y) * UNIT) as i64).collect(),
            lines: (0..BAND * scale)
                .map(|y| y / scale * width * scale + y % scale)
                .collect(),
        }
    }
    /// Primera fila cuyo centro no precede a una altura.
    fn row(&self, y: f64) -> usize {
        let at = y * self.scale as f64 - 0.5;
        let down = at as usize;
        down.saturating_add(usize::from((down as f64) < at))
    }
    /// Filas que toca un segmento ordenado, ninguna si queda fuera.
    fn rows(&self, [p, q]: [Point; 2], r: f64) -> std::ops::Range<usize> {
        let first = self.row(p[1] - r);
        let last = self.row(q[1] + r).min(self.phases.len());
        if p[0].max(q[0]) + r <= 0. || p[0].min(q[0]) - r >= self.width as f64 {
            return 0..0;
        }
        first..last.max(first)
    }
}
fn sorted([p, q]: [Point; 2]) -> [Point; 2] {
    if p[1] > q[1] || (p[1] == q[1] && p[0] > q[0]) {
        [q, p]
    } else {
        [p, q]
    }
}

/// Muestras de una banda. Las filas de un píxel van seguidas en memoria,
/// porque un segmento casi vertical las toca todas.
struct Mask<'a> {
    grid: &'a Grid,
    /// Primera fila de la rejilla.
    first: usize,
    rows: usize,
    bits: Vec<u64>,
    /// Columnas de píxeles con alguna marca.
    columns: std::ops::Range<usize>,
}
impl<'a> Mask<'a> {
    fn new(grid: &'a Grid) -> Self {
        Self {
            grid,
            first: 0,
            rows: 0,
            bits: vec![0; grid.width * BAND * grid.scale],
            columns: NOTHING,
        }
    }
    /// Marca las muestras de `from` a `to`, sin incluir la última.
    #[inline]
    fn mark(&mut self, y: usize, from: usize, to: usize) {
        let line = self.grid.lines[y];
        let scale = self.grid.scale;
        let (first, last) = (from / BITS, (to - 1) / BITS);
        let left = u64::MAX << (from % BITS);
        let right = u64::MAX >> (BITS - 1 - (to - 1) % BITS);
        if first == last {
            self.bits[line + first * scale] |= left & right;
            return;
        }
        self.bits[line + first * scale] |= left;
        for x in first + 1..last {
            self.bits[line + x * scale] = u64::MAX;
        }
        self.bits[line + last * scale] |= right;
    }
    /// Marca la parte de un segmento ordenado que cae en la banda.
    fn segment(&mut self, [p, q]: [Point; 2], r: f64) {
        let rows = self.grid.rows([p, q], r);
        let first = rows.start.max(self.first);
        let last = rows.end.min(self.first + self.rows);
        if first >= last {
            return;
        }
        let limit = self.grid.width * BITS;
        let scale = self.grid.scale as f64;
        let dx = q[0] - p[0];
        let dy = q[1] - p[1];
        let len = if dx == 0. {
            dy
        } else {
            (dx * dx + dy * dy).sqrt()
        };
        let rise = if len == 0. { 0. } else { r * dx / len };
        let left = p[0].min(q[0]) - r;
        let right = p[0].max(q[0]) + r;
        let columns = left.max(0.) as usize..(right as usize + 1).min(self.grid.width);
        self.columns.start = self.columns.start.min(columns.start);
        self.columns.end = self.columns.end.max(columns.end);
        // Filas en las que los dos bordes son paralelos al segmento.
        let mut middle = first..first;
        if left > -FAR && right < FAR && dy * scale > 1. {
            let start = self.grid.row(p[1] + rise.abs()).clamp(first, last);
            middle = start..self.grid.row(q[1] - rise.abs()).clamp(start, last);
        }
        for i in (first..middle.start).chain(middle.end..last) {
            let y = (i as f64 + 0.5) / scale;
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
            let index = |x: f64| ((x * BITS as f64 - 0.5 + phase(i)).ceil() as usize).min(limit);
            let [start, end] = [index(edge(-1.)), index(edge(1.))];
            if start < end {
                self.mark(i - self.first, start, end);
            }
        }
        if middle.is_empty() {
            return;
        }
        let columns = BITS as f64 * UNIT;
        let slope = dx / dy;
        let y = (middle.start as f64 + 0.5) / scale;
        let x = p[0] + (y - p[1]) * slope;
        let side = r * len / dy;
        let mut left = ((x - side) * columns) as i64 + BIAS;
        let mut right = ((x + side) * columns) as i64 + BIAS;
        let step = (slope / scale * columns) as i64;
        for i in middle {
            let phase = self.grid.phases[i];
            let start = ((left + phase) >> FRACTION).max(0) as usize;
            let end = (((right + phase) >> FRACTION).max(0) as usize).min(limit);
            left += step;
            right += step;
            if start < end {
                self.mark(i - self.first, start, end);
            }
        }
    }
    /// Entrega la cobertura de cada píxel de la banda, con su posición en ella,
    /// y deja la máscara vacía.
    #[inline]
    fn paint(&mut self, clip: &[Row], mut put: impl FnMut(usize, f32)) {
        let Grid { width, scale, .. } = *self.grid;
        let columns = std::mem::replace(&mut self.columns, NOTHING);
        if columns.is_empty() {
            return;
        }
        let height = self.rows / scale;
        let samples = clip.len() / height;
        let sub = scale / samples;
        let whole = |row: &Row| matches!(row, Row::One([l, r]) if *l <= 0. && *r >= width as f64);
        for y in 0..height {
            let rows = &clip[y * samples..][..samples];
            let cells = &mut self.bits[y * width * scale..][..width * scale];
            let whole = rows.iter().all(whole);
            let mut spans: Vec<_> = rows.iter().map(|r| visible(r, columns.start)).collect();
            for x in columns.clone() {
                let cell = &mut cells[x * scale..][..scale];
                let empty = cell.iter().fold(0, |a, b| a | b) == 0;
                if empty && whole {
                    continue;
                }
                for (j, bits) in cell.chunks_exact(sub).enumerate() {
                    let seen = if whole { u64::MAX } else { spans[j]() };
                    let count: u32 = bits.iter().map(|b| (b & seen).count_ones()).sum();
                    if count > 0 {
                        let alpha = count as f32 / (BITS * sub) as f32;
                        put((y * samples + j) * width + x, alpha);
                    }
                }
                cell.fill(0);
            }
        }
    }
}

/// Segmentos que se reparten juntos: lados de rectángulos compactados o
/// parejas de puntos seguidos del mismo contorno.
#[derive(Clone)]
struct Part<'a> {
    path: &'a Path,
    boxes: bool,
    range: std::ops::Range<usize>,
}
impl<'a> Part<'a> {
    fn all(path: &'a Path) -> impl Iterator<Item = Self> {
        let cut = move |boxes, count: usize, size| {
            (0..count).step_by(size).map(move |i| Self {
                path,
                boxes,
                range: i..count.min(i + size),
            })
        };
        cut(true, path.boxes.len(), PART / 4).chain(cut(false, path.points.len(), PART))
    }
    fn segment(&self, i: usize) -> [Point; 2] {
        if !self.boxes {
            return [self.path.points[i], self.path.points[i + 1]];
        }
        let [a, b] = self.path.box_axis.unwrap_or([1., 0.]);
        let point = |x, y| [a * x - b * y, b * x + a * y];
        let [x, y, u, v] = self.path.boxes[i / 4];
        match i % 4 {
            0 => [point(x, y), point(u, y)],
            1 => [point(u, y), point(u, v)],
            2 => [point(u, v), point(x, v)],
            _ => [point(x, v), point(x, y)],
        }
    }
    fn each(&self, mut run: impl FnMut(usize, [Point; 2])) {
        let range = self.range.clone();
        if self.boxes {
            for i in range.start * 4..range.end * 4 {
                run(i, sorted(self.segment(i)));
            }
            return;
        }
        let Path { points, starts, .. } = self.path;
        let mut next = starts.partition_point(|&s| s <= range.start);
        let mut i = range.start;
        while i < range.end {
            // El último punto de un contorno no empieza otro segmento.
            let end = starts.get(next).copied().unwrap_or(points.len()) - 1;
            for i in i..end.min(range.end) {
                run(i, sorted([points[i], points[i + 1]]));
            }
            i = end + 1;
            next += 1;
        }
    }
}
/// Segmentos de una parte en cada banda, desde `first`.
struct Bins<'a> {
    part: Part<'a>,
    first: usize,
    ends: Vec<u32>,
    /// Vacía si hay que recorrer la parte entera.
    segments: Vec<u32>,
}
impl<'a> Bins<'a> {
    fn new(part: Part<'a>, grid: &Grid, r: f64, spare: &mut Vec<[u32; 2]>) -> (Self, usize) {
        let height = BAND * grid.scale;
        let mut work = 0;
        let (mut low, mut high) = (usize::MAX, 0);
        let mut count = 0;
        let mut total = 0;
        spare.clear();
        part.each(|i, [p, q]| {
            total += 1;
            let rows = grid.rows([p, q], r);
            if rows.is_empty() {
                return;
            }
            let columns = (q[0] - p[0]).abs().min(grid.width as f64) as usize;
            work += rows.len() + columns;
            let bands = rows.start / height..(rows.end - 1) / height + 1;
            low = low.min(bands.start);
            high = high.max(bands.end);
            count += bands.len();
            if count <= COPIES * PART {
                spare.extend(bands.map(|band| [band as u32, i as u32]));
            }
        });
        let bands = high.saturating_sub(low);
        let mut ends = vec![0; bands];
        let mut segments = Vec::new();
        if count <= COPIES * total.min(PART) {
            // Clasificación por recuento: al colocar cada segmento, el inicio
            // de su banda avanza hasta quedar en el final.
            for [band, _] in spare.iter() {
                ends[*band as usize - low] += 1;
            }
            let mut start = 0;
            for end in &mut ends {
                start += std::mem::replace(end, start);
            }
            segments.resize(count, 0);
            for [band, i] in spare.iter() {
                let at = &mut ends[*band as usize - low];
                segments[*at as usize] = *i;
                *at += 1;
            }
        }
        let bins = Self {
            part,
            first: low,
            ends,
            segments,
        };
        (bins, work)
    }
    fn draw(&self, band: usize, r: f64, mask: &mut Mask) {
        let Some(i) = band
            .checked_sub(self.first)
            .filter(|&i| i < self.ends.len())
        else {
            return;
        };
        if self.segments.is_empty() {
            return self.part.each(|_, points| mask.segment(points, r));
        }
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        for &i in &self.segments[start as usize..self.ends[i] as usize] {
            mask.segment(sorted(self.part.segment(i as usize)), r);
        }
    }
}

impl Canvas {
    /// Trazo fino de un trazado dividido en fragmentos. Devuelve `false` si
    /// hace falta el camino general, que lo necesita entero.
    pub fn stroke_pieces(&mut self, pieces: &[Path], ink: Ink, s: &Stroke<'_>) -> Result<bool> {
        Ok(self.simple()
            && pieces.iter().all(|path| path.deferred.is_empty())
            && self.thin_stroke(pieces, ink, s)?)
    }
    pub(super) fn thin_stroke(&mut self, paths: &[Path], ink: Ink, s: &Stroke<'_>) -> Result<bool> {
        let segments = paths.iter().map(|p| p.boxes.len() * 4 + p.points.len());
        let segments: usize = segments.sum();
        let [a, b, c, d, ..] = s.matrix.0;
        let scale = a.hypot(b);
        let radius = scale * s.width * 0.5;
        let mut contours = paths.iter().flat_map(Path::contours);
        // La pluma tiene que ser circular también en coordenadas de pantalla.
        // Unos rectángulos compactados con giro no tienen otro camino.
        if (segments < FEW && paths.iter().all(|p| p.box_axis.is_none()))
            || !(radius > 0. && radius <= 0.125)
            || (scale - c.hypot(d)).abs() > 1e-10 * scale
            || (a * c + b * d).abs() > 1e-10 * scale * scale
            || s.join != 1
            || !s.dash.is_empty()
            || (s.cap != 1 && contours.any(|p| p.first() != p.last()))
        {
            return Ok(false);
        }
        let scale = 8usize.div_ceil(self.samples) * self.samples;
        let (width, height) = (self.width, self.height);
        let threads = 1 + (segments + width * height / 256) / PART;
        let threads = threads.min(self.threads).min(height.div_ceil(BAND));
        // Referencias a los segmentos y una máscara por hilo.
        let needed = segments * COPIES * size_of::<u32>()
            + threads * width * BAND * scale * size_of::<u64>();
        let count = width * height * self.samples;
        if needed > self.limit.saturating_sub(count * size_of::<Color>()) {
            return Ok(false);
        }
        let grid = Grid::new(width, height, scale);
        let parts = paths.iter().flat_map(Part::all);
        // La suma no depende del reparto, y así tampoco el límite.
        let total = AtomicUsize::new(0);
        let bins = std::sync::Mutex::new(Vec::new());
        share(threads, parts, |next| {
            let mut spare = Vec::new();
            let mut found = Vec::new();
            while total.load(Relaxed) <= WORK
                && let Some(part) = next()
            {
                let (bins, work) = Bins::new(part, &grid, radius, &mut spare);
                total.fetch_add(work, Relaxed);
                found.push(bins);
            }
            if let Ok(mut bins) = bins.lock() {
                bins.append(&mut found);
            }
        });
        if total.into_inner() > WORK {
            return Err(Limit);
        }
        let bins = bins.into_inner().map_err(|_| Geometry)?;
        // El fondo pendiente queda debajo del trazo.
        self.flush();
        let simple = self.simple();
        let color = rounded(ink);
        let composite = &self.composite;
        let samples = self.samples;
        let rows = BAND * samples;
        let mut covers = self.alpha.as_mut().map(|a| a.chunks_mut(width * rows));
        let bands = self.pixels.chunks_mut(width * rows);
        let clip = self.clip.0.whole();
        let bands = bands.zip(clip.chunks(rows)).enumerate();
        let bands = bands.map(|band| (band, covers.as_mut().and_then(Iterator::next)));
        share(threads, bands, |next| {
            let mut mask = Mask::new(&grid);
            while let Some(((band, (pixels, clip)), mut covers)) = next() {
                mask.first = band * BAND * scale;
                mask.rows = clip.len() / samples * scale;
                for bins in &bins {
                    bins.draw(band, radius, &mut mask);
                }
                if simple {
                    mask.paint(clip, |i, alpha| mix(&mut pixels[i], ink, alpha));
                    continue;
                }
                mask.paint(clip, |i, alpha| {
                    let row = i / width / samples + band * BAND;
                    let cover = covers.as_deref_mut().map(|a| &mut a[i]);
                    let at = row * width + i % width;
                    composite.write(&mut pixels[i], cover, at, color, alpha);
                });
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
        let grid = Grid::new(width, BAND, scale);
        for (p, q) in [
            ([0.75, 1.], [2.5, 1.]),
            ([2., 3.], [2., -1.]),
            ([3., 0.1], [1., 2.8]),
            ([0., 0.45], [3.75, 0.7]),
            ([0.75, 1.], [0.75, 1.]),
            ([1.2, 0.3], [2.9, 7.7]),
        ] {
            let r = 0.119;
            let mut mask = Mask::new(&grid);
            mask.rows = BAND * scale;
            mask.segment(sorted([p, q]), r);
            assert!(!mask.columns.is_empty());
            let [u, v] = [q[0] - p[0], q[1] - p[1]];
            for i in 0..BAND * scale {
                let y = (i as f64 + 0.5) / scale as f64;
                for j in 0..width * BITS {
                    let x = (j as f64 + 0.5 - phase(i)) / BITS as f64;
                    let t = if p == q {
                        0.
                    } else {
                        (((x - p[0]) * u + (y - p[1]) * v) / (u * u + v * v)).clamp(0., 1.)
                    };
                    let inside = (x - p[0] - u * t).hypot(y - p[1] - v * t) < r;
                    let word = mask.bits[grid.lines[i] + j / BITS * scale];
                    assert_eq!(word >> (j % BITS) & 1, u64::from(inside), "{p:?} {i} {j}");
                }
            }
        }
    }
}
