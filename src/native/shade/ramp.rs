//! Colores de un degradado por tramos de su parámetro.
//!
//! Entre dos cortes, cada componente de una función exponencial, muestreada o
//! por tramos solo crece o solo decrece. Un perfil ICC recibe esos componentes
//! en ocho bits. Si los dos extremos de un intervalo dan los mismos bytes, todo
//! el intervalo tiene el mismo color. Los intervalos con un corte o con dos
//! colores se siguen evaluando en cada píxel, así que el resultado es el mismo
//! que sin la tabla.
use super::{CHANNELS, Curve, Function, Tone};
use centollo_raster::Point;

/// Con menos píxeles la tabla cuesta más de lo que ahorra.
const FEW: usize = 1 << 13;
/// Intervalos de una tabla.
const MOST: usize = 1 << 14;

pub(super) struct Ramp {
    low: f64,
    scale: f64,
    /// Sin opacidad donde hay que evaluar la función.
    colors: Vec<[u8; 4]>,
}
impl Ramp {
    pub fn new(function: &Function, tone: Tone, [a, b]: Point, pixels: usize) -> Option<Self> {
        let (low, high) = (a.min(b), a.max(b));
        if pixels < FEW || !(high - low).is_normal() {
            return None;
        }
        let count = (pixels / 8).min(MOST);
        let mut cuts = Vec::new();
        function.cuts(&mut cuts, count / 8)?;
        let step = (high - low) / count as f64;
        let scale = 1. / step;
        if !scale.is_finite() || cuts.iter().any(|v| v.is_nan()) {
            return None;
        }
        // Un corte junto al borde de un intervalo también cuenta en el vecino.
        let cell = |at: f64| ((at.clamp(0., count as f64)) as usize).min(count - 1);
        let mut broken: Vec<usize> = cuts
            .iter()
            .filter(|v| (low - step..=high + step).contains(v))
            .flat_map(|v| [-0.01, 0.01].map(|side| cell((v - low) * scale + side)))
            .collect();
        broken.sort_unstable();
        broken.dedup();
        let sample = |i: usize| {
            let at = if i == count {
                high
            } else {
                low + i as f64 * step
            };
            let mut value = [0.; CHANNELS];
            let value = &mut value[..tone.channels];
            function.evaluate(&mut [at, 0.], value).ok()?;
            value.iter().all(|v| v.is_finite()).then_some(())?;
            Some((tone.samples(value)?, tone.color(value).ok()?))
        };
        let mut colors = vec![[0; 4]; count];
        let mut first = 0;
        let mut list = Vec::new();
        for end in broken.into_iter().chain([count]) {
            if first < end {
                list.push((first..end, [sample(first)?, sample(end)?]));
            }
            first = end + 1;
            while let Some((range, [left, right])) = list.pop() {
                if left.0 == right.0 {
                    colors[range].fill(left.1);
                } else if range.len() > 1 {
                    let middle = range.start.midpoint(range.end);
                    let half = sample(middle)?;
                    list.push((range.start..middle, [left, half]));
                    list.push((middle..range.end, [half, right]));
                }
            }
        }
        Some(Self { low, scale, colors })
    }
    /// Color de un parámetro, si es el de todo su intervalo.
    #[inline]
    pub fn color(&self, at: f64) -> Option<[u8; 4]> {
        let cell = ((at - self.low) * self.scale) as usize;
        let color = self.colors[cell.min(self.colors.len() - 1)];
        (color[3] != 0).then_some(color)
    }
}
impl Function {
    /// Parámetros entre los que cada componente solo crece o solo decrece. Nada
    /// si no se conocen o si son más de `most`.
    pub(super) fn cuts(&self, out: &mut Vec<f64>, most: usize) -> Option<()> {
        match &self.curve {
            Curve::Power { exponent, .. } => {
                (self.domain[0][0] >= 0. && *exponent > 0. && exponent.is_finite()).then_some(())?
            }
            Curve::Table(table) => table.cuts(self.domain[0], out, most)?,
            Curve::Segments(segments) => segments.cuts(out, most)?,
            Curve::Joined(parts) => parts.iter().try_for_each(|part| part.cuts(out, most))?,
            Curve::Code(..) => return None,
        }
        (out.len() <= most).then_some(())
    }
}

#[cfg(all(test, feature = "icc"))]
mod tests {
    use super::*;

    #[test]
    fn inks_match_evaluating_every_point() {
        let tone = Tone {
            channels: 4,
            space: None,
        };
        let ends = [
            ([0., 0.1, 0.9, 0.], [1., 0.4, 0., 0.3]),
            ([0.2, 0., 0., 0.], [0.7, 0., 0., 0.]),
            ([1., 0.6, 0.3, 0.05], [0., 0.61, 0.3, 0.95]),
        ];
        let mut hits = 0;
        for (first, last) in ends {
            for exponent in [0.4, 1., 2.7] {
                let function = Function {
                    domain: vec![[0., 1.]],
                    range: vec![[0., 1.]; 4],
                    curve: Curve::Power {
                        first: first.to_vec(),
                        last: last.to_vec(),
                        exponent,
                    },
                };
                let ramp = Ramp::new(&function, tone, [0., 1.], 1 << 18).unwrap();
                for i in 0..40_000 {
                    let at = f64::from(i) / 39_999.;
                    let Some(color) = ramp.color(at) else {
                        continue;
                    };
                    let mut value = [0.; 4];
                    function.evaluate(&mut [at, 0.], &mut value).unwrap();
                    assert_eq!(color, tone.color(&value).unwrap(), "{at}");
                    hits += 1;
                }
            }
        }
        // La mayoría de los puntos no necesita evaluar la función.
        assert!(hits > 300_000, "{hits}");
    }
}
