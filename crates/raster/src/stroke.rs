mod combined;
mod dots;
mod horizontal;
#[cfg(test)]
mod tests;
mod thin;
use super::*;

pub struct Stroke<'a> {
    pub matrix: Matrix,
    pub width: f64,
    pub cap: u8,
    pub join: u8,
    pub miter: f64,
    pub dash: &'a [f64],
    pub phase: f64,
}
fn shift(p: Point, v: Point, f: f64) -> Point {
    [p[0] + v[0] * f, p[1] + v[1] * f]
}
fn direction(p: Point, q: Point) -> Option<(Point, f64)> {
    let (x, y) = (q[0] - p[0], q[1] - p[1]);
    let length = x.hypot(y);
    (length > 0.).then_some(([x / length, y / length], length))
}
static UNIT: std::sync::LazyLock<[Point; 32]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| {
        let a = i as f64 * std::f64::consts::TAU / 32.;
        [a.cos(), a.sin()]
    })
});
fn disk(path: &mut Path, m: Matrix, p: Point, r: f64) -> Result<()> {
    for (i, &unit) in UNIT.iter().enumerate() {
        let v = m.map(shift(p, unit, r));
        if i == 0 {
            path.begin(v)?
        } else {
            path.line(v)?
        }
    }
    path.close()
}
fn segment(
    path: &mut Path,
    m: Matrix,
    from: Point,
    to: Point,
    r: f64,
    [start, end]: [u8; 2],
) -> Result<()> {
    let Some(([x, y], _)) = direction(from, to) else {
        return if start == 1 {
            disk(path, m, from, r)
        } else {
            Ok(())
        };
    };
    let n = [-y, x];
    let a = if start == 2 {
        shift(from, [x, y], -r)
    } else {
        from
    };
    let b = if end == 2 { shift(to, [x, y], r) } else { to };
    path.begin(m.map(shift(a, n, -r)))?;
    for p in [shift(b, n, -r), shift(b, n, r), shift(a, n, r)] {
        path.line(m.map(p))?
    }
    path.close()?;
    if start == 1 {
        disk(path, m, a, r)?;
    }
    if end == 1 {
        disk(path, m, b, r)?
    }
    Ok(())
}
fn connect(out: &mut Path, m: Matrix, points: [Point; 3], r: f64, s: &Stroke<'_>) -> Result<()> {
    let [a, b, c] = points;
    let (Some(([x, y], before)), Some(([u, v], after))) = (direction(a, b), direction(b, c)) else {
        return Ok(());
    };
    let side = (x * v - y * u).signum();
    let dot = x * u + y * v;
    if dot <= -1. + 1e-10 && s.join != 1 {
        return Ok(());
    }
    // En una unión redonda, ángulo y lados del sector entre los dos bordes
    // exteriores (8.4.3.4).
    let (mut turn, mut steps) = (0., 1.);
    if s.join == 1 {
        turn = (x * v - y * u).abs().atan2(dot);
        steps = (turn / (std::f64::consts::TAU / 32.)).ceil().max(1.);
        // El resto del círculo lo cubren los tramos, salvo si uno es muy corto.
        // Los de una curva giran poco y los tapan sus vecinos.
        if steps > 1. && before.min(after) < r {
            return disk(out, m, b, r);
        }
    }
    let start = shift(b, [y, -x], r * side);
    let end = shift(b, [v, -u], r * side);
    let (l, h) = if side > 0. {
        (start, end)
    } else {
        (end, start)
    };
    out.begin(m.map(b))?;
    out.line(m.map(l))?;
    if s.join == 0 && 2. / (1. + dot) <= s.miter * s.miter {
        out.line(m.map(shift(b, [y + v, -x - u], r * side / (1. + dot))))?;
    }
    // Entre los tramos de una curva suele bastar con el triángulo.
    if steps > 1. {
        let (sin, cos) = (turn / steps).sin_cos();
        let mut arm = [l[0] - b[0], l[1] - b[1]];
        for _ in 1..steps as usize {
            arm = [arm[0] * cos - arm[1] * sin, arm[0] * sin + arm[1] * cos];
            out.line(m.map([b[0] + arm[0], b[1] + arm[1]]))?;
        }
    }
    out.line(m.map(h))?;
    out.close()
}
// Los puntos del eje ya están en coordenadas de la tesela. Proyectar el
// radio con ambas filas de la matriz incluye cizalla y escala no uniforme.
// Un extremo cuadrado puede sobresalir una diagonal y una unión, el límite
// de inglete. Un píxel extra protege el redondeo en la frontera.
fn extent(m: Matrix, radius: f64, s: &Stroke<'_>) -> Point {
    let [a, b, c, d, ..] = m.0;
    let cap = if s.cap == 2 {
        std::f64::consts::SQRT_2
    } else {
        1.
    };
    let factor = if s.join == 0 {
        s.miter.abs().max(cap)
    } else {
        cap
    };
    [
        1. + a.hypot(c) * radius * factor,
        1. + b.hypot(d) * radius * factor,
    ]
}

