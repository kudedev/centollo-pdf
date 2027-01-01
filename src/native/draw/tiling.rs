//! Muestreo de celdas de patrón giradas.
//!
//! La posición dentro de la celda se guarda como fracción del período en 64 bits.
//! Al pasar de una celda a otra la suma desborda y vuelve a empezar: no hay que
//! dividir en cada muestra.
use super::layers::{Layer, Mean};
use centollo_raster::{Matrix, Point};

/// Fracción de un período, en unidades de 2^-64.
fn phase(turns: f64) -> u64 {
    ((turns - turns.floor()) * 18446744073709551616.) as u64
}

/// Cruce de un eje de la capa con las filas de la superficie.
struct Axis {
    /// Vueltas por píxel en horizontal y en vertical, y las del origen.
    turns: [f64; 3],
    /// Avance entre dos muestras seguidas de una fila.
    step: u64,
    /// Píxeles de la capa por período, con 16 bits de fracción.
    period: u64,
    size: u32,
}
impl Axis {
    fn new([a, c, e]: [f64; 3], period: f64, size: usize, taps: u32) -> Option<Self> {
        let turns = [a / period, c / period, e / period];
        // Una celda mucho menor que su paso no cabe en esta precisión.
        let fits = (1.0..32768.).contains(&period) && turns.iter().all(|n| n.is_finite());
        fits.then(|| Self {
            turns,
            step: phase(turns[0] / f64::from(taps)),
            period: (period * 65536.).round() as u64,
            size: size as u32,
        })
    }
    fn start(&self, y: f64, taps: u32) -> u64 {
        let [a, c, e] = self.turns;
        phase(a * 0.5 / f64::from(taps) + c * y + e)
    }
    /// Píxel de la capa, que puede quedar fuera si la celda no llena el paso.
    #[inline]
    fn index(&self, phase: u64) -> u32 {
        (((phase >> 32) * self.period) >> 48) as u32
    }
}

/// Celda que se repite por la superficie con cualquier matriz.
pub(super) struct Tiling<'a> {
    layer: &'a Layer,
    axes: [Axis; 2],
    taps: u32,
    reach: f64,
}
/// Fases de las dos primeras muestras de una fila: las pares y las impares.
type Row = [[u64; 2]; 2];
impl<'a> Tiling<'a> {
    /// `matrix` lleva la superficie a la capa y `period` es el paso entre
    /// celdas, en píxeles de la capa. `taps` debe ser potencia de dos, hasta 128.
    /// Las muestras de una fila se separan de ella `reach`, unas hacia arriba y
    /// otras hacia abajo: así un píxel ve el doble de alturas.
    pub fn new(
        layer: &'a Layer,
        matrix: Matrix,
        period: Point,
        (taps, reach): (u32, f64),
    ) -> Option<Self> {
        if !taps.is_power_of_two() || taps > 128 {
            return None;
        }
        let [a, b, c, d, e, f] = matrix.0;
        let [w, h] = layer.size;
        let axes = [
            Axis::new([a, c, e], period[0], w, taps)?,
            Axis::new([b, d, f], period[1], h, taps)?,
        ];
        Some(Self {
            layer,
            axes,
            taps,
            reach: if taps > 1 { reach } else { 0. },
        })
    }
    pub fn row(&self, y: f64) -> Row {
        let start = |y| self.axes.each_ref().map(|axis| axis.start(y, self.taps));
        [start(y - self.reach), self.next(start(y + self.reach), 1)]
    }
    #[inline]
    fn next(&self, at: [u64; 2], count: u64) -> [u64; 2] {
        let [u, v] = &self.axes;
        [
            at[0].wrapping_add(u.step.wrapping_mul(count)),
            at[1].wrapping_add(v.step.wrapping_mul(count)),
        ]
    }
    pub fn span(&self, row: &Row, x: usize, pixels: &mut [[u8; 4]]) {
        // Si el paso cabe en la capa, todas las muestras tienen color.
        // Elegir una sola vez por tramo la longitud y el recorte de la celda.
        let full = self
            .axes
            .iter()
            .all(|a| a.period <= u64::from(a.size) << 16);
        match (self.taps, full) {
            (8, true) => self.fill(row, x, pixels, 8, true),
            (16, true) => self.fill(row, x, pixels, 16, true),
            _ => self.fill(row, x, pixels, self.taps, false),
        }
    }

