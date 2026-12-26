//! Superficies aisladas con mucho dibujo. En vez de guardar la opacidad de cada
//! muestra se pinta lo mismo en dos lienzos opacos, uno sobre papel blanco y otro
//! sobre papel negro. Una mezcla normal es lineal, así que la diferencia entre los
//! dos conserva la opacidad exacta y todas las rutas de una superficie opaca
//! sirven sin cambios. Los demás modos de fusión recuperan antes color y
//! opacidad, solo en la zona que tocan.
use super::*;

/// El mismo dibujo sobre papel negro.
pub(super) struct Twin {
    pub(super) canvas: Canvas,
    /// Opacidades de la zona en curso de una mezcla que no es lineal.
    cover: Vec<u8>,
}

/// Color y opacidad de una muestra a partir de sus valores sobre blanco y negro.
#[inline]
fn split(white: Color, black: Color) -> (Color, u8) {
    if white == black {
        return (white, 255);
    }
    let gap: i32 = (0..3)
        .map(|i| i32::from(white[i]) - i32::from(black[i]))
        .sum();
    let a = 255 - (gap.max(0) as u32 + 1) / 3;
    if a == 0 {
        return ([0; 3], 0);
    }
    let color = black.map(|v| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8);
    (color, a as u8)
}
/// Inversa de `split`. Volver a separar el resultado da los mismos valores.
#[inline]
fn join(color: Color, a: u8) -> (Color, Color) {
    if a == 255 {
        return (color, color);
    }
    let black = color.map(|v| ((u32::from(v) * u32::from(a) + 127) / 255) as u8);
    (black.map(|v| v + (255 - a)), black)
}