fn outside(points: &[Point], [dx, dy]: Point, w: usize, h: usize) -> bool {
    points.iter().all(|p| p[0] < -dx)
        || points.iter().all(|p| p[0] > w as f64 + dx)
        || points.iter().all(|p| p[1] < -dy)
        || points.iter().all(|p| p[1] > h as f64 + dy)
}

/// Contorno cerrado de un trazo con ingletes, por ejemplo una letra.
/// Recorremos el borde derecho hacia delante y el izquierdo hacia atrás.
/// Si las uniones caben en las respectivas mitades del segmento basta
/// con el punto de intersección. En un lado corto se conserva la vuelta
/// interior por el vértice, igual que al unir los rectángulos por separado.
fn miter_ring(
    contour: &[Point],
    m: Matrix,
    inv: Matrix,
    radius: f64,
    limit: f64,
    edges: &mut [Vec<Point>; 2],
) -> bool {
    edges.iter_mut().for_each(Vec::clear);
    let mut b = inv.map(contour[0]);
    let Some(a) = contour.iter().rev().map(|&p| inv.map(p)).find(|&p| p != b) else {
        return false;
    };
    let Some((mut incoming, mut length)) = direction(a, b) else {
        return false;
    };
    for &p in &contour[1..] {
        let c = inv.map(p);
        if b == c {
            continue;
        }
        let Some((outgoing, next)) = direction(b, c) else {
            return false;
        };
        let [x, y] = incoming;
        let [u, v] = outgoing;
        let cross = x * v - y * u;
        let denominator = 1. + (x * u + y * v);
        if denominator <= 1e-10 {
            return false;
        }
        let miter = 2. / denominator <= limit * limit;
        let short = 2. * radius * cross.abs() >= length.min(next) * denominator;
        let normal = [y + v, -x - u];
        for (edge, side) in edges.iter_mut().zip([1., -1.]) {
            let outer = cross.signum() == side;
            if (outer && miter) || (!outer && !short) {
                edge.push(m.map(shift(b, normal, radius * side / denominator)));
            } else {
                edge.push(m.map(shift(b, [y, -x], radius * side)));
                if !outer {
                    edge.push(m.map(b));
                }
                edge.push(m.map(shift(b, [v, -u], radius * side)));
            }
        }
        b = c;
        incoming = outgoing;
        length = next;
    }
    true
}

// Los remates pertenecen solo a los extremos abiertos. Los vértices
// internos y el cierre usan la unión aunque el remate sea redondo.
fn continuous(
    out: &mut Path,
    vertices: impl Iterator<Item = Point>,
    closed: bool,
    m: Matrix,
    r: f64,
    s: &Stroke<'_>,
) -> Result<()> {
    let mut vertices = vertices.peekable();
    let Some(first) = vertices.next() else {
        return Ok(());
    };
    let mut a = first;
    let mut prev = None;
    let mut second = None;
    let single = vertices.peek().is_none();
    while let Some(b) = vertices.next() {
        if a == b {
            continue;
        }
        while vertices.peek() == Some(&b) {
            vertices.next();
        }
        let start = if !closed && prev.is_none() { s.cap } else { 0 };
        let end = if !closed && vertices.peek().is_none() {
            s.cap
        } else {
            0
        };
        segment(out, m, a, b, r, [start, end])?;
        if let Some(p) = prev {
            connect(out, m, [p, a, b], r, s)?;
        } else {
            second = Some(b);
        }
        prev = Some(a);
        a = b;
    }
    if let (Some(p), Some(b)) = (prev, second) {
        if closed {
            connect(out, m, [p, first, b], r, s)?;
        }
    } else if !single && s.cap == 1 {
        disk(out, m, first, r)?;
    }
    Ok(())
}

