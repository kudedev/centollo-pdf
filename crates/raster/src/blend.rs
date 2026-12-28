use super::{Canvas, Color, Failure::Limit, Ink, Result, byte};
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
/// `top` es el valor de un canal lleno.
fn with_lum(c: Ink, l: f32, top: f32) -> Ink {
    let d = l - lum(c);
    let c = c.map(|x| x + d);
    let (n, x) = bounds(c);
    // Sin saltos, para poder calcular varios colores a la vez.
    let low = if n < 0. { l / (l - n) } else { 1. };
    let high = if x > top {
        (top - l).max(0.) / (x - l).max(1e-6)
    } else {
        1.
    };
    let k = low.min(high);
    c.map(|v| l + (v - l) * k)
}
impl Blend {
    #[inline(always)]
    pub(super) fn apply(self, d: Ink, s: Ink) -> Ink {
        use Blend::*;
        match self {
            Normal => s,
            Luminosity => with_lum(d, lum(s), 255.),
            Color => with_lum(s, lum(d), 255.),
            Hue => with_lum(with_sat(s, sat(d)), lum(d), 255.),
            Saturation => with_lum(with_sat(d, sat(s)), lum(d), 255.),
            _ => [
                self.channel(d[0], s[0]),
                self.channel(d[1], s[1]),
                self.channel(d[2], s[2]),
            ],
        }
    }
    /// Resultado del modo multiplicado por las dos opacidades, a partir de
    /// colores de 0 a 1 multiplicados cada uno por la suya.
    #[inline(always)]
    pub(super) fn weighted(self, d: Ink, da: f32, s: Ink, sa: f32) -> Ink {
        use Blend::*;
        let (below, above) = (d.map(|v| v * sa), s.map(|v| v * da));
        let each = |f: fn(f32, f32) -> f32| {
            [
                f(below[0], above[0]),
                f(below[1], above[1]),
                f(below[2], above[2]),
            ]
        };
        let less = |n: f32| std::array::from_fn(|i| below[i] + above[i] - n * d[i] * s[i]);
        match self {
            Normal => above,
            Multiply => [d[0] * s[0], d[1] * s[1], d[2] * s[2]],
            Screen => less(1.),
            Exclusion => less(2.),
            Darken => each(f32::min),
            Lighten => each(f32::max),
            Difference => each(|d, s| (d - s).abs()),
            Luminosity => with_lum(below, lum(above), sa * da),
            Color => with_lum(above, lum(below), sa * da),
            _ => {
                let plain = |c: Ink, a: f32| c.map(|v| (v * 255. / a.max(1e-6)).min(255.));
                let full = sa * da / 255.;
                self.apply(plain(d, da), plain(s, sa)).map(|v| v * full)
            }
        }
    }
    /// Modos separables: cada canal, por su cuenta.
    #[inline(always)]
    fn channel(self, a: f32, b: f32) -> f32 {
        use Blend::*;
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
    /// Curva de salida de cada canal. Solo cuenta en las marcas opacas.
    pub transfer: Option<Arc<[[u8; 256]; 3]>>,
    /// La opacidad y la máscara forman parte de la forma de la marca. Solo
    /// cambia el resultado en un grupo con calado.
    pub alpha_is_shape: bool,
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
            transfer: None,
            alpha_is_shape: false,
        }
    }
}
impl Composite {
    pub(super) fn simple(&self) -> bool {
        !self.gray && self.direct()
    }
    /// Si mezclar dos fondos y combinarlos después da lo mismo que al revés.
    pub(super) fn linear(&self) -> bool {
        self.blend == Blend::Normal && !self.knockout
    }
    /// En modo normal sin máscara, toda la fila comparte la opacidad.
    pub(super) fn uniform_opacity(&self) -> bool {
        self.linear()
            && self.mask.is_none()
            && self.transfer.is_none()
            && !self.gray
            && self.opacity >= f32::MIN_POSITIVE
    }
    /// Lo opaco sustituye a lo que hubiera, salvo por el paso a grises.
    pub(super) fn direct(&self) -> bool {
        !self.knockout
            && self.opacity == 1.
            && self.blend == Blend::Normal
            && self.mask.is_none()
            && self.transfer.is_none()
    }
    /// En un grupo con calado, la forma completa sustituye también la
    /// opacidad anterior. Si la forma no depende del alfa y el color no
    /// consulta el fondo, basta componer una muestra para todo el interior.
    pub(super) fn replacement(&self, color: Color, alpha: bool) -> Option<(Color, u8)> {
        if self.direct() {
            let ink = if self.gray {
                [luminance(color); 3]
            } else {
                color
            };
            return Some((ink, 255));
        }
        if alpha
            && self.knockout
            && !self.alpha_is_shape
            && self.mask.is_none()
            && self.blend == Blend::Normal
        {
            let (mut ink, mut opacity) = ([0; 3], 0);
            self.write(&mut ink, Some(&mut opacity), 0, color, 1.);
            return Some((ink, opacity));
        }
        None
    }

