//! El fondo pendiente y el acumulador que evita redondearlo cada vez que se
//! recorta.
use super::*;

impl Canvas {
    pub(super) fn integrate(&mut self) -> Result<()> {
        self.drain();
        // Una lista de rellenos vacía conserva el fondo blanco inicial.
        let blank = self.runs.as_ref().is_some_and(Runs::is_empty);
        let paper = self.paper.map(f32::from);
        self.materialize();
        // El fondo de una imagen opaca puede estar a una fila por píxel.
        self.expand();
        if !self.integrated.is_empty() {
            return Ok(());
        }
        let n = self.width * self.height;
        if n * 12 + self.pixels.len() * 3 > self.limit {
            return Err(Limit);
        }
        self.integrated = vec![[0.; 3]; n];
        let (width, samples, pixels) = (self.width, self.samples, &self.pixels);
        bands(self.threads, width, &mut self.integrated, |first, band| {
            if blank {
                return band.fill(paper);
            }
            if samples == 4 {
                // Sumar los cuatro canales homólogos antes de convertirlos.
                // La división por cuatro es exacta también en coma flotante.
                let rows = pixels[first * 4 * width..].chunks_exact(4 * width);
                for (target, rows) in band.chunks_exact_mut(width).zip(rows) {
                    let line = |j| rows[j * width..][..width].as_flattened();
                    let (a, b, c, d) = (line(0), line(1), line(2), line(3));
                    for (i, dst) in target.as_flattened_mut().iter_mut().enumerate() {
                        let sum =
                            u16::from(a[i]) + u16::from(b[i]) + u16::from(c[i]) + u16::from(d[i]);
                        *dst = f32::from(sum) * 0.25;
                    }
                }
                return;
            }
            let rows = pixels[first * samples * width..].chunks_exact(samples * width);
            for (target, rows) in band.chunks_exact_mut(width).zip(rows) {
                for row in rows.chunks_exact(width) {
                    for (dest, src) in target.iter_mut().zip(row) {
                        for k in 0..3 {
                            dest[k] += src[k] as f32 / samples as f32
                        }
                    }
                }
            }
        });
        Ok(())
    }
    pub(super) fn flush_pending(&mut self) {
        self.materialize();
        self.expand();
        if let Some(color) = self.pending.take() {
            let (width, band) = (self.width, self.clip.1.clone());
            let rows = self.pixels[band.start * width..band.end * width].chunks_exact_mut(width);
            for (i, (p, r)) in band.zip(rows.zip(self.clip.visible())) {
                if self.integrated.is_empty() {
                    for [a, b] in r.covered() {
                        paint(p, a, b, rounded(color))
                    }
                } else {
                    for &[a, b] in r.spans() {
                        let start = i / self.samples * self.width;
                        expose(
                            &mut self.integrated[start..start + self.width],
                            p,
                            a,
                            b,
                            color,
                            self.samples,
                        )
                    }
                }
            }
        }
    }
    pub(super) fn flush(&mut self) {
        self.flush_pending();
        if !self.integrated.is_empty() {
            let (width, stride) = (self.width, self.width * self.samples);
            let integrated = &self.integrated;
            bands(self.threads, stride, &mut self.pixels, |first, band| {
                let rows = integrated[first * width..].chunks_exact(width);
                for (target, colors) in band.chunks_exact_mut(stride).zip(rows) {
                    let (row, rest) = target.split_at_mut(width);
                    for (dst, src) in row.iter_mut().zip(colors) {
                        *dst = rounded(*src)
                    }
                    for copy in rest.chunks_exact_mut(width) {
                        copy.copy_from_slice(row)
                    }
                }
            });
            self.integrated.clear()
        }
    }
}

// Al encoger un recorte cada muestra queda expuesta una sola vez. Acumular
// la diferencia respecto al fondo evita redondear en cada intersección.
#[inline(always)]
pub(super) fn expose(acc: &mut [Ink], base: &[Color], l: f64, r: f64, ink: Ink, samples: usize) {
    let a = first_sample(l * samples as f64);
    let b = first_sample(r * samples as f64).min(samples * base.len());
    reveal(acc, base, [a, b], ink, samples);
}
#[inline(always)]
pub(super) fn reveal(
    acc: &mut [Ink],
    base: &[Color],
    [a, b]: [usize; 2],
    ink: Ink,
    samples: usize,
) {
    if a >= b {
        return;
    }
    // Con cuatro muestras el compilador evita las divisiones.
    if samples == 4 {
        add(acc, base, [a, b], ink, 4);
    } else {
        add(acc, base, [a, b], ink, samples);
    }
}
#[inline(always)]
fn add(acc: &mut [Ink], base: &[Color], [a, b]: [usize; 2], ink: Ink, samples: usize) {
    for x in a / samples..b.div_ceil(samples) {
        let n = b.min((x + 1) * samples) - a.max(x * samples);
        let f = n as f32 / (samples * samples) as f32;
        for k in 0..3 {
            acc[x][k] += (ink[k] - base[x][k] as f32) * f
        }
    }
}
