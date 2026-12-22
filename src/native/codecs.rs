use super::{Document, Error, Result};
use centollo_syntax::{Dict, Keys, Value};

pub(super) fn expand(
    doc: &Document,
    d: &Dict,
    source: &[u8],
    [w, h, channels, bits]: [usize; 4],
    len: usize,
    stats: &mut super::Stats,
    stop: &super::Cancel,
) -> Result<Option<Vec<u8>>> {
    let key = match d.opt("Filter") {
        Some(Value::Array(a)) if !a.is_empty() => a.last().unwrap().name()?,
        Some(Value::Name(n)) => n,
        _ => return Ok(None),
    };
    if !matches!(
        key,
        b"DCTDecode" | b"DCT" | b"JPXDecode" | b"CCITTFaxDecode" | b"CCF" | b"JBIG2Decode"
    ) {
        return Ok(None);
    }
    let limit = doc.0.options.surface_bytes;
    if len > limit {
        return Err(Error::Limit("códec de imagen"));
    }
    if d.opt("F").is_some() {
        return Err(Error::Unsupported("flujo externo"));
    }
    let mut params = d
        .opt("DecodeParms")
        .or_else(|| d.opt("DP"))
        .unwrap_or(&Value::Null);
    let prefix;
    let mut source = source;
    if let Some(Value::Array(chain)) = d.opt("Filter") {
        if chain.len() > 16 {
            return Err(Error::Limit("filtros"));
        }
        let mut filters = Dict::new();
        if let Value::Array(values) = params {
            if values.len() != chain.len() {
                return Err(Error::Pdf("DecodeParms"));
            }
            let (last, prior) = values.split_last().ok_or(Error::Pdf("DecodeParms"))?;
            params = last;
            filters.insert(b"DecodeParms".to_vec(), Value::Array(prior.to_vec()));
        } else if chain.len() > 1 && *params != Value::Null {
            return Err(Error::Pdf("DecodeParms"));
        }
        if chain.len() > 1 {
            filters.insert(
                b"Filter".to_vec(),
                Value::Array(chain[..chain.len() - 1].to_vec()),
            );
            let remaining = doc
                .0
                .options
                .decoded_bytes
                .saturating_sub(stats.bytes_decoded);
            let budget = (limit - len).min(usize::try_from(remaining).unwrap_or(usize::MAX));
            prefix = super::filters::decode(&filters, source, budget)?;
            stats.bytes_decoded += prefix.len() as u64;
            source = &prefix;
        }
    }
    let empty = Dict::new();
    let p = if *params == Value::Null {
        &empty
    } else {
        params.dict()?
    };
    let _ = p;
    if stop() {
        return Err(Error::Cancelled);
    }
    let output = match key {
        #[cfg(feature = "jpeg")]
        b"DCTDecode" | b"DCT" => {
            use zune_jpeg::{
                JpegDecoder,
                zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
            };
            let cs = match (channels, bits) {
                (1, 8) => ColorSpace::Luma,
                (3, 8) => ColorSpace::RGB,
                // Conservar los cuatro canales. La inversión de muestras corresponde
                // al Decode de la imagen, antes de la conversión del perfil de color.
                (4, 8) => ColorSpace::CMYK,
                _ => return Err(Error::Unsupported("color JPEG")),
            };
            if p.opt("ColorTransform").is_some() {
                return Err(Error::Unsupported("JPEG ColorTransform"));
            }
            let options = DecoderOptions::default()
                .set_max_width(w)
                .set_max_height(h)
                .jpeg_set_out_colorspace(cs);
            let mut decoder = JpegDecoder::new_with_options(ZCursor::new(source), options);
            decoder
                .decode_headers()
                .map_err(|_| Error::Pdf("cabecera JPEG"))?;
            let info = decoder.info().ok_or(Error::Pdf("JPEG"))?;
            if (info.width as usize, info.height as usize) != (w, h) {
                return Err(Error::Pdf("dimensiones JPEG"));
            }
            if stop() {
                return Err(Error::Cancelled);
            }
            decoder.decode().map_err(|_| Error::Pdf("JPEG"))?
        }
        #[cfg(feature = "jpeg2000")]
        b"JPXDecode" => {
            use hayro_jpeg2000::{DecoderContext, Image};
            let check = stop.clone();
            let settings = hayro_jpeg2000::DecodeSettings {
                cancel: Some(hayro_jpeg2000::CancelHandle::new(move || check())),
                ..Default::default()
            };
            let image = Image::new(source, &settings).map_err(|_| Error::Pdf("JPEG 2000"))?;
            if image.width() as usize != w || image.height() as usize != h {
                return Err(Error::Pdf("dimensiones JPEG 2000"));
            }
            if image.has_alpha()
                || image.color_space().num_channels() as usize != channels
                || bits != 8
                || image.original_bit_depth() != 8
            {
                return Err(Error::Unsupported("componentes JPEG 2000"));
            }
            let mut context = DecoderContext::default();
            context.set_workers(stats.max_workers);
            image
                .decode(&mut context)
                .map_err(|_| Error::Pdf("JPEG 2000"))?
                .data_u8()
                .map_err(|_| Error::Cancelled)?
        }
        #[cfg(feature = "jbig2")]
        b"JBIG2Decode" if bits == 1 && channels == 1 => {
            use hayro_jbig2::{DecodeSettings, Globals, Page};
            let check = stop.clone();
            let settings = DecodeSettings {
                cancel: Some(hayro_jbig2::CancelHandle::new(move || check())),
                memory_limit: Some(limit),
                ..Default::default()
            };
            let globals = if let Some(g) = p.opt("JBIG2Globals") {
                let obj = doc.object(g.id()?)?;
                let data = super::filters::decode(
                    obj.value.dict()?,
                    &doc.stream(g.id()?, &obj, "JBIG2Globals")?,
                    limit,
                )?;
                Some(Globals::new(&data, &settings).map_err(|_| Error::Pdf("JBIG2Globals"))?)
            } else {
                None
            };
            let page = Page::new_embedded(source, globals.as_ref(), &settings)
                .map_err(|_| Error::Pdf("JBIG2"))?;
            if page.width() as usize != w || page.height() as usize != h {
                return Err(Error::Pdf("dimensiones JBIG2"));
            }
            page.decode()
                .map_err(|_| Error::Pdf("JBIG2"))?
                .data_u8()
                .map_err(|_| Error::Cancelled)?
        }
        #[cfg(feature = "ccitt")]
        b"CCITTFaxDecode" | b"CCF" if bits == 1 && channels == 1 => {
            fax(source, p, w, h, stop.clone())?
        }
        _ => return Err(Error::Unsupported("códec de imagen")),
    };
    if stop() {
        return Err(Error::Cancelled);
    }
    if output.len() != len {
        return Err(Error::Pdf("muestras de imagen"));
    }
    Ok(Some(output))
}
#[cfg(feature = "ccitt")]
fn fax(bytes: &[u8], p: &Dict, w: usize, h: usize, stop: super::Cancel) -> Result<Vec<u8>> {
    use hayro_ccitt::{DecodeSettings, Decoder, EncodingMode::*};
    struct Rows {
        width: usize,
        limit: usize,
        white: u8,
        pixels: Vec<u8>,
    }
    impl Decoder for Rows {
        fn push_row(&mut self, changes: &[u32]) {
            let start = self.pixels.len();
            if start >= self.limit {
                return;
            }
            let mut v = self.white;
            for &x in changes {
                self.pixels.resize(start + (x as usize).min(self.width), v);
                v = !v
            }
            self.pixels.resize(start + self.width, v)
        }
    }
    let flag = |name: &str, default: bool| match p.opt(name) {
        Some(Value::Bool(b)) => Ok(*b),
        None => Ok(default),
        _ => Err(Error::Pdf("opción CCITT")),
    };
    let k = p.opt("K").map(Value::number).transpose()?.unwrap_or(0.);
    if p.opt("Columns")
        .map(Value::uint)
        .transpose()?
        .unwrap_or(1728)
        != w
    {
        return Err(Error::Pdf("columnas CCITT"));
    }
    let config = DecodeSettings {
        columns: w as u32,
        rows: h as u32,
        end_of_block: flag("EndOfBlock", true)?,
        end_of_line: flag("EndOfLine", false)?,
        rows_are_byte_aligned: flag("EncodedByteAlign", false)?,
        encoding: if k < 0. {
            Group4
        } else if k > 0. {
            Group3_2D
        } else {
            Group3_1D
        },
        strict: true,
        cancel: Some(hayro_ccitt::CancelHandle::new(move || stop())),
    };
    let mut rows = Rows {
        width: w,
        limit: w * h,
        white: if flag("BlackIs1", false)? { 0 } else { 255 },
        pixels: Vec::new(),
    };
    hayro_ccitt::decode(bytes, &mut rows, &config).map_err(|_| Error::Pdf("CCITT"))?;
    Ok(rows.pixels)
}