    #[inline(always)]
    fn fill(&self, row: &Row, x: usize, pixels: &mut [[u8; 4]], taps: u32, full: bool) {
        const PAIR: u32 = 0x00ff_00ff;
        let [u, v] = &self.axes;
        let first = x as u64 * u64::from(taps);
        let [mut at, mut other] = row.map(|at| self.next(at, first));
        let half = taps / 2 * 0x0001_0001;
        for dst in pixels {
            let first = (at, other);
            let (mut even, mut odd) = (half, half);
            for _ in 0..taps {
                let (i, j) = (u.index(at[0]), v.index(at[1]));
                if full || (i < u.size && j < v.size) {
                    let place = j as usize * u.size as usize + i as usize;
                    let pixel = u32::from_le_bytes(self.layer.data[place]);
                    even += pixel & PAIR;
                    odd += pixel >> 8 & PAIR;
                }
                (at, other) = (other, self.next(at, 2));
            }
            let shift = taps.trailing_zeros();
            *dst = ((even >> shift & PAIR) | (odd >> shift & PAIR) << 8).to_le_bytes();
            // Con RGBA en orden little-endian el alfa está en el byte alto.
            let alpha = (odd >> 16) - taps / 2;
            if alpha != 0 && alpha != 255 * taps {
                *dst = self.weighted(first, taps);
            }
        }
    }
    /// Media de las muestras de un píxel donde la celda deja ver el fondo.
    #[cold]
    fn weighted(&self, (mut at, mut other): ([u64; 2], [u64; 2]), taps: u32) -> [u8; 4] {
        let [u, v] = &self.axes;
        let mut mean = Mean::default();
        for _ in 0..taps {
            let (i, j) = (u.index(at[0]), v.index(at[1]));
            if i < u.size && j < v.size {
                mean.add(self.layer.data[j as usize * u.size as usize + i as usize]);
            }
            (at, other) = (other, self.next(at, 2));
        }
        mean.finish(u64::from(taps))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(size: [usize; 2]) -> Layer {
        let data: Vec<_> = (0..size[0] * size[1])
            .map(|i| [i as u8, (i >> 8) as u8, (i * 7) as u8, 255 - (i % 3) as u8])
            .collect();
        Layer {
            size,
            data: data.into(),
        }
    }

    /// Lo mismo, con la división de cada muestra.
    fn direct(
        layer: &Layer,
        m: Matrix,
        period: Point,
        (taps, reach): (u32, f64),
        [x, y]: Point,
    ) -> [u8; 4] {
        let mut mean = Mean::default();
        for i in 0..taps {
            let side = match i % 2 {
                _ if taps == 1 => 0.,
                0 => -reach,
                _ => reach,
            };
            let p = m.map([x + (f64::from(i) + 0.5) / f64::from(taps), y + side]);
            let at = [p[0].rem_euclid(period[0]), p[1].rem_euclid(period[1])];
            mean.add(layer.at(at).unwrap_or_default());
        }
        mean.finish(u64::from(taps))
    }

    #[test]
    fn transparent_half_preserves_the_green_of_a_rotated_cell() {
        // Mitad verde y mitad sin pintar. El rojo es siempre cero, de modo
        // que confundirlo con el alfa haría que se oscureciese el verde.
        let layer = Layer {
            size: [2, 1],
            data: vec![[0, 255, 0, 255], [0, 0, 0, 0]].into(),
        };
        let m = Matrix([2., 0.25, 0., 1., 0., 0.]);
        for taps in [4, 8, 16] {
            let tiling = Tiling::new(&layer, m, [2., 1.], (taps, 0.0625)).unwrap();
            let mut pixel = [[0; 4]; 1];
            tiling.span(&tiling.row(0.25), 0, &mut pixel);
            assert_eq!(pixel[0], [0, 255, 0, 128], "{taps} muestras");
        }
    }

    #[test]
    fn phases_choose_the_same_samples_as_dividing() {
        let layer = layer([37, 53]);
        for period in [[37., 53.], [41.25, 60.5]] {
            for (angle, scale) in [(0.3f64, 1.7), (-1.1, 0.21), (2.9, 6.3), (4., 40.)] {
                let (s, c) = angle.sin_cos();
                let [s, c] = [s * scale, c * scale];
                let m = Matrix([c, s, -s, c, -712.37, 95.113]);
                for taps in [(1, 0.25), (2, 0.), (4, 0.25), (8, 0.0625), (16, 0.0625)] {
                    let tiling = Tiling::new(&layer, m, period, taps).unwrap();
                    for y in 0..40 {
                        let y = f64::from(y) + 0.375;
                        let row = tiling.row(y);
                        let mut pixels = [[0; 4]; 90];
                        tiling.span(&row, 0, &mut pixels[..17]);
                        tiling.span(&row, 17, &mut pixels[17..]);
                        for (x, pixel) in pixels.into_iter().enumerate() {
                            assert_eq!(
                                pixel,
                                direct(&layer, m, period, taps, [x as f64, y]),
                                "{period:?} {angle} {taps:?} {x} {y}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unusual_periods_keep_the_general_path() {
        let layer = layer([8, 8]);
        let m = Matrix([1., 0.5, -0.5, 1., 0., 0.]);
        assert!(Tiling::new(&layer, m, [8., 40000.], (4, 0.)).is_none());
        assert!(Tiling::new(&layer, m, [8., 8.], (3, 0.)).is_none());
        let far = Matrix([f64::INFINITY, 0., 0., 1., 0., 0.]);
        assert!(Tiling::new(&layer, far, [8., 8.], (4, 0.)).is_none());
    }
}
