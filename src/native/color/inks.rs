//! Conversión de CMYK a sRGB para los perfiles de tabla en Lab. Una página
//! usa muy pocos colores de los 83 521 nodos de la rejilla. Cada fila de nodos
//! se calcula la primera vez que hace falta, desde cualquier hilo, y el
//! resultado es el mismo que al construir la tabla entera.
use moxcms::{CmsError, ColorProfile, Hypercube, Lab, LutWarehouse};
use moxcms::{DataColorSpace, ProfileVersion, RenderingIntent, TransformExecutor};
use std::sync::{LazyLock, OnceLock};

/// Nodos por eje de la rejilla.
const SIDE: usize = 17;
/// Entradas de la curva de salida.
const LEVELS: usize = 4096;

// Misma precisión que la biblioteca de color en cada arquitectura.
#[inline(always)]
fn add_product(sum: f32, a: f32, b: f32) -> f32 {
    if cfg!(any(
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "fma"
        ),
        all(target_arch = "aarch64", target_feature = "neon")
    )) {
        a.mul_add(b, sum)
    } else {
        sum + a * b
    }
}
#[inline(always)]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    add_product(add_product(a, a, -t), b, t)
}
/// Curva de un perfil entre 0 y 1.
fn curve(x: f32, table: &[f32]) -> f32 {
    let value = x.clamp(0., 1.) * (table.len() - 1) as f32;
    let (upper, lower) = (value.ceil(), value.floor());
    let rest = upper - value;
    let high = table[upper as usize];
    add_product(add_product(high, high, -rest), table[lower as usize], rest)
}

/// Curva de salida de sRGB, común a todos los perfiles.
static ENCODE: LazyLock<Option<Box<[u8]>>> = LazyLock::new(|| {
    let srgb = ColorProfile::new_srgb();
    let table = srgb.build_gamma_table::<u8, 65536, LEVELS, 8>(&srgb.red_trc, true);
    Some(table.ok()?[..LEVELS].into())
});

/// Nodos que solo se diferencian en el amarillo. El cuarto valor no se usa:
/// con cuatro, el compilador mezcla los colores como vectores.
type Row = [[f32; 4]; SIDE];
/// Los dos nodos entre los que cae una muestra de ocho bits.
type Ends = [u8; 2];

pub(super) struct Grid {
    /// Entrada linealizada de cada nodo, por tinta.
    axes: [[f32; SIDE]; 4],
    clut: Vec<f32>,
    side: usize,
    output: [Vec<f32>; 3],
    /// Los perfiles anteriores a la versión 4 codifican Lab con otra escala.
    scale: Option<f32>,
    matrix: [[f32; 3]; 3],
    encode: &'static [u8],
    ends: [Ends; 256],
    /// Lo cerca que está cada muestra del segundo.
    weights: [f32; 256],
    rows: Box<[OnceLock<Box<Row>>]>,
}

impl Grid {
    /// `None` si el perfil no tiene esta forma.
    pub fn new(profile: &ColorProfile, intent: RenderingIntent) -> Option<Self> {
        let table = match intent {
            RenderingIntent::Perceptual => &profile.lut_a_to_b_perceptual,
            RenderingIntent::Saturation => &profile.lut_a_to_b_saturation,
            _ => &profile.lut_a_to_b_colorimetric,
        };
        let Some(LutWarehouse::Lut(lut)) = table else {
            return None;
        };
        let side = usize::from(lut.num_clut_grid_points);
        let entries = usize::from(lut.num_input_table_entries);
        let levels = usize::from(lut.num_output_table_entries);
        if profile.color_space != DataColorSpace::Cmyk
            || profile.pcs != DataColorSpace::Lab
            || (lut.num_input_channels, lut.num_output_channels) != (4, 3)
            || side < 2
            || entries < 2
            || levels < 2
        {
            return None;
        }
        let clut = lut.clut_table.to_clut_f32();
        let input = lut.input_table.to_clut_f32();
        let output = lut.output_table.to_clut_f32();
        if clut.len() != side.pow(4) * 3 || input.len() < entries * 4 || output.len() < levels * 3 {
            return None;
        }
        let unit = 1. / (SIDE - 1) as f32;
        let axes = std::array::from_fn(|ink| {
            let table = &input[ink * entries..][..entries];
            std::array::from_fn(|i| curve(i as f32 * unit, table))
        });
        let span = (SIDE - 1) as f32 * (1. / 255.);
        let low = |v: usize| v * (SIDE - 1) / 255;
        let weights: [f32; 256] =
            std::array::from_fn(|v| add_product(-(low(v) as f32), v as f32, span));
        let ends = std::array::from_fn(|v| {
            // Sin peso, el nodo siguiente no cambia el color.
            let high = low(v) + usize::from(weights[v] != 0.);
            [low(v), high.min(SIDE - 1)].map(|n| n as u8)
        });
        let matrix = ColorProfile::new_srgb().rgb_to_xyz_matrix().inverse();
        Some(Self {
            axes,
            clut,
            side,
            output: std::array::from_fn(|i| output[i * levels..][..levels].to_vec()),
            scale: (profile.version() < ProfileVersion::V4_0).then_some(65535. / 65280.),
            matrix: matrix.to_f32().v,
            encode: ENCODE.as_deref()?,
            ends,
            weights,
            rows: std::iter::repeat_with(OnceLock::new)
                .take(SIDE.pow(3))
                .collect(),
        })
    }