/// Un tramo de guion puede doblar una o varias esquinas. Cada una lleva su
/// unión y los remates quedan en los extremos del tramo (ISO 32000-2, 8.4.3.6).
fn dashed(
    out: &mut Path,
    contour: &[Point],
    pattern: &[f64],
    (m, inv, r): (Matrix, Matrix, f64),
    s: &Stroke<'_>,
) -> Result<()> {
    let mut k = 0;
    let mut phase = s.phase.rem_euclid(pattern.iter().sum());
    for _ in 0..pattern.len() {
        // Un guion de longitud nula al principio también deja su remate.
        if phase < pattern[k] || phase == 0. && pattern[k] == 0. {
            break;
        }
        phase -= pattern[k];
        k = (k + 1) % pattern.len()
    }
    let mut run: Vec<Point> = Vec::new();
    let mut steps = 0;
    for pair in contour.windows(2) {
        let a = inv.map(pair[0]);
        let b = inv.map(pair[1]);
        let Some((v, distance)) = direction(a, b) else {
            continue;
        };
        let mut pos = 0.;
        while pos < distance {
            steps += 1;
            if steps > 200_000 {
                return Err(Limit);
            }
            let take = (pattern[k] - phase).min(distance - pos);
            if k % 2 == 0 {
                if pattern[k] == 0. && s.cap == 2 {
                    // Un punto cuadrado se orienta según el trazado.
                    let p = shift(a, v, pos);
                    segment(out, m, shift(p, v, -r), shift(p, v, r), r, [0; 2])?;
                } else {
                    if run.is_empty() {
                        run.push(shift(a, v, pos));
                    }
                    run.push(if pos + take >= distance {
                        b
                    } else {
                        shift(a, v, pos + take)
                    });
                }
            }
            phase += take;
            pos += take;
            if phase >= pattern[k] {
                k = (k + 1) % pattern.len();
                phase = 0.;
                finish(out, &mut run, m, r, s)?;
            }
        }
    }
    finish(out, &mut run, m, r, s)
}
fn finish(out: &mut Path, run: &mut Vec<Point>, m: Matrix, r: f64, s: &Stroke<'_>) -> Result<()> {
    match run.as_slice() {
        [] => return Ok(()),
        &[a, b] => segment(out, m, a, b, r, [s.cap; 2])?,
        points => continuous(out, points.iter().copied(), false, m, r, s)?,
    }
    run.clear();
    Ok(())
}

/// Matriz, inversa y radio del trazo. Con anchura nula mide un píxel.
fn brush(s: &Stroke<'_>, inv: Matrix) -> (Matrix, Matrix, f64) {
    if s.width == 0. {
        (Matrix::default(), Matrix::default(), 0.5)
    } else {
        (s.matrix, inv, s.width * 0.5)
    }
}

/// Trazo de guiones tan finos que solo se ve la parte de tinta que dejan.
pub struct Faint {
    outline: Path,
    ink: Ink,
    alpha: f32,
}

// Contorno de un trazo recto. Preparar una sola vez sus cuatro aristas
// evita volver a proyectarlas y dividir en cada banda de dos píxeles.
struct FaintQuad {
    rows: std::ops::Range<usize>,
    edges: [Option<(stripes::Side, i32)>; 4],
}
impl FaintQuad {
    fn new(path: &Path, scale: usize, end: usize) -> Option<Self> {
        let [a, b, c, d, e] = path.points.as_slice() else {
            return None;
        };
        if a != e || !path.boxes.is_empty() || !path.deferred.is_empty() || path.starts != [0] {
            return None;
        }
        let s = scale as f64;
        let mut rows = std::ops::Range { start: end, end: 0 };
        let edges = [[*a, *b], [*b, *c], [*c, *d], [*d, *e]].map(|[a, b]| {
            let [from, to] = [a, b].map(|p| first_sample(p[1] * s).min(end));
            if from == to {
                return None;
            }
            let (ends, first, last, sign) = if from < to {
                ([a, b], from, to, 1)
            } else {
                ([b, a], to, from, -1)
            };
            rows.start = rows.start.min(first);
            rows.end = rows.end.max(last);
            Some((stripes::Side::new(ends, [first, last], s), sign))
        });
        Some(Self { rows, edges })
    }
    fn scan(
        &self,
        band: &std::ops::Range<usize>,
        rows: &mut [Crossings],
    ) -> std::ops::Range<usize> {
        let active = band.start.max(self.rows.start)..band.end.min(self.rows.end);
        if !active.is_empty() {
            for &(side, sign) in self.edges.iter().flatten() {
                let from = band.start.max(side.first as usize);
                let to = band.end.min(side.end as usize);
                for y in from..to {
                    rows[y - band.start].push(side.at(y), sign);
                }
            }
        }
        active
    }
}
impl Faint {
    /// Si no deja marca en la superficie.
    pub fn is_empty(&self) -> bool {
        self.outline.is_empty()
    }

