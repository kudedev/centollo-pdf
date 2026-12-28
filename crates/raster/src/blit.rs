//! Una imagen opaca que cubre la tesela completa puede pintarse una
//! vez por píxel si todas las subfilas eligen la misma muestra.
use super::*;

impl Canvas {
    pub fn blit_nearest(&mut self, src: &[[u8; 4]], w: usize, inverse: Matrix) -> bool {
        self.both(|canvas| canvas.blit(src, w, inverse))
    }
    fn blit(&mut self, src: &[[u8; 4]], w: usize, inverse: Matrix) -> bool {
        let [a, b, c, d, e, f] = inverse.0;
        if b != 0.
            || c != 0.
            || !self.simple()
            // Los rellenos diferidos ya combinan la imagen con lo que venga después
            // sin escribir las subfilas de toda la página.
            || self.runs.is_some()
            || w == 0
            || src.is_empty()
            || !src.len().is_multiple_of(w)
            || self.clip.common() != Some([0., self.width as f64])
        {
            return false;
        }
        let h = src.len() / w;
        let mut cols = Vec::with_capacity(self.width);
        for x in 0..self.width {
            let u = a * (x as f64 + 0.5) + e;
            if !(0.0..1.0).contains(&u) {
                return false;
            }
            cols.push(((u * w as f64) as usize).min(w - 1));
        }
        let mut rows = Vec::with_capacity(self.height);
        let sample = |j: usize| {
            let v = d * ((j as f64 + 0.5) / self.samples as f64) + f;
            (0.0..1.0)
                .contains(&v)
                .then(|| (((1. - v) * h as f64) as usize).min(h - 1))
        };
        for y in 0..self.height {
            // Una coordenada afín es monótona. Los extremos bastan.
            let Some(first) = sample(y * self.samples) else {
                return false;
            };
            if Some(first) != sample((y + 1) * self.samples - 1) {
                return false;
            }
            rows.push(first);
        }
        if src.iter().any(|p| p[3] != 255) {
            return false;
        }
        // La imagen opaca sustituye todo el papel, incluso las marcas
        // pendientes. Las subfilas se escriben solo si luego hay que expandir.
        self.queue = Default::default();
        self.pending = None;
        self.integrated.clear();
        let mut previous = None;
        let width = self.width;
        for (i, y) in rows.into_iter().enumerate() {
            if previous == Some(y) {
                self.pixels
                    .copy_within((i - 1) * width..i * width, i * width);
            } else {
                let row = &src[y * w..(y + 1) * w];
                for (p, &x) in self.pixels[i * width..(i + 1) * width]
                    .iter_mut()
                    .zip(&cols)
                {
                    let [r, g, b, _] = row[x];
                    *p = [r, g, b];
                }
                previous = Some(y);
            }
        }
        self.flat = true;
        true
    }

    pub(super) fn expand(&mut self) {
        if self.flat && self.alpha.is_some() {
            return self.start_layer(self.samples);
        }
        if self.flat {
            let width = self.width;
            self.pixels
                .resize(width * self.height * self.samples, [0; 3]);
            for y in (0..self.height).rev() {
                for j in (0..self.samples).rev() {
                    self.pixels
                        .copy_within(y * width..(y + 1) * width, (y * self.samples + j) * width);
                }
            }
            self.flat = false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opaque_page_replaces_previous_paint_before_expansion() {
        let mut c = Canvas::new(512, 256, 4, 8 << 20).unwrap();
        let mut path = Path::default();
        path.rect(Matrix::default(), [6.25, 2.5, 400., 150.])
            .unwrap();
        c.fill(&path, [7; 3], false).unwrap();
        assert!(c.runs.is_some());
        let inv = Matrix([1. / 512., 0., 0., -1. / 256., 0., 1.]);
        // Con rellenos diferidos la imagen es uno más de ellos.
        assert!(!c.blit_nearest(&[[83, 83, 83, 255]], 1, inv));
        c.materialize();
        assert!(c.blit_nearest(&[[83, 83, 83, 255]], 1, inv));
        assert!(c.flat);
        c.fill(&path, [31; 3], false).unwrap();
        let result = c.finish();
        assert_eq!(result[0], [83; 3]);
        assert_eq!(result[2 * 512 + 10], [57; 3]);
        assert_eq!(result[3 * 512 + 10], [31; 3]);
    }

    #[test]
    fn blit_matches_sampling_even_with_following_subpixel_overlay() {
        let src = [
            [1, 2, 3, 255],
            [4, 5, 6, 255],
            [7, 8, 9, 255],
            [10, 11, 12, 255],
        ];
        for inv in [
            Matrix([0.125, 0., 0., -0.125, 0., 1.]),
            Matrix([-0.125, 0., 0., 0.125, 1., 0.]),
        ] {
            for overlay in [false, true] {
                let render = |direct| {
                    let mut c = Canvas::new(8, 8, 4, 8192).unwrap();
                    if direct {
                        assert!(c.blit_nearest(&src, 2, inv));
                    } else {
                        c.shade(|p| {
                            let [x, y] = inv.map(p);
                            Some(src[(x * 2.) as usize + 2 * ((1. - y) * 2.) as usize])
                        });
                    }
                    if overlay {
                        let mut path = Path::default();
                        path.rect(Matrix::default(), [1.4, 1.3, 5.6, 4.2]).unwrap();
                        c.fill(&path, [61, 25, 48], false).unwrap();
                    }
                    c.finish()
                };
                assert_eq!(render(true), render(false));
            }
        }
        let mut c = Canvas::new(8, 8, 4, 8192).unwrap();
        assert!(!c.blit_nearest(&src, 2, Matrix([0.125, 0., 0., -0.1, 0., 0.94])));
        assert!(!c.blit_nearest(&[[0; 4]], 1, Matrix([0.125, 0., 0., -0.125, 0., 1.])));
    }
}
