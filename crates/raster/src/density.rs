//! Unión de piezas finas y contornos con el mismo sentido de giro neto.
//! Cada bit representa una muestra. Superponer una pieza, incluso muchas
//! veces, no aumenta su opacidad. Los huecos se resuelven antes de la unión.
use super::*;

pub(super) const DENSE: usize = 50_000;
pub(super) const BITS: usize = u64::BITS as usize;
// Una trama puede tener piezas de milésimas de píxel. Con cuatro palabras
// por píxel y fila se pierden menos entre dos columnas.
const WORDS: usize = 4;
pub(super) const COLUMNS: usize = BITS * WORDS;
// Filas de la rejilla en cada píxel. Se reparten entre sus subfilas.
const ROWS: usize = 12;
// Los bordes avanzan en coma fija. Las sumas de enteros son exactas, así que
// una fila no depende de la banda en la que se calcula.
const FRACTION: u32 = 32;
const UNIT: f64 = (1u64 << FRACTION) as f64;
// En páginas estrechas recorrer menos veces la lista de piezas. En una
// ampliación, limitar a unos 1,5 MiB la máscara de cada trabajador.
const BAND_BYTES: usize = 2304 << 10;
// Límites de una trama. Fuera de ellos se usa el barrido normal.
const WORK: f64 = 1e9;
const BOXES: usize = 65536;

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

// Escalonar las muestras evita que todas las subfilas se pierdan la misma
// diagonal de una trama regular.
pub(super) fn phase(y: usize) -> f64 {
    ((y * 97 % 251) as f64 - 125.) / 251.
}

/// Muestras de una banda. Las filas de un píxel van seguidas en memoria,
/// porque una pieza casi vertical las toca todas.
struct Mask {
    width: usize,
    /// Palabras de un píxel.
    cell: usize,
    /// Primera palabra de cada fila.
    lines: Vec<usize>,
    bits: Vec<u64>,
}
impl Mask {
    fn new(width: usize, height: usize, scale: usize) -> Self {
        let cell = scale * WORDS;
        Self {
            width,
            cell,
            lines: (0..height * scale)
                .map(|y| y / scale * width * cell + y % scale * WORDS)
                .collect(),
            bits: vec![0; width * height * cell],
        }
    }
    fn word(&self, y: usize, word: usize) -> usize {
        self.lines[y] + word / WORDS * self.cell + word % WORDS
    }
    /// Como `mark`, para tramos muy cortos y casi siempre vacíos. No decide si
    /// hay muestras, porque el procesador no podría predecirlo.
    #[inline(always)]
    fn mark_near(&mut self, y: usize, from: usize, to: usize) {
        let len = to.saturating_sub(from);
        let shift = from % BITS;
        if len + shift >= BITS {
            return self.mark(y, from, to);
        }
        let at = self.lines[y] + from / COLUMNS * self.cell + from / BITS % WORDS;
        self.bits[at] |= !(u64::MAX << len) << shift;
    }
    /// Marca las muestras de `from` a `to`, sin incluir la última.
    // El tramo que cruza palabras es infrecuente en una trama fina.
    // Mantener su bucle fuera del recorrido de una sola palabra.
    #[inline(never)]
    fn mark(&mut self, y: usize, from: usize, to: usize) {
        let first = from / BITS;
        let shift = from % BITS;
        let bits = u64::MAX >> BITS.saturating_sub(to - from);
        let at = self.word(y, first);
        self.bits[at] |= bits << shift;
        if shift + to - from <= BITS {
            return;
        }
        let last = (to - 1) / BITS;
        for word in first + 1..last {
            let at = self.word(y, word);
            self.bits[at] = u64::MAX;
        }
        let at = self.word(y, last);
        self.bits[at] |= u64::MAX >> (BITS - 1 - (to - 1) % BITS);
    }
    /// Suma a cada píxel las muestras de sus filas `rows` en un intervalo.
    fn count(&self, line: usize, rows: std::ops::Range<usize>, [l, r]: Span, out: &mut [u32]) {
        let from = sample(l.max(0.), COLUMNS);
        let to = sample(r, COLUMNS).min(self.width * COLUMNS);
        if from >= to {
            return;
        }
        let words = rows.start * WORDS..rows.end * WORDS;
        let line = &self.bits[line * self.width * self.cell..][..self.width * self.cell];
        for x in from / COLUMNS..to.div_ceil(COLUMNS) {
            let bits = &line[x * self.cell..][words.clone()];
            let start = x * COLUMNS;
            out[x] += if from <= start && start + COLUMNS <= to {
                bits.iter().map(|b| b.count_ones()).sum::<u32>()
            } else {
                let mut clip = [0; WORDS];
                mark(
                    &mut clip,
                    from.max(start) - start,
                    to.min(start + COLUMNS) - start,
                );
                let visible = bits.iter().zip(clip.iter().cycle());
                visible.map(|(b, c)| (b & c).count_ones()).sum()
            };
        }
    }
}