    pub(super) fn write(
        &self,
        dst: &mut Color,
        mut alpha: Option<&mut u8>,
        index: usize,
        src: Color,
        coverage: f32,
    ) {
        let mask = self.mask.as_ref().map_or(1., |m| m[index] as f32 / 255.);
        let sa = coverage * self.opacity * mask;
        let shape = if self.alpha_is_shape { sa } else { coverage };
        // Una celda transparente no necesita evaluar el modo de mezcla.
        // En grupos con calado la forma sí puede borrar la marca anterior.
        if sa <= 0. && !(self.knockout && shape > 0.) {
            return;
        }
        let src = match &self.transfer {
            Some(curves) if self.opacity * mask == 1. && self.blend == Blend::Normal => {
                std::array::from_fn(|i| curves[i][usize::from(src[i])])
            }
            _ => src,
        };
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
            src = std::array::from_fn(|i| byte(s[i] + (b[i] - s[i]) * f));
            mode = Blend::Normal;
        }
        if self.knockout
            && let Some(alpha) = alpha.as_deref_mut()
        {
            // La forma sustituye el fondo anterior, incluso si la opacidad
            // del nuevo objeto es cero. En los bordes queda cobertura parcial.
            let keep = f32::from(*alpha) / 255. * (1. - shape);
            let sum = keep + sa;
            if sum > 0. {
                for (d, s) in dst.iter_mut().zip(src) {
                    *d = byte((f32::from(*d) * keep + f32::from(s) * sa) / sum);
                }
            } else {
                *dst = [0; 3];
            }
            *alpha = byte(sum * 255.);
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
                *dest = byte(sa * 255.);
            }
            return;
        }
        let a = sa + da * (1. - sa);
        let s = src.map(f32::from);
        let d = dst.map(f32::from);
        let c = mode.apply(d, s);
        for i in 0..3 {
            let v = s[i] + da * (c[i] - s[i]);
            dst[i] = byte(d[i] + (v - d[i]) * sa / a);
        }
        if let Some(dest) = alpha {
            *dest = byte(a * 255.)
        }
    }
}
/// Píxeles que se mezclan a la vez, con cada canal por separado.
const BLOCK: usize = 64;

/// Un canal de píxeles guardados en palabras, de 0 a 255.
#[inline(always)]
fn plane(pixels: &[u32], channel: usize, out: &mut [f32; BLOCK]) {
    for (v, p) in out.iter_mut().zip(pixels) {
        *v = (p >> (8 * channel) & 255) as i32 as f32;
    }
}
/// Como `byte`, para valores que ya están entre 0 y 255. La conversión a entero
/// comprueba los límites valor a valor. Al sumar esta potencia, la parte
/// entera queda en los bits bajos y se pueden convertir varios a la vez.
#[inline(always)]
fn level(v: f32) -> u32 {
    const SHIFT: f32 = 8388608.;
    let v = v + 0.5f32.next_down();
    let sum = v + SHIFT;
    // La suma redondea al más cercano y aquí se descarta la fracción.
    let sum = if sum - SHIFT > v { sum - 1. } else { sum };
    sum.to_bits() & 255
}

