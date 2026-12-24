//! Montaje de texturas giradas, una tras otra, con sus modos de mezcla.
//!
//! Un modo de mezcla no es lineal: mezclar los promedios de un píxel no da el
//! promedio de la mezcla. Por eso cada píxel se compone con varias muestras,
//! que se promedian al final. Cada hilo monta una fila de muestras entera, con
//! todas sus texturas, y la suma a la de sus píxeles. Las muestras guardan el
//! color multiplicado por la opacidad y sin redondear: así los modos corrientes
//! no dividen y los redondeos no se acumulan de una textura a otra.
use super::*;

/// Muestras que un hilo compone cada vez que pide trabajo.
const BAND: usize = 1 << 14;
/// Muestras de cada bloque. El compilador reparte sus pasos entre registros.
const BLOCK: usize = 32;
type Lane = [f32; BLOCK];

/// Celdas de color y opacidad, por filas, con el color sin multiplicar. Al
/// menos dos en cada eje.
pub struct Texture<'a> {
    pub data: &'a [[u8; 4]],
    pub size: [usize; 2],
}
/// Opacidad de cada punto de una textura. Fuera de sus celdas no se pinta.
pub struct Veil {
    pub data: Vec<u8>,
    pub size: [usize; 2],
    /// De las muestras del montaje a las celdas.
    pub inverse: Matrix,
}
pub struct Piece<'a> {
    pub texture: Texture<'a>,
    /// De las muestras del montaje a las celdas de la textura.
    pub inverse: Matrix,
    pub opacity: f32,
    pub blend: Blend,
    pub veil: Option<Veil>,
}
/// Rectángulo de `size` unidades desde el origen de `inverse`, que limita todo
/// el montaje.
pub struct Window {
    pub size: Point,
    pub inverse: Matrix,
}

