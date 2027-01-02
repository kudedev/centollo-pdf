//! Rellenos, opacos y mezclados, y el pintado de un intervalo de una fila.
use super::*;

impl Canvas {
    /// Relleno opaco de piezas pequeñas sin construir un trayecto. El
    /// llamador conserva la ruta general para recortes no rectangulares.
    pub fn fill_small_rect(&mut self, sides: [f64; 4], ink: Ink) -> bool {
        self.both(|canvas| canvas.fill_piece(sides, ink))
    }
    fn fill_piece(&mut self, [x, y, u, v]: [f64; 4], ink: Ink) -> bool {
        let small = (x - u).abs() <= 8. && (y - v).abs() <= 8.;
        if !self.simple()
            || !self.clip.2
            || self.pending.is_some()
            || self.flat
            || !self.integrated.is_empty()
            || !small
            || [x, y, u, v].iter().any(|a| a.abs() >= 1e24)
            || self.width <= 8
            || self.height <= 8
        {
            return false;
        }
        let at =
            |y| first_sample(y * self.samples as f64).clamp(self.clip.1.start, self.clip.1.end);
        let color = rounded(ink);
        for j in at(y.min(v))..at(y.max(v)) {
            let Row::One([a, b]) = self.clip.0[j] else {
                unreachable!()
            };
            let span = [x.min(u).max(a), x.max(u).min(b)];
            if span[0] < span[1] {
                self.paint_interval(j, span, color);
            }
        }
        true
    }
    pub fn fill(&mut self, path: &Path, color: Color, odd: bool) -> Result<()> {
        self.fill_ink(path, color.map(f32::from), odd)
    }
    pub fn fill_ink(&mut self, path: &Path, color: Ink, odd: bool) -> Result<()> {
        self.fill_ink_with_cancel(path, color, odd, &|| false)
    }
    /// Relleno con comprobación de cancelación entre franjas de trazados densos.
    pub fn fill_ink_with_cancel(
        &mut self,
        path: &Path,
        color: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        self.settle(path);
        self.strain(1 + path.points.len() / 32 + path.boxes.len() / 8);
        self.compose(
            |canvas| canvas.touched(path),
            |canvas| canvas.fill_with(path, color, odd, stop),
        )
    }
    fn fill_with(
        &mut self,
        path: &Path,
        color: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        if !self.simple() {
            if self.can_multiply() && self.postpone(path, rounded(color), odd) {
                return Ok(());
            }
            return self.fill_blended(path, color, odd, stop);
        }
        // Una trama densa tiene su propia ruta, si le sirve.
        let dense = path.points.len() >= density::DENSE;
        if !dense && self.postpone(path, rounded(color), odd) {
            return Ok(());
        }
        let plain = path.boxes.is_empty();
        if plain && path.covers(self.width, self.height) {
            self.drain();
            self.background(color);
            return Ok(());
        }
        if self.runs.is_none() || self.pending.is_some() {
            self.commit_background();
        }
        if plain && !odd && self.density(path, color, stop)? {
            return Ok(());
        }
        if dense && self.postpone(path, rounded(color), odd) {
            return Ok(());
        }
        self.drain();
        if plain && self.runs.is_some() && self.initial_strip(path, rounded(color)) {
            return Ok(());
        }
        let bands = match batch::fill_bands(path, self.samples, self.clip.1.clone()) {
            Ok(bands) => bands,
            Err(Limit) => return self.fill_winding(path, color, odd, stop),
            Err(e) => return Err(e),
        };
        let color = rounded(color);
        if bands.is_empty() {
            self.crossings(path)?;
            self.paint_crossings(color, odd, Self::paint_interval);
        } else {
            for band in bands {
                if stop() {
                    return Err(Cancelled);
                }
                self.crossings_in(path, band)?;
                self.paint_crossings(color, odd, Self::paint_interval);
                // Las reservas de una franja no se acumulan en las siguientes.
                for row in &mut self.rows[self.active.clone()] {
                    *row = Crossings::default();
                }
            }
        }
        Ok(())
    }
    /// Relleno que se mezcla con lo que hay, sin tocar el recorte ni las filas
    /// que el trazado no alcanza. Cada muestra se compone una sola vez.
    fn fill_blended(
        &mut self,
        path: &Path,
        ink: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let color = rounded(ink);
        // Un rectángulo puede conservar una capa con una fila por píxel.
        if self.flat && path.boxes.is_empty() && path.rectangle().is_some() {
            let clip = self.save_clip();
            self.clip(path, odd)?;
            let [r, g, b] = color;
            self.shade_lines(
                [0, 0, self.width, self.height],
                |_| (),
                |_, _| Some([r, g, b, 255]),
            );
            return self.restore_clip(clip);
        }
        let mut bands = match batch::fill_bands(path, self.samples, self.clip.1.clone()) {
            Ok(bands) => bands,
            Err(Limit) => return self.fill_winding(path, ink, odd, stop),
            Err(e) => return Err(e),
        };
        let c = &self.composite;
        let defer = self.runs.is_some()
            && self.is_settled()
            && self.alpha.is_none()
            && c.uniform_opacity()
            && c.opacity < 1.;
        if defer {
            self.drain();
        } else {
            self.flush();
        }
        let [left, _, right, _] = self.touched(path);
        let single = bands.is_empty();
        if single {
            bands.push(self.clip.1.clone());
        }
        for band in bands {
            if stop() {
                return Err(Cancelled);
            }
            self.crossings_in(path, band)?;
            if defer {
                self.paint_crossings(color, odd, Self::translucent_interval);
            } else {
                self.blend_crossings(color, odd, right - left);
            }
            if !single {
                for row in &mut self.rows[self.active.clone()] {
                    *row = Crossings::default();
                }
            }
        }
        Ok(())
    }
    /// Compone los cruces reunidos, en un trazado de `span` columnas.
    fn blend_crossings(&mut self, color: Color, odd: bool, span: usize) {
        const LINES: usize = 64;
        let active = self.active.clone();
        let (width, samples) = (self.width, self.samples);
        let threads = self.threads.min(active.len() * span / 131072).max(1);
        let area = active.start * width..active.end * width;
        let (clips, composite) = (&self.clip.0, &self.composite);
        let plain = composite.replacement(color, self.alpha.is_some());
        // En modo normal sin máscara toda la fila comparte la opacidad.
        // Solo los dos bordes necesitan calcular su cobertura.
        let uniform = composite.uniform_opacity();
        let mut covers = self
            .alpha
            .as_mut()
            .map(|alpha| alpha[area.clone()].chunks_mut(LINES * width));
        let parts = self.rows[active.clone()]
            .chunks_mut(LINES)
            .zip(self.pixels[area].chunks_mut(LINES * width))
            .map(|part| (part, covers.as_mut().and_then(Iterator::next)))
            .enumerate();
        share(threads, parts, |next| {
            let mut spans = Vec::new();
            while let Some((k, ((rows, pixels), mut cover))) = next() {
                let lines = rows.iter_mut().enumerate();
                for ((j, row), pixels) in lines.zip(pixels.chunks_exact_mut(width)) {
                    if row.len == 0 {
                        continue;
                    }
                    let line = active.start + k * LINES + j;
                    let (place, clip) = (line / samples * width, &clips[line]);
                    let mut cover = cover
                        .as_deref_mut()
                        .map(|cover| &mut cover[j * width..(j + 1) * width]);
                    let row = row.intersect_in(clip, odd, &mut spans);
                    for [l, r] in row.covered() {
                        let a = l as usize;
                        let b = (r.ceil() as usize).min(width);
                        // Lo opaco sustituye a lo que hubiera.
                        let inner = if plain.is_some() || uniform {
                            (l.ceil() as usize).min(b)..(r as usize).min(b)
                        } else {
                            b..b
                        };
                        let inner = inner.start..inner.end.max(inner.start);
                        if let Some((ink, opacity)) = plain {
                            pixels[inner.clone()].fill(ink);
                            if let Some(cover) = cover.as_deref_mut() {
                                cover[inner.clone()].fill(opacity);
                            }
                        } else if uniform {
                            let opacity = composite.opacity;
                            let dst = &mut pixels[inner.clone()];
                            if let Some(alpha) = cover.as_deref_mut() {
                                let alpha = &mut alpha[inner.clone()];
                                if alpha.iter().all(|&a| a == 255) {
                                    blend::uniform(dst, color, opacity);
                                } else if alpha.iter().all(|&a| a == 0) {
                                    dst.fill(color);
                                    alpha.fill(byte(opacity * 255.));
                                } else {
                                    for (pixel, a) in dst.iter_mut().zip(alpha) {
                                        let total = opacity + f32::from(*a) / 255. * (1. - opacity);
                                        if *a == 0 {
                                            *pixel = color;
                                        } else {
                                            for (d, s) in pixel.iter_mut().zip(color) {
                                                let v = f32::from(*d);
                                                *d = byte(v + (f32::from(s) - v) * opacity / total);
                                            }
                                        }
                                        *a = byte(total * 255.);
                                    }
                                }
                            } else {
                                blend::uniform(dst, color, opacity);
                            }
                        }
                        for i in (a..inner.start).chain(inner.end..b) {
                            let x = i as f64;
                            let weight = ((x + 1.).min(r) - x.max(l)) as f32;
                            let cover = cover.as_deref_mut().map(|cover| &mut cover[i]);
                            composite.write(&mut pixels[i], cover, place + i, color, weight);
                        }
                    }
                    if let Row::Many(buffer) = row {
                        spans = buffer
                    }
                }
            }
        });
    }
    fn paint_crossings(
        &mut self,
        color: Color,
        odd: bool,
        paint: impl Fn(&mut Self, usize, Span, Color),
    ) {
        let mut spans = Vec::new();
        for i in self.active.clone() {
            let line = &mut self.rows[i];
            let clip = &self.clip.0[i];
            let row = line.intersect_in(clip, odd, &mut spans);
            match row {
                Row::One([a, b]) => {
                    if a < b {
                        paint(self, i, [a, b], color);
                    }
                }
                Row::Many(_) => {
                    for span in row.covered() {
                        paint(self, i, span, color);
                    }
                    if let Row::Many(buffer) = row {
                        spans = buffer;
                    }
                }
            }
        }
    }
}

