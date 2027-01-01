//! Transformaciones de color compartidas por pintura y muestras de imagen.
//! Solo las imágenes necesitan reservar espacio para filas.
use super::{Intent, inks};
use crate::limits;
use crate::native::{Document, Error, Result, Stats};
use centollo_raster::Ink as Color;
use centollo_syntax::{Error as Syntax, Keys, Value};
use moxcms::{ColorProfile, DataColorSpace, Layout, Transform8BitExecutor};
use moxcms::{RenderingIntent, TransformOptions};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// Los perfiles del documento se leen.
pub(in crate::native) const ENABLED: bool = true;

struct Variants {
    profile: ColorProfile,
    layout: Layout,
    other: [OnceLock<Option<Arc<Transform8BitExecutor>>>; 3],
}

pub(in crate::native) struct Profile {
    transform: Arc<Transform8BitExecutor>,
    variants: Option<Box<Variants>>,
    channels: usize,
    limits: [[u8; 2]; 4],
}

/// Perfiles leídos de un documento, del más reciente al más antiguo. Casi
/// todas las imágenes y los colores de un documento comparten uno o dos.
#[derive(Default)]
pub(in crate::native) struct Profiles(Mutex<Vec<Saved>>);

struct Saved {
    id: centollo_syntax::Id,
    source: Source,
    profile: Arc<Profile>,
    _charge: Option<crate::native::budget::Reservation>,
}

/// Datos de los que sale un perfil. Muchos generadores repiten el mismo en
/// un objeto distinto para cada imagen.
struct Source {
    range: std::ops::Range<usize>,
    coding: [Option<Value>; 3],
    channels: usize,
    limits: [[u8; 2]; 4],
}
impl Source {
    fn same(&self, other: &Self, bytes: &[u8]) -> bool {
        self.channels == other.channels
            && self.limits == other.limits
            && self.coding == other.coding
            && self.range.len() == other.range.len()
            && bytes[self.range.clone()] == bytes[other.range.clone()]
    }
}

