//! Reparte una imagen reducida sobre los píxeles del lienzo.
use super::Matrix;
#[cfg(feature = "flate")]
use super::fold::PARTS;

/// Píxeles de destino que cubre una imagen sin giro. Al reducirla sobre ellos
/// cada celda es exactamente un píxel, sin volver a muestrear.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Frame {
    x: Axis,
    y: Axis,
}
#[derive(Clone, Copy, PartialEq)]
struct Axis {
    /// Del borde del primer píxel al de la imagen, y tamaño de esta.
    phase: f64,
    length: f64,
    cells: usize,
    forward: bool,
}
impl Axis {
    /// Cubre los píxeles cuyo centro cae dentro. Así dos imágenes contiguas
    /// no se pisan ni dejan una costura. Devuelve también el primero.
    fn new(start: f64, step: f64, forward: bool) -> Option<(Self, f64)> {
        let [low, high] = [start.min(start + step), start.max(start + step)];
        let [first, last] = [low, high].map(|v| (v - 0.5).ceil());
        let cells = last - first;
        // Sin precisión de sobra las celdas dejarían de ser regulares.
        if !(1.0..=65536.0).contains(&cells) || low.abs().max(high.abs()) > 1e6 {
            return None;
        }
        let axis = Self {
            phase: low - first,
            length: high - low,
            cells: cells as usize,
            forward,
        };
        Some((axis, first))
    }
    /// Principio de cada celda en las `n` muestras de la imagen, y el final, en
    /// unidades de `1 / PARTS`. Las de los extremos se quedan con lo que asoma
    /// por fuera.
    #[cfg(feature = "flate")]
    fn cuts(&self, n: usize) -> Vec<usize> {
        let cut = |i: usize| {
            let edge = if self.forward { i } else { self.cells - i };
            let part = (edge as f64 - self.phase) / self.length;
            let part = if self.forward { part } else { 1. - part };
            let n = n * PARTS;
            match i {
                0 => 0,
                _ if i == self.cells => n,
                _ => (part.clamp(0., 1.) * n as f64).round() as usize,
            }
        };
        (0..=self.cells).map(cut).collect()
    }
}
impl Frame {
    /// La posición de la imagen y, si se puede alinear, la de sus celdas.
    pub fn new(m: Matrix) -> Option<(Self, Matrix)> {
        let [a, b, c, d, x, y] = m.0;
        if b != 0. || c != 0. {
            return None;
        }
        // La primera fila de la imagen está arriba, en v = 1.
        let (x, left) = Axis::new(x, a, a > 0.)?;
        let (y, top) = Axis::new(y, d, d < 0.)?;
        let [w, h] = [x.cells as f64, y.cells as f64];
        let (a, left) = if x.forward { (w, left) } else { (-w, left + w) };
        let (d, top) = if y.forward { (-h, top + h) } else { (h, top) };
        Some((Self { x, y }, Matrix([a, 0., 0., d, left, top])))
    }
    /// Donde empieza cada columna y cada fila de celdas, en `1 / PARTS` muestras.
    #[cfg(feature = "flate")]
    pub fn cuts(&self, w: usize, h: usize) -> [Vec<usize>; 2] {
        [self.x.cuts(w), self.y.cuts(h)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "flate")]
    fn cells_follow_the_target_pixels_in_every_direction() {
        // De 2,25 a 7,25: los centros de los píxeles 2 a 6 caen dentro.
        let (frame, m) = Frame::new(Matrix([5., 0., 0., -5., 2.25, 7.25])).unwrap();
        assert_eq!(m.0, [5., 0., 0., -5., 2., 7.]);
        let [columns, lines] = frame.cuts(100, 200);
        assert_eq!(columns, [0, 15, 35, 55, 75, 100].map(|v| v * PARTS));
        assert_eq!(lines, [0, 30, 70, 110, 150, 200].map(|v| v * PARTS));
        // Reflejada en los dos ejes, las celdas se recorren al revés.
        let (frame, m) = Frame::new(Matrix([-5., 0., 0., 5., 7.25, 2.25])).unwrap();
        assert_eq!(m.0, [-5., 0., 0., 5., 7., 2.]);
        let [columns, lines] = frame.cuts(100, 200);
        assert_eq!(columns, [0, 25, 45, 65, 85, 100].map(|v| v * PARTS));
        assert_eq!(lines, [0, 50, 90, 130, 170, 200].map(|v| v * PARTS));
        // Un desplazamiento entero conserva las celdas.
        let (moved, _) = Frame::new(Matrix([-5., 0., 0., 5., 10.25, -3.75])).unwrap();
        assert!(moved == frame);
        // Dos imágenes contiguas se reparten los píxeles sin pisarse.
        let [(_, one), (_, two)] =
            [0.3, 4.9].map(|x| Frame::new(Matrix([4.6, 0., 0., -3., x, 3.])).unwrap());
        assert_eq!(one.0[4] + one.0[0], two.0[4]);
        assert!(Frame::new(Matrix([5., 1., 0., 5., 0., 0.])).is_none());
        assert!(Frame::new(Matrix([0.2, 0., 0., 5., 0.6, 0.])).is_none());
        assert!(Frame::new(Matrix([f64::NAN, 0., 0., 5., 0., 0.])).is_none());
    }

    #[test]
    fn an_aligned_image_is_not_smoothed_when_its_size_rounds_down() {
        // De 39,68 a 952,32 hay 912 centros de píxel, pero se piden 913.
        let m = Matrix([912.64, 0., 0., -912.64, 39.68, 952.32]);
        let (frame, _) = Frame::new(m).unwrap();
        assert_eq!([frame.x.cells, frame.y.cells], [912; 2]);
        let mut image = super::super::Image::new(912, 912, Vec::new());
        assert!(image.enlarged([913, 913]));
        image.frame = Some(frame);
        assert!(!image.enlarged([913, 913]));
    }
}
