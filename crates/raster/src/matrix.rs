//! Transformaciones afines del plano.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f64; 6]);
impl Default for Matrix {
    fn default() -> Self {
        Self([1., 0., 0., 1., 0., 0.])
    }
}
impl Matrix {
    pub fn map(self, [x, y]: Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }
    pub fn concat(self, other: Self) -> Self {
        let [a, b, c, d, _, _] = self.0;
        let [u, v, w, x, y, z] = other.0;
        let [e, f] = self.map([y, z]);
        Self([
            a * u + c * v,
            b * u + d * v,
            a * w + c * x,
            b * w + d * x,
            e,
            f,
        ])
    }
    /// Las transformaciones singulares o con determinante fuera del rango
    /// de f64 no admiten muestreo inverso.
    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det == 0. {
            return None;
        }
        let m = Self([
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ]);
        m.0.iter().all(|n| n.is_finite()).then_some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transforms() {
        let m = Matrix([0., -2., 3., 0., -20., 80.]);
        assert_eq!(m.inverse().unwrap().map(m.map([50., 20.])), [50., 20.]);
        assert!(Matrix([0.; 6]).inverse().is_none());
    }
}
