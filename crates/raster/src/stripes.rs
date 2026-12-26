//! Recortes seguidos sobre un fondo que cubre la página. Entre dos recortes
//! solo cambia el color de lo que sigue visible, así que cada franja de filas
//! puede aplicar toda la serie sin esperar a las demás.
use super::*;

/// Lado de un contorno. Sus cruces se calculan desde su primera subfila y no
/// dependen de la franja que los pide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Side {
    pub first: u32,
    pub end: u32,
    x: f64,
    step: f64,
}
impl Side {
    /// `a` es el extremo de menor ordenada. `first` y `end` son las subfilas
    /// de sus dos extremos sin limitar a la superficie.
    #[inline]
    pub fn new([a, b]: [Point; 2], [first, end]: [usize; 2], samples: f64) -> Self {
        let slope = (b[0] - a[0]) / (b[1] - a[1]);
        let inverse = samples.recip();
        Self {
            first: first as u32,
            end: end as u32,
            x: a[0] + ((first as f64 + 0.5) * inverse - a[1]) * slope,
            step: slope * inverse,
        }
    }
    #[inline]
    pub fn at(&self, row: usize) -> f64 {
        self.x + f64::from(row as u32 - self.first) * self.step
    }
}

/// Lados seguidos con el mismo sentido dentro de una franja. Cruzan una vez
/// cada subfila entre `first` y `end`, que se cuentan desde la de la franja.
#[derive(Clone, Copy)]
struct Chain {
    layer: u32,
    /// Primer vértice y lados que siguen, negativos si van hacia arriba.
    from: u32,
    count: i16,
    first: u8,
    end: u8,
}
impl Chain {
    fn sign(&self) -> i32 {
        i32::from(self.count.signum())
    }
}
struct Layer {
    odd: bool,
    ink: Ink,
    disc: Disc,
}
/// Círculo que ningún lado toca y que queda dentro del recorte.
#[derive(Clone, Copy, Default)]
struct Disc {
    center: Point,
    square: f64,
}
/// Distancia de un punto a los lados de un contorno, al cuadrado, y vueltas que
/// da a su alrededor.
struct Around {
    square: f64,
    winding: i32,
}
impl Around {
    fn side(&mut self, a: Point, b: Point) {
        let d = [b[0] - a[0], b[1] - a[1]];
        let cross = a[0] * b[1] - a[1] * b[0];
        // Lados a la derecha del centro que cruzan su horizontal.
        if (a[1] <= 0.) != (b[1] <= 0.) && (cross > 0.) == (d[1] > 0.) {
            self.winding += if d[1] > 0. { 1 } else { -1 };
        }
        let ends = [a, b].map(|p| p[0] * p[0] + p[1] * p[1]);
        let length = d[0] * d[0] + d[1] * d[1];
        let along = -(a[0] * d[0] + a[1] * d[1]);
        let near = if length * SHORT < ends[1] {
            // Un lado corto apenas se acerca más que sus extremos.
            ends[0].min(ends[1]) - length / 4.
        } else if along <= 0. {
            ends[0]
        } else if along >= length {
            ends[1]
        } else {
            cross * cross / length
        };
        self.square = self.square.min(near);
    }
    /// Los mismos lados a la vez, si todos son cortos y ninguno cruza la
    /// horizontal del centro.
    fn sides(&mut self, points: &[Point; SIDES + 1], center: Point) -> bool {
        let [x, y] = [0, 1].map(|k| points.map(|p| p[k] - center[k]));
        let mut ends = [0.; SIDES + 1];
        for ((end, x), y) in ends.iter_mut().zip(&x).zip(&y) {
            *end = x * x + y * y;
        }
        let mut near = [0.; SIDES];
        let mut other = false;
        for i in 0..SIDES {
            let (dx, dy) = (x[i + 1] - x[i], y[i + 1] - y[i]);
            let length = dx * dx + dy * dy;
            let least = if ends[i] < ends[i + 1] {
                ends[i]
            } else {
                ends[i + 1]
            };
            near[i] = least - length / 4.;
            other |= (length * SHORT >= ends[i + 1]) | ((y[i] <= 0.) != (y[i + 1] <= 0.));
        }
        if !other {
            self.square = near.into_iter().fold(self.square, f64::min);
        }
        !other
    }
}
/// Veces que la distancia al centro supera a un lado corto, al cuadrado.
const SHORT: f64 = 1024.;
/// Lados que se miden a la vez.
const SIDES: usize = 4;
impl Disc {
    fn new(path: &Path, odd: bool) -> Self {
        let Some(&first) = path.points.first() else {
            return Self::default();
        };
        let [mut lo, mut hi] = [first; 2];
        for p in &path.points {
            for k in [0, 1] {
                lo[k] = if p[k] < lo[k] { p[k] } else { lo[k] };
                hi[k] = if p[k] > hi[k] { p[k] } else { hi[k] };
            }
        }
        let center = [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.];
        let mut around = Around {
            square: f64::INFINITY,
            winding: 0,
        };
        for points in path.contours().filter(|points| points.len() > 2) {
            let from = |p: Point| [p[0] - center[0], p[1] - center[1]];
            around.side(from(points[points.len() - 1]), from(points[0]));
            let mut rest = points;
            while let Some(block) = rest.first_chunk() {
                if !around.sides(block, center) {
                    for p in block.windows(2) {
                        around.side(from(p[0]), from(p[1]));
                    }
                }
                rest = &rest[SIDES..];
            }
            for p in rest.windows(2) {
                around.side(from(p[0]), from(p[1]));
            }
        }
        let winding = around.winding;
        let inside = if odd { winding & 1 != 0 } else { winding != 0 };
        // El margen cubre el redondeo de los cruces.
        let radius = around.square.sqrt() - 1e-6;
        Self {
            center,
            square: if inside && radius > 0. && radius < 1e9 {
                radius * radius
            } else {
                0.
            },
        }
    }
    /// Del primero al último de los grupos cuyo borde izquierdo no contiene, y
    /// lo mismo con el derecho.
    #[inline]
    fn outside(&self, boxes: &Boxes) -> [std::ops::Range<usize>; 2] {
        let [x, y] = self.center;
        let mut out = [[0u8; GROUPS]; 2];
        let [left, right] = &mut out;
        for k in 0..GROUPS {
            let (l, r) = (boxes.left[k] - x, boxes.right[k] - x);
            let (t, b) = (y - boxes.top[k], boxes.bottom[k] - y);
            let dy = if t > b { t } else { b };
            let alive = l < r;
            left[k] = u8::from((l * l + dy * dy > self.square) & alive);
            right[k] = u8::from((r * r + dy * dy > self.square) & alive);
        }
        out.map(|out| {
            let out = u64::from_le_bytes(out);
            out.trailing_zeros() as usize / 8..GROUPS - out.leading_zeros() as usize / 8
        })
    }
}
/// Cajas de lo visible en cada grupo de subfilas. Las que no contienen nada
/// quedan del revés.
struct Boxes {
    left: [f64; GROUPS],
    right: [f64; GROUPS],
    top: [f64; GROUPS],
    bottom: [f64; GROUPS],
}
impl Boxes {
    const EMPTY: Self = Self {
        left: [f64::INFINITY; GROUPS],
        right: [f64::NEG_INFINITY; GROUPS],
        top: [f64::INFINITY; GROUPS],
        bottom: [f64::NEG_INFINITY; GROUPS],
    };
}

