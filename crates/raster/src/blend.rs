use super::{Canvas, Color, Failure::Limit, Ink, Result};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Darken,
    Lighten,
    Overlay,
    HardLight,
    SoftLight,
    ColorDodge,
    ColorBurn,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}
fn lum(c: Ink) -> f32 {
    c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11
}
fn bounds(c: Ink) -> (f32, f32) {
    (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]))
}
fn sat(c: Ink) -> f32 {
    let (a, b) = bounds(c);
    b - a
}
fn with_sat(c: Ink, s: f32) -> Ink {
    let (a, b) = bounds(c);
    if b > a {
        c.map(|x| (x - a) * s / (b - a))
    } else {
        [0.; 3]
    }
}
fn with_lum(c: Ink, l: f32) -> Ink {
    let d = l - lum(c);
    let c = c.map(|x| x + d);
    let (n, x) = bounds(c);
    let mut k = 1.;
    if n < 0. {
        k = l / (l - n)
    }
    if x > 255. {
        k = k.min((255. - l) / (x - l))
    }
    c.map(|v| l + (v - l) * k)
}
impl Blend {
    fn apply(self, d: Ink, s: Ink) -> Ink {
        use Blend::*;
        match self {
            Normal => s,
            Luminosity => with_lum(d, lum(s)),
            Color => with_lum(s, lum(d)),
            Hue => with_lum(with_sat(s, sat(d)), lum(d)),
            Saturation => with_lum(with_sat(d, sat(s)), lum(d)),
            _ => std::array::from_fn(|i| {
                let (a, b) = (d[i], s[i]);
                match self {
                    Multiply => a * b / 255.,
                    Screen => a + b - a * b / 255.,
                    Darken => a.min(b),
                    Lighten => a.max(b),
                    Difference => (a - b).abs(),
                    Exclusion => a + b - 2. * a * b / 255.,
                    ColorDodge if a == 0. => 0.,
                    ColorDodge if b >= 255. => 255.,
                    ColorDodge => (a * 255. / (255. - b)).min(255.),
                    ColorBurn if a == 255. => 255.,
                    ColorBurn if b <= 0. => 0.,
                    ColorBurn => 255. - ((255. - a) * 255. / b).min(255.),
                    SoftLight => {
                        let x = a / 255.;
                        let t = 2. * b - 255.;
                        if t <= 0. {
                            a + t * x * (1. - x)
                        } else {
                            let f = if x <= 0.25 {
                                ((16. * x - 12.) * x + 4.) * x
                            } else {
                                x.sqrt()
                            };
                            a + t * (f - x)
                        }
                    }
                    Overlay | HardLight => {
                        if (if self == Overlay { a } else { b }) <= 127.5 {
                            2. * a * b / 255.
                        } else {
                            255. - 2. * (255. - a) * (255. - b) / 255.
                        }
                    }
                    _ => b,
                }
            }),
        }
    }
}
#[derive(Clone, PartialEq)]
pub struct Composite {
    pub opacity: f32,
    /// Los objetos de un grupo aislado con calado se componen contra
    /// el fondo inicial transparente de la capa.
    pub knockout: bool,
    /// Convertir cada marca antes de mezclarla en un grupo DeviceGray.
    pub gray: bool,
    pub blend: Blend,
    pub mask: Option<Arc<Vec<u8>>>,
    /// Fondo inicial para resolver mezclas dentro de un grupo no aislado.
    /// La capa conserva únicamente el aporte de las marcas del grupo.
    pub backdrop: Option<Arc<Vec<[u8; 4]>>>,
}
impl Default for Composite {
    fn default() -> Self {
        Self {
            opacity: 1.,
            knockout: false,
            gray: false,
            blend: Blend::Normal,
            mask: None,
            backdrop: None,
        }
    }
}
impl Composite {
    pub(super) fn simple(&self) -> bool {
        !self.gray
            && !self.knockout
            && self.opacity == 1.
            && self.blend == Blend::Normal
            && self.mask.is_none()
    }
    pub(super) fn write(
        &self,
        dst: &mut Color,
        mut alpha: Option<&mut u8>,
        index: usize,
        src: Color,
        coverage: f32,
    ) {
        let sa =
            coverage * self.opacity * self.mask.as_ref().map_or(1., |m| m[index] as f32 / 255.);
        // Una celda transparente no necesita evaluar el modo de mezcla.
        // En grupos con calado la forma sí puede borrar la marca anterior.
        if sa <= 0. && !self.knockout {
            return;
        }
        // El modo de mezcla de una marca ve el color real detrás de ella.
        // El fondo heredado no se vuelve a sumar al cerrar el grupo.
        let mut mode = self.blend;
        let mut src = if self.gray { [luminance(src); 3] } else { src };
        if mode != Blend::Normal
            && let Some(base) = &self.backdrop
        {
            let da = if self.knockout {
                0.
            } else {
                alpha.as_deref().map_or(1., |a| *a as f32 / 255.)
            };
            let mut initial = base[index];
            if self.gray {
                let [r, g, b, a] = initial;
                let v = luminance([r, g, b]);
                initial = [v, v, v, a];
            }
            let bg = over(initial, *dst, da);
            let f = bg[3] as f32 / 255.;
            let s = src.map(f32::from);
            let b = mode.apply([bg[0], bg[1], bg[2]].map(f32::from), s);
            src = std::array::from_fn(|i| (s[i] + (b[i] - s[i]) * f).round() as u8);
            mode = Blend::Normal;
        }
        if self.knockout
            && let Some(alpha) = alpha.as_deref_mut()
        {
            // La forma sustituye el fondo anterior, incluso si la opacidad
            // del nuevo objeto es cero. En los bordes queda cobertura parcial.
            let keep = f32::from(*alpha) / 255. * (1. - coverage);
            let sum = keep + sa;
            if sum > 0. {
                for (d, s) in dst.iter_mut().zip(src) {
                    *d = ((f32::from(*d) * keep + f32::from(s) * sa) / sum).round() as u8;
                }
            } else {
                *dst = [0; 3];
            }
            *alpha = (sum * 255.).round() as u8;
            return;
        }
        if sa <= 0. {
            return;
        }
        if mode == Blend::Normal && sa == 1. {
            *dst = src;
            if let Some(a) = alpha {
                *a = 255;
            }
            return;
        }
        let da = alpha.as_deref().map_or(1., |a| *a as f32 / 255.);
        // Sin pintura previa, el color de la primera marca es su color
        // fuente incluso en modos de mezcla no separables. Conservar la
        // vía general cuando el producto pueda ser subnormal.
        if da == 0. && (f32::MIN_POSITIVE..=1.).contains(&sa) {
            *dst = src;
            if let Some(dest) = alpha {
                *dest = (sa * 255.).round() as u8;
            }
            return;
        }
        let a = sa + da * (1. - sa);
        let s = src.map(f32::from);
        let d = dst.map(f32::from);
        let c = mode.apply(d, s);
        for i in 0..3 {
            let v = s[i] + da * (c[i] - s[i]);
            dst[i] = (d[i] + (v - d[i]) * sa / a).round() as u8;
        }
        if let Some(dest) = alpha {
            *dest = (a * 255.).round() as u8
        }
    }
}
fn luminance(rgb: Color) -> u8 {
    let [r, g, b] = rgb.map(u16::from);
    ((30 * r + 59 * g + 11 * b + 50) / 100) as u8
}
fn over(base: [u8; 4], src: Color, alpha: f32) -> [u8; 4] {
    let keep = (1. - alpha) * f32::from(base[3]) / 255.;
    let a = alpha + keep;
    if a == 0. {
        return [0; 4];
    }
    let mut output = [0; 4];
    for i in 0..3 {
        output[i] = ((f32::from(src[i]) * alpha + f32::from(base[i]) * keep) / a).round() as u8;
    }
    output[3] = (a * 255.).round() as u8;
    output
}