pub(super) fn mix(p: &mut Color, c: Color, a: f64) {
    if a >= 1. {
        *p = c;
        return;
    }
    // Trasladar el origen a la tesela cambia unas ulp de las intersecciones.
    // Conservar el mismo desempate al cuantizar un canal en el punto medio.
    let half = 0.5 + 1e-9;
    let channel = |d: u8, s: u8| {
        let v = f64::from(d);
        (v + (f64::from(s) - v) * a + half) as u8
    };
    // En tinta y papel neutros el redondeo de los tres canales coincide.
    if c == [c[0]; 3] && *p == [p[0]; 3] {
        *p = [channel(p[0], c[0]); 3];
    } else {
        for i in 0..3 {
            p[i] = channel(p[i], c[i]);
        }
    }
}
pub(super) fn paint(p: &mut [Color], l: f64, r: f64, c: Color) {
    let r = r.min(p.len() as f64);
    if l >= r {
        return;
    }
    let first = l as usize;
    let end = r as usize;
    if first == end {
        mix(&mut p[first], c, r - l);
        return;
    }
    let start = first + usize::from(l > first as f64);
    if start != first {
        mix(&mut p[first], c, start as f64 - l)
    }
    if end - start >= 16 && c == [c[0]; 3] {
        p[start..end].as_flattened_mut().fill(c[0]);
    } else {
        p[start..end].fill(c);
    }
    if end < p.len() && r > end as f64 {
        mix(&mut p[end], c, r - end as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn covers_holes_and_winding() {
        let mut path = Path::default();
        for r in [[0., 0., 4., 4.], [1., 1., 2., 2.]] {
            path.rect(Matrix::default(), r).unwrap()
        }
        for odd in [false, true] {
            let mut c = Canvas::new(4, 4, 16, 4096).unwrap();
            c.fill(&path, [0; 3], odd).unwrap();
            let out = c.finish();
            assert_eq!(
                out.iter().filter(|&&c| c == [0; 3]).count(),
                if odd { 12 } else { 16 }
            );
        }
    }
}