impl Profile {
    // Con DeviceCMYK no hay perfil de entrada. Usamos el mismo perfil de
    // impresión en todas las plataformas y lo construimos una sola vez.
    pub fn print() -> Result<&'static Self> {
        static PRINT: LazyLock<Option<Profile>> = LazyLock::new(|| {
            let profile = ColorProfile::new_from_slice(include_bytes!(
                "../../../assets/icc/CGATS001Compat-v2-micro.icc"
            ))
            .ok()?;
            Profile::new(profile, Layout::Rgba, 4).ok()
        });
        PRINT.as_ref().ok_or(Error::Unsupported("perfil CMYK"))
    }

    fn quantized(ink: [f64; 4]) -> [u8; 4] {
        ink.map(|v| (v * 255.).round() as u8)
    }
    /// Muestras de las que depende por completo el color de unas tintas. Nada si
    /// no es así.
    pub fn samples(ink: [f64; 4]) -> Option<[u8; 4]> {
        Some(Self::quantized(ink))
    }
    /// Color de unas tintas de dispositivo, para pintar con él.
    pub fn device(ink: [f64; 4]) -> Result<Color> {
        Ok(Self::cmyk(ink)?.map(f32::from))
    }
    /// Color de unas tintas de dispositivo que ya vienen en bytes.
    pub fn bytes(ink: &[u8]) -> Result<[u8; 3]> {
        Self::print()?.single(ink)
    }
    /// La conversión de las filas de una imagen en `DeviceCMYK`. Nada si no hace
    /// falta ninguna.
    pub fn print_row(doc: &Document, width: usize, intent: Intent) -> Result<Option<Conversion>> {
        Self::print()?.row(doc, width, intent).map(Some)
    }
    pub fn cmyk(ink: [f64; 4]) -> Result<[u8; 3]> {
        let values = Self::quantized(ink);
        let (axis, value) = match values {
            [0, 0, 0, k] => (3, k),
            [c, 0, 0, 0] => (0, c),
            [0, m, 0, 0] => (1, m),
            [0, 0, y, 0] => (2, y),
            _ => return Self::print()?.single(&values),
        };
        const TABLE: &[u8; 4 * 256 * 3] =
            include_bytes!(concat!(env!("OUT_DIR"), "/single-inks.rgb"));
        Ok(TABLE.as_chunks::<3>().0[256 * axis + usize::from(value)])
    }

    pub fn load(doc: &Document, profile: &Value, stats: &mut Stats) -> Result<Arc<Self>> {
        const SAVED: usize = 8;
        let id = profile.id()?;
        // Quien pida el mismo perfil desde otro hilo espera a que esté.
        let mut saved = doc
            .inner
            .profiles
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(i) = saved.iter().position(|s| s.id == id) {
            saved[..=i].rotate_right(1);
            return Ok(saved[0].profile.clone());
        }
        let obj = doc.object(id)?;
        let d = obj.value.dict()?;
        let n = doc.resolve(d.req("N")?)?.uint()?;
        if !matches!(n, 1 | 3 | 4) {
            return Err(Error::Unsupported("canales ICC"));
        }
        let mut limits = [[0, 255]; 4];
        if let Some(range) = d.opt("Range") {
            let range = doc.resolve(range)?;
            let (pairs, remainder) = range.array()?.as_chunks::<2>();
            if !remainder.is_empty() || pairs.len() != n {
                return Err(Error::Pdf("rango ICC"));
            }
            for (dest, [lo, hi]) in limits.iter_mut().zip(pairs) {
                let (lo, hi) = (lo.number()?, hi.number()?);
                if !lo.is_finite() || !hi.is_finite() || lo > hi || hi < 0. || lo > 1. {
                    return Err(Error::Unsupported("rango ICC"));
                }
                // Los perfiles Gray/RGB/CMYK de ocho bits solo representan
                // el dominio unitario, aunque Range sea más amplio.
                *dest = [lo, hi].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
            }
        }
        let source = Source {
            range: obj.stream.clone().ok_or(Error::Pdf("perfil ICC"))?,
            coding: ["Filter", "DecodeParms", "DP"].map(|key| d.opt(key).cloned()),
            channels: n,
            limits,
        };
        let twin = saved
            .iter()
            .filter(|_| doc.access().is_none())
            .find(|s| s.source.same(&source, doc.bytes()))
            .map(|s| s.profile.clone());
        let profile = match twin {
            Some(profile) => profile,
            None => {
                let max = doc
                    .options()
                    .decoded_bytes
                    .saturating_sub(stats.bytes_decoded)
                    .min(limits::PROFILE) as usize;
                let bytes = doc.decode(d, &doc.stream(id, &obj, "perfil ICC")?, max)?;
                stats.bytes_decoded += bytes.len() as u64;
                let mut result = Self::parse(&bytes, n)?;
                result.limits = limits;
                Arc::new(result)
            }
        };
        // Las tablas de un perfil CMYK ocupan unos pocos MB.
        let cost = if n == 4 {
            limits::CMYK_TABLES
        } else {
            limits::PROFILE_TABLES
        };
        if let Ok(charge) = doc.reserve(cost) {
            saved.truncate(SAVED - 1);
            saved.insert(
                0,
                Saved {
                    id,
                    source,
                    profile: profile.clone(),
                    _charge: charge,
                },
            );
        }
        Ok(profile)
    }

    /// Perfil suelto, como el que puede traer una imagen JPEG 2000.
    pub(in crate::native) fn parse(bytes: &[u8], channels: usize) -> Result<Self> {
        let (space, layout) = match channels {
            1 => (DataColorSpace::Gray, Layout::Gray),
            3 => (DataColorSpace::Rgb, Layout::Rgb),
            4 => (DataColorSpace::Cmyk, Layout::Rgba),
            _ => return Err(Error::Unsupported("canales ICC")),
        };
        let profile = ColorProfile::new_from_slice(bytes).map_err(|_| Error::Pdf("perfil ICC"))?;
        if profile.color_space != space {
            return Err(Error::Pdf("canales del perfil ICC"));
        }
        Self::new(profile, layout, channels)
    }

    fn new(profile: ColorProfile, layout: Layout, channels: usize) -> Result<Self> {
        let transform = Self::create(&profile, layout, Intent::Relative)
            .ok_or(Error::Unsupported("conversión ICC"))?;
        let variants = (profile.lut_a_to_b_colorimetric.is_some()
            || profile.lut_a_to_b_saturation.is_some())
        .then(|| {
            Box::new(Variants {
                profile,
                layout,
                other: Default::default(),
            })
        });
        Ok(Self {
            transform,
            variants,
            channels,
            limits: [[0, 255]; 4],
        })
    }

    fn create(
        profile: &ColorProfile,
        layout: Layout,
        intent: Intent,
    ) -> Option<Arc<Transform8BitExecutor>> {
        let rendering_intent = match intent {
            Intent::Absolute if profile.lut_a_to_b_colorimetric.is_some() => {
                RenderingIntent::AbsoluteColorimetric
            }
            Intent::Saturation if profile.lut_a_to_b_saturation.is_some() => {
                RenderingIntent::Saturation
            }
            Intent::Perceptual => RenderingIntent::Perceptual,
            _ if profile.lut_a_to_b_colorimetric.is_some() => RenderingIntent::RelativeColorimetric,
            _ => RenderingIntent::Perceptual,
        };
        if let Some(grid) = inks::Grid::new(profile, rendering_intent) {
            return Some(Arc::new(grid));
        }
        profile
            .create_transform_8bit(
                layout,
                &ColorProfile::new_srgb(),
                Layout::Rgb,
                TransformOptions {
                    rendering_intent,
                    ..Default::default()
                },
            )
            .ok()
    }
    fn transform(&self, intent: Intent) -> &Arc<Transform8BitExecutor> {
        let Some(v) = &self.variants else {
            return &self.transform;
        };
        let index = match intent {
            Intent::Relative => return &self.transform,
            Intent::Perceptual => 0,
            Intent::Absolute => 1,
            Intent::Saturation => 2,
        };
        v.other[index]
            .get_or_init(|| Self::create(&v.profile, v.layout, intent))
            .as_ref()
            .unwrap_or(&self.transform)
    }
    pub fn single(&self, input: &[u8]) -> Result<[u8; 3]> {
        self.color(input, Intent::Relative)
    }
    pub(in crate::native) fn color(&self, input: &[u8], intent: Intent) -> Result<[u8; 3]> {
        if input.len() != self.channels {
            return Err(Error::Pdf("componentes ICC"));
        }
        let mut clipped = [0; 4];
        for (i, &sample) in input.iter().enumerate() {
            let [lo, hi] = self.limits[i];
            clipped[i] = sample.clamp(lo, hi);
        }
        let input = &clipped[..self.channels];
        let mut output = [0; 3];
        self.transform(intent)
            .transform(input, &mut output)
            .map_err(|_| Error::Render)?;
        Ok(output)
    }
    pub fn channels(&self) -> usize {
        self.channels
    }
    /// Entrada Range del perfil, limitada a lo que admite.
    pub fn range(&self, channel: usize) -> [f64; 2] {
        self.limits[channel].map(|v| f64::from(v) / 255.)
    }

    pub(in crate::native) fn row(
        &self,
        doc: &Document,
        width: usize,
        intent: Intent,
    ) -> Result<Conversion> {
        let n = self.channels;
        if width > doc.options().surface_bytes / (n + 3) {
            return Err(Error::Limit("fila ICC"));
        }
        Ok(Conversion {
            transform: self.transform(intent).clone(),
            input: Vec::new(),
            output: vec![0; width * 3],
            channels: n,
            limits: self.limits,
        })
    }
}