impl Composite {
    /// Mezcla los colores de un tramo cubierto por completo, sobre papel opaco
    /// o sobre una capa con las opacidades `alpha`. Da lo mismo que `write` en
    /// cada píxel. Devuelve `false` si el modo necesita los tres canales a la
    /// vez o consultar algo más.
    pub(super) fn cover(
        &self,
        row: &mut [Color],
        alpha: Option<&mut [u8]>,
        colors: &[[u8; 4]],
        mask: Option<&[u8]>,
    ) -> bool {
        macro_rules! modes {
            ($($mode:ident),*) => {
                match self.blend {
                    // La fuente sustituye al fondo.
                    Blend::Normal => self.blocks(row, alpha, colors, mask, |_, s| s),
                    $(Blend::$mode => self.blocks(row, alpha, colors, mask, |d, s| {
                        Blend::$mode.channel(d, s)
                    }),)*
                    _ => return false,
                }
            };
        }
        if self.knockout
            || self.gray
            || self.transfer.is_some()
            || (self.blend != Blend::Normal && self.backdrop.is_some())
            // Productos que podrían ser subnormales.
            || (self.opacity != 0. && self.opacity < 1e-20)
        {
            return false;
        }
        modes!(
            Multiply, Screen, Darken, Lighten, Overlay, HardLight, SoftLight, ColorDodge,
            ColorBurn, Difference, Exclusion
        );
        true
    }
    #[inline(always)]
    fn blocks(
        &self,
        row: &mut [Color],
        mut alpha: Option<&mut [u8]>,
        colors: &[[u8; 4]],
        mask: Option<&[u8]>,
        mode: impl Fn(f32, f32) -> f32,
    ) {
        let (mut src, mut dst, mut out) = ([0; BLOCK], [0; BLOCK], [0; BLOCK]);
        let (mut ink, mut below) = ([0.; BLOCK], [1.; BLOCK]);
        let (mut d, mut s) = ([0.; BLOCK], [0.; BLOCK]);
        for (n, line) in row.chunks_mut(BLOCK).enumerate() {
            let area = n * BLOCK..n * BLOCK + line.len();
            let count = line.len();
            let (src, dst, out) = (&mut src[..count], &mut dst[..count], &mut out[..count]);
            let (ink, below) = (&mut ink[..count], &mut below[..count]);
            for (word, &color) in src.iter_mut().zip(&colors[area.clone()]) {
                *word = u32::from_le_bytes(color);
            }
            // Lo que no lleva tinta y lo opaco son los casos más repetidos.
            let (mut least, mut most) = (u32::MAX, 0);
            for word in &*src {
                least = least.min(*word);
                most = most.max(*word);
            }
            if most >> 24 == 0 {
                continue;
            }
            for (c, word) in ink.iter_mut().zip(&*src) {
                *c = (word >> 24) as i32 as f32 / 255. * self.opacity;
            }
            let mut solid = least >> 24 == 255 && self.opacity == 1.;
            if let Some(mask) = mask {
                let mask = &mask[area.clone()];
                let (mut least, mut most) = (255, 0);
                for (c, &m) in ink.iter_mut().zip(mask) {
                    *c *= f32::from(m) / 255.;
                    least = least.min(m);
                    most = most.max(m);
                }
                if most == 0 {
                    continue;
                }
                solid &= least == 255;
            }
            if solid && self.blend == Blend::Normal {
                for (pixel, &[r, g, b, _]) in line.iter_mut().zip(&colors[area.clone()]) {
                    *pixel = [r, g, b];
                }
                if let Some(alpha) = alpha.as_deref_mut() {
                    alpha[area].fill(255);
                }
                continue;
            }
            for (word, &[r, g, b]) in dst.iter_mut().zip(&*line) {
                *word = u32::from_le_bytes([r, g, b, 0]);
            }
            out.fill(0);
            if let Some(alpha) = alpha.as_deref_mut() {
                let alpha = &mut alpha[area];
                for (v, &a) in below.iter_mut().zip(&*alpha) {
                    *v = f32::from(a) / 255.;
                }
                for channel in 0..3 {
                    plane(dst, channel, &mut d);
                    plane(src, channel, &mut s);
                    let inks = ink.iter().zip(&*below);
                    let marks = d.iter().zip(&s).zip(inks);
                    for (out, ((&d, &s), (&ink, &below))) in out.iter_mut().zip(marks) {
                        let sum = ink + below * (1. - ink);
                        let v = s + below * (mode(d, s) - s);
                        // Sin tinta ni fondo, el color se queda como estaba.
                        let v = d + (v - d) * ink / sum.max(f32::MIN_POSITIVE);
                        *out |= level(v) << (8 * channel);
                    }
                }
                for (a, (&ink, &below)) in alpha.iter_mut().zip(ink.iter().zip(&*below)) {
                    *a = level((ink + below * (1. - ink)) * 255.) as u8;
                }
            } else {
                // Con papel opaco la opacidad de salida es siempre uno.
                for channel in 0..3 {
                    plane(dst, channel, &mut d);
                    plane(src, channel, &mut s);
                    let marks = d.iter().zip(&s).zip(&*ink);
                    for (out, ((&d, &s), &ink)) in out.iter_mut().zip(marks) {
                        let v = s + (mode(d, s) - s);
                        *out |= level(d + (v - d) * ink) << (8 * channel);
                    }
                }
            }
            for (pixel, value) in line.iter_mut().zip(&*out) {
                let [r, g, b, _] = value.to_le_bytes();
                *pixel = [r, g, b];
            }
        }
    }
}
pub(super) fn uniform(row: &mut [Color], color: Color, opacity: f32) {
    for pixel in row {
        for (d, s) in pixel.iter_mut().zip(color) {
            let v = f32::from(*d);
            *d = byte(v + (f32::from(s) - v) * opacity);
        }
    }
}

