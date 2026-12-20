//! Patrón vectorial rectangular. Los cortes de cada eje dividen la celda
//! en regiones de tinta constante. Así se puede filtrar el último nivel
//! sin interpolar texturas ya reducidas en los niveles anteriores.
use super::*;
use centollo_raster::Point;
use std::{collections::BTreeMap, sync::Arc};
const FALLBACK: Error = Error::Unsupported("mosaico vectorial");
type Box2 = [f64; 4];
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
                    nested: self.state.pattern,
                })
            }
        }
        self.path.clear();
        Ok(())
    }
    pub(super) fn rectangular(&mut self, id: Id) -> Result<bool> {
        let mut cache = BTreeMap::new();
        let cell = match self.cell(id, &mut cache, 0) {
            Ok(cell) => cell,
            Err(Error::Unsupported("mosaico vectorial")) => return Ok(false),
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
        let taps = self.doc.0.options.samples.clamp(1, 8);
        self.canvas.shade(|[x, y]| {
            let mut total = [0.; 3];
            for k in 0..taps {
                let p = transform.map([x - 0.5 + (k as f64 + 0.5) / taps as f64, y]);
                let c = node.sample(p, resolution);
                for i in 0..3 {
                    total[i] += c[i]
                }
            }
            let [r, g, b] = total.map(|v| (v / taps as f32).round() as u8);
            Some([r, g, b, 255])
        });
        Ok(true)
    }
    fn cell(
        &mut self,
        id: Id,
        cache: &mut BTreeMap<Id, Arc<Cell>>,
        depth: usize,
    ) -> Result<Arc<Cell>> {
        if let Some(cell) = cache.get(&id) {
            return Ok(cell.clone());
        }
        if depth >= 60 || cache.len() >= 256 {
            return Err(FALLBACK);
        }
        let obj = self.doc.object(id)?;
        let d = obj.value.dict()?;
        if d.req("PatternType")?.uint()? != 1 || d.req("PaintType")?.uint()? != 1 {
            return Err(FALLBACK);
        }
        let bounds = d.req("BBox")?.numbers()?;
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
            );
            draw.recorded = Some(vec![]);
            draw.execute(&[id], self.doc.resolve(d.req("Resources")?)?.dict()?)?;
            draw.recorded.take().ok_or(Error::Render)?
        };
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
                    let child = self.cell(id, cache, depth + 1)?;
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
struct Cell {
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
        [
            self.x.partition_point(|&v| v <= x).min(self.x.len() - 1),
            self.y.partition_point(|&v| v <= y).min(self.y.len() - 1),
        ]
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
                    x + (p[0] - x).rem_euclid(a - x),
                    y + (p[1] - y).rem_euclid(b - y),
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