    #[inline(always)]
    fn row(&self, [c, m, k]: [usize; 3]) -> &Row {
        let at = (k * SIDE + c) * SIDE + m;
        self.rows[at].get_or_init(|| self.fill(at))
    }
    #[cold]
    fn fill(&self, at: usize) -> Box<Row> {
        let [c, m, k] = [at / SIDE % SIDE, at % SIDE, at / SIDE / SIDE];
        Box::new(std::array::from_fn(|y| {
            let [r, g, b] = self.compute([c, m, y, k]);
            [r, g, b, 0].map(|v| f32::from(v) * (1. / 255.))
        }))
    }

    fn compute(&self, at: [usize; 4]) -> [u8; 3] {
        let [c, m, y, k] = std::array::from_fn(|i| self.axes[i][at[i]]);
        let cube = Hypercube::new(&self.clut, self.side, 3);
        let Ok(cube) = cube else { return [0; 3] };
        let lab = cube.quadlinear_vec3(c, m, y, k).v;
        let mut lab: [f32; 3] = std::array::from_fn(|i| curve(lab[i], &self.output[i]));
        if let Some(scale) = self.scale {
            lab = lab.map(|v| v * scale);
        }
        let xyz = Lab::new(lab[0], lab[1], lab[2]).to_pcs_xyz();
        let [x, y, z] = [xyz.x, xyz.y, xyz.z].map(|v| v * (65535. / 32768.));
        let top = (LEVELS - 1) as f32;
        self.matrix.map(|[a, b, c]| {
            let v = add_product(add_product(x * a, y, b), z, c);
            self.encode[add_product(0.5, v, top).min(top).max(0.) as usize]
        })
    }
}

/// Mezcla cada nodo de la primera mitad con el suyo de la segunda.
#[inline(always)]
fn halve<const N: usize, const HALF: usize>(nodes: &[[f32; 4]; N], t: f32) -> [[f32; 4]; HALF] {
    let mut mixed = [[0.; 4]; HALF];
    let (low, high) = nodes.split_at(HALF);
    for ((out, a), b) in mixed.iter_mut().zip(low).zip(high) {
        for i in 0..4 {
            out[i] = lerp(a[i], b[i], t);
        }
    }
    mixed
}

impl Grid {
    #[inline(always)]
    fn color(&self, ink: [u8; 4]) -> [u8; 3] {
        let weights = ink.map(|v| self.weights[usize::from(v)]);
        let [c, m, y, k] = ink.map(|v| self.ends[usize::from(v)].map(usize::from));
        // Los dieciséis nodos que rodean el color. De más a menos peso en su
        // posición: cian, magenta, amarillo y negro.
        let mut nodes = [[0.; 4]; 16];
        for i in 0..8 {
            let row = self.row([c[i >> 2], m[i >> 1 & 1], k[i & 1]]);
            let first = (i & 6) << 1 | i & 1;
            nodes[first] = row[y[0]];
            nodes[first + 2] = row[y[1]];
        }
        // El orden de las mezclas decide el redondeo.
        let line: [_; 8] = halve(&nodes, weights[0]);
        let face: [_; 4] = halve(&line, weights[1]);
        let edge: [_; 2] = halve(&face, weights[2]);
        let [[r, g, b, _]] = halve(&edge, weights[3]);
        [r, g, b].map(|v| add_product(0.5, v, 255.).clamp(0., 255.) as u8)
    }
}

impl TransformExecutor<u8> for Grid {
    fn transform(&self, src: &[u8], dst: &mut [u8]) -> Result<(), CmsError> {
        let (inks, rest) = src.as_chunks::<4>();
        let (colors, tail) = dst.as_chunks_mut::<3>();
        if !rest.is_empty() || !tail.is_empty() {
            return Err(CmsError::LaneMultipleOfChannels);
        }
        if inks.len() != colors.len() {
            return Err(CmsError::LaneSizeMismatch);
        }
        let mut last = ([0; 4], self.color([0; 4]));
        for (ink, color) in inks.iter().zip(colors) {
            if *ink != last.0 {
                last = (*ink, self.color(*ink));
            }
            *color = last.1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moxcms::{Layout, TransformOptions};

    /// La biblioteca de color construye la tabla entera. Deben coincidir todos
    /// los nodos y los colores intermedios.
    #[test]
    fn matches_the_complete_table() {
        let bytes = include_bytes!("../../../assets/icc/CGATS001Compat-v2-micro.icc");
        check(&ColorProfile::new_from_slice(bytes).unwrap());
    }

    fn check(profile: &ColorProfile) {
        for intent in [
            RenderingIntent::Perceptual,
            RenderingIntent::RelativeColorimetric,
            RenderingIntent::Saturation,
        ] {
            let options = TransformOptions {
                rendering_intent: intent,
                ..Default::default()
            };
            let srgb = ColorProfile::new_srgb();
            let whole = profile.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgb, options);
            let Some(grid) = Grid::new(profile, intent) else {
                continue;
            };
            let whole = whole.unwrap();
            let level = |i: usize| (i * 255 / (SIDE - 1)) as u8;
            let mut inks: Vec<[u8; 4]> = (0..SIDE.pow(4))
                .map(|i| [1, SIDE, SIDE.pow(2), SIDE.pow(3)].map(|n| level(i / n % SIDE)))
                .collect();
            let mut seed = 1u32;
            let random = std::iter::repeat_with(|| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed ^ seed >> 15).to_le_bytes()
            });
            inks.extend(random.take(1 << 17));
            let mut expected = vec![0; inks.len() * 3];
            let mut found = expected.clone();
            whole.transform(inks.as_flattened(), &mut expected).unwrap();
            grid.transform(inks.as_flattened(), &mut found).unwrap();
            let wrong = found
                .chunks(3)
                .zip(expected.chunks(3))
                .position(|(a, b)| a != b);
            assert_eq!(wrong.map(|i| inks[i]), None);
        }
    }
}
