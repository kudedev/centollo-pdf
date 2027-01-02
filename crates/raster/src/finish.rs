//! La salida: resolver las muestras de cada píxel en la imagen final.
use super::*;

impl Canvas {
    pub(super) fn final_band(&self) -> Option<(usize, usize)> {
        let runs = self.runs.as_ref()?;
        if self.pending.is_some() || self.twin.is_some() || self.alpha.is_some() {
            return None;
        }
        let (rows, work) = self.queue.final_band(self.width, self.height)?;
        // El espacio de las cuatro subfilas por banda sale del reservado
        // para las muestras completas, descontando la salida RGB.
        let jobs = runs
            .split(self.width, self.height)
            .1
            .max(work / 16384)
            .min(self.height * 3 / (4 * rows))
            .min(16);
        (jobs > 0).then_some((rows, jobs))
    }
    /// Hilos que puede aprovechar `finish`.
    pub fn finish_lanes(&mut self) -> usize {
        if let Some((_, jobs)) = self.final_band() {
            return jobs;
        }
        self.drain();
        match &self.runs {
            Some(runs) if self.pending.is_none() => runs.split(self.width, self.height).1,
            None if !self.flat && self.samples == 4 && self.pixels.len() >= 1 << 20 => {
                (self.width * self.height / 65536).min(self.height)
            }
            _ => 1,
        }
    }
    pub fn finish(self) -> Vec<Color> {
        self.finish_into(Vec::new())
    }
    /// Puede reutilizar el almacenamiento de una imagen RGB ya expulsada.
    /// El contenido anterior se sustituye por completo.
    pub fn finish_into(mut self, recycled: Vec<Color>) -> Vec<Color> {
        if recycled.len() == self.width * self.height
            && self.pending.is_none()
            && self.runs.is_some()
        {
            self.pixels = recycled;
        } else {
            drop(recycled);
        }
        if let Some((rows, jobs)) = self.final_band() {
            let runs = self.runs.take().unwrap();
            return runs.finish_queue(
                self.pixels,
                &self.queue,
                self.width,
                self.height,
                rows,
                jobs.min(self.threads),
            );
        }
        self.drain();
        // Sobre papel blanco ya está lo que se ve.
        self.twin = None;
        self.lay_on_paper();
        if self.pending.is_none()
            && let Some(runs) = self.runs.take()
        {
            return runs.finish(self.pixels, self.width, self.height, self.threads);
        }
        if self.flat {
            self.pixels.truncate(self.width * self.height);
            return self.pixels;
        }
        self.flush_pending();
        // Cada entrada ya contiene el promedio de todas las subfilas.
        // Al finalizar basta redondear una vez en la salida definitiva.
        let width = self.width;
        if !self.integrated.is_empty() {
            self.pixels.truncate(width * self.height);
            let integrated = &self.integrated;
            bands(self.threads, width, &mut self.pixels, |first, band| {
                for (dst, &ink) in band.iter_mut().zip(&integrated[first * width..]) {
                    *dst = rounded(ink);
                }
            });
            return self.pixels;
        }
        if self.samples == 4 && self.threads > 1 && self.pixels.len() >= 1 << 20 {
            let mut out = vec![[0; 3]; width * self.height];
            let pixels = &self.pixels;
            bands(self.threads, width, &mut out, |first, band| {
                let rows = pixels[4 * first * width..].chunks_exact(4 * width);
                for (target, rows) in band.chunks_exact_mut(width).zip(rows) {
                    let row = |i: usize| rows[i * width..][..width].as_flattened();
                    runs::reduce(target.as_flattened_mut(), row(0), row(1), row(2), row(3));
                }
            });
            return out;
        }
        if self.samples == 4 {
            // Trabajar por canales contiguos permite vectorizar la reducción.
            // La primera fila se resuelve en su propio lugar.
            let stride = self.width * 3;
            let data = self.pixels.as_flattened_mut();
            for y in 0..self.height {
                let (done, input) = data.split_at_mut(y * 4 * stride);
                let (a, rest) = input.split_at_mut(stride);
                let (b, rest) = rest.split_at(stride);
                let (c, rest) = rest.split_at(stride);
                let d = &rest[..stride];
                if y == 0 {
                    for i in 0..stride {
                        a[i] = mean(a[i], b[i], c[i], d[i]);
                    }
                } else {
                    let dst = &mut done[y * stride..(y + 1) * stride];
                    runs::reduce(dst, a, b, c, d);
                }
            }
            self.pixels.truncate(self.width * self.height);
            return self.pixels;
        }
        let mut out = 0;
        for y in 0..self.height {
            for x in 0..self.width {
                let mut sums = [0usize; 3];
                for dy in 0..self.samples {
                    let p = self.pixels[(y * self.samples + dy) * self.width + x];
                    for i in 0..3 {
                        sums[i] += p[i] as usize
                    }
                }
                self.pixels[out] = sums.map(|v| ((v + self.samples / 2) / self.samples) as u8);
                out += 1;
            }
        }
        self.pixels.truncate(out);
        self.pixels
    }
}
