//! Transformaciones de color compartidas por pintura y muestras de imagen.
//! Solo las imágenes necesitan reservar espacio para filas.
use super::colors::Intent;
use super::*;
use moxcms::{ColorProfile, DataColorSpace, Layout, Transform8BitExecutor};
use moxcms::{RenderingIntent, TransformOptions};
use std::sync::{Arc, LazyLock, OnceLock};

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

    pub fn cmyk(ink: [f64; 4]) -> Result<[u8; 3]> {
        Self::print()?.single(&ink.map(|v| (v * 255.).round() as u8))
    }

    pub fn load(doc: &Document, profile: &Value, stats: &mut Stats) -> Result<Self> {
        let obj = doc.object(profile.id()?)?;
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
        let max = doc
            .0
            .options
            .decoded_bytes
            .saturating_sub(stats.bytes_decoded)
            .min(8 << 20) as usize;
        let bytes = doc.decode(d, &doc.stream(profile.id()?, &obj, "perfil ICC")?, max)?;
        stats.bytes_decoded += bytes.len() as u64;
        let mut result = Self::parse(&bytes, n)?;
        result.limits = limits;
        Ok(result)
    }

    /// Perfil suelto, como el que puede traer una imagen JPEG 2000.
    pub(super) fn parse(bytes: &[u8], channels: usize) -> Result<Self> {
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

    pub(super) fn row(&self, doc: &Document, width: usize, intent: Intent) -> Result<Conversion> {
        let n = self.channels;
        if width > doc.0.options.surface_bytes / (n + 3) {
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
pub(super) struct Conversion {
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