pub(super) fn luminance(rgb: Color) -> u8 {
    let [r, g, b] = rgb.map(u16::from);
    ((30 * r + 59 * g + 11 * b + 50) / 100) as u8
}
fn over(base: [u8; 4], src: Color, alpha: f32) -> [u8; 4] {
    if alpha == 1. {
        return [src[0], src[1], src[2], 255];
    }
    if alpha == 0. {
        return if base[3] == 0 { [0; 4] } else { base };
    }
    let keep = (1. - alpha) * f32::from(base[3]) / 255.;
    let a = alpha + keep;
    if a == 0. {
        return [0; 4];
    }
    let mut output = [0; 4];
    for i in 0..3 {
        output[i] = byte((f32::from(src[i]) * alpha + f32::from(base[i]) * keep) / a);
    }
    output[3] = byte(a * 255.);
    output
}

fn rgba_row(out: &mut [[u8; 4]], colors: &[Color], alpha: &[u8]) {
    for (pixel, (&[r, g, b], &a)) in out.iter_mut().zip(colors.iter().zip(alpha)) {
        *pixel = if a == 0 { [0; 4] } else { [r, g, b, a] };
    }
}

// Con la misma opacidad en las cuatro subfilas, el factor común se
// cancela en la media ponderada. Los bordes conservan todos sus pesos.
fn resolve_four(line: &mut [[u8; 4]], colors: &[Color], alpha: &[u8]) {
    let w = line.len();
    let mut colors = colors.chunks_exact(w);
    let [a, b, c, d] = std::array::from_fn(|_| colors.next().unwrap());
    let mut alpha = alpha.chunks_exact(w);
    let [aa, ab, ac, ad] = std::array::from_fn(|_| alpha.next().unwrap());
    for (x, pixel) in line.iter_mut().enumerate() {
        let weights = [aa[x], ab[x], ac[x], ad[x]];
        if weights == [aa[x]; 4] {
            if aa[x] != 0 {
                for i in 0..3 {
                    pixel[i] = super::runs::mean(a[x][i], b[x][i], c[x][i], d[x][i]);
                }
                pixel[3] = aa[x];
            }
        } else {
            let [q, r, s, t] = weights.map(u32::from);
            let sum = q + r + s + t;
            for i in 0..3 {
                let total = q * u32::from(a[x][i])
                    + r * u32::from(b[x][i])
                    + s * u32::from(c[x][i])
                    + t * u32::from(d[x][i]);
                pixel[i] = ((total + sum / 2) / sum) as u8;
            }
            pixel[3] = ((sum + 2) / 4) as u8;
        }
    }
}

