//! El trazo y el relleno de B son un solo objeto. La parte del relleno
//! tapada por el trazo no interviene, incluso si el trazo es translúcido.
use super::*;

// Los intervalos de cada lista ya están ordenados y recortados. Emitir
// segmentos disjuntos, dando prioridad al trazo en la intersección.
fn segments(fill: &Row, line: &Row, mut emit: impl FnMut(Span, usize)) {
    let mut fs = fill.spans().iter().copied().filter(|s| s[0] < s[1]);
    let mut f = fs.next();
    for &[a, b] in line.spans() {
        if a >= b {
            continue;
        }
        while let Some([l, r]) = f {
            if l >= b {
                break;
            }
            if l < a {
                emit([l, r.min(a)], 0);
            }
            if r > b {
                f = Some([b, r]);
                break;
            }
            f = fs.next();
        }
        emit([a, b], 1);
    }
    for span in f.into_iter().chain(fs) {
        emit(span, 0);
    }
}

// Acumular las dos coberturas del píxel de borde antes de componerlo.
fn coverage(fill: &Row, line: &Row, mut paint: impl FnMut(usize, [f32; 2])) {
    let mut pending = [0.; 2];
    let mut col = 0;
    segments(fill, line, |[l, r], ink| {
        for x in l as usize..r.ceil() as usize {
            if x != col {
                if pending != [0.; 2] {
                    paint(col, pending);
                }
                pending = [0.; 2];
                col = x;
            }
            pending[ink] += (r.min(x as f64 + 1.) - l.max(x as f64)) as f32;
        }
    });
    if pending != [0.; 2] {
        paint(col, pending);
    }
}

impl Canvas {
    /// Composición conjunta sin una segunda superficie. Solo se conservan
    /// las filas activas del relleno mientras se barre el contorno del trazo.
    pub fn fill_stroke(
        &mut self,
        path: &Path,
        fill: Ink,
        odd: bool,
        line: Ink,
        opacity: f32,
        s: &Stroke<'_>,
    ) -> Result<()> {
        self.compose(
            |canvas| canvas.brushed(path, s),
            |canvas| canvas.fill_stroke_with(path, fill, odd, line, opacity, s),
        )
    }
    fn fill_stroke_with(
        &mut self,
        path: &Path,
        fill: Ink,
        odd: bool,
        line: Ink,
        opacity: f32,
        s: &Stroke<'_>,
    ) -> Result<()> {
        if !(0. ..=1.).contains(&opacity)
            || s.width < 0.
            || s.cap > 2
            || s.join > 2
            || s.dash.iter().any(|&v| v < 0.)
        {
            return Err(Geometry);
        }
        let expanded;
        let path = if path.deferred.is_empty() {
            path
        } else {
            expanded = path.expanded()?;
            &expanded
        };
        if path.box_axis.is_some() {
            return Err(Limit);
        }
        // Los rectángulos ya reunidos no tienen contorno que recorrer.
        let outline = match path.boxes.is_empty() {
            true => self.outline(path, s)?,
            false => Some((path.frames(s)?.ok_or(Limit)?, None)),
        };
        let Some((outline, dense)) = outline else {
            return self.fill_ink(path, fill, odd);
        };
        self.flush();
        self.crossings(path)?;
        let band = self.active.clone();
        let mut rows = Vec::new();
        let mut bytes = band.len() * size_of::<Row>();
        if bytes > self.limit {
            return Err(Limit);
        }
        rows.try_reserve_exact(band.len()).map_err(|_| Limit)?;
        for j in band.clone() {
            let row = self.rows[j].intersect(&self.clip.0[j], odd);
            if let Row::Many(v) = &row {
                bytes = bytes.saturating_add(v.capacity() * size_of::<Span>());
                if bytes > self.limit {
                    return Err(Limit);
                }
            }
            rows.push(row);
        }
        self.crossings(&outline)?;
        let mut stroke = self.composite.clone();
        stroke.opacity = opacity * dense.unwrap_or(1.) as f32;
        let colors = [rounded(fill), rounded(line)];
        let empty = Row::One([0.; 2]);
        for j in band.start.min(self.active.start)..band.end.max(self.active.end) {
            let f = if band.contains(&j) {
                &rows[j - band.start]
            } else {
                &empty
            };
            let edge = self.rows[j].intersect(&self.clip.0[j], false);
            coverage(f, &edge, |x, [a, b]| {
                let i = j * self.width + x;
                let dst = &mut self.pixels[i];
                let idx = j / self.samples * self.width + x;
                let alpha = self.alpha.as_mut().map(|v| &mut v[i]);
                if a == 0. {
                    stroke.write(dst, alpha, idx, colors[1], b.min(1.));
                } else if b == 0. {
                    self.composite.write(dst, alpha, idx, colors[0], a.min(1.));
                } else {
                    // Dos áreas del mismo píxel, ambas sobre el fondo original.
                    // Promediar en alfa premultiplicado también en grupos aislados.
                    let mut l = *dst;
                    let mut la = alpha.as_deref().copied().unwrap_or(255);
                    let sum = (a + b).min(1.);
                    stroke.write(&mut l, alpha.as_ref().map(|_| &mut la), idx, colors[1], sum);
                    let mut alpha = alpha;
                    self.composite
                        .write(dst, alpha.as_deref_mut(), idx, colors[0], sum);
                    let fa = alpha.as_deref().copied().unwrap_or(255);
                    let w = a * f32::from(fa);
                    let v = b * f32::from(la);
                    if w + v > 0. {
                        *dst = std::array::from_fn(|k| {
                            byte((w * f32::from(dst[k]) + v * f32::from(l[k])) / (w + v))
                        });
                    }
                    if let Some(alpha) = alpha {
                        *alpha = byte((w + v) / (a + b));
                    }
                }
            });
        }
        Ok(())
    }
}