    fn same(&self, next: &Self) -> bool {
        self.alpha == next.alpha && self.ink == next.ink && self.outline == next.outline
    }

    /// Una sola proyección para trazos consecutivos iguales, conservando el
    /// redondeo de cada aplicación de tinta sobre el fondo de cada muestra.
    fn paint(&self, pixels: &mut [Ink], copies: usize) {
        let mix = |p: &mut Ink| {
            for (dst, src) in p.iter_mut().zip(self.ink) {
                *dst += (src - *dst) * self.alpha;
            }
        };
        if copies == 1 {
            for p in pixels {
                mix(p);
            }
            return;
        }
        // Sobre un fondo uniforme basta calcular una muestra. Una vez que
        // la mezcla deja de cambiarla, volver a aplicarla ya no tiene efecto.
        for span in pixels.chunk_by_mut(|a, b| a == b) {
            let mut color = span[0];
            for _ in 0..copies {
                let before = color;
                mix(&mut color);
                if color == before {
                    break;
                }
            }
            span.fill(color);
        }
    }
}

impl Canvas {
    /// Contorno que se rellena para dibujar el trazo, `None` si no deja marca.
    /// Un guion mucho menor que un píxel se traza seguido y devuelve además
    /// la fracción de tinta que le corresponde.
    pub fn outline(&self, path: &Path, s: &Stroke<'_>) -> Result<Option<(Path, Option<f64>)>> {
        let Some(inv) = s.matrix.inverse() else {
            return Ok(None);
        };
        let [a, b, c, d, ..] = s.matrix.0;
        let scale = a.hypot(b).max(c.hypot(d));
        let (m, inv, r) = brush(s, inv);
        let mut pattern = s.dash.to_vec();
        if pattern.len() % 2 == 1 {
            pattern.extend_from_slice(s.dash)
        }
        let total: f64 = pattern.iter().sum();
        if !pattern.is_empty() && (total <= 0. || !total.is_finite()) {
            return Err(Geometry);
        }
        // Un período mucho menor que un píxel se integra por su fracción de tinta.
        let dense = (total > 0. && total * scale < 0.01).then(|| {
            if s.cap == 0 {
                pattern.iter().step_by(2).sum::<f64>() / total
            } else {
                1.
            }
        });
        let mut outline = Path::default();
        let mut ring = [Vec::new(), Vec::new()];
        let margin = extent(m, r, s);
        for contour in path.contours() {
            if dense.is_some() || pattern.is_empty() {
                if !outside(contour, margin, self.width, self.height) {
                    let closed = contour.first() == contour.last();
                    if closed
                        && contour.len() >= 9
                        && contour.len() <= 65536
                        && s.join == 0
                        && pattern.is_empty()
                        && miter_ring(contour, m, inv, r, s.miter, &mut ring)
                    {
                        outline.begin(ring[0][0])?;
                        for &point in &ring[0][1..] {
                            outline.line(point)?;
                        }
                        outline.close()?;
                        outline.begin(ring[1][0])?;
                        for &point in ring[1][1..].iter().rev() {
                            outline.line(point)?;
                        }
                        outline.close()?;
                        continue;
                    }
                    let vertices = contour.iter().map(|&p| inv.map(p));
                    continuous(&mut outline, vertices, closed, m, r, s)?;
                }
                continue;
            }
            dashed(&mut outline, contour, &pattern, (m, inv, r), s)?;
        }
        Ok((!outline.is_empty()).then_some((outline, dense)))
    }

