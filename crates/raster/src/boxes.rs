//! Contornos rectangulares compactos para planos con muchos subtrazados.
use super::*;

pub(super) fn bounds(path: &[Point]) -> Option<[f64; 4]> {
    if path.len() < 5 || path.first() != path.last() {
        return None;
    }
    let [mut x, mut y] = path[0];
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

impl Path {
    pub(super) fn compact(&mut self) -> Result<()> {
        if self.boxes.len() + self.starts.len() > 2_000_000 {
            return Err(Limit);
        }
        let Some(items) = self.contours().map(bounds).collect::<Option<Vec<_>>>() else {
            self.mixed = true;
            return Ok(());
        };
        self.boxes.extend(items);
        self.points.clear();
        self.starts.clear();
        Ok(())
    }
}
impl Canvas {
    // Integrar los bordes de cada rectángulo como diferencia de áreas.
    // La caja interior desaparece cuando el trazo supera la anchura.
    pub(super) fn stroke_boxes(&mut self, path: &Path, ink: Ink, s: &Stroke<'_>) -> Result<bool> {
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
        let common = if self.samples == 4
            && let Row::One(span) = self.clip.0[0]
            && self
                .clip
                .0
                .iter()
                .all(|row| matches!(row, Row::One(s) if *s==span))
        {
            Some(span)
        } else {
            None
        };
        let mut work = 0u64;
        for [x, y, r, b] in path
            .boxes
            .iter()
            .copied()
            .chain(path.contours().filter_map(bounds))
        {
            let top = ((y - ry).floor() as usize).min(self.height);
            let bottom = ((b + ry).ceil() as usize).min(self.height);
            let left = ((x - rx).floor() as usize).min(self.width);
            let right = ((r + rx).ceil() as usize).min(self.width);
            if top >= bottom || left >= right {
                continue;
            }
            work += ((bottom - top) * (right - left)) as u64;
            if work > 128_000_000 {
                return Err(Limit);
            }
            for j in top..bottom {
                let overlap = |a: f64, b: f64, y: f64| (b.min(y + 1.) - a.max(y)).max(0.);
                let outer_y = overlap(y - ry, b + ry, j as f64);
                let inner_y = overlap(y + ry, b - ry, j as f64);
                for i in left..right {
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
                            let w = self.width;
                            let p = &mut self.pixels[(j * 4) * w + i..];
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
                    for row in j * self.samples..(j + 1) * self.samples {
                        for &[l, h] in self.clip.0[row].spans() {
                            let weight = alpha * overlap(l, h, i as f64);
                            if weight > 0. {
                                mix(&mut self.pixels[row * self.width + i], col, weight)
                            }
                        }
                    }
                }
            }
        }
        Ok(true)
    }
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
        for row in Arc::make_mut(&mut canvas.clip.0) {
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