/// Zona entre dos bordes que no se cruzan. `x` es su posición en la primera
/// fila y `slope` lo que avanzan en cada una, en columnas de la rejilla.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Piece {
    rows: [u32; 2],
    x: [i64; 2],
    slope: [i64; 2],
}
impl Piece {
    fn draw(&self, first: usize, phases: &[i64], mask: &mut Mask) {
        let [from, to] = self.rows.map(|y| y as usize);
        let start = from.max(first);
        let end = to.min(first + phases.len());
        if start >= end {
            return;
        }
        let limit = (mask.width * COLUMNS) as i64;
        let steps = [start - from, end - 1 - from].map(|k| k as i64);
        let [mut l, mut r] = [0, 1].map(|i| self.x[i] + steps[0] * self.slope[i]);
        let last = [0, 1].map(|i| self.x[i] + steps[1] * self.slope[i]);
        let rows = (start - first..).zip(&phases[start - first..end - first]);
        // Dos filas de margen a cada lado por el escalonado de las muestras.
        let inside = 1 << FRACTION..(limit - 1) << FRACTION;
        if [l, r, last[0], last[1]].iter().all(|x| inside.contains(x)) {
            for (y, phase) in rows {
                let a = ((l + phase) >> FRACTION) as usize;
                let b = ((r + phase) >> FRACTION) as usize;
                l += self.slope[0];
                r += self.slope[1];
                mask.mark_near(y, a, b);
            }
            return;
        }
        for (y, phase) in rows {
            let a = ((l + phase) >> FRACTION).max(0);
            let b = ((r + phase) >> FRACTION).min(limit);
            l += self.slope[0];
            r += self.slope[1];
            if a < b {
                mask.mark(y, a as usize, b as usize);
            }
        }
    }
}