/// Reparto de las subfilas visibles en franjas.
#[derive(Clone, PartialEq)]
pub(crate) struct Cuts {
    samples: usize,
    /// Subfilas de una franja, siempre píxeles enteros.
    lanes: usize,
    live: std::ops::Range<usize>,
}
impl Cuts {
    /// Si unos recortes preparados con este reparto sirven para otra zona
    /// visible, que solo puede haber encogido.
    pub fn covers(&self, samples: usize, live: &std::ops::Range<usize>) -> bool {
        self.samples == samples
            && (live.is_empty() || self.live.start <= live.start && live.end <= self.live.end)
    }
    /// Las franjas del borde de la zona visible se agotan antes que las del
    /// centro, así que cada hilo debe poder tomar varias.
    pub fn new(samples: usize, live: std::ops::Range<usize>, threads: usize) -> Self {
        let mut lanes = LANES;
        while lanes > 2 * BLOCK && live.len() < 5 * threads * lanes {
            lanes /= 2;
        }
        Self {
            samples,
            lanes: (lanes / samples).max(1) * samples,
            live,
        }
    }
    fn row(&self, y: f64) -> usize {
        first_sample(y * self.samples as f64)
    }
}
/// Serie de recortes. Tras cada uno, la zona visible toma su color.
#[derive(Default)]
pub(crate) struct Layers {
    /// Contornos cerrados, cada uno desde su vértice más bajo.
    points: Vec<Point>,
    /// Primera subfila visible que no precede a cada vértice.
    rows: Vec<u32>,
    /// Lo que toca a cada franja, en el orden en que lo va a leer.
    shelves: Vec<Vec<Chain>>,
    layers: Vec<Layer>,
    bytes: usize,
}
/// Memoria de un vértice.
const VERTEX: usize = size_of::<Point>() + size_of::<u32>();
impl Layers {
    pub fn len(&self) -> usize {
        self.layers.len()
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    /// Vacía la serie y conserva hasta `most` bytes para otra.
    pub fn clear(&mut self, most: usize) {
        let chains: usize = self.shelves.iter().map(Vec::capacity).sum();
        let kept = chains * size_of::<Chain>() + self.points.capacity() * VERTEX;
        if kept > most {
            *self = Self::default();
            return;
        }
        self.points.clear();
        self.rows.clear();
        self.shelves.iter_mut().for_each(Vec::clear);
        self.layers.clear();
        self.bytes = 0;
    }
    pub fn tint(&mut self, count: usize, ink: Ink) {
        for layer in self.layers.iter_mut().take(count) {
            layer.ink = ink;
        }
    }
    /// Añade un recorte si cabe en `budget`.
    pub fn push(
        &mut self,
        (path, odd): (&Path, bool),
        ink: Ink,
        cuts: &Cuts,
        budget: usize,
    ) -> Result<()> {
        if self.layers.is_empty() {
            let shelves = cuts.live.end.div_ceil(cuts.lanes);
            if self.shelves.len() < shelves {
                self.shelves.resize_with(shelves, Vec::new);
            }
            self.bytes = self.shelves.len() * size_of::<Vec<Chain>>();
        }
        // Cada lado que pasa de una franja a otra añade una cadena a las dos.
        let most = path.points.len() * (VERTEX + size_of::<Chain>());
        if self.bytes + most + size_of::<Layer>() > budget || path.points.len() >= 1 << 15 {
            return Err(Limit);
        }
        for points in path.contours().filter(|points| points.len() > 2) {
            // Al empezar por el vértice más bajo ninguna cadena queda partida.
            let mut low = 0;
            for (i, p) in points.iter().enumerate() {
                if p[1] < points[low][1] {
                    low = i;
                }
            }
            let start = self.points.len();
            self.points.extend_from_slice(&points[low..]);
            self.points.extend_from_slice(&points[..=low]);
            let row = |p: &Point| cuts.row(p[1]).clamp(cuts.live.start, cuts.live.end) as u32;
            self.rows.extend(self.points[start..].iter().map(row));
            self.bytes += (points.len() + 1) * VERTEX;
            let mut from = start;
            let mut sign = 0;
            for i in start + 1..self.rows.len() {
                let next = self.rows[i].cmp(&self.rows[i - 1]) as i32;
                // Un lado que no llega a ninguna subfila no cambia el sentido.
                if next != 0 && next != sign {
                    self.chain([from, i - 1], sign, cuts.lanes);
                    (from, sign) = (i - 1, next);
                }
            }
            self.chain([from, self.rows.len() - 1], sign, cuts.lanes);
        }
        self.bytes += size_of::<Layer>();
        self.layers.push(Layer {
            odd,
            ink,
            disc: Disc::new(path, odd),
        });
        Ok(())
    }
    /// Reparte entre las franjas unos lados con el mismo sentido.
    fn chain(&mut self, [from, to]: [usize; 2], sign: i32, lanes: usize) {
        let layer = self.layers.len() as u32;
        let rows = &self.rows[from..=to];
        // Siempre desde la primera subfila.
        let at = |k: usize| match sign {
            -1 => rows[rows.len() - 1 - k],
            _ => rows[k],
        };
        let (mut row, last) = (at(0), at(rows.len() - 1));
        let mut k = 0;
        while row < last {
            let i = row as usize / lanes;
            let end = last.min(((i + 1) * lanes) as u32);
            let first = k;
            while at(k) < end {
                k += 1;
            }
            let origin = (i * lanes) as u32;
            self.shelves[i].push(Chain {
                layer,
                from: match sign {
                    -1 => to - k,
                    _ => from + first,
                } as u32,
                count: (k - first) as i16 * sign as i16,
                first: (row - origin) as u8,
                end: (end - origin) as u8,
            });
            self.bytes += size_of::<Chain>();
            // El último lado puede seguir en la franja siguiente.
            k -= usize::from(at(k) > end);
            row = end;
        }
    }
    /// Lados de una cadena que cruzan unas subfilas, desde la primera.
    #[inline]
    fn sides(
        &self,
        chain: &Chain,
        [from, to]: [usize; 2],
        cuts: &Cuts,
        mut visit: impl FnMut(Side, std::ops::Range<usize>),
    ) {
        let from_point = chain.from as usize;
        let vertices = from_point..=from_point + usize::from(chain.count.unsigned_abs());
        let (points, rows) = (&self.points[vertices.clone()], &self.rows[vertices]);
        let mut side = |k: usize, next: usize| {
            let [mut first, end] = [rows[k] as usize, rows[next] as usize];
            let range = from.max(first)..to.min(end);
            if range.start < range.end {
                if first == cuts.live.start {
                    // El cruce se calcula desde el primero del lado, aunque
                    // quede fuera de la zona visible.
                    first = cuts.row(points[k][1]);
                }
                let ends = [points[k], points[next]];
                visit(Side::new(ends, [first, end], cuts.samples as f64), range);
            }
        };
        if chain.count > 0 {
            (1..rows.len()).for_each(|k| side(k - 1, k));
        } else {
            (1..rows.len()).rev().for_each(|k| side(k, k - 1));
        }
    }
}

/// Subfilas de una franja, como mucho las de un píxel con 64 muestras.
const LANES: usize = 64;
/// Subfilas que se calculan a la vez.
const BLOCK: usize = 8;
const STEPS: [f64; BLOCK] = [0., 1., 2., 3., 4., 5., 6., 7.];
/// Grupos de subfilas de una franja que se miden por separado.
const GROUPS: usize = LANES / BLOCK;
/// Tramos de una subfila que se siguen por separado.
const SHEETS: usize = 8;
/// Cadenas de un recorte que se comparan a la vez en una franja.
const CHAINS: usize = 8;

/// Un tramo de cada subfila de una franja. En las que no queda nada los bordes
/// están del revés.
struct Sheet {
    left: [f64; LANES],
    right: [f64; LANES],
    /// Muestras visibles.
    samples: [[usize; 2]; LANES],
    /// Un borde que no pasa de aquí no descubre ninguna muestra.
    low: [f64; LANES],
    high: [f64; LANES],
    boxes: Boxes,
}
impl Sheet {
    const EMPTY: Self = Self {
        left: [f64::INFINITY; LANES],
        right: [f64::NEG_INFINITY; LANES],
        samples: [[0; 2]; LANES],
        low: [f64::NAN; LANES],
        high: [f64::NAN; LANES],
        boxes: Boxes::EMPTY,
    };
    #[inline]
    fn alive(&self, i: usize) -> bool {
        self.left[i] < self.right[i]
    }
    #[inline]
    fn set(&mut self, i: usize, [l, r]: Span, [a, b]: [usize; 2], scale: f64) {
        [self.left[i], self.right[i]] = [l, r];
        self.samples[i] = [a, b];
        [self.low[i], self.high[i]] = if a < b {
            [(a as f64 + 0.5) / scale, (b as f64 - 0.5) / scale]
        } else {
            // Ninguna comparación se cumple.
            [f64::NAN; 2]
        };
    }
    fn clear(&mut self, i: usize) {
        self.set(i, [f64::INFINITY, f64::NEG_INFINITY], [0; 2], 1.);
    }
    /// Mide los extremos de un grupo de subfilas.
    #[inline]
    fn measure(&mut self, group: usize) {
        self.measure_left(group);
        self.measure_right(group);
    }
    #[inline]
    fn measure_left(&mut self, group: usize) {
        let mut l = [f64::INFINITY; 2];
        for a in self.left.as_chunks::<BLOCK>().0[group].as_chunks::<2>().0 {
            for k in [0, 1] {
                l[k] = if a[k] < l[k] { a[k] } else { l[k] };
            }
        }
        self.boxes.left[group] = if l[0] < l[1] { l[0] } else { l[1] };
    }
    #[inline]
    fn measure_right(&mut self, group: usize) {
        let mut r = [f64::NEG_INFINITY; 2];
        for b in self.right.as_chunks::<BLOCK>().0[group].as_chunks::<2>().0 {
            for k in [0, 1] {
                r[k] = if b[k] > r[k] { b[k] } else { r[k] };
            }
        }
        self.boxes.right[group] = if r[0] > r[1] { r[0] } else { r[1] };
    }
    /// Mide también las alturas, tras aparecer o vaciarse alguna subfila.
    fn bound(&mut self, group: usize, origin: usize, samples: usize) {
        self.measure(group);
        let mut lanes = group * BLOCK..(group + 1) * BLOCK;
        let height = |row: usize| (origin + row) as f64 / samples as f64;
        let first = lanes.clone().find(|&i| self.alive(i));
        let last = lanes.rfind(|&i| self.alive(i));
        [self.boxes.top[group], self.boxes.bottom[group]] = match (first, last) {
            (Some(a), Some(b)) => [height(a), height(b + 1)],
            _ => [f64::INFINITY, f64::NEG_INFINITY],
        };
    }
}
/// Estado de una franja mientras recorre la serie.
struct Stripe<'a> {
    cuts: &'a Cuts,
    /// Primera subfila.
    origin: usize,
    rows: &'a mut [Row],
    sums: &'a mut [Ink],
    pixels: &'a [Color],
    width: usize,
    /// Si lo visible está en `sheets` en lugar de en `rows`.
    simple: bool,
    /// Tramos que quedan en `sheets`.
    alive: usize,
    /// Las primeras que pueden tener algún tramo.
    used: usize,
    /// Cadena que quedó a la izquierda en el último recorte de dos.
    first: usize,
    scratch: &'a mut Scratch,
}
struct Scratch {
    sheets: [Sheet; SHEETS],
    /// Cruces de cada cadena, con sitio para el último bloque.
    sides: [[f64; LANES + BLOCK]; CHAINS],
    events: Vec<Crossings>,
}
impl Scratch {
    fn new() -> Self {
        let mut events = Vec::new();
        events.resize_with(LANES, Crossings::default);
        Self {
            sheets: [Sheet::EMPTY; SHEETS],
            sides: [[0.; LANES + BLOCK]; CHAINS],
            events,
        }
    }
}
fn visible(row: &Row) -> impl Iterator<Item = &Span> {
    row.spans().iter().filter(|s| s[0] < s[1])
}
impl Stripe<'_> {
    /// Si un tramo contiene alguna muestra.
    fn sampled(&self, &span: &Span) -> bool {
        let [a, b] = range(span, self.width, self.cuts.samples);
        a < b
    }
    /// Pasa lo visible a `sheets` si caben los tramos de todas las subfilas.
    /// Cuando no caben, prescinde de los que no contienen ninguna muestra.
    fn load(&mut self) {
        let count = |all: bool| {
            let counts = self
                .rows
                .iter()
                .map(|row| visible(row).filter(|s| all || self.sampled(s)).count());
            counts.max().unwrap_or(0)
        };
        let whole = count(true);
        let all = whole <= SHEETS;
        self.used = if all { whole } else { count(false) };
        self.simple = self.used <= SHEETS;
        if !self.simple {
            return;
        }
        self.alive = 0;
        for k in 0..SHEETS {
            let mut sheet = Sheet::EMPTY;
            for (i, row) in self.rows.iter().enumerate() {
                let mut spans = visible(row).filter(|s| all || self.sampled(s));
                if let Some(&span) = spans.nth(k) {
                    let samples = self.cuts.samples;
                    let range = range(span, self.width, samples);
                    sheet.set(i, span, range, samples as f64);
                    self.alive += 1;
                }
            }
            for group in 0..GROUPS {
                sheet.bound(group, self.origin, self.cuts.samples);
            }
            self.scratch.sheets[k] = sheet;
        }
    }
    fn store(&mut self) {
        if !std::mem::take(&mut self.simple) {
            return;
        }
        let sheets = &self.scratch.sheets[..self.used];
        for (i, row) in self.rows.iter_mut().enumerate() {
            let alive = sheets.iter().filter(|sheet| sheet.alive(i));
            let mut spans = alive.map(|sheet| [sheet.left[i], sheet.right[i]]);
            *row = match (spans.next(), spans.next()) {
                (Some(a), Some(b)) => {
                    let mut spans: Vec<_> = [a, b].into_iter().chain(spans).collect();
                    spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
                    Row::Many(spans)
                }
                (span, _) => Row::One(span.unwrap_or_default()),
            };
        }
    }
    /// Color de las filas de píxeles y fondo de una subfila.
    #[inline]
    fn line(&mut self, row: usize) -> (&mut [Ink], &[Color]) {
        let y = match self.cuts.samples {
            4 => row / 4,
            n => row / n,
        };
        (
            &mut self.sums[y * self.width..(y + 1) * self.width],
            &self.pixels[row * self.width..(row + 1) * self.width],
        )
    }
    /// Cruces de unas cadenas con las subfilas de varios grupos.
    #[inline]
    fn trace(&mut self, series: &Layers, chains: &[Chain], groups: &std::ops::Range<usize>) {
        let lanes = groups.start * BLOCK..groups.end * BLOCK;
        let (from, to) = (self.origin + lanes.start, self.origin + lanes.end);
        for (edge, chain) in self.scratch.sides.iter_mut().zip(chains) {
            series.sides(chain, [from, to], self.cuts, |side, rows| {
                let start = rows.start - self.origin;
                let mut skipped = f64::from(rows.start as u32 - side.first);
                // Siempre bloques enteros. El lado siguiente, o las subfilas sin
                // cruces, pisan lo que sobra.
                let edge = &mut edge[start..start + rows.len().next_multiple_of(BLOCK)];
                for block in edge.as_chunks_mut::<BLOCK>().0 {
                    for (x, step) in block.iter_mut().zip(STEPS) {
                        *x = side.x + (skipped + step) * side.step;
                    }
                    skipped += BLOCK as f64;
                }
            });
            let first = usize::from(chain.first).clamp(lanes.start, lanes.end);
            let end = usize::from(chain.end).clamp(lanes.start, lanes.end);
            edge[lanes.start..first].fill(f64::INFINITY);
            edge[end..lanes.end].fill(f64::INFINITY);
        }
    }
    /// Recorte con dos cadenas ya calculadas en las mismas subfilas de la
    /// franja. Los demás grupos no cambian.
    fn squeeze(&mut self, k: usize, groups: std::ops::Range<usize>, ink: Ink) {
        for group in groups {
            let hits = self.narrow(k, group);
            if !self.cut_all(k, group, hits, ink) {
                self.scratch.sheets[k].measure(group);
            }
        }
    }
    /// Subfilas de un grupo que dejan muestras fuera. Si alguna se vacía, mide
    /// el grupo y devuelve verdadero.
    #[inline]
    fn cut_all(&mut self, k: usize, group: usize, mut hits: u64, ink: Ink) -> bool {
        let mut emptied = false;
        while hits != 0 {
            let i = group * BLOCK + hits.trailing_zeros() as usize / 8;
            hits &= hits - 1;
            emptied |= self.cut(k, i, ink);
        }
        if emptied {
            self.scratch.sheets[k].bound(group, self.origin, self.cuts.samples);
        }
        emptied
    }
    /// Recorte de dos cadenas que solo puede alcanzar los bordes izquierdos, o
    /// los derechos, porque los otros quedan dentro del círculo.
    fn squeeze_side<const RIGHT: bool>(
        &mut self,
        k: usize,
        series: &Layers,
        chains: &[Chain],
        groups: std::ops::Range<usize>,
        ink: Ink,
    ) {
        // Entre las dos cadenas está el círculo, así que ninguna pasa al otro
        // lado y basta con mirar una subfila.
        let sheet = &self.scratch.sheets[k];
        let Some(lane) = (groups.start * BLOCK..groups.end * BLOCK).find(|&i| sheet.alive(i))
        else {
            return;
        };
        let boxes = &sheet.boxes;
        let (l, r) = (boxes.left[lane / BLOCK], boxes.right[lane / BLOCK]);
        let index = self.first ^ usize::from(RIGHT);
        self.trace(series, &chains[index..=index], &groups);
        let x = self.scratch.sides[0][lane];
        if if RIGHT { x <= l } else { x >= r } {
            self.first ^= 1;
            let index = index ^ 1;
            self.trace(series, &chains[index..=index], &groups);
        }
        for group in groups {
            let Scratch { sheets, sides, .. } = &mut *self.scratch;
            let sheet = &mut sheets[k];
            let x = &sides[0].as_chunks::<BLOCK>().0[group];
            let mut hits = [0u8; BLOCK];
            if RIGHT {
                let right = &mut sheet.right.as_chunks_mut::<BLOCK>().0[group];
                let high = &sheet.high.as_chunks::<BLOCK>().0[group];
                for i in 0..BLOCK {
                    right[i] = if x[i] < right[i] { x[i] } else { right[i] };
                    hits[i] = u8::from(right[i] <= high[i]);
                }
            } else {
                let left = &mut sheet.left.as_chunks_mut::<BLOCK>().0[group];
                let low = &sheet.low.as_chunks::<BLOCK>().0[group];
                for i in 0..BLOCK {
                    left[i] = if x[i] > left[i] { x[i] } else { left[i] };
                    hits[i] = u8::from(left[i] > low[i]);
                }
            }
            if self.cut_all(k, group, u64::from_le_bytes(hits), ink) {
                continue;
            }
            let sheet = &mut self.scratch.sheets[k];
            if RIGHT {
                sheet.measure_right(group);
            } else {
                sheet.measure_left(group);
            }
        }
    }
    /// Acerca los bordes de un grupo a los lados calculados. Un octeto por
    /// subfila indica si deja muestras fuera.
    #[inline]
    fn narrow(&mut self, k: usize, group: usize) -> u64 {
        let Scratch { sheets, sides, .. } = &mut *self.scratch;
        let [u, v] = [0, 1].map(|c| &sides[c].as_chunks::<BLOCK>().0[group]);
        let sheet = &mut sheets[k];
        let left = &mut sheet.left.as_chunks_mut::<BLOCK>().0[group];
        let right = &mut sheet.right.as_chunks_mut::<BLOCK>().0[group];
        let low = &sheet.low.as_chunks::<BLOCK>().0[group];
        let high = &sheet.high.as_chunks::<BLOCK>().0[group];
        let mut hits = [0u8; BLOCK];
        for i in 0..BLOCK {
            let lo = if u[i] < v[i] { u[i] } else { v[i] };
            let hi = if u[i] < v[i] { v[i] } else { u[i] };
            left[i] = if lo > left[i] { lo } else { left[i] };
            right[i] = if hi < right[i] { hi } else { right[i] };
            hits[i] = u8::from((left[i] > low[i]) | (right[i] <= high[i]));
        }
        u64::from_le_bytes(hits)
    }
    /// Da color a las muestras que dejan de verse en una subfila. Indica si ya
    /// no queda ninguna.
    #[inline]
    fn cut(&mut self, k: usize, i: usize, ink: Ink) -> bool {
        let samples = self.cuts.samples;
        let sheet = &self.scratch.sheets[k];
        let [l, r] = [sheet.left[i], sheet.right[i]];
        let [a, b] = sheet.samples[i];
        let [first, end] = range([l, r], self.width, samples);
        let (sums, pixels) = self.line(i);
        if l < r {
            reveal(sums, pixels, [a, first.min(b)], ink, samples);
            reveal(sums, pixels, [end.max(a), b], ink, samples);
            self.scratch.sheets[k].set(i, [l, r], [first, end], samples as f64);
            false
        } else {
            reveal(sums, pixels, [a, b], ink, samples);
            self.scratch.sheets[k].clear(i);
            self.alive -= 1;
            true
        }
    }
    /// Subfilas de un grupo en las que alguna cadena cruza lo visible, o que
    /// quedan fuera del recorte.
    #[inline]
    fn crossed(&self, k: usize, group: usize, chains: &[Chain], odd: bool) -> [u64; 2] {
        let sheet = &self.scratch.sheets[k];
        let left = &sheet.left.as_chunks::<BLOCK>().0[group];
        let right = &sheet.right.as_chunks::<BLOCK>().0[group];
        let mut winding = [0.; BLOCK];
        let mut inside = [0u8; BLOCK];
        for (edge, chain) in self.scratch.sides.iter().zip(chains) {
            let x = &edge.as_chunks::<BLOCK>().0[group];
            let sign = if odd {
                1.
            } else {
                f64::from(chain.count.signum())
            };
            for i in 0..BLOCK {
                winding[i] += if x[i] <= left[i] { sign } else { 0. };
                inside[i] |= u8::from((x[i] > left[i]) & (x[i] < right[i]));
            }
        }
        let mut out = [0u8; BLOCK];
        for i in 0..BLOCK {
            let turns = winding[i] as i32;
            let filled = if odd { turns & 1 != 0 } else { turns != 0 };
            out[i] = u8::from(!filled & (left[i] < right[i]));
        }
        [inside, out].map(u64::from_le_bytes)
    }
    /// Recorte con pocas cadenas. Los tramos nuevos de una subfila pasan a otra
    /// hoja. Falso si no caben.
    fn part(
        &mut self,
        k: usize,
        series: &Layers,
        groups: std::ops::Range<usize>,
        (chains, odd): (&[Chain], bool),
        ink: Ink,
    ) -> bool {
        self.trace(series, chains, &groups);
        let samples = self.cuts.samples;
        for group in groups {
            let [inside, out] = self.crossed(k, group, chains, odd);
            let mut hits = inside | out;
            if hits == 0 {
                continue;
            }
            // Hojas que hay que volver a medir.
            let mut changed = [false; SHEETS];
            changed[k] = true;
            while hits != 0 {
                let bit = hits.trailing_zeros() as usize;
                let i = group * BLOCK + bit / 8;
                hits &= hits - 1;
                let sheet = &mut self.scratch.sheets[k];
                let old = Row::One([sheet.left[i], sheet.right[i]]);
                let mut new = Row::One([0.; 2]);
                if inside >> bit & 1 != 0 {
                    let event = &mut self.scratch.events[i];
                    for (edge, chain) in self.scratch.sides.iter().zip(chains) {
                        if edge[i] < f64::INFINITY {
                            event.push(edge[i], chain.sign());
                        }
                    }
                    new = event.intersect(&old, odd);
                }
                let sheets = &self.scratch.sheets;
                let places = (0..SHEETS)
                    .filter(|&s| s == k || !sheets[s].alive(i))
                    .count();
                let all = visible(&new).count() <= places;
                if !all && visible(&new).filter(|s| self.sampled(s)).count() > places {
                    return false;
                }
                let (sums, pixels) = self.line(i);
                uncover(sums, pixels, &old, &new, ink, samples);
                self.scratch.sheets[k].clear(i);
                self.alive -= 1;
                let mut place = k;
                for &span in visible(&new) {
                    if !all && !self.sampled(&span) {
                        continue;
                    }
                    while self.scratch.sheets[place].alive(i) {
                        place = (place + 1) % SHEETS;
                    }
                    let range = range(span, self.width, samples);
                    self.scratch.sheets[place].set(i, span, range, samples as f64);
                    self.alive += 1;
                    self.used = self.used.max(place + 1);
                    changed[place] = true;
                }
            }
            for (sheet, changed) in self.scratch.sheets.iter_mut().zip(changed) {
                if changed {
                    sheet.bound(group, self.origin, samples);
                }
            }
        }
        true
    }
    /// Recorte con cualquier número de cadenas y de tramos.
    fn general(&mut self, series: &Layers, chains: &[Chain], odd: bool, ink: Ink) {
        self.store();
        let rows = [self.origin, self.origin + self.rows.len()];
        for chain in chains {
            series.sides(chain, rows, self.cuts, |side, rows| {
                let events =
                    &mut self.scratch.events[rows.start - self.origin..rows.end - self.origin];
                for (event, row) in events.iter_mut().zip(rows) {
                    event.push(side.at(row), chain.sign());
                }
            });
        }
        let mut most = 0;
        for i in 0..self.rows.len() {
            let new = self.scratch.events[i].intersect(&self.rows[i], odd);
            if self.rows[i] != new {
                let old = std::mem::replace(&mut self.rows[i], Row::One([0.; 2]));
                let samples = self.cuts.samples;
                let (sums, pixels) = self.line(i);
                uncover(sums, pixels, &old, &new, ink, samples);
                self.rows[i] = new;
            }
            let seen = visible(&self.rows[i]).filter(|s| self.sampled(s));
            most = most.max(seen.count());
        }
        // Con sitio de sobra, para no volver aquí enseguida.
        if most <= SHEETS / 2 {
            self.load();
        }
    }
    fn apply(&mut self, series: &Layers, shelf: &[Chain], mut ink: Ink) {
        let mut rest = shelf;
        for (i, layer) in series.layers.iter().enumerate() {
            let count = rest.iter().take_while(|c| c.layer == i as u32).count();
            let (chains, next) = rest.split_at(count);
            rest = next;
            if self.simple && self.alive == 0 {
                return;
            }
            let mut k = 0;
            while self.simple && k < self.used {
                let [left, right] = layer.disc.outside(&self.scratch.sheets[k].boxes);
                let groups = left.start.min(right.start)..left.end.max(right.end);
                if groups.start < groups.end {
                    let paired = matches!(chains, [a, b] if [a.first, a.end] == [b.first, b.end]);
                    if paired && right.start >= right.end {
                        self.squeeze_side::<false>(k, series, chains, groups, ink);
                    } else if paired && left.start >= left.end {
                        self.squeeze_side::<true>(k, series, chains, groups, ink);
                    } else if paired {
                        self.trace(series, chains, &groups);
                        self.squeeze(k, groups, ink);
                    } else if chains.len() > CHAINS
                        || !self.part(k, series, groups, (chains, layer.odd), ink)
                    {
                        // Lo que ya se aplicó no cambia al repetirlo.
                        self.store();
                    }
                }
                k += 1;
            }
            if !self.simple {
                self.general(series, chains, layer.odd, ink);
            }
            ink = layer.ink;
        }
    }
}
/// Muestras de un tramo, que son las que cambian de color.
#[inline]
fn range([l, r]: Span, width: usize, samples: usize) -> [usize; 2] {
    let scale = samples as f64;
    [
        first_sample(l * scale),
        first_sample(r * scale).min(samples * width),
    ]
}