/// Muestras de una fila cuya coordenada cae en `0..limit`.
fn within(start: f64, step: f64, limit: f64) -> [f64; 2] {
    if step == 0. {
        let inside = (0. ..limit).contains(&start);
        return if inside { [0., f64::MAX] } else { [0.; 2] };
    }
    let (a, b) = (-start / step, (limit - start) / step);
    [a.min(b).ceil().max(0.), a.max(b).ceil().max(0.)]
}
/// Recorrido de una fila de muestras sobre otra cuadrícula.
struct Walk {
    start: Point,
    step: Point,
    size: Point,
}
impl Walk {
    fn new(inverse: Matrix, y: usize, size: Point) -> Self {
        let [a, b, ..] = inverse.0;
        Self {
            start: inverse.map([0.5, y as f64 + 0.5]),
            step: [a, b],
            size,
        }
    }
    fn span(&self) -> [f64; 2] {
        let axis = |i: usize| within(self.start[i], self.step[i], self.size[i]);
        let ([a, b], [c, d]) = (axis(0), axis(1));
        [a.max(c), b.min(d)]
    }
    /// Coordenada de un bloque de muestras en un eje, en coma fija para no
    /// convertir cada una. `shift` son las celdas que se le restan. Solo son
    /// exactas a partir de `from`, la primera muestra que se pinta: las demás
    /// pueden quedar fuera de lo que admite la coma fija.
    #[inline(always)]
    fn axis(&self, i: usize, x: usize, from: usize, shift: f64) -> [i32; BLOCK] {
        const ONE: f64 = 65536.;
        let start = ((self.start[i] + self.step[i] * from as f64 - shift) * ONE) as i32;
        let step = (self.step[i] * ONE).round() as i32;
        let start = start.wrapping_sub(step.wrapping_mul((from - x) as i32));
        let mut places = [0i32; BLOCK];
        for (k, place) in places.iter_mut().enumerate() {
            *place = start.wrapping_add(step.wrapping_mul(k as i32));
        }
        places
    }
    /// Celda que contiene cada muestra.
    #[inline(always)]
    fn cells(&self, x: usize, from: usize, stride: usize) -> [u32; BLOCK] {
        let last = self.size.map(|n| n as i32 - 1);
        let mut cells = [0; BLOCK];
        let columns = self.axis(0, x, from, 0.);
        let rows = self.axis(1, x, from, 0.);
        for ((cell, x), y) in cells.iter_mut().zip(columns).zip(rows) {
            let (x, y) = ((x >> 16).clamp(0, last[0]), (y >> 16).clamp(0, last[1]));
            *cell = y as u32 * stride as u32 + x as u32;
        }
        cells
    }
    /// Interpola la textura entre los centros de las cuatro celdas vecinas.
    /// Devuelve el color multiplicado por la opacidad, y la opacidad.
    #[inline(always)]
    fn smooth(&self, x: usize, from: usize, texture: &Texture<'_>) -> [Lane; 4] {
        let stride = texture.size[0];
        let last = self.size.map(|n| n as i32 - 1);
        let columns = self.axis(0, x, from, 0.5);
        let rows = self.axis(1, x, from, 0.5);
        let mut cells = [0u32; BLOCK];
        let mut part = [[0f32; BLOCK]; 2];
        for k in 0..BLOCK {
            // En el borde final toda la muestra es de la segunda celda.
            let x = columns[k].clamp(0, last[0] << 16);
            let y = rows[k].clamp(0, last[1] << 16);
            let (i, j) = ((x >> 16).min(last[0] - 1), (y >> 16).min(last[1] - 1));
            part[0][k] = (x - (i << 16)) as f32 / 65536.;
            part[1][k] = (y - (j << 16)) as f32 / 65536.;
            cells[k] = j as u32 * stride as u32 + i as u32;
        }
        let mut near = [[0u32; BLOCK]; 4];
        let data = texture.data;
        for (k, cell) in cells.into_iter().enumerate() {
            let area = &data[cell as usize..][..stride + 2];
            near[0][k] = u32::from_le_bytes(area[0]);
            near[1][k] = u32::from_le_bytes(area[1]);
            near[2][k] = u32::from_le_bytes(area[stride]);
            near[3][k] = u32::from_le_bytes(area[stride + 1]);
        }
        let mut out = [[0.; BLOCK]; 4];
        let [red, green, blue, alpha] = &mut out;
        for k in 0..BLOCK {
            let (u, v) = (part[0][k], part[1][k]);
            let weights = [(1. - u) * (1. - v), u * (1. - v), (1. - u) * v, u * v];
            let mut total = [0f32; 4];
            for (near, weight) in near.iter().zip(weights) {
                let channel = |shift: u32| (near[k] >> shift & 255) as i32 as f32;
                let a = channel(24) * weight;
                total[0] += channel(0) * a;
                total[1] += channel(8) * a;
                total[2] += channel(16) * a;
                total[3] += a;
            }
            red[k] = total[0] * (1. / 65025.);
            green[k] = total[1] * (1. / 65025.);
            blue[k] = total[2] * (1. / 65025.);
            alpha[k] = total[3] * (1. / 255.);
        }
        out
    }
}

/// Redondeo de un valor de 0 a 255 sin instrucciones de conversión: la suma
/// deja el entero en los bits bajos.
#[inline(always)]
fn whole(value: f32) -> u32 {
    (value + 12_582_912.).to_bits() & 255
}

