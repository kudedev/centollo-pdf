//! Transformaciones de color compartidas por pintura y muestras de imagen.
//! Solo las imágenes necesitan reservar espacio para filas.
use super::*;
use moxcms::{ColorProfile, DataColorSpace, Layout, Transform8BitExecutor};
use std::sync::{Arc, LazyLock};

pub(in crate::native) struct Profile {
    transform: Arc<Transform8BitExecutor>,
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
        let (space, layout) = match n {
            1 => (DataColorSpace::Gray, Layout::Gray),
            3 => (DataColorSpace::Rgb, Layout::Rgb),
            4 => (DataColorSpace::Cmyk, Layout::Rgba),
            _ => return Err(Error::Unsupported("canales ICC")),
        };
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
        let bytes = filters::decode(d, &doc.stream(profile.id()?, &obj, "perfil ICC")?, max)?;
        stats.bytes_decoded += bytes.len() as u64;
        let profile = ColorProfile::new_from_slice(&bytes).map_err(|_| Error::Pdf("perfil ICC"))?;
        if profile.color_space != space {
            return Err(Error::Pdf("canales del perfil ICC"));
        }
        let mut result = Self::new(profile, layout, n)?;
        result.limits = limits;
        Ok(result)
    }

    fn new(profile: ColorProfile, layout: Layout, channels: usize) -> Result<Self> {
        let transform = profile
            .create_transform_8bit(
                layout,
                &ColorProfile::new_srgb(),
                Layout::Rgb,
                Default::default(),
            )
            .map_err(|_| Error::Unsupported("conversión ICC"))?;
        Ok(Self {
            transform,
            channels,
            limits: [[0, 255]; 4],
        })
    }

    pub fn single(&self, input: &[u8]) -> Result<[u8; 3]> {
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
        self.transform
            .transform(input, &mut output)
            .map_err(|_| Error::Render)?;
        Ok(output)
    }
    pub fn channels(&self) -> usize {
        self.channels
    }

    pub(super) fn row(&self, doc: &Document, width: usize) -> Result<Conversion> {
        let n = self.channels;
        if width > doc.0.options.surface_bytes / (n + 3) {
            return Err(Error::Limit("fila ICC"));
        }
        Ok(Conversion {
            transform: self.transform.clone(),
            input: Vec::with_capacity(width * n),
            output: vec![0; width * 3],
            channels: n,
            limits: self.limits,
        })
    }
}

pub(super) struct Conversion {
    transform: Arc<Transform8BitExecutor>,
    input: Vec<u8>,
    output: Vec<u8>,
    channels: usize,
    limits: [[u8; 2]; 4],
}

impl Conversion {
    pub fn add(&mut self, sample: impl Fn(usize) -> u8) {
        self.input.extend((0..self.channels).map(|i| {
            let [lo, hi] = self.limits[i];
            sample(i).clamp(lo, hi)
        }));
    }
    pub fn finish(&mut self, row: &mut [[u8; 4]]) -> centollo_syntax::Result<()> {
        self.transform
            .transform(&self.input, &mut self.output)
            .map_err(|_| Syntax::Unsupported("transformación ICC"))?;
        for (pixel, color) in row.iter_mut().zip(self.output.as_chunks::<3>().0) {
            pixel[..3].copy_from_slice(color);
        }
        self.input.clear();
        Ok(())
    }
}