/// Suma el color de los tramos de `old` que no están en `new`.
pub(super) fn uncover(
    sums: &mut [Ink],
    pixels: &[Color],
    old: &Row,
    new: &Row,
    ink: Ink,
    samples: usize,
) {
    if let (Row::One([a, b]), Row::One([l, r])) = (old, new) {
        if a < b {
            if l >= r {
                expose(sums, pixels, *a, *b, ink, samples)
            } else {
                if l > a {
                    expose(sums, pixels, *a, *l, ink, samples)
                }
                if r < b {
                    expose(sums, pixels, *r, *b, ink, samples)
                }
            }
        }
        return;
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
            expose(sums, pixels, x, lo.min(b), ink, samples);
            x = x.max(hi);
        }
        expose(sums, pixels, x, b, ink, samples);
    }
}

impl Canvas {
    pub(super) fn intersect_layers(
        &mut self,
        groups: &[&Layers],
        cuts: &Cuts,
        crew: Option<&dyn Crew>,
    ) -> Result<()> {
        let last = groups.iter().rev().find_map(|group| group.layers.last());
        let Some(last) = last else {
            return Ok(());
        };
        if !self.simple() {
            return Err(Geometry);
        }
        let mut ink = self.pending.ok_or(Geometry)?;
        self.integrate()?;
        let mut starts = Vec::with_capacity(groups.len());
        for group in groups {
            starts.push(ink);
            ink = group.layers.last().map_or(ink, |layer| layer.ink);
        }
        let (width, samples) = (self.width, self.samples);
        // Filas de píxeles de una franja. Cada hilo toma la siguiente en cuanto
        // termina.
        let height = cuts.lanes / samples;
        let band = self.clip.1.clone();
        let rows = Arc::make_mut(&mut self.clip.0)
            .whole_mut()
            .chunks_mut(height * samples);
        let sums = self.integrated.chunks_mut(height * width);
        let pixels = self.pixels.chunks(height * samples * width);
        let stripes = rows.zip(sums).zip(pixels).enumerate().filter(|(i, _)| {
            let first = i * height * samples;
            first < band.end && first + height * samples > band.start
        });
        share_with(self.threads, crew, stripes, |next| {
            let mut scratch = Scratch::new();
            while let Some((i, ((rows, sums), pixels))) = next() {
                let mut stripe = Stripe {
                    cuts,
                    origin: i * height * samples,
                    rows,
                    sums,
                    pixels,
                    width,
                    simple: false,
                    alive: 0,
                    used: 0,
                    first: 0,
                    scratch: &mut scratch,
                };
                stripe.load();
                for (group, &ink) in groups.iter().zip(&starts) {
                    if let Some(shelf) = group.shelves.get(i) {
                        stripe.apply(group, shelf, ink);
                    }
                }
                stripe.store();
            }
        });
        self.pending = Some(last.ink);
        let rows = self.clip.0.whole();
        let live = |row: &Row| row.spans().iter().any(|s| s[0] < s[1]);
        let start = rows[band.clone()].iter().position(live);
        let start = start.map_or(band.end, |i| band.start + i);
        let end = rows[start..band.end].iter().rposition(live);
        self.clip.1 = start..end.map_or(start, |i| start + i + 1);
        self.clip.2 = rows.iter().all(|row| matches!(row, Row::One(_)));
        Ok(())
    }
}