/// Filas de muestras, o su suma, con cada canal seguido.
struct Line {
    data: Vec<f32>,
    /// Muestras de un canal, con el último bloque entero.
    stride: usize,
}
impl Line {
    fn new(columns: usize) -> Self {
        let stride = columns.next_multiple_of(BLOCK);
        Self {
            data: vec![0.; stride * 4],
            stride,
        }
    }
    fn channels(&mut self) -> [&mut [Lane]; 4] {
        let (blocks, _) = self.data.as_chunks_mut();
        let (red, rest) = blocks.split_at_mut(self.stride / BLOCK);
        let (green, rest) = rest.split_at_mut(self.stride / BLOCK);
        let (blue, alpha) = rest.split_at_mut(self.stride / BLOCK);
        [red, green, blue, alpha]
    }
    fn add(&mut self, other: &Self) {
        for (sum, value) in self.data.iter_mut().zip(&other.data) {
            *sum += value;
        }
    }
    /// Escribe una fila de píxeles con las sumas de `density` filas, con
    /// `density` muestras cada una.
    fn resolve(&self, density: usize, row: &mut [[u8; 4]]) {
        match density {
            1 => self.reduce::<1>(row),
            2 => self.reduce::<2>(row),
            3 => self.reduce::<3>(row),
            4 => self.reduce::<4>(row),
            _ => {
                let mean = |k: usize, x: usize| {
                    let from = k * self.stride + x * density;
                    self.data[from..from + density].iter().sum::<f32>()
                };
                for (x, pixel) in row.iter_mut().enumerate() {
                    *pixel = Self::pixel([0, 1, 2, 3].map(|k| mean(k, x)), density);
                }
            }
        }
    }
    fn reduce<const N: usize>(&self, row: &mut [[u8; 4]]) {
        let mut channels = self.data.chunks_exact(self.stride);
        let channels = [(); 4].map(|()| channels.next().unwrap_or_default());
        let [red, green, blue, alpha] = channels.map(|c| c.as_chunks::<N>().0);
        let samples = red.iter().zip(green).zip(blue).zip(alpha);
        for (pixel, (((r, g), b), a)) in row.iter_mut().zip(samples) {
            *pixel = Self::pixel([r, g, b, a].map(|v| v.iter().sum()), N);
        }
    }
    #[inline(always)]
    fn pixel([r, g, b, a]: [f32; 4], density: usize) -> [u8; 4] {
        let scale = 255. / a.max(1e-6);
        let tone = |v: f32| whole((v * scale).clamp(0., 255.));
        let cover = whole((a * 255. / (density * density) as f32).clamp(0., 255.));
        (tone(r) | tone(g) << 8 | tone(b) << 16 | cover << 24).to_le_bytes()
    }
}

/// Compone una muestra. Todos los colores van multiplicados por su opacidad.
#[inline(always)]
fn over(mode: Blend, d: Ink, da: f32, s: Ink, sa: f32) -> Ink {
    let each = |f: &dyn Fn(f32, f32) -> f32| [f(d[0], s[0]), f(d[1], s[1]), f(d[2], s[2])];
    if mode == Blend::Normal {
        return each(&|d, s| d * (1. - sa) + s);
    }
    let mixed = mode.weighted(d, da, s, sa);
    let bare = each(&|d, s| d * (1. - sa) + s * (1. - da));
    std::array::from_fn(|i| bare[i] + mixed[i])
}

