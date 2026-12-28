//! Pinta una imagen interpolada, o con una máscara de otra resolución, por
//! filas. Lo interpolado es la media de las alturas de cada píxel, que se saca
//! de una vez repartiendo los pesos entre las filas de la imagen. Las subfilas
//! solo deciden qué parte cubre.
use super::*;
use centollo_raster::byte;
use std::ops::Range;

/// Posición sobre un eje de una imagen con `n` muestras.
#[derive(Clone, Copy, PartialEq)]
struct Mix {
    first: usize,
    second: usize,
    weight: f32,
}
impl Mix {
    /// `at` va de 0 a 1. Fuera de los centros extremos el color no cambia.
    fn new(at: f64, n: usize) -> Self {
        let at = (at * n as f64 - 0.5).clamp(0., (n - 1) as f64);
        let first = at as usize;
        Self {
            first,
            second: (first + 1).min(n - 1),
            weight: (at - first as f64) as f32,
        }
    }
}
/// Alturas de cada píxel que se promedian.
const HEIGHTS: usize = 4;
/// Fila de una imagen: la más cercana, o el peso de cada una de las que cubre
/// el píxel. Las que sobran no pesan nada.
#[derive(PartialEq)]
enum Line {
    Nearest(usize),
    Smooth([(usize, f32); 2 * HEIGHTS]),
}
struct Layer<'a> {
    image: &'a Image,
    smooth: bool,
    opaque: bool,
    columns: Vec<Mix>,
}
impl<'a> Layer<'a> {
    fn new(image: &'a Image, smooth: bool, places: &[f64]) -> Self {
        let columns = places.iter().map(|&u| match smooth {
            true => Mix::new(u, image.w),
            false => {
                let first = ((u * image.w as f64) as usize).min(image.w - 1);
                Mix {
                    first,
                    second: first,
                    weight: 0.,
                }
            }
        });
        Self {
            columns: columns.collect(),
            opaque: !smooth || image.data.iter().all(|p| p[3] == 255),
            image,
            smooth,
        }
    }
    /// `v` es la altura de la subfila y `heights` las de su píxel.
    fn line(&self, v: f64, heights: [f64; HEIGHTS]) -> Line {
        let h = self.image.h;
        if !self.smooth {
            return Line::Nearest((((1. - v) * h as f64) as usize).min(h - 1));
        }
        let mut rows = [(0, 0.); 2 * HEIGHTS];
        let mut used = 0;
        for mix in heights.map(|v| Mix::new(1. - v, h)) {
            let parts = [(mix.first, 1. - mix.weight), (mix.second, mix.weight)];
            for (y, part) in parts {
                let part = part / HEIGHTS as f32;
                match rows[..used].iter_mut().find(|row| row.0 == y) {
                    Some(row) => row.1 += part,
                    None => {
                        rows[used] = (y, part);
                        used += 1;
                    }
                }
            }
        }
        Line::Smooth(rows)
    }
    /// Colores de las columnas de `span`.
    fn read(&self, line: &Line, span: Range<usize>, mut put: impl FnMut(usize, [u8; 4])) {
        let w = self.image.w;
        let row = |y: usize| &self.image.data[y * w..(y + 1) * w];
        let columns = &self.columns[span];
        let rows = match line {
            Line::Nearest(y) => {
                let row = row(*y);
                for (i, column) in columns.iter().enumerate() {
                    put(i, row[column.first]);
                }
                return;
            }
            Line::Smooth(rows) => rows,
        };
        // Primero se mezclan las filas y después, dentro de la mezcla, las
        // columnas. Una fila de la imagen es más corta que la de la superficie.
        let ends = columns.iter().flat_map(|c| [c.first, c.second]);
        let (low, high) = ends.fold((w, 0), |(a, b), x| (a.min(x), b.max(x)));
        let mut blended = vec![[0f32; 4]; high + 1 - low];
        for &(y, weight) in rows.iter().filter(|row| row.1 > 0.) {
            for (sum, pixel) in blended.iter_mut().zip(&row(y)[low..=high]) {
                let [r, g, b, a] = pixel.map(f32::from);
                let color = match self.opaque {
                    true => [r, g, b, a],
                    false => [r * a, g * a, b * a, a],
                };
                for k in 0..4 {
                    sum[k] += color[k] * weight;
                }
            }
        }
        for (i, column) in columns.iter().enumerate() {
            let (left, right) = (blended[column.first - low], blended[column.second - low]);
            let mut color: [f32; 4] =
                std::array::from_fn(|k| left[k] + (right[k] - left[k]) * column.weight);
            if !self.opaque && color[3] > 0. {
                for k in 0..3 {
                    color[k] /= color[3];
                }
            }
            put(i, color.map(byte));
        }
    }
}

/// Las matrices llevan al contorno, a la imagen y a su máscara, que pueden tener
/// las celdas en sitios distintos. Devuelve si se ha podido pintar así. Una
/// imagen girada no va por filas.
pub(super) fn draw(
    target: &mut Canvas,
    image: &Image,
    [outline, inverse, veil]: [Matrix; 3],
    smooth: bool,
) -> bool {
    let [a, b, c, d, e, f] = outline.0;
    if b != 0. || c != 0. {
        return false;
    }
    let width = target.dimensions().0;
    let (top, bottom) = image_rows(target, outline);
    if top >= bottom {
        return true;
    }
    let inside = |v: &f64| (0.0..1.0).contains(v);
    let place = |x: usize| a * (x as f64 + 0.5) + e;
    // La posición crece o decrece con la columna, así que son consecutivas.
    let Some(left) = (0..width).find(|&x| inside(&place(x))) else {
        return true;
    };
    let right = left + (left..width).map(place).take_while(inside).count();
    let layer = |image, smooth, inverse: Matrix| {
        let [a, .., e, _] = inverse.0;
        let place = |x: usize| (a * (x as f64 + 0.5) + e).clamp(0., 1.);
        Layer::new(image, smooth, &(left..right).map(place).collect::<Vec<_>>())
    };
    let color = layer(image, smooth, inverse);
    let mask = image.mask.as_deref();
    let mask = mask.map(|mask| layer(mask, mask.smooth, veil));
    target.shade_spans(
        [left, top, right, bottom],
        |y| {
            let part = |k: usize| (k as f64 + 0.5) / HEIGHTS as f64;
            let line = |layer: &Layer, inverse: Matrix| {
                let [.., d, _, f] = inverse.0;
                let height = |y: f64| (d * y + f).clamp(0., 1.);
                let heights = std::array::from_fn(|k| height(y.floor() + part(k)));
                layer.line(height(y), heights)
            };
            inside(&(d * y + f)).then(|| {
                let veil = mask.as_ref().map(|mask| line(mask, veil));
                (line(&color, inverse), veil)
            })
        },
        |(line, veil), start, out| {
            let span = start - left..start - left + out.len();
            color.read(line, span.clone(), |i, p| out[i] = p);
            if let (Some(mask), Some(line)) = (&mask, veil) {
                mask.read(line, span, |i, p| out[i][3] = p[0]);
            }
        },
    );
    true
}