#[derive(Clone)]
pub(in crate::native) struct Conversion {
    transform: Arc<Transform8BitExecutor>,
    input: Vec<u8>,
    output: Vec<u8>,
    channels: usize,
    limits: [[u8; 2]; 4],
}

impl Conversion {
    /// Convierte una fila de muestras y conserva la opacidad de los píxeles.
    pub fn convert(&mut self, values: &[u8], row: &mut [[u8; 4]]) -> centollo_syntax::Result<()> {
        let mut source = values;
        if self.limits[..self.channels] != [[0, 255]; 4][..self.channels] {
            self.input.clear();
            for sample in values.chunks_exact(self.channels) {
                let sample = sample.iter().zip(&self.limits);
                self.input
                    .extend(sample.map(|(&v, &[lo, hi])| v.clamp(lo, hi)));
            }
            source = &self.input;
        } else if self.channels == 4 && row.len() >= 128 && values.len() == row.len() * 4 {
            // En documentos CMYK con zonas de tinta plana, transformar una
            // sola vez cada tramo constante. Muestrear primero para dejar
            // las fotografías en el recorrido continuo del perfil.
            let (ink, _) = values.as_chunks::<4>();
            let repeated = ink
                .windows(2)
                .step_by(ink.len() / 32)
                .filter(|p| p[0] == p[1])
                .take(8)
                .count();
            if repeated == 8 {
                self.input.clear();
                self.input.reserve_exact(values.len());
                for run in ink.chunk_by(|a, b| a == b) {
                    self.input.extend_from_slice(&run[0]);
                }
                let output = &mut self.output[..self.input.len() / 4 * 3];
                self.transform
                    .transform(&self.input, output)
                    .map_err(|_| Syntax::Unsupported("transformación ICC"))?;
                let mut dst = row;
                for (run, rgb) in ink.chunk_by(|a, b| a == b).zip(output.as_chunks::<3>().0) {
                    let (part, rest) = dst.split_at_mut(run.len());
                    for pixel in part {
                        [pixel[0], pixel[1], pixel[2]] = *rgb;
                    }
                    dst = rest;
                }
                return Ok(());
            }
        }
        self.transform
            .transform(source, &mut self.output)
            .map_err(|_| Syntax::Unsupported("transformación ICC"))?;
        for (pixel, color) in row.iter_mut().zip(self.output.as_chunks::<3>().0) {
            [pixel[0], pixel[1], pixel[2]] = *color;
        }
        Ok(())
    }
}

