//! Patrón vectorial rectangular. Los cortes de cada eje dividen la celda
//! en regiones de tinta constante. Así se puede filtrar el último nivel
//! sin interpolar texturas ya reducidas en los niveles anteriores.
use super::*;
use centollo_raster::{Point, byte};
use std::{collections::BTreeMap, sync::Arc};
pub(super) const FALLBACK: Error = Error::Unsupported("mosaico vectorial");
pub(super) fn incomplete_tile(d: &Dict) -> bool {
    d.opt("PatternType") == Some(&Value::Num(1.))
        && ["PaintType", "XStep", "YStep"]
            .iter()
            .any(|key| d.opt(key).is_none())
}
type Box2 = [f64; 4];

/// Patrón elegido como color. Su matriz parte del espacio del contenido que
/// lo define, aunque lo herede un formulario o un glifo (ISO 32000-2, 8.7.2).
#[derive(Clone, PartialEq)]
pub(super) struct Pattern {
    source: Source,
    pub base: Matrix,
    /// Sin color propio: pinta con el que lo acompaña.
    pub stencil: bool,
}
#[derive(Clone, PartialEq)]
enum Source {
    Object(Id),
    /// Un patrón de sombreado puede ser un diccionario directo.
    Direct(Arc<Value>),
}
impl Pattern {
    pub fn new(value: &Value, base: Matrix) -> Self {
        let source = match value {
            Value::Ref(id) => Source::Object(*id),
            _ => Source::Direct(Arc::new(value.clone())),
        };
        Self {
            source,
            base,
            stencil: false,
        }
    }
    /// Si el patrón trae su propio color, como los sombreados.
    pub fn colored(&self, doc: &Document) -> Result<bool> {
        let value = self.value(doc)?;
        let d = value.dict()?;
        Ok(d.req("PatternType")?.uint()? != 1 || d.opt("PaintType") == Some(&Value::Num(1.)))
    }
    pub fn id(&self) -> Option<Id> {
        match self.source {
            Source::Object(id) => Some(id),
            Source::Direct(_) => None,
        }
    }
    pub fn value(&self, doc: &Document) -> Result<Value> {
        match &self.source {
            Source::Object(id) => Ok(doc.object(*id)?.value.clone()),
            Source::Direct(value) => Ok(value.as_ref().clone()),
        }
    }
}
pub(super) struct Command {
    bounds: Box2,
    color: Color,
    nested: Option<Id>,
}
fn contains([x, y, a, b]: Box2, [u, v]: Point) -> bool {
    x <= u && y <= v && u < a && v < b
}
impl Draw<'_> {
    pub(super) fn record(&mut self, op: &[u8]) -> Result<()> {
        let cmd = self.recorded.as_mut().ok_or(Error::Render)?;
        let stroke = matches!(op, b"S" | b"s");
        let [u, v, r, s, ..] = self.state.matrix.0;
        let wx = self.state.width * u.abs() * 0.5;
        let wy = self.state.width * s.abs() * 0.5;
        let start = cmd.len();
        let nested = match &self.state.pattern {
            Some(pattern) => Some(pattern.id().ok_or(FALLBACK)?),
            None => None,
        };
        if stroke && self.state.stroke_pattern.is_some() {
            return Err(FALLBACK);
        }
        for points in self.path.contours() {
            if cmd.len() > 96
                || !(points.len() == 4 || points.len() == 5 && points.first() == points.last())
            {
                return Err(FALLBACK);
            }
            let [[x, y], p, [a, b], q] = [points[0], points[1], points[2], points[3]];
            if !(p == [x, b] && q == [a, y] || p == [a, y] && q == [x, b]) {
                return Err(FALLBACK);
            }
            let (l, t, h, k) = (x.min(a), y.min(b), x.max(a), y.max(b));
            if stroke {
                if points.len() != 5
                    || v != 0.
                    || r != 0.
                    || wx <= 0.
                    || wy <= 0.
                    || self.state.join != 0
                    || !self.state.dash.is_empty()
                    || self.state.miter < 2.
                {
                    return Err(FALLBACK);
                }
                for bounds in [
                    [l - wx, t - wy, l + wx, k + wy],
                    [h - wx, t - wy, h + wx, k + wy],
                    [l - wx, t - wy, h + wx, t + wy],
                    [l - wx, k - wy, h + wx, k + wy],
                ] {
                    cmd.push(Command {
                        bounds,
                        color: self.state.stroke,
                        nested: None,
                    })
                }
            } else {
                // A compound path may cut holes using either winding rule.
                // Keep the full interpreter whenever its rectangles overlap.
                if cmd[start..].iter().any(|c| {
                    let [x, y, a, b] = c.bounds;
                    x < h && l < a && y < k && t < b
                }) {
                    return Err(FALLBACK);
                }
                cmd.push(Command {
                    bounds: [l, t, h, k],
                    color: self.state.fill,
                    nested,
                })
            }
        }
        self.path.clear();
        Ok(())
    }
    pub(super) fn rectangular(&mut self, id: Id) -> Result<bool> {
        if self.layers.irregular.contains_key(&id) {
            return Ok(false);
        }
        let mut cache = BTreeMap::new();
        let mut repeated = None;
        let cell = match self.cell(id, &mut cache, 0, &mut repeated) {
            Ok(cell) => cell,
            Err(Error::Unsupported("mosaico vectorial")) => {
                self.layers.irregular.insert(id, repeated);
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        let inv = self.base.inverse().ok_or(Error::Pdf("matriz de patrón"))?;
        let [a, b, c, d, ..] = self.base.0;
        let scale = (a * d - b * c).abs().sqrt();
        let (w, h) = self.canvas.dimensions();
        let mut node = cell.as_ref();
        let mut transform = inv;
        let mut resolution = scale;
        // Si la ventana entera pertenece a una misma región, componer sus
        // matrices sin restar el origen, incluso con ampliaciones extremas.
        loop {
            let next = node.inverse.concat(transform);
            let size = resolution * node.factor;
            if size * node.period < 2. {
                break;
            }
            let mut regions = [[0usize; 2]; 4];
            let mut inside = true;
            for (p, ij) in [
                [0., 0.],
                [w as f64, 0.],
                [0., h as f64],
                [w as f64, h as f64],
            ]
            .into_iter()
            .zip(&mut regions)
            {
                let q = next.map(p);
                if !contains(node.bounds, q) {
                    inside = false;
                    break;
                }
                *ij = node.indices(q)
            }
            if !inside || !regions.iter().all(|v| *v == regions[0]) {
                break;
            }
            let [i, j] = regions[0];
            let Paint::Nested(child) = &node.contents[j * node.x.len() + i] else {
                break;
            };
            node = child;
            transform = next;
            resolution = size
        }
        let taps = self.doc.options().samples.clamp(1, 8);
        // En patrones alineados se repite la misma proyección de columna
        // para todas las subfilas. Separar también las dos posibilidades
        // de ajuste, ya que el original envuelve ambos ejes si uno sale.
        let size = resolution * node.factor;
        if transform.0[1] == 0.
            && transform.0[2] == 0.
            && node.inverse.0[1] == 0.
            && node.inverse.0[2] == 0.
            && size * node.period >= 2.
            && w * taps * size_of::<Axis>() <= self.doc.options().cache_bytes / 8
        {
            let [l, t, a, b] = node.bounds;
            let axis = |p| node.inverse.map(transform.map(p));
            let columns: Vec<_> = (0..w * taps)
                .map(|k| {
                    let x = (k / taps) as f64 + ((k % taps) as f64 + 0.5) / taps as f64;
                    Axis::new(axis([x, 0.])[0], l, a, &node.columns, &node.x)
                })
                .collect();
            let spare = (self.doc.options().cache_bytes / 8)
                .saturating_sub(size_of_val(columns.as_slice()));
            let (slots, count) = projected_columns(&columns, spare, self.canvas.workers());
            self.canvas.shade_rows(
                |y| {
                    let row = Axis::new(axis([0., y])[1], t, b, &node.rows, &node.y);
                    let colors = vec![std::cell::Cell::new(None); count];
                    (row, colors)
                },
                |(row, colors), x| {
                    let mut total = [0.; 3];
                    let start = x as usize * taps;
                    for (offset, col) in columns[start..start + taps].iter().enumerate() {
                        let axis = usize::from(!col.inside || !row.inside);
                        let (i, u) = col.slots[axis];
                        let (j, v) = row.slots[axis];
                        let c = match &node.contents[j * node.x.len() + i] {
                            Paint::Flat(c) => *c,
                            Paint::Nested(child) => {
                                if let Some(slot) = slots.get(start + offset).map(|&s| &colors[s]) {
                                    slot.get().unwrap_or_else(|| {
                                        let c = child.sample([u, v], size);
                                        slot.set(Some(c));
                                        c
                                    })
                                } else {
                                    child.sample([u, v], size)
                                }
                            }
                        };
                        for i in 0..3 {
                            total[i] += c[i]
                        }
                    }
                    let [r, g, b] = total.map(|v| byte(v / taps as f32));
                    Some([r, g, b, 255])
                },
            );
            return Ok(true);
        }
        if taps == 4 {
            self.canvas.shade(|[x, y]| {
                let points = [-0.375, -0.125, 0.125, 0.375].map(|d| transform.map([x + d, y]));
                let colors = node.four(points, resolution);
                let [r, g, b] = std::array::from_fn(|i| {
                    byte((colors[0][i] + colors[1][i] + colors[2][i] + colors[3][i]) * 0.25)
                });
                Some([r, g, b, 255])
            });
            return Ok(true);
        }
        self.canvas.shade(|[x, y]| {
            let mut total = [0.; 3];
            for k in 0..taps {
                let p = transform.map([x - 0.5 + (k as f64 + 0.5) / taps as f64, y]);
                let c = node.sample(p, resolution);
                for i in 0..3 {
                    total[i] += c[i]
                }
            }
            let [r, g, b] = total.map(|v| byte(v / taps as f32));
            Some([r, g, b, 255])
        });
        Ok(true)
    }
    fn cell(
        &mut self,
        id: Id,
        cache: &mut BTreeMap<Id, Arc<Cell>>,
        depth: usize,
        repeated: &mut Option<(Id, u64)>,
    ) -> Result<Arc<Cell>> {
        if let Some(cell) = cache.get(&id) {
            return Ok(cell.clone());
        }
        if depth >= 60 || cache.len() >= 256 {
            return Err(FALLBACK);
        }
        let obj = self.doc.object(id)?;
        let d = obj.value.dict()?;
        if self.doc.preview() && incomplete_tile(d) {
            return Err(FALLBACK);
        }
        if d.req("PatternType")?.uint()? != 1 || d.req("PaintType")?.uint()? != 1 {
            return Err(FALLBACK);
        }
        let bounds = d.req("BBox")?.rectangle()?;
        let [l, t, a, b] = bounds;
        let (w, h) = (a - l, b - t);
        if w <= 0. || h <= 0. || d.req("XStep")?.number()? != w || d.req("YStep")?.number()? != h {
            return Err(FALLBACK);
        }
        let m = d
            .opt("Matrix")
            .map(Value::numbers)
            .transpose()?
            .map(Matrix)
            .unwrap_or_default();
        let inverse = m.inverse().ok_or(Error::Pdf("matriz de patrón"))?;
        let [u, v, r, s, ..] = m.0;
        let factor = (u * s - v * r).abs().sqrt();
        if (u.hypot(v) - factor).abs() > 1e-8 * factor
            || (r.hypot(s) - factor).abs() > 1e-8 * factor
        {
            return Err(FALLBACK);
        }
        let ops = {
            let mut surface = Canvas::new(1, 1, 1, 128)?;
            let mut draw = setup(
                self.doc,
                Matrix::default(),
                &mut surface,
                self.cancelled,
                self.stats,
                self.memory,
            );
            draw.recorded = Some(vec![]);
            draw.execute(&[id], self.doc.resolve(d.req("Resources")?)?.dict()?)?;
            draw.recorded.take().ok_or(Error::Render)?
        };
        // Dos rectángulos superpuestos no pueden ser contornos de la
        // misma operación: record los habría rechazado. Si todas las
        // operaciones cubren la misma celda con el mismo patrón, cada una
        // volverá a llamar al hijo cuando falle la vía rectangular.
        if depth == 0
            && ops.len() > 1
            && let Some(child) = ops[0].nested
            && ops
                .iter()
                .all(|op| op.bounds == bounds && op.nested == Some(child))
        {
            *repeated = Some((child, ops.len() as u64));
        }
        let split = |axis: usize, low: f64, high: f64| {
            let mut cuts = vec![high];
            for op in &ops {
                for value in [op.bounds[axis], op.bounds[axis + 2]] {
                    if value > low && value < high {
                        cuts.push(value)
                    }
                }
            }
            cuts.sort_by(f64::total_cmp);
            cuts.dedup();
            cuts
        };
        let x = split(0, l, a);
        let y = split(1, t, b);
        if x.len() * y.len() > 1024 {
            return Err(FALLBACK);
        }
        let mut contents = vec![];
        let mut mean = [0.; 3];
        let mut y0 = t;
        for &y1 in &y {
            let mut x0 = l;
            for &x1 in &x {
                let p = [(x0 + x1) * 0.5, (y0 + y1) * 0.5];
                let paint = ops
                    .iter()
                    .rev()
                    .find(|op| contains(op.bounds, p))
                    .ok_or(FALLBACK)?;
                let (color, source) = if let Some(id) = paint.nested {
                    let child = self.cell(id, cache, depth + 1, repeated)?;
                    (child.mean, Paint::Nested(child))
                } else {
                    (paint.color, Paint::Flat(paint.color))
                };
                let area = ((x1 - x0) * (y1 - y0) / (w * h)) as f32;
                for i in 0..3 {
                    mean[i] += area * color[i]
                }
                contents.push(source);
                x0 = x1
            }
            y0 = y1
        }
        let cell = Arc::new(Cell {
            bounds,
            columns: Grid::new(&x, l, a),
            rows: Grid::new(&y, t, b),
            x,
            y,
            contents,
            mean,
            inverse,
            period: w.max(h),
            factor,
        });
        cache.insert(id, cell.clone());
        Ok(cell)
    }
}
enum Paint {
    Flat(Color),
    Nested(Arc<Cell>),
}
// En patrones de cortes enteros pequeños, precalcular la región
// correspondiente a cada unidad. El índice es exacto para los límites
// semiabiertos y conserva el cálculo general para cualquier otra rejilla.
struct Grid {
    start: i32,
    slots: Vec<u16>,
    reciprocal: f64,
}
impl Grid {
    fn new(cuts: &[f64], lo: f64, hi: f64) -> Self {
        let start = lo as i32;
        let mut slots = vec![];
        if lo == start as f64
            && hi == hi as i32 as f64
            && hi - lo <= 512.
            && cuts.iter().all(|v| v.fract() == 0.)
        {
            for at in start..hi as i32 {
                slots.push(cuts.partition_point(|&v| v <= at as f64) as u16);
            }
        }
        Self {
            start,
            slots,
            reciprocal: (hi - lo).recip(),
        }
    }
    #[inline]
    fn index(&self, cuts: &[f64], p: f64) -> usize {
        if !self.slots.is_empty() && p.is_finite() {
            let n = p as i32;
            let position = (n as i64) - (p < f64::from(n)) as i64 - i64::from(self.start);
            if let Some(&v) = self.slots.get(position as usize) {
                return v as usize;
            }
        }
        cuts.partition_point(|&v| v <= p).min(cuts.len() - 1)
    }
    #[inline]
    fn wrap(&self, delta: f64, period: f64) -> f64 {
        // El producto entre el período entero y el cociente truncado es
        // exacto. Si el cociente redondea al lado opuesto, usar el original.
        if !self.slots.is_empty() {
            let quotient = (delta * self.reciprocal) as i32;
            let r = delta - f64::from(quotient) * period;
            if r.abs() < period && (r == 0. || (r < 0.) == (delta < 0.)) {
                return if r < 0. { period + r } else { r };
            }
        }
        delta.rem_euclid(period)
    }
}
// Dos muestras de la misma subfila pueden compartir color solo si las
// coordenadas proyectadas coinciden bit a bit en ambos modos de ajuste.
fn projected_columns(columns: &[Axis], spare: usize, workers: usize) -> (Vec<usize>, usize) {
    // El índice de claves se destruye antes de crear los colores por banda.
    // Acotar también la construcción del árbol cuando hay poca repetición.
    let budget = spare.saturating_sub(columns.len() * size_of::<usize>());
    let cost = (workers * size_of::<Option<Color>>()).max(128);
    let limit = (columns.len() * 2 / 3).min(2048).min(budget / cost);
    if limit == 0 {
        return (vec![], 0);
    }
    let mut keys = BTreeMap::new();
    let mut slots = Vec::with_capacity(columns.len());
    for axis in columns {
        let key = (
            axis.inside,
            axis.slots[0].1.to_bits(),
            axis.slots[1].1.to_bits(),
        );
        let count = keys.len();
        slots.push(*keys.entry(key).or_insert(count));
        if keys.len() > limit {
            return (vec![], 0);
        }
    }
    (slots, keys.len())
}
struct Axis {
    inside: bool,
    slots: [(usize, f64); 2],
}
impl Axis {
    fn new(v: f64, lo: f64, hi: f64, grid: &Grid, cuts: &[f64]) -> Self {
        let inside = lo <= v && v < hi;
        let wrap = lo + grid.wrap(v - lo, hi - lo);
        let wrapped = (grid.index(cuts, wrap), wrap);
        let raw = if inside {
            (grid.index(cuts, v), v)
        } else {
            wrapped
        };
        Self {
            inside,
            slots: [raw, wrapped],
        }
    }
}
struct Cell {
    columns: Grid,
    rows: Grid,
    bounds: Box2,
    x: Vec<f64>,
    y: Vec<f64>,
    contents: Vec<Paint>,
    mean: Color,
    inverse: Matrix,
    period: f64,
    factor: f64,
}
impl Cell {
    fn indices(&self, [x, y]: Point) -> [usize; 2] {
        [self.columns.index(&self.x, x), self.rows.index(&self.y, y)]
    }
    // Las cuatro muestras de un píxel pueden recorrer juntas las celdas
    // grandes hasta que sus coordenadas caigan en regiones distintas.
    fn four(&self, mut points: [Point; 4], mut scale: f64) -> [Color; 4] {
        let mut node = self;
        loop {
            let next_scale = scale * node.factor;
            if next_scale * node.period < 2. {
                return [node.mean; 4];
            }
            let mapped = points.map(|p| node.inverse.map(p));
            let [u, v] = mapped[0];
            let [i, j] = node.indices([u, v]);
            let [x, y, _, _] = node.bounds;
            let l = if i == 0 { x } else { node.x[i - 1] };
            let t = if j == 0 { y } else { node.y[j - 1] };
            let region = [l, t, node.x[i], node.y[j]];
            if !mapped.iter().all(|&p| contains(region, p)) {
                return points.map(|p| node.sample(p, scale));
            }
            match &node.contents[j * node.x.len() + i] {
                Paint::Flat(c) => return [*c; 4],
                Paint::Nested(child) => node = child,
            }
            points = mapped;
            scale = next_scale;
        }
    }
    fn sample(&self, mut p: Point, mut scale: f64) -> Color {
        let mut node = self;
        loop {
            scale *= node.factor;
            if scale * node.period < 2. {
                return node.mean;
            }
            p = node.inverse.map(p);
            let [x, y, a, b] = node.bounds;
            if !contains(node.bounds, p) {
                p = [
                    x + node.columns.wrap(p[0] - x, a - x),
                    y + node.rows.wrap(p[1] - y, b - y),
                ]
            }
            let [i, j] = node.indices(p);
            match &node.contents[j * node.x.len() + i] {
                Paint::Flat(c) => return *c,
                Paint::Nested(c) => node = c,
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projected_samples_check_both_coordinates_and_memory() {
        let grid = Grid::new(&[2., 4.], 0., 4.);
        let axis = |p| Axis::new(p, 0., 4., &grid, &[2., 4.]);
        let mut cols = vec![axis(1.), axis(5.), axis(-3.), axis(5.), axis(1.), axis(9.)];
        assert_eq!(
            projected_columns(&cols, usize::MAX, 4),
            (vec![0, 1, 1, 1, 0, 1], 2)
        );
        cols[3].slots[1].1 = 1f64.next_up();
        cols[4].slots[0].1 = 1f64.next_down();
        assert_eq!(projected_columns(&cols, usize::MAX, 4).1, 4);
        assert!(projected_columns(&cols, 0, 4).0.is_empty());
        assert!(projected_columns(&cols, 256, 32).0.is_empty());
    }
    #[test]
    fn rotated_samples_match_scalar_at_edges_and_different_scales() {
        let cell = |inverse, paint| Cell {
            columns: Grid::new(&[0., 2.], -2., 2.),
            rows: Grid::new(&[2.], -2., 2.),
            x: vec![0., 2.],
            y: vec![2.],
            bounds: [-2., -2., 2., 2.],
            inverse,
            factor: 0.5,
            period: 4.,
            mean: [8.; 3],
            contents: vec![paint, Paint::Flat([37.; 3])],
        };
        let leaf = cell(Matrix([0., 2., -2., 0., 0., 0.]), Paint::Flat([12.; 3]));
        let pattern = cell(
            Matrix([1.2, -1.6, 1.6, 1.2, 0., 0.]),
            Paint::Nested(Arc::new(leaf)),
        );
        for scale in [0.5, 1., 2., 8.] {
            for y in -12..=12 {
                for x in -18..=18 {
                    let points =
                        [-0.375, -0.125, 0.125, 0.375].map(|d| [x as f64 / 8. + d, y as f64 / 8.]);
                    assert_eq!(
                        pattern.four(points, scale),
                        points.map(|p| pattern.sample(p, scale))
                    );
                }
            }
        }
    }
    #[test]
    fn small_grid_preserves_half_open_edges_and_negative_remainders() {
        for cuts in [vec![-9., 0., 6., 11.], vec![-9., 0.125, 6., 11.]] {
            let g = Grid::new(&cuts, -12., 11.);
            for k in -1000..=1000 {
                for p in [
                    k as f64,
                    (k as f64).next_up(),
                    (k as f64).next_down(),
                    k as f64 / 31.,
                ] {
                    assert_eq!(g.wrap(p, 23.), p.rem_euclid(23.));
                    let expected = cuts.partition_point(|&v| v <= p).min(cuts.len() - 1);
                    assert_eq!(g.index(&cuts, p), expected);
                }
            }
        }
        let g = Grid::new(&[100.], 0., 100.);
        for p in [-1e28, 1e28, 0.3, f64::MAX, -f64::MAX] {
            assert_eq!(g.wrap(p, 100.), p.rem_euclid(100.));
        }
    }
}