impl Canvas {
    /// Proyecta el fondo del padre a la cuadrícula de una capa hija.
    pub fn group_backdrop(
        &mut self,
        w: usize,
        h: usize,
        to_parent: super::Matrix,
    ) -> Result<Arc<Vec<[u8; 4]>>> {
        self.flush();
        self.materialize();
        let mut data = Vec::new();
        data.try_reserve_exact(w.checked_mul(h).ok_or(Limit)?)
            .map_err(|_| Limit)?;
        for y in 0..h {
            for x in 0..w {
                let [u, v] = to_parent.map([x as f64 + 0.5, y as f64 + 0.5]);
                if !(0. ..self.width as f64).contains(&u) || !(0. ..self.height as f64).contains(&v)
                {
                    data.push([0; 4]);
                    continue;
                }
                let index = v as usize * self.width + u as usize;
                let initial = self
                    .composite
                    .backdrop
                    .as_ref()
                    .map_or([0; 4], |bg| bg[index]);
                if self.composite.knockout {
                    data.push(initial);
                    continue;
                }
                let at = ((v * self.samples as f64) as usize).min(self.height * self.samples - 1)
                    * self.width
                    + u as usize;
                let a = self.alpha.as_ref().map_or(1., |a| a[at] as f32 / 255.);
                data.push(over(initial, self.pixels[at], a));
            }
        }
        Ok(Arc::new(data))
    }
    pub fn set_composite(&mut self, c: Composite) -> Result<()> {
        if c.backdrop
            .as_ref()
            .is_some_and(|v| v.len() != self.width * self.height)
            || !c.opacity.is_finite()
            || !(0.0..=1.0).contains(&c.opacity)
            || c.mask
                .as_ref()
                .is_some_and(|m| m.len() != self.width * self.height)
        {
            return Err(super::Geometry);
        }
        if self.pending.is_some() && !c.simple() {
            self.flush()
        }
        self.composite = c;
        Ok(())
    }
    pub fn isolated(w: usize, h: usize, samples: usize, limit: usize) -> Result<Self> {
        let mut c = Self::new(w, h, samples, limit)?;
        c.materialize();
        if c.pixels.len() > limit / 4 {
            return Err(Limit);
        }
        c.alpha = Some(vec![0; c.pixels.len()]);
        Ok(c)
    }
    pub(super) fn simple(&self) -> bool {
        self.alpha.is_none() && self.composite.simple()
    }
    pub fn rgba(mut self) -> Vec<[u8; 4]> {
        self.flush();
        let mut out = vec![[0; 4]; self.width * self.height];
        let resolve = |base: usize, block: &mut [[u8; 4]]| {
            for (row, line) in block.chunks_exact_mut(self.width).enumerate() {
                let y = base + row;
                for (x, pixel) in line.iter_mut().enumerate() {
                    let mut total = [0u32; 3];
                    let mut sum = 0;
                    for j in 0..self.samples {
                        let i = (y * self.samples + j) * self.width + x;
                        let a = self.alpha.as_ref().map_or(255, |alpha| alpha[i] as u32);
                        for (t, c) in total.iter_mut().zip(self.pixels[i]) {
                            *t += a * c as u32
                        }
                        sum += a
                    }
                    let [r, g, b] = total.map(|v| ((v + sum / 2) / sum.max(1)) as u8);
                    *pixel = [
                        r,
                        g,
                        b,
                        ((sum as usize + self.samples / 2) / self.samples) as u8,
                    ];
                }
            }
        };
        let jobs = self.threads.min((out.len() / 65536).max(1));
        if jobs <= 1 {
            resolve(0, &mut out);
        } else {
            // El grupo ya está compuesto. Reducir las subfilas de cada banda
            // sin cambiar el orden de las operaciones ni reservar otra capa.
            let rows = self.height.div_ceil(jobs);
            std::thread::scope(|scope| {
                let mut bands = out.chunks_mut(rows * self.width);
                let first = bands.next().unwrap();
                for (i, band) in bands.enumerate() {
                    let resolve = &resolve;
                    scope.spawn(move || resolve((i + 1) * rows, band));
                }
                resolve(0, first);
            });
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_backdrop_and_parallel_resolution_preserve_rgba() {
        let (w, h) = (601, 511);
        let draw = |threads| {
            let mut canvas = Canvas::isolated(w, h, 4, 16 << 20).unwrap();
            canvas.set_threads(threads);
            canvas
                .set_composite(Composite {
                    blend: Blend::Luminosity,
                    opacity: 0.625,
                    ..Default::default()
                })
                .unwrap();
            canvas.shade(|[x, y]| Some([x as u8, y as u8, 17, ((x + y) as usize % 256) as u8]));
            canvas.rgba()
        };
        let scalar = draw(1);
        // Dos subfilas con alfa 144 y dos con 145. Al aplicar 5/8
        // quedan 90, 90, 91 y 91, cuya media se redondea a 91.
        assert_eq!(scalar[80 * w + 64], [64, 80, 17, 91]);
        assert!(scalar == draw(4));
    }
    #[test]
    fn isolated_and_masked() {
        let mut c = Canvas::isolated(2, 1, 2, 128).unwrap();
        c.set_composite(Composite {
            opacity: 0.5,
            mask: Some(Arc::new(vec![255, 0])),
            ..Default::default()
        })
        .unwrap();
        c.shade(|_| Some([200, 0, 0, 255]));
        assert_eq!(c.rgba(), [[200, 0, 0, 128], [0, 0, 0, 0]]);
    }
}
