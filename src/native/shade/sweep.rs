//! Parámetro de un degradado axial o radial, varios píxeles a la vez.
//!
//! Sin saltos, para que el compilador lo calcule con vectores. Las operaciones
//! y su orden son los de `Shape::at`, así que el resultado es el mismo.
use super::{Grid, Shape};
use centollo_raster::Matrix;

/// Píxeles seguidos de una fila que se calculan juntos.
pub(super) const RUN: usize = 64;

pub(super) struct Sweep {
    inverse: Matrix,
    /// Centro y radio iniciales, y lo que cambian hasta el final.
    start: [f64; 3],
    change: [f64; 3],
    aa: f64,
    radial: bool,
    /// Valores válidos antes de limitarlos al dominio.
    limits: [f64; 2],
    domain: [f64; 2],
}
impl Sweep {
    pub fn new(grid: &Grid) -> Option<Self> {
        let Shape::Gradient {
            coords: [a, b, r, c, d, s],
            extend,
            domain,
            radial,
        } = *grid.shape
        else {
            return None;
        };
        let (dx, dy, dr) = (c - a, d - b, s - r);
        Some(Self {
            inverse: grid.inverse,
            start: [a, b, r],
            change: [dx, dy, dr],
            aa: dx * dx + dy * dy - dr * dr,
            radial,
            limits: [
                if extend[0] { f64::MIN } else { 0. },
                if extend[1] { f64::MAX } else { 1. },
            ],
            domain,
        })
    }
    /// Entradas de la función en los centros de `RUN` píxeles a partir de uno.
    /// NaN donde el degradado no cubre.
    pub fn run(&self, [left, top]: [usize; 2]) -> [f64; RUN] {
        if !self.radial {
            self.solve([left, top], |dot, _| [dot / self.aa; 2])
        } else if self.aa.abs() < 1e-14 {
            self.solve([left, top], |dot, cc| [cc / (2. * dot); 2])
        } else {
            let aa = self.aa;
            self.solve([left, top], |dot, cc| {
                // Sin raíz real sale NaN, que no es válido.
                let k = (dot * dot - aa * cc).sqrt().copysign(aa);
                [(dot + k) / aa, (dot - k) / aa]
            })
        }
    }
    /// `roots` da los dos candidatos. El segundo cuenta si el primero no vale.
    #[inline(always)]
    fn solve(&self, [left, top]: [usize; 2], roots: impl Fn(f64, f64) -> [f64; 2]) -> [f64; RUN] {
        let ([a, b, r], [dx, dy, dr]) = (self.start, self.change);
        let ([low, high], [from, to]) = (self.limits, self.domain);
        let y = top as f64 + 0.5;
        let mut out = [0.; RUN];
        for (i, out) in out.iter_mut().enumerate() {
            let x = (left + i) as f64 + 0.5;
            let [x, y] = self.inverse.map([x, y]);
            let (x, y) = (x - a, y - b);
            let dot = x * dx + y * dy + r * dr;
            let cc = x * x + y * y - r * r;
            // Los infinitos quedan fuera de los límites, y NaN también.
            let valid = |t: f64| (t >= low) & (t <= high) & (r + t * dr >= 0.);
            let [one, two] = roots(dot, cc);
            let t = if valid(one) { one } else { two };
            let value = from + t.clamp(0., 1.) * (to - from);
            *out = if valid(t) { value } else { f64::NAN };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_match_each_pixel_in_every_kind_of_gradient() {
        let coords = [
            [10., 20., 0., 90., 70., 0.],
            [10., 20., 0., 10., 20., 0.],
            // Concéntrico, de conos abierto y cerrado, y con radios iguales.
            [50., 40., 5., 50., 40., 45.],
            [20., 40., 25., 80., 45., 5.],
            [30., 40., 5., 50., 40., 60.],
            [20., 40., 15., 80., 45., 15.],
            // El segundo círculo toca al primero por dentro.
            [30., 40., 10., 50., 40., 30.],
        ];
        let inverses = [
            Matrix([1., 0., 0., 1., 0., 0.]),
            Matrix([0.7, -0.3, 0.2, -1.1, 4.25, 88.]),
        ];
        let mut covered = 0;
        for coords in coords {
            for (n, inverse) in (0..8).flat_map(|n| inverses.map(|m| (n, m))) {
                let shape = Shape::Gradient {
                    coords,
                    extend: [n & 1 > 0, n & 2 > 0],
                    domain: if n & 4 > 0 { [2., -1.] } else { [0., 1.] },
                    radial: coords[2] + coords[5] > 0. || n == 7,
                };
                let grid = Grid {
                    shape: &shape,
                    inverse,
                    origin: [3, 2],
                    width: RUN,
                };
                let sweep = Sweep::new(&grid).unwrap();
                let mut pixels = grid.walk(0);
                for y in 0..96 {
                    for got in sweep.run([3, 2 + y]) {
                        let expected = pixels.next().unwrap().map(|p| p[0]);
                        assert_eq!((!got.is_nan()).then_some(got), expected);
                        covered += usize::from(expected.is_some());
                    }
                }
            }
        }
        assert!(covered > 1 << 17);
    }
}