impl Piece<'_> {
    fn row(&self, y: usize, [left, right]: [f64; 2], line: &mut Line) {
        // Una función por modo: dentro del bucle no queda ninguna decisión.
        macro_rules! modes {
            ($($name:ident),*) => {
                match self.blend {
                    $(Blend::$name => self.lay(y, [left, right], line, |d, da, s, sa| {
                        over(Blend::$name, d, da, s, sa)
                    }),)*
                }
            };
        }
        modes!(
            Normal, Multiply, Screen, Darken, Lighten, Overlay, HardLight, SoftLight, ColorDodge,
            ColorBurn, Difference, Exclusion, Hue, Saturation, Color, Luminosity
        )
    }
    #[inline(always)]
    fn lay(
        &self,
        y: usize,
        [mut left, mut right]: [f64; 2],
        line: &mut Line,
        over: impl Fn(Ink, f32, Ink, f32) -> Ink,
    ) {
        let size = |[w, h]: [usize; 2]| [w as f64, h as f64];
        let walk = Walk::new(self.inverse, y, size(self.texture.size));
        let veil = self
            .veil
            .as_ref()
            .map(|v| (v, Walk::new(v.inverse, y, size(v.size))));
        for [a, b] in [Some(walk.span()), veil.as_ref().map(|(_, w)| w.span())]
            .into_iter()
            .flatten()
        {
            (left, right) = (left.max(a), right.min(b));
        }
        if left >= right {
            return;
        }
        let (left, right) = (left as usize, right as usize);
        let [red, green, blue, alpha] = line.channels();
        for i in left / BLOCK..right.div_ceil(BLOCK) {
            let x = i * BLOCK;
            let from = x.max(left);
            let [r, g, b, a] = walk.smooth(x, from, &self.texture);
            let mut cover = [self.opacity; BLOCK];
            if let Some((veil, walk)) = &veil {
                for (cover, cell) in cover.iter_mut().zip(walk.cells(x, from, veil.size[0])) {
                    *cover *= f32::from(veil.data[cell as usize]) / 255.;
                }
            }
            cover[..from - x].fill(0.);
            cover[(right - x).min(BLOCK)..].fill(0.);
            let (red, green, blue) = (&mut red[i], &mut green[i], &mut blue[i]);
            let alpha = &mut alpha[i];
            for k in 0..BLOCK {
                let (below, da) = ([red[k], green[k], blue[k]], alpha[k]);
                let above = [r[k], g[k], b[k]].map(|v| v * cover[k]);
                let sa = a[k] * cover[k];
                [red[k], green[k], blue[k]] = over(below, da, above, sa);
                alpha[k] = da + sa - da * sa;
            }
        }
    }
}