impl Canvas {
    /// Aplica una operación a los dos papeles.
    #[inline]
    pub(super) fn both<R>(&mut self, mut f: impl FnMut(&mut Self) -> R) -> R {
        let Some(mut twin) = self.twin.take() else {
            return f(self);
        };
        f(&mut twin.canvas);
        let result = f(self);
        self.twin = Some(twin);
        result
    }
    /// Aplica una operación solo al papel negro, si lo hay.
    pub(super) fn mirror<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
        self.twin.as_mut().map(|twin| f(&mut twin.canvas))
    }
    /// Como `both`, si la composición en curso es lineal. En otro caso aplica la
    /// operación una vez, sobre el color y la opacidad de las muestras de `region`.
    pub(super) fn compose<R>(
        &mut self,
        region: impl FnOnce(&Self) -> [usize; 4],
        mut f: impl FnMut(&mut Self) -> R,
    ) -> R {
        if self.twin.is_none() || self.composite.linear() {
            return self.both(f);
        }
        let [left, top, right, bottom] = region(self);
        let right = right.min(self.width);
        let left = left.min(right);
        let bottom = bottom.min(self.height);
        let top = top.min(bottom);
        let Some(mut twin) = self.twin.take() else {
            return f(self);
        };
        self.flush();
        twin.canvas.flush();
        let (width, samples) = (self.width, self.samples);
        let mut cover = std::mem::take(&mut twin.cover);
        cover.resize(width * self.height * samples, 0);
        let area = top * samples * width..bottom * samples * width;
        // Menos filas no compensan otro hilo.
        let threads = self
            .threads
            .min((right - left) * (bottom - top) * samples / 131072)
            .max(1);
        let stride = (bottom - top).div_ceil(threads).max(1) * samples * width;
        std::thread::scope(|scope| {
            let whites = self.pixels[area.clone()].chunks_mut(stride);
            let blacks = twin.canvas.pixels[area.clone()].chunks(stride);
            let covers = cover[area.clone()].chunks_mut(stride);
            let run = |white: &mut [Color], black: &[Color], cover: &mut [u8]| {
                let rows = white.chunks_exact_mut(width).zip(black.chunks_exact(width));
                for ((white, black), cover) in rows.zip(cover.chunks_exact_mut(width)) {
                    let marks = white[left..right].iter_mut().zip(&black[left..right]);
                    for ((white, &black), cover) in marks.zip(&mut cover[left..right]) {
                        (*white, *cover) = split(*white, black);
                    }
                }
            };
            let mut parts = whites.zip(blacks).zip(covers);
            let first = parts.next();
            for ((white, black), cover) in parts {
                scope.spawn(move || run(white, black, cover));
            }
            if let Some(((white, black), cover)) = first {
                run(white, black, cover)
            }
        });
        self.alpha = Some(cover);
        let result = f(self);
        let cover = self.alpha.take().unwrap_or_default();
        std::thread::scope(|scope| {
            let whites = self.pixels[area.clone()].chunks_mut(stride);
            let blacks = twin.canvas.pixels[area.clone()].chunks_mut(stride);
            let covers = cover[area].chunks(stride);
            let run = |white: &mut [Color], black: &mut [Color], cover: &[u8]| {
                let rows = white
                    .chunks_exact_mut(width)
                    .zip(black.chunks_exact_mut(width));
                for ((white, black), cover) in rows.zip(cover.chunks_exact(width)) {
                    let marks = white[left..right].iter_mut().zip(&mut black[left..right]);
                    for ((white, black), &a) in marks.zip(&cover[left..right]) {
                        (*white, *black) = join(*white, a);
                    }
                }
            };
            let mut parts = whites.zip(blacks).zip(covers);
            let first = parts.next();
            for ((white, black), cover) in parts {
                scope.spawn(move || run(white, black, cover));
            }
            if let Some(((white, black), cover)) = first {
                run(white, black, cover)
            }
        });
        twin.cover = cover;
        self.twin = Some(twin);
        result
    }

    /// Cuenta el dibujo que recibe una superficie con opacidades. A partir de
    /// cierta cantidad cuesta menos pintarlo dos veces por las rutas rápidas.
    pub(super) fn strain(&mut self, weight: usize) {
        if self.alpha.is_none() || !self.composite.simple() {
            return;
        }
        self.strain = self.strain.saturating_add(weight);
        let area = self.width * self.height * self.samples;
        if self.strain >= (area / 8192).clamp(64, 1024) {
            self.pair();
        }
    }
    /// Una página aislada usa los dos papeles desde el principio: sin imágenes
    /// ni siquiera llega a reservar sus muestras.
    pub fn expect_work(&mut self) {
        if self.alpha.is_some() {
            self.pair();
        }
    }
    /// Pasa de una superficie con opacidades a dos papeles, si caben.
    pub(super) fn pair(&mut self) -> bool {
        let n = self.width * self.height * self.samples;
        // Dos superficies y las opacidades de las mezclas que no son lineales.
        let spare = self.limit.checked_sub(7 * n);
        let (Some(spare), true) = (spare, self.alpha.is_some()) else {
            // No se vuelve a intentar con cada trazado.
            self.strain = 0;
            return false;
        };
        let limit = 3 * n + spare;
        let blank = self.alpha.as_ref().is_some_and(Vec::is_empty);
        if !blank {
            self.expand();
        }
        let mut black = Self {
            threads: self.threads,
            clip: self.clip.clone(),
            composite: self.composite.clone(),
            paper: [0; 3],
            ..Self::bare(self.width, self.height, self.samples, limit)
        };
        self.limit = limit;
        if blank {
            self.alpha = None;
            self.flat = false;
            for canvas in [&mut black, &mut *self] {
                canvas.renew(spare / 2);
            }
        } else {
            let alpha = self.alpha.take().unwrap_or_default();
            black.pixels = vec![[0; 3]; n];
            let width = self.width;
            let colors = &self.pixels;
            super::bands(self.threads, width, &mut black.pixels, |first, band| {
                let from = first * width;
                for ((dst, &color), &a) in band.iter_mut().zip(&colors[from..]).zip(&alpha[from..])
                {
                    *dst = join(color, a).1;
                }
            });
            super::bands(self.threads, width, &mut self.pixels, |first, band| {
                for (dst, &a) in band.iter_mut().zip(&alpha[first * width..]) {
                    *dst = join(*dst, a).0;
                }
            });
        }
        self.twin = Some(Box::new(Twin {
            canvas: black,
            cover: Vec::new(),
        }));
        true
    }
    /// Deja la superficie opaca, del color del papel.
    fn renew(&mut self, spare: usize) {
        self.pending = None;
        self.integrated = Vec::new();
        self.flat = false;
        self.runs = Runs::new(self.width, self.height, self.samples, spare);
        if let Some(runs) = &mut self.runs {
            runs.paper = self.paper;
        }
        self.pixels = match self.runs {
            Some(_) => Vec::new(),
            None => vec![self.paper; self.width * self.height * self.samples],
        };
    }

    /// Fija la zona visible inicial, fuera de la cual no se pinta nada y queda
    /// el papel.
    pub fn set_frame(&mut self) {
        self.frame = Some(self.clip.clone());
    }
    /// Como `set_frame`, para una capa: lo que quede fuera es transparente, así
    /// que la zona visible debe ocuparla entera.
    pub fn set_layer_frame(&mut self) {
        let wide =
            |row: &Row| matches!(row, Row::One([a, b]) if *a <= 0. && *b >= self.width as f64);
        if self.clip.1 == (0..self.clip.0.len()) && self.clip.visible().all(wide) {
            self.set_frame();
        }
    }
    /// Si toda la zona visible inicial es ya opaca.
    pub fn is_solid(&self) -> bool {
        self.solid
    }
    /// Un relleno opaco que tapa toda la zona visible la deja opaca. Desde ahí,
    /// aislada o no, cualquier mezcla da lo mismo y no hace falta la opacidad.
    pub(super) fn settle(&mut self, path: &Path) {
        if self.solid || !self.composite.simple() || !path.boxes.is_empty() {
            return;
        }
        let Some(frame) = &self.frame else { return };
        let Some(([l, r], [t, b])) = path.rectangle() else {
            return;
        };
        // La página y su fondo llegan a la misma medida por cuentas distintas.
        const SLACK: f64 = 1e-6;
        let count = self.samples as f64;
        let band = &frame.1;
        // Por filas decide el centro de cada muestra, como en cualquier relleno.
        if first_sample((t - SLACK) * count) > band.start
            || first_sample((b + SLACK) * count) < band.end
            || *band != self.clip.1
            || !frame.same(&self.clip) && frame.visible().ne(self.clip.visible())
            || !frame
                .visible()
                .flat_map(|row| row.spans())
                .all(|&[x, y]| l <= x + SLACK && r + SLACK >= y)
        {
            return;
        }
        self.solid = true;
        self.twin = None;
        if self.alpha.take().is_some() {
            let area = self.width * self.height * self.samples;
            self.renew(self.limit.saturating_sub(area * 3));
        }
    }

    /// Capa con el color y la opacidad de cada píxel.
    pub(super) fn merge(mut self) -> Vec<[u8; 4]> {
        let Some(twin) = self.twin.take() else {
            return Vec::new();
        };
        let (threads, width) = (self.threads, self.width);
        let black = twin.canvas.finish();
        let white = self.finish();
        let mut out = vec![[0; 4]; white.len()];
        super::bands(threads, width, &mut out, |first, band| {
            let from = first * width;
            for ((dst, &white), &black) in band.iter_mut().zip(&white[from..]).zip(&black[from..]) {
                let ([r, g, b], a) = split(white, black);
                *dst = if a == 0 { [0; 4] } else { [r, g, b, a] };
            }
        });
        out
    }
    /// Deja las muestras de los dos papeles listas para leerlas.
    pub(super) fn settle_samples(&mut self) {
        self.both(|canvas| {
            canvas.flush();
            canvas.materialize();
        });
    }
    /// Color y opacidad de una muestra ya calculada.
    pub(super) fn sampled(&self, at: usize) -> (Color, u8) {
        match (&self.twin, &self.alpha) {
            (Some(twin), _) => split(self.pixels[at], twin.canvas.pixels[at]),
            (None, Some(alpha)) => (self.pixels[at], alpha[at]),
            (None, None) => (self.pixels[at], 255),
        }
    }

    /// Píxeles que puede tocar un trazado, con los extremos derecho e inferior
    /// excluidos.
    pub(super) fn touched(&self, path: &Path) -> [usize; 4] {
        let Some([l, t, r, b]) = path.reach() else {
            return [0; 4];
        };
        let side = |v: f64, n: usize| (v.max(0.) as usize).min(n);
        [
            side(l, self.width),
            side(t, self.height),
            side(r.ceil() + 1., self.width),
            side(b.ceil() + 1., self.height),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_and_opacity_survives_the_round_trip() {
        for a in 0..=255u8 {
            for v in (0..=255).step_by(5) {
                let color = [v as u8, 255 - v as u8, (v / 2) as u8];
                let (white, black) = join(color, a);
                let (back, b) = split(white, black);
                assert_eq!(a, b);
                assert_eq!(join(back, b), (white, black), "{color:?} {a}");
                if a == 255 {
                    assert_eq!(back, color);
                }
            }
        }
    }

    fn noise(seed: &mut u64) -> f64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 40) as f64 / (1u64 << 24) as f64
    }

    /// Escena con rellenos, trazos, recortes, imágenes y modos de fusión.
    fn scene(canvas: &mut Canvas, marks: usize) {
        let (w, h) = canvas.dimensions();
        let (w, h) = (w as f64, h as f64);
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let blends = [Blend::Difference, Blend::Screen, Blend::Multiply];
        for i in 0..marks {
            let mut n = || noise(&mut seed);
            let ink = [n() * 255., n() * 255., n() * 255.].map(|v| v as f32);
            let mut path = Path::default();
            let centre = [n() * w, n() * h];
            for k in 0..5 {
                let p = [centre[0] + (n() - 0.5) * 50., centre[1] + (n() - 0.5) * 50.];
                if k == 0 {
                    path.begin(p).unwrap()
                } else {
                    path.line(p).unwrap()
                }
            }
            path.close().unwrap();
            let composite = Composite {
                blend: if i % 11 == 3 {
                    blends[i / 11 % 3]
                } else {
                    Blend::Normal
                },
                opacity: if i % 7 == 2 { 0.4 } else { 1. },
                ..Composite::default()
            };
            canvas.set_composite(composite).unwrap();
            let saved = canvas.save_clip();
            if i % 5 == 1 {
                let mut hole = Path::default();
                let r = [centre[0] - 15.3, centre[1] - 10.2, 30.7, 25.1];
                hole.rect(Matrix::default(), r).unwrap();
                canvas.clip(&hole, false).unwrap();
            }
            match i % 4 {
                0 | 1 => canvas.fill_ink(&path, ink, i % 8 == 0).unwrap(),
                2 => {
                    let stroke = Stroke {
                        matrix: Matrix::default(),
                        width: 1. + n() * 4.,
                        cap: 1,
                        join: 1,
                        miter: 10.,
                        dash: &[],
                        phase: 0.,
                    };
                    canvas.stroke(&path, ink, &stroke).unwrap()
                }
                _ => {
                    let [x, y] = centre.map(|v| v as usize);
                    canvas.shade_region(
                        [x, y, x + 20, y + 14],
                        |y| y,
                        |&y, x| Some([x as u8, y as u8, 80, ((x + y) * 3.) as u8]),
                    )
                }
            }
            canvas.restore_clip(saved).unwrap();
        }
        canvas.set_composite(Composite::default()).unwrap();
    }

    #[test]
    fn both_papers_match_the_surface_with_opacities() {
        for threads in [1, 4] {
            let draw = |pairs: bool| {
                let mut canvas = Canvas::isolated(320, 260, 4, 64 << 20).unwrap();
                canvas.set_threads(threads);
                if pairs {
                    assert!(canvas.pair());
                } else {
                    // El contador no llega nunca al cambio.
                    canvas.limit = 5 * 320 * 260 * 4;
                }
                scene(&mut canvas, 160);
                assert_eq!(canvas.twin.is_some(), pairs);
                canvas.rgba()
            };
            let (expected, actual) = (draw(false), draw(true));
            let mut far = 0;
            for (e, a) in expected.iter().zip(&actual) {
                assert!(e[3].abs_diff(a[3]) <= 4, "{e:?} {a:?}");
                // El aporte de cada canal, no el color de lo casi transparente.
                for k in 0..3 {
                    let part = |p: &[u8; 4]| i32::from(p[k]) * i32::from(p[3]) / 255;
                    far += usize::from((part(e) - part(a)).abs() > 6);
                }
            }
            assert!(far * 1000 < expected.len() * 3, "{far}");
        }
    }

    #[test]
    fn a_page_with_much_work_changes_by_itself() {
        let draw = |marks| {
            let mut canvas = Canvas::isolated(300, 300, 4, 64 << 20).unwrap();
            scene(&mut canvas, marks);
            canvas.twin.is_some()
        };
        assert!(!draw(12));
        assert!(draw(400));
    }

    #[test]
    fn an_opaque_background_makes_the_opacity_unnecessary() {
        let page = |path: &Path, opacity: f32, prior: bool| {
            let mut canvas = Canvas::isolated(300, 280, 4, 64 << 20).unwrap();
            let mut border = Path::default();
            border
                .rect(Matrix::default(), [0., 0., 299.4, 279.7])
                .unwrap();
            canvas.clip(&border, false).unwrap();
            canvas.set_frame();
            if prior {
                assert!(canvas.pair());
            }
            canvas
                .set_composite(Composite {
                    opacity,
                    ..Composite::default()
                })
                .unwrap();
            canvas.fill(path, [20, 90, 160], false).unwrap();
            canvas
        };
        let mut whole = Path::default();
        whole
            .rect(Matrix::default(), [0., 0., 299.4, 279.7])
            .unwrap();
        let mut part = Path::default();
        part.rect(Matrix::default(), [0., 0.5, 299.4, 279.7])
            .unwrap();
        for prior in [false, true] {
            let canvas = page(&whole, 1., prior);
            assert!(canvas.is_solid() && canvas.simple() && canvas.twin.is_none());
            // Los bordes de la página se mezclan con el papel, como sin aislar.
            let mut plain = Canvas::new(300, 280, 4, 64 << 20).unwrap();
            plain.clip(&whole, false).unwrap();
            plain.fill(&whole, [20, 90, 160], false).unwrap();
            assert!(canvas.finish() == plain.finish());
            assert!(!page(&whole, 0.9, prior).is_solid());
            assert!(!page(&part, 1., prior).is_solid());
        }
    }
}
