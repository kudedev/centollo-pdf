//! Marcas menores que un píxel, reducidas a su centro y su área.
use super::*;

/// Forma cuya caja es menor que un píxel, reducida a su centro y su área.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dab {
    x: f64,
    row: u32,
    area: f32,
}
impl Dab {
    /// Una marca menor no puede cambiar ningún canal de la superficie opaca.
    pub const MIN_AREA: f64 = FAINT;

    /// `None` si queda fuera de la superficie o no puede cambiar ningún canal.
    pub fn new([x, y]: Point, area: f64, [width, height]: [usize; 2]) -> Option<Self> {
        let inside = x >= 0. && y >= 0. && x < width as f64 && y < height as f64;
        (inside && area >= Self::MIN_AREA).then(|| Self {
            x,
            row: y as u32,
            area: area.min(1.) as f32,
        })
    }
}
/// Área por debajo de la cual una marca opaca no varía media unidad en ningún
/// canal.
const FAINT: f64 = 0.00195;

impl Canvas {
    /// Área por debajo de la cual `speck` no puede tocar píxeles ni
    /// cambiar el estado de una superficie ya materializada.
    pub fn speck_threshold(&self) -> f64 {
        if self.pending.is_none() && self.runs.is_none() && !self.flat && self.simple() {
            FAINT
        } else {
            0.
        }
    }
    /// Depositar tinta de una forma cuya caja es menor que un píxel.
    pub fn speck(&mut self, [x, y]: Point, area: f64, ink: Ink) {
        if x < 0. || y < 0. || x >= self.width as f64 || y >= self.height as f64 || area <= 0. {
            return;
        }
        let (u, v) = (x as usize, y as usize);
        self.strain(1);
        self.compose(
            |_| [u, v, u + 1, v + 1],
            |canvas| canvas.drop_ink([x, y], area, ink),
        );
    }
    fn drop_ink(&mut self, [x, y]: Point, area: f64, ink: Ink) {
        // En una superficie opaca ningún canal puede variar media unidad.
        // Mantener flush para conservar las transiciones de recorte diferido.
        self.flush();
        if self.simple() && area < FAINT {
            return;
        }
        let col = rounded(ink);
        for i in y as usize * self.samples..(y as usize + 1) * self.samples {
            if self.clip.0[i].spans().iter().any(|&[a, b]| x >= a && x < b) {
                let ix = i * self.width + x as usize;
                self.composite.write(
                    &mut self.pixels[ix],
                    self.alpha.as_mut().map(|a| &mut a[ix]),
                    i / self.samples * self.width + x as usize,
                    col,
                    area.min(1.) as f32,
                );
            }
        }
    }
    /// Deposita en orden muchas formas menores que un píxel del mismo color.
    /// Devuelve `false` si la superficie no es opaca.
    pub fn dabs(&mut self, lists: &[Vec<Dab>], ink: Ink) -> bool {
        self.both(|canvas| canvas.drop_dabs(lists, ink))
    }
    fn drop_dabs(&mut self, lists: &[Vec<Dab>], ink: Ink) -> bool {
        // Con menos marcas cuesta más despertar a los hilos.
        const FEW: usize = 1 << 14;
        if !self.simple() {
            return false;
        }
        let count: usize = lists.iter().map(Vec::len).sum();
        if count == 0 {
            return true;
        }
        self.flush();
        let color = rounded(ink);
        let (width, samples) = (self.width, self.samples);
        let threads = self.threads.min(count.div_ceil(FEW));
        let rows = self.height.div_ceil(threads);
        let bands = self.pixels.chunks_mut(rows * samples * width).enumerate();
        let (clip, composite) = (&self.clip.0, &self.composite);
        share(threads, bands, |next| {
            while let Some((band, pixels)) = next() {
                let lines = band * rows..(band + 1) * rows;
                for dab in lists.iter().flatten() {
                    let y = dab.row as usize;
                    if !lines.contains(&y) {
                        continue;
                    }
                    for i in y * samples..(y + 1) * samples {
                        let mut spans = clip[i].spans().iter();
                        if spans.any(|&[a, b]| dab.x >= a && dab.x < b) {
                            let at = (i - lines.start * samples) * width + dab.x as usize;
                            composite.write(&mut pixels[at], None, 0, color, dab.area);
                        }
                    }
                }
            }
        });
        true
    }
}