/// Solo se conserva la respuesta de la tinta negra. Un destino opcional,
/// ausente o ilegible deja disponible la simulación habitual de DeviceCMYK.
pub(in crate::native) fn print_black(
    doc: &Document,
    stats: &mut Stats,
) -> Option<Box<[[u8; 3]; 256]>> {
    let root = doc.object(doc.index().root).ok()?;
    let intents = doc
        .resolve(root.value.dict().ok()?.opt("OutputIntents")?)
        .ok()?;
    for item in intents.array().ok()?.iter().take(16) {
        let intent = doc.resolve(item).ok()?;
        let d = intent.dict().ok()?;
        if d.opt("S").and_then(|v| v.name().ok()) != Some(b"GTS_PDFX") {
            continue;
        }
        let profile = Profile::load(doc, d.opt("DestOutputProfile")?, stats).ok()?;
        if profile.channels() != 4 {
            return None;
        }
        let mut curve = Box::new([[255; 3]; 256]);
        for (k, rgb) in curve.iter_mut().enumerate().skip(1) {
            *rgb = profile.single(&[0, 0, 0, k as u8]).ok()?;
        }
        return Some(curve);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_inks_match_the_print_profile() {
        let profile = Profile::print().unwrap();
        let check = |values: [u8; 4]| {
            let ink = values.map(|v| f64::from(v) / 255.);
            assert_eq!(
                Profile::cmyk(ink).unwrap(),
                profile.single(&values).unwrap(),
                "{values:?}"
            );
        };
        for axis in 0..4 {
            for n in 0..=255 {
                let mut values = [0; 4];
                values[axis] = n;
                check(values);
            }
        }
        check([32, 0, 0, 255]);
        check([255, 23, 100, 17]);
    }

    #[test]
    fn cmyk_runs_match_direct_transforms_and_preserve_alpha() {
        let profile = Profile::print().unwrap();
        let width = 521;
        let mut conversion = Conversion {
            transform: profile.transform(Intent::Relative).clone(),
            input: Vec::new(),
            output: vec![0; width * 3],
            channels: 4,
            limits: [[0, 255]; 4],
        };
        for length in [width, 8, 1, 23] {
            let input: Vec<_> = (0..width)
                .map(|i| {
                    let v = i / length;
                    [v as u8, (v * 17) as u8, (v * 23) as u8, (v * 37) as u8]
                })
                .collect();
            let mut reference = vec![0u8; width * 3];
            conversion
                .transform
                .transform(input.as_flattened(), &mut reference)
                .unwrap();
            let mut out: Vec<_> = (0..width).map(|i| [0, 0, 0, i as u8]).collect();
            conversion.convert(input.as_flattened(), &mut out).unwrap();
            for (i, pixel) in out.iter().enumerate() {
                assert_eq!(pixel[..3], reference[i * 3..i * 3 + 3]);
                assert_eq!(pixel[3], i as u8);
            }
        }
    }
}
