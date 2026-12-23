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
    if s.join == 1 {
        return disk(out, m, b, r);
    }
    let (Some(([x, y], _)), Some(([u, v], _))) = (direction(a, b), direction(b, c)) else {
        return Ok(());
    };
    let side = (x * v - y * u).signum();
    let dot = x * u + y * v;
    if dot <= -1. + 1e-10 {
        return Ok(());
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

// Los remates pertenecen solo a los extremos abiertos. Los vértices
// internos y el cierre usan la unión aunque el remate sea redondo.
fn continuous(
    out: &mut Path,
    points: &[Point],
    m: Matrix,
    inv: Matrix,
    r: f64,
    s: &Stroke<'_>,
) -> Result<()> {
    let mut vertices = points.iter().map(|&p| inv.map(p)).peekable();
    let Some(first) = vertices.next() else {
        return Ok(());
    };
    let mut a = first;
    let mut prev = None;
    let mut second = None;
    let closed = points.first() == points.last();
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
    } else if points.len() > 1 && s.cap == 1 {
        disk(out, m, first, r)?;
    }
    Ok(())
}

impl Canvas {
    pub fn stroke(&mut self, path: &Path, color: Ink, s: &Stroke<'_>) -> Result<()> {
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
        if self.simple()
            && (self.thin_stroke(path, color, s)? || self.stroke_boxes(path, color, s)?)
        {
            return Ok(());
        }
        if path.box_axis.is_some() {
            return Err(Limit);
        }
        let Some(inv) = s.matrix.inverse() else {
            return Ok(());
        };
        let [a, b, c, d, ..] = s.matrix.0;
        let scale = a.hypot(b).max(c.hypot(d));
        let (m, inv, r) = if s.width == 0. {
            (Matrix::default(), Matrix::default(), 0.5)
        } else {
            (s.matrix, inv, s.width * 0.5)
        };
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
        let mut pattern = s.dash.to_vec();
        if pattern.len() % 2 == 1 {
            pattern.extend_from_slice(s.dash)
        }
        let total: f64 = pattern.iter().sum();
        if !pattern.is_empty() && (total <= 0. || !total.is_finite()) {
            return Err(Geometry);
        }
        // Un período mucho menor que un píxel se integra por su fracción de tinta.
        let dense = total > 0. && total * scale < 0.01;
        let alpha = if dense {
            if s.cap == 0 {
                pattern.iter().step_by(2).sum::<f64>() / total
            } else {
                1.
            }
        } else {
            1.
        };
        let mut outline = Path::default();
        let margin = extent(m, r, s);
        for contour in path.contours() {
            if dense || pattern.is_empty() {
                if !outside(contour, margin, self.width, self.height) {
                    continuous(&mut outline, contour, m, inv, r, s)?;
                }
                continue;
            }
            let mut k = 0;
            let mut phase = s.phase.rem_euclid(total);
            for _ in 0..pattern.len() {
                if phase < pattern[k] {
                    break;
                }
                phase -= pattern[k];
                k = (k + 1) % pattern.len()
            }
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
                        segment(
                            &mut outline,
                            m,
                            shift(a, v, pos),
                            shift(a, v, pos + take),
                            r,
                            [s.cap; 2],
                        )?
                    }
                    phase += take;
                    pos += take;
                    if phase >= pattern[k] {
                        k = (k + 1) % pattern.len();
                        phase = 0.
                    }
                }
            }
        }
        if outline.is_empty() {
            return Ok(());
        }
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
        if self.pending.is_some() {
            self.flush()
        }
        self.integrate()?;
        self.crossings_at(&outline, 1)?;
        for y in self.active.clone() {
            let line = &mut self.rows[y];
            let clip = &self.clip.0[y * self.samples + self.samples / 2];
            let target = &mut self.integrated[y * self.width..(y + 1) * self.width];
            for &[l, r] in line.intersect(clip, false).spans() {
                let start = first_sample(l);
                let end = first_sample(r);
                if start < end {
                    for p in &mut target[start..end] {
                        for i in 0..3 {
                            p[i] += (color[i] - p[i]) * alpha as f32
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
