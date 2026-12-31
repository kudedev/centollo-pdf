//! La superficie: su tamaño, sus muestras y lo que guarda mientras se pinta.
//! Cada operación está en su archivo, como otro bloque de `Canvas`.
use super::*;

/// Cobertura horizontal continua, con varias muestras verticales por píxel.
pub struct Canvas {
    pub(super) threads: usize,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) samples: usize,
    pub(super) pixels: Vec<Color>,
    /// Una fila por píxel: todas sus subfilas son iguales. Una capa sin pintar
    /// todavía no tiene ninguna.
    pub(super) flat: bool,
    pub(super) runs: Option<Runs>,
    pub(super) alpha: Option<Vec<u8>>,
    pub(super) composite: Composite,
    pub(super) clip: Clip,
    pub(super) rows: Vec<Crossings>,
    pub(super) edges: Vec<Span>,
    pub(super) pending: Option<Ink>,
    pub(super) active: std::ops::Range<usize>,
    /// Rellenos opacos que todavía no se han pintado.
    pub(super) queue: queue::Queue,
    pub(super) integrated: Vec<Ink>,
    pub(super) limit: usize,
    /// Color inicial de una superficie opaca.
    pub(super) paper: Color,
    /// El mismo dibujo sobre papel negro, para saber qué parte es opaca.
    pub(super) twin: Option<Box<twin::Twin>>,
    /// Trabajo acumulado con opacidades por muestra.
    pub(super) strain: usize,
    /// Recorte inicial, si fuera de él no se pinta nada.
    pub(super) frame: Option<Clip>,
    /// Un relleno opaco ha cubierto ya todo `frame`.
    pub(super) solid: bool,
}
impl Canvas {
    /// Muestras de una superficie de tamaño admitido.
    pub(super) fn area(width: usize, height: usize, samples: usize, limit: usize) -> Result<usize> {
        let sides = 1..=16384;
        if !sides.contains(&width) || !sides.contains(&height) || !(1..=64).contains(&samples) {
            return Err(Limit);
        }
        let n = (width * height).checked_mul(samples);
        n.filter(|&n| n <= limit).ok_or(Limit)
    }
    pub fn new(width: usize, height: usize, samples: usize, limit: usize) -> Result<Self> {
        let n = Self::area(width, height, samples, limit / 3)?;
        let runs = Runs::new(width, height, samples, limit - n * 3);
        // En modo diferido se resuelven todas las subfilas de una línea
        // en el mismo espacio temporal. La salida solo necesita una copia.
        // Si hay composición, materialize amplía al tamaño ya presupuestado.
        let mut pixels = Vec::new();
        let initial = if runs.is_some() { width * height } else { n };
        pixels.try_reserve_exact(initial).map_err(|_| Limit)?;
        if runs.is_none() {
            pixels.resize(n, [255; 3]);
        }
        Ok(Self {
            pixels,
            runs,
            ..Self::bare(width, height, samples, limit)
        })
    }
    /// Superficie sin memoria para sus píxeles.
    pub(super) fn bare(width: usize, height: usize, samples: usize, limit: usize) -> Self {
        Self {
            threads: 1,
            width,
            height,
            samples,
            pixels: Vec::new(),
            flat: false,
            runs: None,
            alpha: None,
            composite: Default::default(),
            clip: Clip::full(width, height * samples),
            edges: vec![],
            // Las texturas, los rectángulos y la cola por bandas no usan
            // el barrido de página completa.
            rows: Vec::new(),
            pending: None,
            active: 0..0,
            queue: Default::default(),
            integrated: Vec::new(),
            limit,
            paper: [255; 3],
            twin: None,
            strain: 0,
            frame: None,
            solid: false,
        }
    }
    pub fn set_threads(&mut self, n: usize) {
        self.both(|canvas| canvas.threads = n.clamp(1, 32));
    }
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    /// Subfilas de cada píxel.
    pub fn samples(&self) -> usize {
        self.samples
    }
    /// Descarte conservador con margen de un píxel para los bordes.
    pub fn outside(&self, m: Matrix, bounds: [f64; 4]) -> bool {
        self.outside_margin(m, bounds, [0.; 2])
    }
    /// Comprueba la caja en coordenadas de superficie, con márgenes por eje.
    pub fn outside_margin(&self, m: Matrix, [x, y, r, b]: [f64; 4], [dx, dy]: Point) -> bool {
        if !(dx >= 0. && dy >= 0.) {
            return false;
        }
        let corners = [[x, y], [x, b], [r, y], [r, b]].map(|p| m.map(p));
        if !corners
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() < 1e24)
        {
            return false;
        }
        let (w, h) = (self.width as f64, self.height as f64);
        corners.iter().all(|p| p[0] < -1. - dx)
            || corners.iter().all(|p| p[0] > w + 1. + dx)
            || corners.iter().all(|p| p[1] < -1. - dy)
            || corners.iter().all(|p| p[1] > h + 1. + dy)
    }
}
// Índice del primer centro de muestra a la derecha del borde. La
// superficie admite como máximo 16384*64 muestras en cada dimensión.
#[inline]
pub(super) fn first_sample(x: f64) -> usize {
    let edge = x - 0.5;
    let whole = edge as i32;
    whole.max(0) as usize + usize::from(edge > whole as f64)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_centres_keep_exact_ties_and_limits() {
        let cap = 16384 * 64;
        for i in [0, 1, 7, 128, 1000, 65535, cap] {
            let x = i as f64 + 0.5;
            for x in [x, x.next_up(), x.next_down(), -x, 1e24, -1e24] {
                assert_eq!(
                    first_sample(x).min(cap),
                    ((x - 0.5).ceil() as usize).min(cap)
                );
            }
        }
    }
}
