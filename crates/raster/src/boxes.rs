//! Contornos rectangulares compactos para planos con muchos subtrazados.
use super::*;

// Con los límites ya validados basta la dirección del primer lado no vacío.
fn turn(points: &[Point], [l, t, _, _]: [f64; 4]) -> i8 {
    let [x, y] = points[0];
    let &[u, v] = points.iter().find(|&&p| p != points[0]).unwrap();
    let positive = if x == u {
        (x == l) == (v < y)
    } else {
        (y == t) == (u > x)
    };
    if positive { 1 } else { -1 }
}

pub(super) fn bounds(path: &[Point]) -> Option<[f64; 4]> {
    if path.len() < 5 || path.first() != path.last() {
        return None;
    }
    let [mut x, mut y] = path[0];
    if path.len() == 5 {
        let [u, v] = path[2];
        // Las cuatro esquinas deben ser distintas, sin saltos diagonales.
        return (u != x
            && v != y
            && ((path[1] == [x, v] && path[3] == [u, y])
                || (path[1] == [u, y] && path[3] == [x, v])))
        .then(|| [x.min(u), y.min(v), x.max(u), y.max(v)]);
    }
    let (mut r, mut b) = (x, y);
    let mut last = [0., 0.];
    let mut first = [0., 0.];
    let mut turns = 0;
    for pair in path.windows(2) {
        let [a, c] = pair[0];
        let [u, v] = pair[1];
        if u != a && c != v {
            return None;
        }
        if u == a && v == c {
            continue;
        }
        let dir = [
            if a == u { 0. } else { (u - a).signum() },
            if c == v { 0. } else { (v - c).signum() },
        ];
        if last != dir {
            if dir == [-last[0], -last[1]] {
                return None;
            }
            if turns == 0 {
                first = dir
            }
            turns += 1;
            last = dir;
        }
        x = x.min(u);
        y = y.min(v);
        r = r.max(u);
        b = b.max(v);
    }
    (turns == 4 + usize::from(first == last) && x < r && y < b).then_some([x, y, r, b])
}

/// Rectángulos o puntos desde los que compensa repartir un trazado.
const MANY: usize = 16 << 10;

impl Path {
    // Al agotar el espacio de puntos, convertir los contornos completos
    // al sistema de ejes del plano. El último aún se puede prolongar.
    pub(super) fn compact_rotated(&mut self) -> Result<()> {
        if self.starts.len() < 2 || !self.boxes.is_empty() || !self.deferred.is_empty() {
            return Err(Limit);
        }
        let Some(&[p, q, ..]) = self.contours().next() else {
            return Err(Limit);
        };
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        let len = dx.hypot(dy);
        if len == 0. {
            return Err(Limit);
        }
        let [a, b] = [dx / len, dy / len];
        let mut boxes = Vec::new();
        let mut turns = Vec::new();
        turns
            .try_reserve_exact(self.starts.len())
            .map_err(|_| Limit)?;
        boxes
            .try_reserve_exact(self.starts.len())
            .map_err(|_| Limit)?;
        for path in self.contours().take(self.starts.len() - 1) {
            if !(5..=16).contains(&path.len()) || path.first() != path.last() {
                return Err(Limit);
            }
            let mut local = [[0.; 2]; 16];
            let points = &mut local[..path.len()];
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            for (dst, &[x, y]) in points.iter_mut().zip(path) {
                *dst = [a * x + b * y, a * y - b * x];
                for i in 0..2 {
                    lo[i] = lo[i].min(dst[i]);
                    hi[i] = hi[i].max(dst[i]);
                }
            }
            // Corregir únicamente el ruido de la proyección en las rectas
            // de los bordes. bounds valida el orden y los vértices extra.
            for pt in &mut *points {
                for i in 0..2 {
                    for edge in [lo[i], hi[i]] {
                        if (pt[i] - edge).abs() <= 1e-7 {
                            pt[i] = edge;
                        }
                    }
                }
            }
            let rect = bounds(points).ok_or(Limit)?;
            turns.push(turn(points, rect));
            boxes.push(rect);
        }
        self.boxes = boxes;
        self.box_turns = turns;
        self.box_axis = Some([a, b]);
        self.mixed = true;
        let start = self.starts[self.starts.len() - 1];
        self.points.copy_within(start.., 0);
        self.points.truncate(self.points.len() - start);
        self.starts.truncate(1);
        Ok(())
    }

