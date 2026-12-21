//! Conversión de una fila de la imagen a sRGB después de Decode.
//! Los límites del perfil son independientes de las dimensiones de salida.
use super::*;
use moxcms::{ColorProfile, DataColorSpace, Layout, Transform8BitExecutor};
use std::sync::Arc;

pub(super) struct Conversion {
    transform: Arc<Transform8BitExecutor>,
    input: Vec<u8>,
    output: Vec<u8>,
    channels: usize,
}
impl Conversion {
    pub fn new(doc: &Document, profile: &Value, width: usize, stats: &mut Stats) -> Result<Self> {
        let obj = doc.object(profile.id()?)?;
        let d = obj.value.dict()?;
        let n = doc.resolve(d.req("N")?)?.uint()?;
        let (space, layout) = match n {
            1 => (DataColorSpace::Gray, Layout::Gray),
            3 => (DataColorSpace::Rgb, Layout::Rgb),
            4 => (DataColorSpace::Cmyk, Layout::Rgba),
            _ => return Err(Error::Unsupported("canales ICC")),
        };
        if let Some(range) = d.opt("Range") {
            let range = doc.resolve(range)?;
            let (pairs, remainder) = range.array()?.as_chunks::<2>();
            if !remainder.is_empty()
                || pairs.len() != n
                || pairs.iter().any(|p| *p != [Value::Num(0.), Value::Num(1.)])
            {
                return Err(Error::Unsupported("rango ICC"));
            }
        }
        let max = doc
            .0
            .options
            .decoded_bytes
            .saturating_sub(stats.bytes_decoded)
            .min(8 << 20) as usize;
        let bytes = filters::decode(
            d,
            &doc.0.bytes[obj.stream.ok_or(Error::Pdf("perfil ICC"))?],
            max,
        )?;
        stats.bytes_decoded += bytes.len() as u64;
        let profile = ColorProfile::new_from_slice(&bytes).map_err(|_| Error::Pdf("perfil ICC"))?;
        if profile.color_space != space {
            return Err(Error::Pdf("canales del perfil ICC"));
        }
        let transform = profile
            .create_transform_8bit(
                layout,
                &ColorProfile::new_srgb(),
                Layout::Rgb,
                Default::default(),
            )
            .map_err(|_| Error::Unsupported("conversión ICC"))?;
        if width * (n + 3) > doc.0.options.surface_bytes {
            return Err(Error::Limit("fila ICC"));
        }
        Ok(Self {
            transform,
            input: Vec::with_capacity(width * n),
            output: vec![0; width * 3],
            channels: n,
        })
    }
    pub fn channels(&self) -> usize {
        self.channels
    }
    pub fn add(&mut self, sample: impl Fn(usize) -> u8) {
        self.input.extend((0..self.channels).map(sample));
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