#[derive(Default)]
struct Shapes {
    pieces: Vec<Piece>,
    other: Path,
    size: (usize, usize),
    scale: usize,
    direction: f64,
    work: f64,
    thin: usize,
    boxes: usize,
}
impl Shapes {
    fn accept(&mut self, area: f64, cost: f64) -> Option<()> {
        if self.work + cost > WORK || area * self.direction < 0. {
            return None;
        }
        self.work += cost;
        self.direction = area;
        Some(())
    }
    /// Añade la zona entre dos bordes, cada uno con su punto y su pendiente.
    fn add(&mut self, rows: std::ops::Range<usize>, edges: [(Point, f64); 2]) {
        let end = rows.end.min(self.size.1 * self.scale);
        if rows.start >= end {
            return;
        }
        let scale = self.scale as f64;
        let at = |row: usize, (p, slope): (Point, f64)| {
            p[0] + ((row as f64 + 0.5) / scale - p[1]) * slope
        };
        // Los dos bordes pueden coincidir en un extremo, nunca en los dos.
        let side = |[a, b]: [(Point, f64); 2]| {
            at(rows.start, a) + at(end - 1, a) <= at(rows.start, b) + at(end - 1, b)
        };
        let edges = if side(edges) {
            edges
        } else {
            [edges[1], edges[0]]
        };
        let columns = COLUMNS as f64 * UNIT;
        // La parte entera de la posición es la primera muestra a la derecha.
        let bias = (UNIT * 0.5) as i64 - 1;
        self.pieces.push(Piece {
            rows: [rows.start as u32, end as u32],
            x: edges.map(|e| (at(rows.start, e) * columns) as i64 + bias),
            slope: edges.map(|(_, slope)| (slope * columns / scale) as i64),
        });
    }
    fn triangle(&mut self, [a, b, c]: [Point; 3]) -> Option<()> {
        let distance = |p: Point, q: Point| (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2);
        // Al ampliar la vista un extremo fino puede acercarse al píxel.
        // El área del triángulo sigue acotada por su lado más largo.
        if distance(a, b).min(distance(b, c)).min(distance(c, a)) > 1. {
            return None;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if area == 0. {
            return Some(());
        }
        let mut points = [a, b, c];
        points.sort_unstable_by(|a, b| a[1].total_cmp(&b[1]));
        let [lo, mid, hi] = points;
        let scale = self.scale;
        let first = sample(lo[1], scale);
        let last = sample(hi[1], scale);
        let left = a[0].min(b[0]).min(c[0]);
        let right = a[0].max(b[0]).max(c[0]);
        let dx = right - left;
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
        if right <= 0. || left >= self.size.0 as f64 {
            return Some(());
        }
        let middle = sample(mid[1], scale);
        let edge = |from: Point, to: Point| (from, (to[0] - from[0]) / (to[1] - from[1]));
        for (rows, p, q) in [(first..middle, lo, mid), (middle..last, mid, hi)] {
            if !rows.is_empty() {
                self.add(rows, [edge(lo, hi), edge(p, q)]);
            }
        }
        Some(())
    }
    fn rectangle(&mut self, [a, b, c, d]: [Point; 4]) -> Option<()> {
        let axis = |p: Point, q: Point| (p[0] == q[0]) != (p[1] == q[1]);
        if !axis(a, b)
            || !axis(b, c)
            || !axis(c, d)
            || !axis(d, a)
            || a[0] == c[0]
            || a[1] == c[1]
            || b == d
            || self.boxes >= BOXES
        {
            return None;
        }
        let area = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
        if area == 0. {
            return None;
        }
        let width = self.size.0 as f64;
        let [l, r] = [a[0].min(c[0]), a[0].max(c[0])];
        let [t, u] = [a[1].min(c[1]), a[1].max(c[1])];
        self.accept(area, (u - t + 1.) * (r - l + 1.))?;
        self.boxes += 1;
        let rows = sample(t, self.scale)..sample(u, self.scale);
        let [l, r] = [l, r].map(|x| ([x.clamp(-1., width + 1.), t], 0.));
        self.add(rows, [l, r]);
        Some(())
    }
}

impl Shapes {
    // Al recorrer un puente de ida y vuelta, sus dos aristas se cancelan.
    fn read<'a>(&mut self, runs: impl Iterator<Item = &'a [Point]>) -> Option<()> {
        let mut chain = Vec::new();
        for run in runs {
            chain.clear();
            for &p in run.iter().chain(run.first()) {
                let n = chain.len();
                if n > 0 && chain[n - 1] == p {
                    continue;
                }
                if n >= 2 && chain[n - 2] == p {
                    chain.pop();
                } else if n >= 3
                    && chain[n - 3] == p
                    && self.triangle([p, chain[n - 2], chain[n - 1]]).is_some()
                {
                    chain.truncate(n - 2);
                } else if n >= 4
                    && chain[n - 4] == p
                    && self
                        .rectangle([p, chain[n - 3], chain[n - 2], chain[n - 1]])
                        .is_some()
                {
                    chain.truncate(n - 3);
                } else {
                    chain.push(p);
                }
            }
            if chain.len() > 1 {
                // Solo se han extraído vueltas cerradas. Conservar también
                // los puentes que van y vuelven por el resto del contorno.
                if self.other.points.len() + chain.len() > DENSE {
                    return None;
                }
                self.other.starts.push(self.other.points.len());
                self.other.points.extend_from_slice(&chain);
            }
        }
        Some(())
    }
    /// Suma la parte siguiente del trazado, menos sus piezas.
    fn join(&mut self, next: &Self) -> Option<()> {
        self.work += next.work;
        self.thin += next.thin;
        self.boxes += next.boxes;
        if self.work > WORK || self.boxes > BOXES || self.direction * next.direction < 0. {
            return None;
        }
        if self.direction == 0. {
            self.direction = next.direction;
        }
        Some(())
    }
}
/// Barrer juntos los contornos restantes. Un agujero puede anular una vuelta
/// exterior. Si también podría anular piezas de la trama, la unión por bits
/// perdería información y hay que conservar todas las vueltas.
fn add_contours(parts: &[Shapes], all: &mut Shapes, budget: usize, samples: usize) -> Option<()> {
    let n: usize = parts.iter().map(|p| p.other.points.len()).sum();
    if n == 0 {
        return Some(());
    }
    if n > DENSE {
        return None;
    }
    let (width, height) = all.size;
    // Las curvas y los huecos conservan el mismo barrido que en un
    // relleno normal. Solo las piezas finas necesitan la rejilla extra.
    let repeat = all.scale / samples;
    let band = 0..height * samples;
    // Durante el barrido conviven los vértices, las filas y sus cruces.
    // Reservar margen para el crecimiento de cada vector de cruces.
    let fixed = band.len() * size_of::<Crossings>() + n * (size_of::<Point>() + size_of::<usize>());
    let limit = budget.checked_sub(fixed)? / (2 * size_of::<(f64, i32)>());
    let mut path = Path::default();
    path.points.try_reserve_exact(n).ok()?;
    for part in parts {
        let base = path.points.len();
        path.starts
            .extend(part.other.starts.iter().map(|&i| i + base));
        path.points.extend_from_slice(&part.other.points);
    }
    let mut rows = Vec::new();
    rows.try_reserve_exact(band.len()).ok()?;
    rows.resize_with(band.len(), Crossings::default);
    let active = batch::scan(
        &path,
        samples,
        samples,
        height,
        &band,
        0,
        limit.min(batch::CROSSINGS),
        &mut rows,
    )
    .ok()?;
    for y in active {
        let row = &mut rows[y];
        let edges = row.sorted(row.len);
        let mut winding = 0;
        let mut left = 0.;
        for &(x, step) in edges {
            let right = x.clamp(0., width as f64);
            if left < right && winding != 0 {
                // En el borde izquierdo el signo del cruce es el opuesto
                // al del área orientada del contorno.
                if f64::from(winding) * all.direction > 0. || all.pieces.len() >= BOXES {
                    return None;
                }
                all.add(
                    y * repeat..(y + 1) * repeat,
                    [left, right].map(|x| ([x, 0.], 0.)),
                );
            }
            winding += step;
            left = right;
        }
    }
    Some(())
}
/// Combina las piezas de las distintas partes. Un plano puede escribir muchas
/// veces la misma línea sin cambiar el resultado. Si se agotan los sondeos
/// puede quedar una copia de más, pero nunca se omite una pieza distinta.
fn unique(parts: &[Shapes]) -> Vec<Piece> {
    let total = parts.iter().map(|part| part.pieces.len()).sum::<usize>();
    let size = (2 * total).next_power_of_two();
    let mut seen = vec![0u32; size];
    let mut kept: Vec<Piece> = Vec::with_capacity(total);
    for &piece in parts.iter().flat_map(|part| &part.pieces) {
        let key = [piece.x[0], piece.slope[1], i64::from(piece.rows[0])];
        let hash = key.iter().fold(0u64, |hash, &v| {
            (hash.rotate_left(26) ^ v as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        });
        let slot = (hash >> 32) as usize;
        // Comprobar hasta cuatro vecinos. Una colisión aislada no debe
        // expulsar la pieza anterior ni disparar el coste de buscarla.
        let mut i = slot & (size - 1);
        for _ in 1..4 {
            if seen[i] == 0 || kept[seen[i] as usize - 1] == piece {
                break;
            }
            i = (i + 1) & (size - 1);
        }
        if seen[i] == 0 || kept[seen[i] as usize - 1] != piece {
            kept.push(piece);
            seen[i] = kept.len() as u32;
        }
    }
    kept
}
fn contours(
    path: &Path,
    size: (usize, usize),
    samples: usize,
    scale: usize,
    jobs: usize,
    budget: usize,
) -> Option<Vec<Piece>> {
    if !path.boxes.is_empty() {
        return None;
    }
    let jobs = jobs
        .min(path.points.len() / DENSE)
        .min(path.starts.len())
        .max(1);
    let each = path.starts.len().div_ceil(jobs);
    let read = |part: usize| {
        let mut shapes = Shapes {
            size,
            scale,
            ..Shapes::default()
        };
        let runs = path.contours().skip(part * each).take(each);
        shapes.read(runs).map(|()| shapes)
    };
    let parts: Vec<_> = std::thread::scope(|scope| {
        let read = &read;
        let rest: Vec<_> = (1..jobs).map(|i| scope.spawn(move || read(i))).collect();
        let first = read(0);
        let rest = rest.into_iter().map(|job| job.join().ok().flatten());
        std::iter::once(first).chain(rest).collect()
    });
    let parts = parts.into_iter().collect::<Option<Vec<_>>>()?;
    let mut all = Shapes {
        size,
        scale,
        ..Shapes::default()
    };
    for part in &parts {
        all.join(part)?;
    }
    if all.thin <= 1024 {
        return None;
    }
    add_contours(&parts, &mut all, budget, samples)?;
    let mut pieces = unique(&parts);
    pieces.append(&mut all.pieces);
    Some(pieces)
}
impl Canvas {
    pub(super) fn density(
        &mut self,
        path: &Path,
        ink: Ink,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool> {
        if path.points.len() < DENSE {
            return Ok(false);
        }
        let samples = self.samples;
        let w = self.width;
        let budget = self.limit.saturating_sub(w * self.height * samples * 3);
        // Si la rejilla fina no cabe en una banda de una fila, conservar
        // la resolución anterior en vez de rechazar el dibujo.
        let line = w * samples * WORDS * size_of::<u64>();
        let sub = ROWS
            .div_ceil(samples)
            .min((budget / line).max(4_usize.div_ceil(samples)));
        let scale = sub * samples;
        let Some(pieces) = contours(
            path,
            self.dimensions(),
            samples,
            scale,
            self.threads,
            budget,
        ) else {
            return Ok(false);
        };
        self.materialize();
        // Cada trabajador mantiene solo una banda de máscaras.
        let line = w * scale * WORDS * size_of::<u64>();
        let band = (BAND_BYTES / line).clamp(1, 6);
        let jobs = self
            .threads
            .min(budget / line)
            .min(self.height.div_ceil(band));
        if jobs == 0 {
            return Err(Limit);
        }
        let height = (budget / jobs / line).min(band);
        let clip = &self.clip.0;
        let phases: Vec<_> = (0..self.height * scale)
            .map(|y| (phase(y) * UNIT) as i64)
            .collect();
        // Cada banda mira todas las piezas, y casi todas quedan fuera. Las filas
        // solas caben en la caché.
        let spans: Vec<_> = pieces.iter().map(|piece| piece.rows).collect();
        // Una trama suele ser más densa por el centro y los núcleos pueden
        // ser distintos. Cada hilo toma la banda siguiente al acabar la suya.
        let stride = height * samples * w;
        let bands = self.pixels.chunks_mut(stride).enumerate();
        share_cancellable(jobs, bands, stop, |next| {
            let mut mask = Mask::new(w, height, scale);
            let mut counts = vec![0; w];
            while let Some((i, rows)) = next() {
                let first = i * height;
                let lines = rows.len() / (samples * w);
                mask.bits.fill(0);
                let phases = &phases[first * scale..(first + lines) * scale];
                let near = [first * scale, (first + lines) * scale].map(|y| y as u32);
                for (piece, [from, to]) in pieces.iter().zip(&spans) {
                    if *from < near[1] && *to > near[0] {
                        piece.draw(first * scale, phases, &mut mask);
                    }
                }
                for (j, row) in rows.chunks_exact_mut(w).enumerate() {
                    let (y, part) = (j / samples, j % samples * sub);
                    counts.fill(0);
                    for &span in clip[first * samples + j].spans() {
                        mask.count(y, part..part + sub, span, &mut counts);
                    }
                    for (x, (pixel, &n)) in row.iter_mut().zip(&counts).enumerate() {
                        if n > 0 {
                            // Una única muestra entre 512 se redondearía siempre
                            // a cero en un canal de ocho bits. Repartir el residuo
                            // por píxeles, en coordenadas independientes de la banda.
                            let n = n as usize;
                            let hits = if n < sub {
                                if (x + first + y) % sub >= n {
                                    continue;
                                }
                                sub
                            } else {
                                n
                            };
                            mix(pixel, ink, hits as f32 / (COLUMNS * sub) as f32);
                        }
                    }
                }
            }
        })?;
        Ok(true)
    }
}
/// Muestras visibles de cada píxel de una fila, desde la columna `x`.
pub(super) fn visible(clip: &Row, mut x: usize) -> impl FnMut() -> u64 {
    let mut spans = clip.spans().iter().peekable();
    move || {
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
        x += 1;
        visible
    }
}

pub(super) fn mix(p: &mut Color, ink: Ink, a: f32) {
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
    fn marks_cover_the_same_samples_with_any_length() {
        let (width, height, scale) = (3, 2, 4);
        let columns = width * COLUMNS;
        for y in 0..height * scale {
            for from in [1, 2, 63, 64, 65, 255, 256, 257, 511, 700] {
                for to in (from..from + 70).chain([columns / 2, columns - 1]) {
                    let to = to.min(columns - 1);
                    let mut near = Mask::new(width, height, scale);
                    near.mark_near(y, from, to);
                    let mut plain = Mask::new(width, height, scale);
                    if from < to {
                        plain.mark(y, from, to);
                    }
                    assert_eq!(near.bits, plain.bits, "{y} {from} {to}");
                    for i in 0..columns {
                        let at = near.word(y, i / BITS);
                        let inside = (from..to).contains(&i);
                        assert_eq!(near.bits[at] >> (i % BITS) & 1 == 1, inside);
                    }
                    let total: u32 = near.bits.iter().map(|b| b.count_ones()).sum();
                    assert_eq!(total as usize, to.saturating_sub(from));
                    // El recorte parte el tramo por cualquier columna.
                    let mut counts = vec![0; width];
                    for span in [[-3., 0.6], [0.6, 1.75], [1.75, 9.]] {
                        near.count(y / scale, y % scale..y % scale + 1, span, &mut counts);
                    }
                    assert_eq!(counts.iter().sum::<u32>(), total);
                }
            }
        }
    }

    #[test]
    fn a_piece_does_not_depend_on_the_band_that_draws_it() {
        let size = (20, 40);
        let phases: Vec<_> = (0..160).map(|y| (phase(y) * UNIT) as i64).collect();
        for (from, to) in [([3.2, -7.], [15.1, 61.]), ([19.9, 2.], [-4., 33.])] {
            for wide in [0.0007f64, 0.031, 0.9, 7.] {
                let mut shapes = Shapes {
                    size,
                    scale: 4,
                    ..Shapes::default()
                };
                let end = [from[0] + wide.min(0.19), from[1]];
                shapes.triangle([from, end, to]).unwrap();
                let corners = [[from[0], 1.5], [from[0] + wide, 1.5]];
                let below = corners.map(|[x, _]| [x, 30.25]);
                shapes
                    .rectangle([corners[0], corners[1], below[1], below[0]])
                    .unwrap();
                let draw = |height: usize| {
                    let mut lines = Vec::new();
                    for first in (0..40).step_by(height) {
                        let mut mask = Mask::new(20, height, 4);
                        let band = first * 4..(first + height).min(40) * 4;
                        for piece in &shapes.pieces {
                            piece.draw(band.start, &phases[band.clone()], &mut mask);
                        }
                        lines.extend(mask.bits.into_iter().take(band.len() * 20 * WORDS));
                    }
                    lines
                };
                let whole = draw(40);
                assert!(whole.iter().any(|&b| b != 0));
                for height in [1, 3, 8] {
                    assert!(draw(height) == whole, "{height} {wide}");
                }
            }
        }
    }

    #[test]
    fn collisions_do_not_discard_different_edges() {
        // La pendiente izquierda no interviene en la clave.
        let piece = |slope| Piece {
            rows: [0, 8],
            x: [3, 100],
            slope: [slope, 1],
        };
        let part = Shapes {
            pieces: (0..4).chain(0..4).map(piece).collect(),
            ..Shapes::default()
        };
        assert_eq!(unique(&[part]), (0..4).map(piece).collect::<Vec<_>>());
        let part = Shapes {
            pieces: (0..9).cycle().take(27).map(piece).collect(),
            ..Shapes::default()
        };
        let kept = unique(&[part]);
        assert!((0..9).all(|s| kept.contains(&piece(s))));
    }

    #[test]
    fn repeated_pieces_are_drawn_once() {
        let piece = |i: i64| Piece {
            rows: [3, 9],
            x: [i << FRACTION, (i + 1) << FRACTION],
            slope: [i, 5],
        };
        // La serie entera aparece seis veces en sitios lejanos, y cada parte del
        // trazado tiene dos.
        let part = |copies: i64| Shapes {
            pieces: (0..copies * 5000).map(|i| piece(i % 5000)).collect(),
            ..Shapes::default()
        };
        let pieces = unique(&[part(2), part(0), part(4)]);
        assert!((5000..10_000).contains(&pieces.len()), "{}", pieces.len());
        let kept: std::collections::HashSet<_> = pieces.iter().copied().collect();
        assert!((0..5000).all(|i| kept.contains(&piece(i))));
        assert!(unique(&[part(0)]).is_empty() && unique(&[]).is_empty());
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
            assert!(c.density(&path, [0.; 3], &|| false).unwrap());
            c.finish()
        };
        let a = render(800, 1 << 20);
        // Una fila de píxeles es la banda más pequeña.
        assert_eq!(a, render(1600, 72 + 3 * 4 * WORDS * 8));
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
                assert!(canvas.density(&path, [90., 20., 0.], &|| false).unwrap());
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
        assert!(contours(&reverse, (12, 6), 4, 4, 1, 1 << 20).is_none());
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
        assert!(c.density(&path, [0.; 3], &|| false).unwrap());
        let img = c.finish();
        assert_eq!(
            &img[13..18],
            &[[128; 3], [0; 3], [255; 3], [0; 3], [255; 3]]
        );
    }
}