    /// Marcos que deja un trazo sin guiones de sus rectángulos, para rellenarlos
    /// de una vez. Cada interior descuenta la vuelta de su contorno exterior.
    /// Nada si los lados no siguen los ejes de la pluma.
    pub(super) fn frames(&self, s: &Stroke<'_>) -> Result<Option<Path>> {
        let [a, b, c, d, ..] = s.matrix.0;
        let aligned = (a == 0. && d == 0.) || (b == 0. && c == 0.);
        if !aligned || !s.dash.is_empty() || self.box_axis.is_some() {
            return Ok(None);
        }
        let (rx, ry) = match s.width {
            0. => (0.5, 0.5),
            width => (a.hypot(c) * width * 0.5, b.hypot(d) * width * 0.5),
        };
        let mut out = Self {
            mixed: true,
            ..Self::default()
        };
        let count = 2 * (self.boxes.len() + self.starts.len());
        out.boxes.try_reserve_exact(count).map_err(|_| Limit)?;
        out.box_turns.try_reserve_exact(count).map_err(|_| Limit)?;
        let last = self.contours().map(bounds);
        for rect in self.boxes.iter().map(|&rect| Some(rect)).chain(last) {
            let Some([l, t, r, b]) = rect else {
                return Ok(None);
            };
            out.boxes.push([l - rx, t - ry, r + rx, b + ry]);
            out.box_turns.push(1);
            if r - l > 2. * rx && b - t > 2. * ry {
                out.boxes.push([l + rx, t + ry, r - rx, b - ry]);
                out.box_turns.push(-1);
            }
        }
        Ok(Some(out))
    }

    /// Quita el último contorno, que aún se puede prolongar, y lo devuelve.
    pub fn split_last(&mut self) -> Path {
        let start = self.starts.pop().unwrap_or(self.points.len());
        let points = self.points.split_off(start);
        Path {
            starts: points.first().map(|_| 0).into_iter().collect(),
            points,
            ..Self::default()
        }
    }
    /// Añade los contornos de otro trazado, con los mismos límites que si se
    /// hubieran leído seguidos.
    pub fn append(&mut self, other: &Path) -> Result<()> {
        if other.box_axis.is_some() || self.boxes.len() + other.boxes.len() > 2_000_000 {
            return Err(Limit);
        }
        self.boxes.extend_from_slice(&other.boxes);
        self.box_turns.extend_from_slice(&other.box_turns);
        // Una curva externa se refiere a su punto por el índice.
        self.mixed |= other.mixed || !other.deferred.is_empty();
        let mut curves = other.deferred.iter().peekable();
        for (contour, &start) in other.contours().zip(&other.starts) {
            let [first, rest @ ..] = contour else {
                continue;
            };
            self.begin(*first)?;
            if self.points.len() + rest.len() > 4_000_000 {
                self.compact_rotated()?;
            }
            let base = self.points.len() - 1;
            while let Some((i, controls)) = curves.next_if(|(i, _)| *i < start + contour.len()) {
                self.deferred.push((base + i - start, *controls));
            }
            self.points.extend_from_slice(rest);
        }
        Ok(())
    }
    /// Memoria aproximada, para no guardar fragmentos sin límite.
    pub fn bytes(&self) -> usize {
        size_of_val(&self.points[..]) + size_of_val(&self.boxes[..]) + self.box_turns.len()
    }

    pub fn many_boxes(&self) -> bool {
        self.boxes.len() >= MANY
    }
    /// Si su contorno da trabajo a más de un hilo.
    pub fn many_segments(&self) -> bool {
        self.many_boxes() || self.points.len() >= MANY
    }

