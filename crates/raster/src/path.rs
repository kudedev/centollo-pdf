//! Trazados: contornos aplanados, con sus curvas ya partidas en segmentos.
use super::*;

/// Segunda diferencia que admite una cuerda. La separa de la curva menos de
/// siete milésimas de píxel en cada eje.
const FLAT: f64 = 0.009;
/// Segunda diferencia de una curva con doce lados. Las letras quedan por debajo.
const EVEN: f64 = 144. * FLAT;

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
    pub(super) points: Vec<Point>,
    pub(super) starts: Vec<usize>,
    pub(super) boxes: Vec<[f64; 4]>,
    // Los límites de una caja no conservan el sentido de su contorno.
    pub(super) box_turns: Vec<i8>,
    // Dirección del eje local de rectángulos girados compactados.
    pub(super) box_axis: Option<Point>,
    // Índice del extremo y controles de las curvas externas a la vista.
    pub(super) deferred: Vec<(usize, [Point; 2])>,
    pub(super) mixed: bool,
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
    pub(super) fn reach(&self) -> Option<[f64; 4]> {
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
    pub(super) fn push(&mut self, p: Point) -> Result<()> {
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

    pub(super) fn expanded(&self) -> Result<Self> {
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
    pub(super) fn rectangle(&self) -> Option<([f64; 2], [f64; 2])> {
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
