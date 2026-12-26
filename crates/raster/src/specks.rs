//! Marcas diminutas de un mismo color, como los puntos de un plano visto
//! entero. Se tapan unas a otras decenas de veces, así que se reúnen en una
//! máscara de muestras y el color se aplica una sola vez.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Muestras por píxel en cada eje.
const GRID: usize = 8;
/// Posiciones que se distinguen entre dos muestras.
const FINE: i32 = 16;
/// Filas y columnas de la plantilla de un punto.
const STENCIL: usize = 16;
/// Una columna de muestras de un píxel. Por un octeto lo repite en cada fila.
const EACH: u64 = 0x0101_0101_0101_0101;

/// Marca ya situada sobre las muestras.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speck {
    /// Centro de un punto en fracciones de muestra.
    Dot([i32; 2]),
    /// Primera muestra y final en cada eje.
    Box([u32; 2], [u32; 2]),
}

/// Muestras que cubre un punto según la posición de su centro.
struct Stencil {
    rows: usize,
    /// Distancia desde la muestra del centro hasta la primera de la plantilla.
    reach: i32,
    bits: Vec<[u16; STENCIL]>,
    /// Las mismas filas en octetos, si caben siete por siete.
    small: Vec<u64>,
}
impl Stencil {
    fn new(matrix: Matrix, radius: f64) -> Option<Self> {
        let [a, b, c, d, ..] = matrix.0.map(|v| v * GRID as f64);
        let inverse = Matrix([a, b, c, d, 0., 0.]).inverse()?;
        let reach = radius * a.hypot(c).max(b.hypot(d));
        // Un punto menor que una muestra podría perderse entero.
        let least = radius * (a * d - b * c).abs() / a.hypot(b).max(c.hypot(d));
        if !(least >= 0.5 && reach < (STENCIL / 2 - 1) as f64) {
            return None;
        }
        let reach = reach.ceil() as i32;
        let rows = 2 * reach as usize + 1;
        let square = radius * radius;
        let bits: Vec<_> = (0..FINE * FINE)
            .map(|i| {
                let center = [i % FINE, i / FINE].map(|v| (f64::from(v) + 0.5) / f64::from(FINE));
                let mut lines = [0u16; STENCIL];
                for (y, line) in lines.iter_mut().enumerate().take(rows) {
                    for x in 0..rows {
                        let at = [x, y].map(|v| v as f64 - f64::from(reach) + 0.5);
                        let [u, v] = inverse.map([at[0] - center[0], at[1] - center[1]]);
                        *line |= u16::from(u * u + v * v <= square) << x;
                    }
                }
                lines
            })
            .collect();
        let small = match rows {
            ..GRID => bits.iter().map(pack).collect(),
            _ => Vec::new(),
        };
        Some(Self {
            rows,
            reach,
            bits,
            small,
        })
    }
}

fn pack(rows: &[u16; STENCIL]) -> u64 {
    let rows = rows.iter().take(GRID).rev();
    rows.fold(0, |word, &row| word << GRID | u64::from(row))
}