    pub(super) fn compact(&mut self) -> Result<()> {
        if self.boxes.len() + self.starts.len() > 2_000_000 {
            return Err(Limit);
        }
        let saved = self.boxes.len();
        self.box_turns
            .try_reserve(self.starts.len())
            .map_err(|_| Limit)?;
        self.boxes
            .try_reserve(self.starts.len())
            .map_err(|_| Limit)?;
        for (i, &start) in self.starts.iter().enumerate() {
            let end = self.starts.get(i + 1).copied().unwrap_or(self.points.len());
            let Some(rect) = bounds(&self.points[start..end]) else {
                self.boxes.truncate(saved);
                self.box_turns.truncate(saved);
                self.mixed = true;
                return Ok(());
            };
            self.box_turns.push(turn(&self.points[start..end], rect));
            self.boxes.push(rect);
        }
        self.points.clear();
        self.starts.clear();
        Ok(())
    }
}
impl Canvas {
    // Integrar los bordes de cada rectángulo como diferencia de áreas.
    // La caja interior desaparece cuando el trazo supera la anchura.
    pub(super) fn stroke_boxes(&mut self, path: &Path, ink: Ink, s: &Stroke<'_>) -> Result<bool> {
        if path.box_axis.is_some() {
            return Err(Limit);
        }
        if path.boxes.is_empty() && path.starts.len() < 128 {
            return Ok(false);
        }
        let [a, b, c, d, ..] = s.matrix.0;
        let aligned = (a == 0. && d == 0.) || (b == 0. && c == 0.);
        let valid = aligned && s.dash.is_empty() && path.contours().all(|p| bounds(p).is_some());
        if !valid {
            return if path.boxes.is_empty() {
                Ok(false)
            } else {
                Err(Limit)
            };
        }
        let rx = if s.width == 0. {
            0.5
        } else {
            a.hypot(c) * s.width * 0.5
        };
        let ry = if s.width == 0. {
            0.5
        } else {
            b.hypot(d) * s.width * 0.5
        };
        self.flush();
        let col = rounded(ink);
        // Cada subfila recibe la misma cobertura si comparten recorte.
        // No aproximar el borde: las cuatro muestras deben coincidir.
        let common = if self.samples == 4 {
            self.clip.common()
        } else {
            None
        };
        let (width, height, samples) = (self.width, self.height, self.samples);
        let rows = &self.clip.0;
        // Indexar grupos por altura sin reordenar el trazado. Cada banda
        // escribe únicamente sus filas, también si se solapan rectángulos.
        const GROUP: usize = 128;
        let mut lanes = if path.many_boxes() {
            self.threads.min(8).min(height.div_ceil(32))
        } else {
            1
        };
        let mut ranges = Vec::new();
        if lanes > 1 {
            let count = path.boxes.len().div_ceil(GROUP);
            let spare = self
                .limit
                .saturating_sub(self.pixels.len() * size_of::<Color>());
            if count * size_of::<[f64; 2]>() > spare || ranges.try_reserve_exact(count).is_err() {
                lanes = 1;
            } else {
                for chunk in path.boxes.chunks(GROUP) {
                    let mut lo = f64::INFINITY;
                    let mut hi = f64::NEG_INFINITY;
                    for p in chunk {
                        lo = lo.min(p[1]);
                        hi = hi.max(p[3]);
                    }
                    ranges.push([lo - ry, hi + ry]);
                }
            }
        }
        let total = std::sync::atomic::AtomicU64::new(0);
        let draw = |first: usize, pixels: &mut [Color]| -> Result<()> {
            let last = first + pixels.len() / (width * samples);
            let mut work = 0u64;
            let items = path
                .boxes
                .chunks(GROUP)
                .enumerate()
                .filter(|(k, _)| {
                    ranges.is_empty()
                        || (ranges[*k][0] < last as f64 && ranges[*k][1] > first as f64)
                })
                .flat_map(|(_, chunk)| chunk)
                .copied();
            for [x, y, r, b] in items.chain(path.contours().filter_map(bounds)) {
                let top = ((y - ry).floor() as usize).max(first);
                let bottom = ((b + ry).ceil() as usize).min(last);
                let left = ((x - rx).floor() as usize).min(width);
                let right = ((r + rx).ceil() as usize).min(width);
                if top >= bottom || left >= right {
                    continue;
                }
                work += ((bottom - top) * (right - left)) as u64;
                if work >= 32768 {
                    if total.fetch_add(work, std::sync::atomic::Ordering::Relaxed) + work
                        > 128_000_000
                    {
                        return Err(Limit);
                    }
                    work = 0;
                }
                for j in top..bottom {
                    let overlap = |a: f64, b: f64, y: f64| (b.min(y + 1.) - a.max(y)).max(0.);
                    let outer_y = overlap(y - ry, b + ry, j as f64);
                    let inner_y = overlap(y + ry, b - ry, j as f64);
                    // Cuando ambos intervalos verticales coinciden, las
                    // columnas interiores tienen cobertura exactamente cero.
                    let (end, resume) = if outer_y == inner_y && right - left > 3 {
                        let end = ((x + rx).ceil() as usize).clamp(left, right);
                        (end, ((r - rx).floor() as usize).clamp(end, right))
                    } else {
                        (right, right)
                    };
                    for i in (left..end).chain(resume..right) {
                        let outer_x = overlap(x - rx, r + rx, i as f64);
                        let inner_x = overlap(x + rx, r - rx, i as f64);
                        let alpha = outer_y * outer_x - inner_x * inner_y;
                        // El recorte solo reduce la cobertura. Con canales de
                        // ocho bits, ni un contraste de 255 cambia el redondeo.
                        if alpha < 0.00195 {
                            continue;
                        }
                        if let Some([l, h]) = common {
                            let weight = alpha * overlap(l, h, i as f64);
                            if weight > 0. {
                                let w = width;
                                let p = &mut pixels[((j - first) * 4) * w + i..];
                                if p[0] == p[w] && p[0] == p[w * 2] && p[0] == p[w * 3] {
                                    mix(&mut p[0], col, weight);
                                    p[w] = p[0];
                                    p[w * 2] = p[0];
                                    p[w * 3] = p[0];
                                } else {
                                    for offset in [0, w, w * 2, w * 3] {
                                        mix(&mut p[offset], col, weight);
                                    }
                                }
                            }
                            continue;
                        }
                        for row in j * samples..(j + 1) * samples {
                            for &[l, h] in rows[row].spans() {
                                let weight = alpha * overlap(l, h, i as f64);
                                if weight > 0. {
                                    mix(
                                        &mut pixels[(row - first * samples) * width + i],
                                        col,
                                        weight,
                                    )
                                }
                            }
                        }
                    }
                }
            }
            if total.fetch_add(work, std::sync::atomic::Ordering::Relaxed) + work > 128_000_000 {
                return Err(Limit);
            }
            Ok(())
        };
        if lanes == 1 {
            draw(0, &mut self.pixels)?;
        } else {
            let h = height.div_ceil(lanes);
            std::thread::scope(|scope| {
                let mut bands = self.pixels.chunks_mut(h * width * samples);
                let first = bands.next().unwrap();
                let mut handles = Vec::new();
                let draw = &draw;
                for (n, band) in bands.enumerate() {
                    handles.push(scope.spawn(move || draw((n + 1) * h, band)));
                }
                draw(0, first)?;
                for job in handles {
                    job.join().unwrap()?;
                }
                Ok(())
            })?;
        }
        Ok(true)
    }
}
#[test]
fn parallel_boxes_preserve_overlap_order_clip_and_trailing_contours() {
    let mut path = Path::default();
    for i in 0..16659 {
        let (x, y) = ((i * 73 % 275) as f64 - 6.25, (i * 17 % 217) as f64 - 4.1);
        path.rect(Matrix::default(), [x, y, 1.3, 3.8]).unwrap();
    }
    assert!(path.many_boxes());
    let stroke = Stroke {
        matrix: Matrix::default(),
        width: 0.31,
        cap: 0,
        join: 0,
        miter: 10.,
        dash: &[],
        phase: 0.,
    };
    for samples in [1, 4] {
        for clip in [true, false] {
            let draw = |threads, budget| {
                let mut c = Canvas::new(267, 209, samples, budget).unwrap();
                c.set_threads(threads);
                if clip {
                    let mut p = Path::default();
                    p.rect(Matrix::default(), [0.1, 14.4, 251.2, 179.1])
                        .unwrap();
                    c.clip(&p, false).unwrap();
                }
                assert!(c.stroke_boxes(&path, [57., 127., 222.], &stroke).unwrap());
                c.finish()
            };
            let single = draw(1, 8 << 20);
            assert!(single.iter().any(|p| *p != [255; 3]));
            assert!(single == draw(8, 8 << 20));
            assert!(single == draw(8, 267 * 209 * samples * 3));
        }
    }
}
#[test]
fn compact_rolls_back_after_a_non_rectangular_contour() {
    let mut p = Path::default();
    p.rect(Matrix::default(), [2., 3., 5., 4.]).unwrap();
    p.compact().unwrap();
    p.rect(Matrix::default(), [1., 2., 3., 4.]).unwrap();
    p.begin([3., 7.]).unwrap();
    p.line([4., 9.]).unwrap();
    p.compact().unwrap();
    assert!(p.mixed);
    assert_eq!(p.boxes, [[2., 3., 7., 7.]]);
    assert_eq!(p.contours().count(), 2);
}
#[test]
fn shared_clip_matches_individual_subrows_over_existing_ink() {
    let draw = |common: bool| {
        let mut canvas = Canvas::new(73, 41, 4, 1 << 20).unwrap();
        let mut path = Path::default();
        for n in 0..230 {
            let x = (n * 31 % 71) as f64;
            let y = (n * 11 % 41) as f64;
            path.rect(Matrix::default(), [x, y, 1.3, 1.25]).unwrap();
        }
        for (i, p) in canvas.pixels.iter_mut().enumerate().step_by(13) {
            *p = [i as u8, 17, 190];
        }
        for row in Arc::make_mut(&mut canvas.clip.0).whole_mut() {
            let span = [0.35, 70.63];
            *row = if common {
                Row::One(span)
            } else {
                Row::Many(vec![span])
            };
        }
        let stroke = Stroke {
            matrix: Matrix::default(),
            width: 0.21,
            cap: 0,
            join: 0,
            miter: 10.,
            dash: &[],
            phase: 0.,
        };
        assert!(
            canvas
                .stroke_boxes(&path, [57., 127., 222.], &stroke)
                .unwrap()
        );
        canvas.pixels
    };
    assert_eq!(draw(true), draw(false));
}
#[test]
fn accepts_reordered_and_split_edges() {
    assert_eq!(
        bounds(&[[1., 0.], [2., 0.], [2., 4.], [0., 4.], [0., 0.], [1., 0.]]),
        Some([0., 0., 2., 4.])
    );
    assert_eq!(bounds(&[[1., 0.]; 5]), None);
    assert_eq!(
        bounds(&[[0., 0.], [2., 0.], [2., 3.], [1., 2.], [0., 0.]]),
        None
    );
}