impl Canvas {
    /// Proyecta el fondo del padre a la cuadrícula de una capa hija.
    pub fn group_backdrop(
        &mut self,
        w: usize,
        h: usize,
        to_parent: super::Matrix,
    ) -> Result<Arc<Vec<[u8; 4]>>> {
        // Una capa plana conserva una sola muestra por píxel. Consultar el
        // fondo de un grupo hijo no obliga a multiplicar esa memoria.
        let flat = self.flat && self.twin.is_none() && self.alpha.is_some();
        let count = w.checked_mul(h).ok_or(Limit)?;
        let mut data = super::zeroed(count)?;
        if count == 0 {
            return Ok(Arc::new(data));
        }
        if self.runs.is_some()
            && self.twin.is_none()
            && self.alpha.is_none()
            && self.is_settled()
            && !self.composite.knockout
        {
            self.drain();
            if let Some(runs) = &mut self.runs
                && runs.backdrop(self.width, w, to_parent, &mut data, self.threads)
            {
                return Ok(Arc::new(data));
            }
        }
        if !flat {
            self.settle_samples();
        }
        let inside = |v: f64, n: usize| (0. ..n as f64).contains(&v);
        let initial_only = self.composite.knockout || (flat && self.pixels.is_empty());
        let backdrop = self.composite.backdrop.as_deref();
        if initial_only && backdrop.is_none() {
            return Ok(Arc::new(data));
        }
        let samples = if flat { 1 } else { self.samples };
        // Cuando ambas cuadrículas coinciden, comprobar una sola vez que
        // las columnas son consecutivas. La matriz inversa puede introducir
        // redondeo, sobre todo al elegir la subfila del padre.
        let left = to_parent.map([0.5, 0.5])[0] as usize;
        let aligned = (initial_only || (self.twin.is_none() && backdrop.is_none()))
            && to_parent.0[1] == 0.
            && to_parent.0[2] == 0.
            && w <= self.width
            && left <= self.width - w
            && (0..w).all(|x| {
                let u = to_parent.map([x as f64 + 0.5, 0.5])[0];
                inside(u, self.width) && u as usize == left + x
            });
        super::bands(self.threads, w, &mut data, |first, band| {
            for (i, row) in band.chunks_exact_mut(w).enumerate() {
                if aligned {
                    let v = to_parent.map([0.5, (first + i) as f64 + 0.5])[1];
                    if !inside(v, self.height) {
                        continue;
                    }
                    if initial_only && let Some(base) = backdrop {
                        let at = v as usize * self.width + left;
                        row.copy_from_slice(&base[at..at + w]);
                    } else {
                        let line = ((v * samples as f64) as usize).min(self.height * samples - 1);
                        let at = line * self.width + left;
                        let colors = &self.pixels[at..at + w];
                        if let Some(alpha) = &self.alpha {
                            rgba_row(row, colors, &alpha[at..at + w]);
                        } else {
                            for (dst, &[r, g, b]) in row.iter_mut().zip(colors) {
                                *dst = [r, g, b, 255];
                            }
                        }
                    }
                    continue;
                }
                for (x, pixel) in row.iter_mut().enumerate() {
                    let [u, v] = to_parent.map([x as f64 + 0.5, (first + i) as f64 + 0.5]);
                    if !inside(u, self.width) || !inside(v, self.height) {
                        continue;
                    }
                    let index = v as usize * self.width + u as usize;
                    let initial = backdrop.map_or([0; 4], |bg| bg[index]);
                    if initial_only {
                        *pixel = initial;
                        continue;
                    }
                    let line = (v * samples as f64) as usize;
                    let line = line.min(self.height * samples - 1);
                    *pixel = match self.sampled(line * self.width + u as usize) {
                        ([r, g, b], 255) => [r, g, b, 255],
                        (color, a) => over(initial, color, f32::from(a) / 255.),
                    };
                }
            }
        });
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
        self.both(|canvas| {
            if canvas.pending.is_some() && !c.simple() {
                canvas.flush()
            }
            canvas.composite = c.clone();
        });
        Ok(())
    }
    pub fn isolated(w: usize, h: usize, samples: usize, limit: usize) -> Result<Self> {
        Self::area(w, h, samples, limit / 4)?;
        Ok(Self {
            alpha: Some(Vec::new()),
            flat: true,
            ..Self::bare(w, h, samples, limit)
        })
    }
    /// Compone una superficie aislada sobre papel blanco.
    pub(super) fn lay_on_paper(&mut self) {
        if self.alpha.is_none() {
            return;
        }
        if !self.flat {
            self.flush();
        } else if self.pixels.is_empty() {
            self.alpha = None;
            self.pixels = vec![[255; 3]; self.width * self.height];
            return;
        }
        let alpha = self.alpha.take().unwrap_or_default();
        super::bands(self.threads, self.width, &mut self.pixels, |first, band| {
            let start = first * self.width;
            let coverage = &alpha[start..start + band.len()];
            if coverage.iter().all(|&a| a == 255) {
                return;
            }
            if coverage.iter().all(|&a| a == 0) {
                band.as_flattened_mut().fill(255);
                return;
            }
            for (pixel, &a) in band.iter_mut().zip(coverage) {
                let (a, rest) = (u32::from(a), 255 * (255 - u32::from(a)));
                *pixel = pixel.map(|v| ((u32::from(v) * a + rest + 127) / 255) as u8);
            }
        });
    }
    /// Prepara una capa plana con `count` filas por píxel: una, o todas sus
    /// subfilas, que dejan de ser iguales.
    pub(super) fn start_layer(&mut self, count: usize) {
        let (width, n) = (self.width, self.width * self.height * count);
        self.flat = count < self.samples;
        let Some(alpha) = self.alpha.as_mut().filter(|a| a.len() < n) else {
            return;
        };
        let colors = std::mem::replace(&mut self.pixels, vec![[0; 3]; n]);
        let covers = std::mem::replace(alpha, vec![0; n]);
        if colors.is_empty() {
            return;
        }
        let stride = width * count;
        let rows = self.pixels.chunks_exact_mut(stride);
        let rows = rows.zip(alpha.chunks_exact_mut(stride));
        let old = colors.chunks_exact(width).zip(covers.chunks_exact(width));
        for ((pixels, alpha), (color, cover)) in rows.zip(old) {
            for (pixels, alpha) in pixels
                .chunks_exact_mut(width)
                .zip(alpha.chunks_exact_mut(width))
            {
                pixels.copy_from_slice(color);
                alpha.copy_from_slice(cover);
            }
        }
    }
    /// Pintar dos veces el mismo punto puede cambiar el resultado.
    pub fn blends(&self) -> bool {
        !self.composite.simple()
    }
    pub(super) fn simple(&self) -> bool {
        self.alpha.is_none() && self.composite.simple()
    }
    /// Las subfilas de un píxel son iguales, así que su media también lo es.
    fn even(&self, y: usize, alpha: &[u8]) -> bool {
        fn repeated<T: PartialEq>(rows: &[T], width: usize) -> bool {
            rows[width..] == rows[..rows.len() - width]
        }
        let rows = y * self.samples * self.width..(y + 1) * self.samples * self.width;
        repeated(&self.pixels[rows.clone()], self.width) && repeated(&alpha[rows], self.width)
    }
    pub fn rgba(mut self) -> Vec<[u8; 4]> {
        if self.twin.is_some() {
            return self.merge();
        }
        if !self.flat && self.alpha.is_some() {
            self.flush();
        }
        let Some(alpha) = &self.alpha else {
            let colors = self.finish().into_iter();
            return colors.map(|[r, g, b]| [r, g, b, 255]).collect();
        };
        let mut out = vec![[0; 4]; self.width * self.height];
        if self.flat || self.samples == 1 {
            if alpha.is_empty() {
                return out;
            }
            super::bands(self.threads, self.width, &mut out, |first, block| {
                let from = first * self.width;
                rgba_row(block, &self.pixels[from..], &alpha[from..]);
            });
            return out;
        }
        let resolve = |base: usize, block: &mut [[u8; 4]]| {
            for (row, line) in block.chunks_exact_mut(self.width).enumerate() {
                let y = base + row;
                let start = y * self.samples * self.width;
                if alpha[start..start + self.samples * self.width]
                    .iter()
                    .all(|&v| v == 0)
                {
                    continue;
                }
                if self.even(y, alpha) {
                    rgba_row(line, &self.pixels[start..], &alpha[start..]);
                    continue;
                }
                if self.samples == 4 {
                    resolve_four(line, &self.pixels[start..], &alpha[start..]);
                    continue;
                }
                for (x, pixel) in line.iter_mut().enumerate() {
                    let mut total = [0u32; 3];
                    let mut sum = 0;
                    for j in 0..self.samples {
                        let i = (y * self.samples + j) * self.width + x;
                        let a = u32::from(alpha[i]);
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
        // El grupo ya está compuesto. Reducir las subfilas de cada banda no
        // cambia el orden de las operaciones ni necesita otra capa.
        super::bands(self.threads, self.width, &mut out, resolve);
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn knockout_replacement_matches_each_backdrop() {
        let color = [47, 111, 191];
        for opacity in [0., 0.01, 0.5, 0.65, 1.] {
            for gray in [false, true] {
                let mut c = Composite {
                    knockout: true,
                    opacity,
                    gray,
                    ..Default::default()
                };
                let expected = c.replacement(color, true).unwrap();
                for a in 0..=255 {
                    let (mut dst, mut alpha) = ([a, 72, 255 - a], a);
                    c.write(&mut dst, Some(&mut alpha), 0, color, 1.);
                    assert_eq!((dst, alpha), expected);
                }
                assert!(c.replacement(color, false).is_none());
                c.alpha_is_shape = true;
                assert!(c.replacement(color, true).is_none());
                c.alpha_is_shape = false;
                c.mask = Some(Arc::new(vec![127]));
                assert!(c.replacement(color, true).is_none());
            }
        }
    }

    #[test]
    fn translated_group_matches_individual_samples() {
        use crate::Matrix;
        for flat in [false, true] {
            let mut canvas = Canvas::isolated(33, 17, 4, 1 << 20).unwrap();
            let samples = if flat { 1 } else { 4 };
            canvas.start_layer(samples);
            for (i, p) in canvas.pixels.iter_mut().enumerate() {
                *p = [i as u8, 77, 201];
                canvas.alpha.as_mut().unwrap()[i] = (i * 23) as u8;
            }
            for scale in [1_f64.next_down(), 1., 1_f64.next_up()] {
                let map = Matrix([scale, 0., 0., scale, 3., -1.]);
                let layer = canvas.group_backdrop(30, 18, map).unwrap();
                for (i, &pixel) in layer.iter().enumerate() {
                    let [u, v] = map.map([(i % 30) as f64 + 0.5, (i / 30) as f64 + 0.5]);
                    let expected = if (0.0..17.).contains(&v) {
                        let line = (v * samples as f64) as usize;
                        let (c, a) = canvas.sampled(line * 33 + u as usize);
                        over([0; 4], c, f32::from(a) / 255.)
                    } else {
                        [0; 4]
                    };
                    assert_eq!(pixel, expected);
                }
            }
        }
        let mut child = Canvas::isolated(9, 8, 4, 1 << 20).unwrap();
        let base: Arc<Vec<_>> = Arc::new((0..72).map(|i| [i, 1, 2, 3]).collect());
        child
            .set_composite(Composite {
                backdrop: Some(base.clone()),
                ..Default::default()
            })
            .unwrap();
        let area = child
            .group_backdrop(5, 2, Matrix([1., 0., 0., 1., 2., 3.]))
            .unwrap();
        assert_eq!(&area[..5], &base[29..34]);
        assert_eq!(&area[5..], &base[38..43]);
    }

    #[test]
    fn flat_backdrops_and_paper_match_expanded_layers() {
        use crate::Matrix;
        let run = |expand: bool, painted: bool| {
            let mut canvas = Canvas::isolated(33, 17, 4, 1 << 20).unwrap();
            if painted {
                canvas.start_layer(1);
                for (i, p) in canvas.pixels.iter_mut().enumerate() {
                    *p = [40, i as u8, 201];
                    canvas.alpha.as_mut().unwrap()[i] = (i * 13) as u8;
                }
            }
            if expand {
                canvas.expand();
            }
            let map = Matrix([0.7, 0.15, 0.1, 0.9, -1.5, 0.25]);
            let backdrop = canvas.group_backdrop(50, 23, map).unwrap();
            assert_eq!(canvas.flat, !expand);
            (backdrop, canvas.finish())
        };
        for painted in [false, true] {
            assert_eq!(run(false, painted), run(true, painted));
        }
    }

    #[test]
    fn four_samples_match_the_weighted_mean_including_transparent_pixels() {
        let w = 1024;
        let colors: Vec<_> = (0..4 * w)
            .map(|i| [i as u8, (i / 7) as u8, (i / 13) as u8])
            .collect();
        let alpha: Vec<_> = (0..4 * w)
            .map(|i| {
                let x = i % w;
                if x < 256 {
                    x as u8
                } else {
                    (x + (i / w) * (x / 17)) as u8
                }
            })
            .collect();
        let mut line = vec![[0; 4]; w];
        resolve_four(&mut line, &colors, &alpha);
        for (x, pixel) in line.into_iter().enumerate() {
            let mut sum = 0;
            let mut total = [0; 3];
            for i in (x..4 * w).step_by(w) {
                let a = u32::from(alpha[i]);
                sum += a;
                for (v, c) in total.iter_mut().zip(colors[i]) {
                    *v += a * u32::from(c);
                }
            }
            let [r, g, b] = total.map(|v| ((v + sum / 2) / sum.max(1)) as u8);
            assert_eq!(pixel, [r, g, b, ((sum + 2) / 4) as u8]);
        }
    }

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
    /// Lienzo con un recorte de lados rectos y oblicuos. Hacia abajo cambia
    /// también de una subfila a otra el color y, más abajo, solo el alfa.
    fn scene([w, h]: [usize; 2], samples: usize, threads: usize, layer: bool) -> Canvas {
        let mut canvas = if layer {
            Canvas::isolated(w, h, samples, 16 << 20).unwrap()
        } else {
            Canvas::new(w, h, samples, 16 << 20).unwrap()
        };
        canvas.set_threads(threads);
        let (r, b) = (w as f64, h as f64);
        canvas.shade(|[x, y]| {
            let fine = y * samples as f64;
            let shade = if (b * 0.5..b * 0.75).contains(&y) {
                fine
            } else {
                y
            };
            let alpha = if y > b * 0.75 { fine } else { x + y.floor() };
            let alpha = if x < r / 4. { 0. } else { alpha };
            Some([x * 2., shade, 90., alpha].map(|v| v as usize as u8))
        });
        let mut path = crate::Path::default();
        path.begin([3.3, 2.4]).unwrap();
        for p in [
            [r - 4.6, 2.4],
            [r - 4.6, b * 0.2],
            [r * 0.6, b * 0.4],
            [r - 9.2, b * 0.7],
            [r - 9.2, b - 1.7],
            [3.3, b - 1.7],
        ] {
            path.line(p).unwrap()
        }
        path.close().unwrap();
        canvas.clip(&path, false).unwrap();
        canvas
    }
    #[test]
    fn repeated_subrows_keep_every_composition() {
        let mask = |n: usize| Some(Arc::new((0..n).map(|i| (i * 7) as u8).collect::<Vec<_>>()));
        let below = |n: usize| {
            let color = |i: usize| [i as u8, (i * 3) as u8, 200, (i * 5) as u8];
            Some(Arc::new((0..n).map(color).collect::<Vec<_>>()))
        };
        let (tw, th) = (40, 30);
        let texture: Vec<[u8; 4]> = (0..tw * th)
            .map(|i: usize| {
                let v = i.wrapping_mul(2_654_435_761) >> 7;
                let alpha = if i.is_multiple_of(5) {
                    0
                } else {
                    (v >> 3) as u8
                };
                [v as u8, (v >> 8) as u8, (v >> 16) as u8, alpha]
            })
            .collect();
        let limit = |n: usize| move |v: f64| (0.0..n as f64).contains(&v).then_some(v as usize);
        for (size, samples, threads) in [
            ([61, 50], 1, 1),
            ([61, 50], 3, 1),
            ([61, 50], 4, 1),
            ([301, 240], 4, 3),
        ] {
            let n = size[0] * size[1];
            let plain = Composite::default;
            for composite in [
                plain(),
                Composite {
                    opacity: 0.6,
                    blend: Blend::Multiply,
                    ..plain()
                },
                Composite {
                    opacity: 0.5,
                    knockout: true,
                    ..plain()
                },
                Composite {
                    gray: true,
                    mask: mask(n),
                    blend: Blend::Luminosity,
                    ..plain()
                },
                Composite {
                    blend: Blend::Difference,
                    backdrop: below(n),
                    ..plain()
                },
            ] {
                for layer in [false, true] {
                    let (sx, sy) = (tw as f64 / size[0] as f64, th as f64 / size[1] as f64);
                    for inverse in [
                        [1., 0., 0., 1., -3., -2.],
                        [sx * 1.1, 0., 0., -sy, -0.7, th as f64 + 0.3],
                        [sx, 0.1, -0.05, sy, 1.2, -0.4],
                    ]
                    .map(crate::Matrix)
                    {
                        let run = |nearest: bool| {
                            let mut canvas = scene(size, samples, threads, layer);
                            canvas.set_composite(composite.clone()).unwrap();
                            let region = [5, 1, size[0] - 2, size[1]];
                            if nearest {
                                let data = (&texture[..], tw);
                                canvas.shade_nearest(region, inverse, data, limit(tw), limit(th))
                            } else {
                                canvas.shade_region(
                                    region,
                                    |y| y,
                                    |&y, x| {
                                        let [u, v] = inverse.map([x, y]);
                                        Some(texture[limit(th)(v)? * tw + limit(tw)(u)?])
                                    },
                                )
                            }
                            (canvas.pixels.clone(), canvas.alpha.clone(), canvas.rgba())
                        };
                        assert!(run(true) == run(false), "{size:?} {samples} {inverse:?}");
                    }
                }
            }
        }
    }
    #[test]
    fn equal_subrows_are_evaluated_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for (layer, varied, expected) in [(false, false, 1), (true, false, 1), (true, true, 4)] {
            let count = AtomicUsize::new(0);
            let mut canvas = if layer {
                Canvas::isolated(40, 30, 4, 1 << 20).unwrap()
            } else {
                Canvas::new(40, 30, 4, 1 << 20).unwrap()
            };
            if varied {
                canvas.shade(|[_, y]| Some([(y * 4.) as u8, 0, 0, 255]));
            }
            canvas.shade_lines(
                [0, 0, 40, 30],
                |y| y as u8,
                |&y, x| {
                    count.fetch_add(1, Ordering::Relaxed);
                    Some([x as u8, y, 9, 128])
                },
            );
            assert_eq!(count.load(Ordering::Relaxed), 40 * 30 * expected);
        }
    }
    #[test]
    fn averaged_layers_match_the_weighted_mean() {
        for samples in [1, 3, 4] {
            let canvas = scene([61, 50], samples, 1, true);
            let (pixels, alpha) = (canvas.pixels.clone(), canvas.alpha.clone().unwrap());
            for (i, actual) in canvas.rgba().into_iter().enumerate() {
                let (y, x) = (i / 61, i % 61);
                let rows = || (0..samples).map(|j| (y * samples + j) * 61 + x);
                let sum: u32 = rows().map(|k| u32::from(alpha[k])).sum();
                let mean = |c: usize| {
                    let total: u32 = rows()
                        .map(|k| u32::from(alpha[k]) * u32::from(pixels[k][c]))
                        .sum();
                    ((total + sum / 2) / sum.max(1)) as u8
                };
                let n = samples as u32;
                assert_eq!(
                    actual,
                    [mean(0), mean(1), mean(2), ((sum + n / 2) / n) as u8]
                );
            }
        }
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
    #[test]
    fn level_matches_byte() {
        for i in 0..=255 * 4096 {
            let v = i as f32 / 4096.;
            for v in [v, v.next_up(), v.next_down().max(0.)] {
                assert_eq!(
                    super::level(v.min(255.)),
                    u32::from(super::byte(v.min(255.))),
                    "{v}"
                );
            }
        }
    }
}