    pub fn stroke(&mut self, path: &Path, color: Ink, s: &Stroke<'_>) -> Result<()> {
        self.strain(1 + path.points.len() / 8 + path.boxes.len() / 8);
        self.compose(
            |canvas| canvas.brushed(path, s),
            |canvas| canvas.stroke_with(path, color, s),
        )
    }
    /// Píxeles que puede tocar un trazo.
    fn brushed(&self, path: &Path, s: &Stroke<'_>) -> [usize; 4] {
        let Some([l, t, r, b]) = path.reach() else {
            return [0; 4];
        };
        let (m, _, radius) = brush(s, Matrix::default());
        let [dx, dy] = extent(m, radius, s);
        let side = |v: f64, n: usize| (v.max(0.) as usize).min(n);
        [
            side(l - dx, self.width),
            side(t - dy, self.height),
            side((r + dx).ceil() + 1., self.width),
            side((b + dy).ceil() + 1., self.height),
        ]
    }
    fn stroke_with(&mut self, path: &Path, color: Ink, s: &Stroke<'_>) -> Result<()> {
        if s.width < 0. || s.cap > 2 || s.join > 2 || s.dash.iter().any(|&v| v < 0.) {
            return Err(Geometry);
        }
        let expanded;
        let path = if path.deferred.is_empty() {
            path
        } else {
            expanded = path.expanded()?;
            &expanded
        };
        let thin = path.boxes.is_empty() || path.box_axis.is_some();
        if thin && self.thin_stroke(std::slice::from_ref(path), color, s)?
            || self.simple() && self.stroke_boxes(path, color, s)?
        {
            return Ok(());
        }
        if path.box_axis.is_some() {
            return Err(Limit);
        }
        // Los rectángulos ya reunidos no tienen contorno que recorrer.
        if !path.boxes.is_empty() {
            return match path.frames(s)? {
                Some(bars) => self.fill_ink(&bars, color, false),
                None => Err(Limit),
            };
        }
        let Some(inv) = s.matrix.inverse() else {
            return Ok(());
        };
        let (m, _, r) = brush(s, inv);
        if s.dash.is_empty()
            && path.starts.len() == 1
            && path.boxes.is_empty()
            && let [p, q] = path.points.as_slice()
            && p[1] == q[1]
            && p[0] != q[0]
            && self.clip.2
            && self.simple()
            && self.horizontal([*p, *q], m, r, s.cap, color)
        {
            return Ok(());
        }
        let Some((outline, alpha)) = self.outline(path, s)? else {
            return Ok(());
        };
        let dense = alpha.is_some();
        let alpha = alpha.unwrap_or(1.);
        if dense && !self.simple() {
            let opacity = self.composite.opacity;
            self.composite.opacity *= alpha as f32;
            let result = self.fill_ink(&outline, color, false);
            self.composite.opacity = opacity;
            return result;
        }
        if !dense {
            return self.fill_ink(&outline, color, false);
        }
        self.paint_faint(&[Faint {
            outline,
            ink: color,
            alpha: alpha as f32,
        }])
    }
    /// Trazo con un período mucho menor que un píxel, para pintarlo con otros.
    /// `None` si hay que dibujarlo con `stroke`.
    pub fn faint(&self, path: &Path, ink: Ink, s: &Stroke<'_>) -> Result<Option<Faint>> {
        let usual = s.width >= 0. && s.cap <= 2 && s.join <= 2 && s.dash.iter().all(|&v| v >= 0.);
        let simple = path.deferred.is_empty() && path.boxes.is_empty() && path.starts.len() < 128;
        let [a, b, c, d, ..] = s.matrix.0;
        let period = s.dash.iter().sum::<f64>() * a.hypot(b).max(c.hypot(d));
        if !(usual && simple && self.simple() && period > 0. && period < 0.005) {
            return Ok(None);
        }
        // Sin contorno queda fuera de la superficie.
        let (outline, alpha) = self.outline(path, s)?.unwrap_or_default();
        Ok(Some(Faint {
            outline,
            ink,
            alpha: alpha.unwrap_or_default() as f32,
        }))
    }
    /// Pinta una serie de trazos en su orden. Cada hilo mezcla todos en una
    /// banda de filas, con el mismo resultado que uno tras otro.
    pub fn paint_faint(&mut self, list: &[Faint]) -> Result<()> {
        self.both(|canvas| canvas.lay_faint(list))
    }
    fn lay_faint(&mut self, list: &[Faint]) -> Result<()> {
        const BAND: usize = 8;
        if self.pending.is_some() {
            self.flush()
        }
        self.integrate()?;
        let (width, samples) = (self.width, self.samples);
        let threads = 1 + list.len() * self.height / (1 << 14);
        let threads = threads.min(self.threads).min(self.height.div_ceil(BAND));
        // Mantener separadas las muestras hasta dibujar la última raya.
        // Si dos trazos se tocan, mezclar sus opacidades ya promediadas
        // dejaría ver el fondo en la unión. Limitar la reserva a una banda.
        let available = self
            .limit
            .saturating_sub(self.pixels.len() * size_of::<Color>())
            .saturating_sub(self.integrated.len() * size_of::<Ink>());
        let band_bytes = width * BAND * 4 * size_of::<Ink>();
        let slots = available / band_bytes;
        let scale = if samples >= 4 && list.len() >= 16 && slots > 0 {
            4
        } else {
            1
        };
        let threads = if scale == 4 {
            threads.min(slots)
        } else {
            threads
        };
        let height = BAND / scale;
        let stride = width * scale;
        // Priorizar la memoria de las bandas. Si no sobra para las aristas
        // o el trazo es más complejo, se sigue usando el barrido general.
        let mut quads = Vec::new();
        let mut uncached = list;
        if scale == 4
            && list.len()
                <= (available - threads * band_bytes) / size_of::<(&[Faint], Option<FaintQuad>)>()
            && quads.try_reserve_exact(list.len()).is_ok()
        {
            quads.extend(list.chunk_by(Faint::same).map(|run| {
                let quad = FaintQuad::new(&run[0].outline, scale, self.height * scale);
                (run, quad)
            }));
            uncached = &[];
        }
        let clip = &self.clip.0;
        let failed = std::sync::Mutex::new(None);
        let bands = self.integrated.chunks_mut(height * width).enumerate();
        share(threads, bands, |next| {
            let mut rows = Vec::from_iter((0..BAND).map(|_| Crossings::default()));
            let mut spans = Vec::new();
            let mut fine = Vec::new();
            while let Some((i, pixels)) = next() {
                let base = i * BAND;
                let band = base..base + pixels.len() / width * scale;
                let target = if scale == 1 {
                    &mut *pixels
                } else {
                    fine.resize(band.len() * stride, [0.; 3]);
                    for (dst, src) in fine
                        .chunks_exact_mut(stride * scale)
                        .zip(pixels.chunks_exact(width))
                    {
                        let (first, rest) = dst.split_at_mut(stride);
                        for (group, pixel) in first.chunks_exact_mut(scale).zip(src) {
                            group.fill(*pixel);
                        }
                        for line in rest.chunks_exact_mut(stride) {
                            line.copy_from_slice(first);
                        }
                    }
                    fine.as_mut_slice()
                };
                let cached = quads.iter().map(|(run, quad)| (*run, quad.as_ref()));
                let other = uncached.chunk_by(Faint::same).map(|run| (run, None));
                for (run, quad) in cached.chain(other) {
                    let line = &run[0];
                    let found = if let Some(quad) = quad {
                        Ok(quad.scan(&band, &mut rows))
                    } else {
                        batch::scan(
                            &line.outline,
                            scale,
                            scale,
                            band.end / scale,
                            &band,
                            base,
                            batch::CROSSINGS,
                            &mut rows,
                        )
                    };
                    let active = match found {
                        Ok(active) => active,
                        Err(e) => {
                            if let Ok(mut failed) = failed.lock() {
                                *failed = Some(e);
                            }
                            return;
                        }
                    };
                    for y in active {
                        let clip = &clip[(y * samples + samples / 2) / scale];
                        let target = &mut target[(y - base) * stride..][..stride];
                        let row = rows[y - base].intersect_in(clip, false, &mut spans);
                        for &[l, r] in row.spans() {
                            let (start, end) = (
                                first_sample(l * scale as f64),
                                first_sample(r * scale as f64).min(stride),
                            );
                            if start < end {
                                line.paint(&mut target[start..end], run.len());
                            }
                        }
                    }
                }
                if scale == 4 {
                    for (dst, chunk) in pixels
                        .chunks_exact_mut(width)
                        .zip(fine.chunks_exact(stride * scale))
                    {
                        for (x, pixel) in dst.iter_mut().enumerate() {
                            let mut total = [0.; 3];
                            for line in chunk.chunks_exact(stride) {
                                for sample in &line[x * 4..x * 4 + 4] {
                                    for k in 0..3 {
                                        total[k] += sample[k];
                                    }
                                }
                            }
                            *pixel = total.map(|v| v / 16.);
                        }
                    }
                }
            }
        });
        match failed.into_inner() {
            Ok(None) => Ok(()),
            Ok(Some(e)) => Err(e),
            Err(_) => Err(Geometry),
        }
    }
}
