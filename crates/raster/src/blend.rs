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
    pub blend: Blend,
    pub mask: Option<Arc<Vec<u8>>>,
}
impl Default for Composite {
    fn default() -> Self {
        Self {
            opacity: 1.,
            blend: Blend::Normal,
            mask: None,
        }
    }
}
impl Composite {
    pub(super) fn simple(&self) -> bool {
        self.opacity == 1. && self.blend == Blend::Normal && self.mask.is_none()
    }
    pub(super) fn write(
        &self,
        dst: &mut Color,
        alpha: Option<&mut u8>,
        index: usize,
        src: Color,
        coverage: f32,
    ) {
        let sa =
            coverage * self.opacity * self.mask.as_ref().map_or(1., |m| m[index] as f32 / 255.);
        if sa <= 0. {
            return;
        }
        let da = alpha.as_deref().map_or(1., |a| *a as f32 / 255.);
        let a = sa + da * (1. - sa);
        let s = src.map(f32::from);
        let d = dst.map(f32::from);
        let c = self.blend.apply(d, s);
        for i in 0..3 {
            let v = s[i] + da * (c[i] - s[i]);
            dst[i] = (d[i] + (v - d[i]) * sa / a).round() as u8;
        }
        if let Some(dest) = alpha {
            *dest = (a * 255.).round() as u8
        }
    }
}
impl Canvas {
    pub fn set_composite(&mut self, c: Composite) -> Result<()> {
        if !c.opacity.is_finite()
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
        let mut out = Vec::with_capacity(self.width * self.height);
        for y in 0..self.height {
            for x in 0..self.width {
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
                out.push([
                    r,
                    g,
                    b,
                    ((sum as usize + self.samples / 2) / self.samples) as u8,
                ])
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