/// Monta las piezas sobre un fondo transparente y devuelve `width` × `height`
/// píxeles, cada uno con `density` × `density` muestras. Las matrices de las
/// piezas parten de las muestras. Si `stop` lo pide, deja bandas sin montar.
pub fn mosaic(
    [width, height]: [usize; 2],
    density: usize,
    pieces: &[Piece<'_>],
    window: Option<&Window>,
    threads: usize,
    stop: &(dyn Fn() -> bool + Sync),
) -> Vec<[u8; 4]> {
    debug_assert!(pieces.iter().all(|p| p.texture.size.iter().all(|&n| n > 1)));
    let mut out = vec![[0; 4]; width * height];
    let columns = width * density;
    let rows = (BAND / (columns * density).max(1)).max(1);
    let threads = threads.min(height.div_ceil(rows));
    let paint = |y: usize, line: &mut Line| {
        line.data.fill(0.);
        let mut span = [0., columns as f64];
        if let Some(window) = window {
            let [a, b] = Walk::new(window.inverse, y, window.size).span();
            span = [a, b.min(span[1])];
        }
        for piece in pieces {
            piece.row(y, span, line);
        }
    };
    share(threads, out.chunks_mut(rows * width).enumerate(), |next| {
        let mut line = Line::new(columns);
        let mut total = Line::new(if density > 1 { columns } else { 0 });
        while !stop()
            && let Some((i, band)) = next()
        {
            for (j, row) in band.chunks_exact_mut(width).enumerate() {
                let first = (i * rows + j) * density;
                paint(first, &mut line);
                if density == 1 {
                    line.resolve(1, row);
                    continue;
                }
                total.data.copy_from_slice(&line.data);
                for k in 1..density {
                    paint(first + k, &mut line);
                    total.add(&line);
                }
                total.resolve(density, row);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::Composite;

    fn noise(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }
    #[test]
    fn blocks_match_the_single_sample_composition() {
        use Blend::*;
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        for blend in [
            Normal, Multiply, Screen, Darken, Lighten, Overlay, HardLight, SoftLight, ColorDodge,
            ColorBurn, Difference, Exclusion, Hue, Saturation, Color, Luminosity,
        ] {
            let mut pick = || {
                let mut p = (noise(&mut seed) as u32).to_le_bytes();
                p[3] = match p[3] {
                    0..80 => 0,
                    80..160 => 255,
                    a => a,
                };
                p
            };
            let data: Vec<_> = (0..64 * 9).map(|_| pick()).collect();
            let below: Vec<_> = (0..64 * 9).map(|_| pick()).collect();
            let layer = |data, blend, opacity| Piece {
                texture: Texture {
                    data,
                    size: [64, 9],
                },
                inverse: Matrix::default(),
                opacity,
                blend,
                veil: None,
            };
            let pieces = [layer(&below, Normal, 1.), layer(&data, blend, 0.75)];
            let actual = mosaic([64, 9], 1, &pieces, None, 3, &|| false);
            let rule = Composite {
                blend,
                opacity: 0.75,
                ..Default::default()
            };
            for ((actual, below), source) in actual.iter().zip(&below).zip(&data) {
                let [r, g, b, mut a] = *below;
                let mut color = if a == 0 { [0; 3] } else { [r, g, b] };
                let [r, g, b, cover] = *source;
                rule.write(
                    &mut color,
                    Some(&mut a),
                    0,
                    [r, g, b],
                    f32::from(cover) / 255.,
                );
                assert!(actual[3].abs_diff(a) <= 1, "{blend:?}");
                for (x, y) in actual.iter().zip(color) {
                    assert!(
                        a == 0 || x.abs_diff(y) <= 1,
                        "{blend:?} {below:?} {source:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn rotated_pieces_cover_their_area_with_any_thread_count() {
        let data = vec![[200, 100, 50, 255]; 40 * 20];
        // Un rectángulo de 40 × 20 girado 30° sobre el centro.
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let to = Matrix([1., 0., 0., 1., 50., 50.])
            .concat(Matrix([cos, sin, -sin, cos, 0., 0.]))
            .concat(Matrix([1., 0., 0., 1., -20., -10.]));
        let draw = |density: usize, threads| {
            let scale = 1. / density as f64;
            let piece = Piece {
                texture: Texture {
                    data: &data,
                    size: [40, 20],
                },
                inverse: to
                    .inverse()
                    .unwrap()
                    .concat(Matrix([scale, 0., 0., scale, 0., 0.])),
                opacity: 1.,
                blend: Blend::Normal,
                veil: None,
            };
            mosaic([100, 100], density, &[piece], None, threads, &|| false)
        };
        for density in [1, 3, 4] {
            let once = draw(density, 1);
            assert_eq!(once, draw(density, 7));
            let area: u32 = once.iter().map(|p| u32::from(p[3])).sum();
            assert!((area as f64 / 255. - 800.).abs() < 8., "{area}");
            assert!(once.iter().all(|p| p[3] == 0 || p[..3] == [200, 100, 50]));
        }
    }
    #[test]
    fn windows_and_veils_limit_the_paint() {
        let data = [[10, 20, 30, 255]; 64];
        let piece = |veil| Piece {
            texture: Texture {
                data: &data,
                size: [8, 8],
            },
            inverse: Matrix::default(),
            opacity: 1.,
            blend: Blend::Normal,
            veil,
        };
        let window = Window {
            size: [4., 8.],
            inverse: Matrix([1., 0., 0., 1., -2., 0.]),
        };
        let out = mosaic([8, 8], 1, &[piece(None)], Some(&window), 1, &|| false);
        for (i, p) in out.iter().enumerate() {
            assert_eq!(p[3] > 0, (2..6).contains(&(i % 8)));
        }
        // Dos celdas de 2 × 8 muestras, y nada a su derecha.
        let veil = Veil {
            data: vec![51, 255],
            size: [2, 1],
            inverse: Matrix([0.5, 0., 0., 0.125, 0., 0.]),
        };
        let out = mosaic([8, 8], 1, &[piece(Some(veil))], None, 1, &|| false);
        for (i, p) in out.iter().enumerate() {
            assert_eq!(p[3], [51, 51, 255, 255, 0, 0, 0, 0][i % 8]);
        }
    }
}