/// Máscara que varios hilos completan a la vez.
pub struct Specks {
    /// Píxeles de cada eje. Cada uno es una palabra con sus muestras por filas.
    size: [usize; 2],
    /// Muestras de cada eje.
    limits: [usize; 2],
    bits: Vec<AtomicU64>,
    stencil: Option<Stencil>,
}
impl Specks {
    /// Sitúa un punto. Devuelve `None` si queda fuera de la superficie.
    #[inline]
    pub fn dot(&self, p: Point) -> Option<Speck> {
        let mut at = [0; 2];
        for i in 0..2 {
            let v = p[i] * (GRID as i32 * FINE) as f64;
            let margin = (STENCIL as i32 * FINE) as f64;
            let end = self.limits[i] as f64 * f64::from(FINE);
            if !(v > -margin && v < end + margin) {
                return None;
            }
            // La conversión trunca hacia cero. Con el margen es un suelo.
            at[i] = (v + margin) as i32 - margin as i32;
        }
        Some(Speck::Dot(at))
    }
    /// Sitúa un rectángulo paralelo a los ejes. Sin muestras no pinta.
    #[inline]
    pub fn rect(&self, a: Point, b: Point) -> Option<Speck> {
        let mut ends = [[0; 2]; 2];
        for i in 0..2 {
            let (lo, hi) = if a[i] < b[i] {
                (a[i], b[i])
            } else {
                (b[i], a[i])
            };
            let end = self.limits[i];
            let [lo, hi] = [lo, hi].map(|v| first_sample(v * GRID as f64).min(end));
            if lo >= hi {
                return None;
            }
            ends[0][i] = lo as u32;
            ends[1][i] = hi as u32;
        }
        Some(Speck::Box(ends[0], ends[1]))
    }
    /// Recorre los píxeles de una marca. Se detiene si `visit` da `false`.
    #[inline(always)]
    fn cells(&self, speck: Speck, mut visit: impl FnMut(&AtomicU64, u64) -> bool) -> bool {
        let [width, height] = self.size;
        match speck {
            Speck::Dot([x, y]) => {
                let Some(stencil) = &self.stencil else {
                    return true;
                };
                let fraction = ((y & (FINE - 1)) * FINE + (x & (FINE - 1))) as usize;
                let [x, y] = [x, y].map(|v| v.div_euclid(FINE) - stencil.reach);
                let [column, line] = [x, y].map(|v| v.div_euclid(GRID as i32) as usize);
                let [right, down] = [x, y].map(|v| v.rem_euclid(GRID as i32) as u32);
                // Una marca pequeña lejos del borde toca como mucho cuatro
                // píxeles.
                if let Some(&shape) = stencil.small.get(fraction)
                    && column < width - 1
                    && line < height - 1
                {
                    let side = EACH * (0xff >> right);
                    let halves = [
                        (shape & side) << right,
                        (shape & !side) >> (GRID as u32 - right),
                    ];
                    let from = line * width + column;
                    let rows = [from, from + width].map(|i| &self.bits[i..i + 2]);
                    let shift = GRID as u32 * down;
                    for i in 0..2 {
                        let (above, below) = (halves[i] << shift, halves[i] >> 1 >> (63 - shift));
                        if !visit(&rows[0][i], above) || !visit(&rows[1][i], below) {
                            return false;
                        }
                    }
                    return true;
                }
                for (i, &row) in stencil.bits[fraction][..stencil.rows].iter().enumerate() {
                    let y = y + i as i32;
                    let Some(line) = usize::try_from(y).ok().filter(|&y| y < height * GRID) else {
                        continue;
                    };
                    let row = u64::from(row) << right;
                    for i in 0..STENCIL / GRID + 1 {
                        let part = row >> (GRID * i) & 0xff;
                        let column = column.wrapping_add(i);
                        if part != 0
                            && column < width
                            && !visit(
                                &self.bits[line / GRID * width + column],
                                part << (GRID * (line % GRID)),
                            )
                        {
                            return false;
                        }
                    }
                }
            }
            Speck::Box([l, t], [r, b]) => {
                let [l, t, r, b] = [l, t, r, b].map(|v| v as usize);
                // Muestras de un píxel que quedan entre dos posiciones.
                let part = |lo: usize, hi: usize, cell: usize| {
                    let start = cell * GRID;
                    let [lo, hi] = [lo, hi].map(|v| v.saturating_sub(start).min(GRID) as u32);
                    (0xffu64 << lo) & (0xff >> (GRID as u32 - hi))
                };
                for y in t / GRID..b.div_ceil(GRID) {
                    let rows = part(t, b, y);
                    // Un bit por fila pasa a un octeto por fila.
                    let lines = u64::MAX << (GRID as u32 * rows.trailing_zeros())
                        & (u64::MAX >> ((rows.leading_zeros() - 56) * GRID as u32));
                    for x in l / GRID..r.div_ceil(GRID) {
                        let mask = (EACH * part(l, r, x)) & lines;
                        if !visit(&self.bits[y * width + x], mask) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
    /// Si lo que ya hay en la máscara tapa la marca entera.
    #[inline]
    pub fn covered(&self, speck: Speck) -> bool {
        self.cells(speck, |cell, mask| cell.load(Relaxed) & mask == mask)
    }
    /// Sitúa varios puntos y añade a `list` los que no estén ya tapados.
    pub fn place_dots(&self, points: &[Point], list: &mut Vec<Speck>) {
        let mut used = list.len();
        list.resize(used + points.len(), Speck::Dot([0; 2]));
        for &p in points {
            let Some(speck) = self.dot(p) else { continue };
            list[used] = speck;
            // Contar sin saltos: unos sí y otros no, sin orden que predecir.
            let mut bare = 0;
            self.cells(speck, |cell, mask| {
                bare |= mask & !cell.load(Relaxed);
                true
            });
            used += usize::from(bare != 0);
        }
        list.truncate(used);
    }
    /// Añade marcas. El orden no importa.
    pub fn draw(&self, specks: &[Speck]) {
        for &speck in specks {
            self.cells(speck, |cell, mask| {
                // Leer es mucho más barato que una operación atómica.
                if cell.load(Relaxed) & mask != mask {
                    cell.fetch_or(mask, Relaxed);
                }
                true
            });
        }
    }
}

/// Muestras de cada píxel que deja ver un recorte, en su fila.
fn visible(row: &Row, open: &mut [u8]) {
    open.fill(0);
    for &[l, r] in row.spans() {
        let end = open.len() * GRID;
        let [lo, hi] = [l, r].map(|v| first_sample(v * GRID as f64).min(end));
        if lo >= hi {
            continue;
        }
        let (first, last) = (lo / GRID, (hi - 1) / GRID);
        let left = 0xff << (lo % GRID);
        let right = 0xff >> (GRID - 1 - (hi - 1) % GRID);
        if first == last {
            open[first] |= left & right;
            continue;
        }
        open[first] |= left;
        open[first + 1..last].fill(0xff);
        open[last] |= right;
    }
}

impl Canvas {
    /// Máscara para marcas opacas. `disk` es la matriz y el diámetro de los
    /// puntos, si los hay. `None` indica que hace falta el relleno general.
    pub fn specks(&self, disk: Option<(Matrix, f64)>) -> Option<Specks> {
        // Con más de ocho subfilas la máscara perdería detalle.
        if !self.simple() || !GRID.is_multiple_of(self.samples) {
            return None;
        }
        let stencil = match disk {
            Some((matrix, width)) => Some(Stencil::new(matrix, width / 2.)?),
            None => None,
        };
        let size = [self.width, self.height];
        let limits = size.map(|n| n * GRID);
        let count = size[0] * size[1];
        if count * size_of::<u64>() > self.limit / 2 {
            return None;
        }
        let mut bits = Vec::new();
        bits.resize_with(count, AtomicU64::default);
        Some(Specks {
            size,
            limits,
            bits,
            stencil,
        })
    }
    /// Si la máscara tiene el tamaño de esta superficie.
    pub fn accepts(&self, specks: &Specks) -> bool {
        self.simple() && specks.limits == [self.width * GRID, self.height * GRID]
    }
    /// Aplica el color a las muestras reunidas y vacía la máscara.
    pub fn emit_specks(&mut self, specks: &Specks, ink: Ink) -> Result<()> {
        if !self.accepts(specks) {
            return Err(Geometry);
        }
        self.mirror(|canvas| canvas.lay_specks(specks, ink, false));
        self.lay_specks(specks, ink, true);
        Ok(())
    }
    /// `last` vacía la máscara.
    fn lay_specks(&mut self, specks: &Specks, ink: Ink, last: bool) {
        self.materialize();
        self.flush();
        const BAND: usize = 8;
        let (width, samples) = (self.width, self.samples);
        // Filas de la máscara en cada fila de la superficie.
        let sub = GRID / samples;
        let full = (GRID * sub) as u32;
        let lane = u64::MAX >> (u64::BITS - full);
        let color = rounded(ink);
        let clip = &self.clip.0;
        let bands = self.pixels.chunks_mut(BAND * samples * width).enumerate();
        share(self.threads, bands, |next| {
            let mut open = vec![0u8; samples * width];
            while let Some((i, rows)) = next() {
                for (j, rows) in rows.chunks_exact_mut(samples * width).enumerate() {
                    let y = i * BAND + j;
                    let cells = &specks.bits[y * width..(y + 1) * width];
                    if cells.iter().all(|cell| cell.load(Relaxed) == 0) {
                        continue;
                    }
                    for (k, open) in open.chunks_exact_mut(width).enumerate() {
                        visible(&clip[y * samples + k], open);
                    }
                    for (x, cell) in cells.iter().enumerate() {
                        if cell.load(Relaxed) == 0 {
                            continue;
                        }
                        let word = match last {
                            true => cell.swap(0, Relaxed),
                            false => cell.load(Relaxed),
                        };
                        for k in 0..samples {
                            let seen = EACH * u64::from(open[k * width + x]);
                            let n = (word >> (k as u32 * full) & seen & lane).count_ones();
                            let pixel = &mut rows[k * width + x];
                            if n == full {
                                *pixel = color;
                            } else if n > 0 {
                                density::mix(pixel, ink, n as f32 / full as f32);
                            }
                        }
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(width: usize, height: usize, threads: usize) -> Canvas {
        let mut canvas = Canvas::new(width, height, 4, 64 << 20).unwrap();
        canvas.set_threads(threads);
        let mut clip = Path::default();
        clip.rect(Matrix::default(), [10.3, 7.6, 50., 41.25])
            .unwrap();
        canvas.clip(&clip, false).unwrap();
        canvas
    }

    #[test]
    fn stencils_cover_the_samples_inside_the_disk() {
        for matrix in [
            Matrix([0.7, 0., 0., -0.7, 3., 5.]),
            Matrix([0.3, 0.8, -0.5, 0.4, 0., 0.]),
        ] {
            let canvas = Canvas::new(70, 20, 4, 1 << 20).unwrap();
            let specks = canvas.specks(Some((matrix, 1.3))).unwrap();
            // Centros en mitad de una de las fracciones de la plantilla.
            for center in [
                [20., 9.],
                [0.1, 0.3],
                [63.9, 10.2],
                [69.9, 19.9],
                [-0.2, 5.],
            ] {
                let grid = (GRID as i32 * FINE) as f64;
                let center = center.map(|v: f64| ((v * grid).floor() + 0.5) / grid);
                let speck = specks.dot(center).unwrap();
                assert!(!specks.covered(speck));
                specks.draw(&[speck]);
                assert!(specks.covered(speck));
                let shape = Matrix([matrix.0[0], matrix.0[1], matrix.0[2], matrix.0[3], 0., 0.]);
                let inverse = shape.inverse().unwrap();
                for y in 0..20 * GRID {
                    for x in 0..70 * GRID {
                        let at = [x, y].map(|v| (v as f64 + 0.5) / GRID as f64);
                        let [u, v] = inverse.map([at[0] - center[0], at[1] - center[1]]);
                        let inside = u * u + v * v <= 0.65f64.powi(2);
                        let word = specks.bits[y / GRID * 70 + x / GRID].load(Relaxed);
                        let bit = word >> (y % GRID * GRID + x % GRID) & 1;
                        assert_eq!(bit == 1, inside, "{center:?} {x} {y}");
                    }
                }
                for cell in &specks.bits {
                    cell.store(0, Relaxed);
                }
            }
            for away in [[-9., 3.], [30., 25.], [f64::NAN, 3.], [3., f64::INFINITY]] {
                assert_eq!(specks.dot(away), None);
            }
        }
        // Un punto menor que una muestra o demasiado grande se pinta aparte.
        let canvas = Canvas::new(70, 20, 4, 1 << 20).unwrap();
        for width in [0., 0.1, 2., f64::NAN] {
            assert!(canvas.specks(Some((Matrix::default(), width))).is_none());
        }
        assert!(
            canvas
                .specks(Some((Matrix([1., 2., 2., 4., 0., 0.]), 1.)))
                .is_none()
        );
    }

    #[test]
    fn boxes_match_the_general_fill_on_the_sample_grid() {
        let boxes = [
            [[11.125, 8.5], [30.25, 9.75]],
            [[29., 9.], [31.5, 40.]],
            [[-4., 38.5], [90., 60.]],
        ];
        for threads in [1, 3] {
            let mut canvas = page(64, 48, threads);
            let mut reference = page(64, 48, 1);
            let specks = canvas.specks(None).unwrap();
            let mut path = Path::default();
            for [a, b] in boxes {
                specks.draw(&[specks.rect(a, b).unwrap()]);
                let size = [a[0], a[1], b[0] - a[0], b[1] - a[1]];
                path.rect(Matrix::default(), size).unwrap();
            }
            assert_eq!(specks.rect([3., 3.], [3.01, 9.]), None);
            let ink = [12., 200., 90.];
            canvas.emit_specks(&specks, ink).unwrap();
            // La máscara queda vacía para la siguiente serie.
            canvas.emit_specks(&specks, [255.; 3]).unwrap();
            reference.fill_ink(&path, ink, false).unwrap();
            for (i, (a, b)) in canvas.finish().iter().zip(reference.finish()).enumerate() {
                let near = a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 12);
                assert!(near, "{} {} {a:?} {b:?}", i % 64, i / 64);
            }
        }
    }

    #[test]
    fn visible_samples_match_each_center() {
        let spans = vec![[0.4, 3.0], [3.3, 3.6], [5.93, 9.2], [9.99, 12.]];
        let row = Row::Many(spans.clone());
        let mut open = [7u8; 11];
        visible(&row, &mut open);
        for x in 0..open.len() * GRID {
            let center = (x as f64 + 0.5) / GRID as f64;
            let inside = spans.iter().any(|s| s[0] <= center && center < s[1]);
            assert_eq!(open[x / GRID] >> (x % GRID) & 1 == 1, inside, "{x}");
        }
    }
}
