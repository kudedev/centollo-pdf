use super::{Document, Error, Result};
use centollo_syntax::{Dict, Keys, Value};
use std::borrow::Cow;
#[cfg(feature = "jpeg")]
mod entropy;
#[cfg(feature = "jpeg")]
mod stripes;

/// Filtro que entrega las muestras, el último de la cadena.
pub(super) fn last(d: &Dict) -> Option<&[u8]> {
    match d.opt("Filter")? {
        Value::Array(a) => a.last()?.name().ok(),
        v => v.name().ok(),
    }
}

/// Datos que recibe el códec, tras los filtros anteriores, y sus parámetros.
fn encoded<'a>(
    doc: &Document,
    d: &'a Dict,
    source: &'a [u8],
    limit: usize,
    stats: &mut super::Stats,
) -> Result<(Cow<'a, [u8]>, &'a Value)> {
    if d.opt("F").is_some() {
        return Err(Error::Unsupported("flujo externo"));
    }
    let params = d
        .opt("DecodeParms")
        .or_else(|| d.opt("DP"))
        .unwrap_or(&Value::Null);
    let Some(Value::Array(chain)) = d.opt("Filter") else {
        return Ok((source.into(), params));
    };
    if chain.len() > 16 {
        return Err(Error::Limit("filtros"));
    }
    let mut filters = Dict::new();
    let mut own = params;
    if let Value::Array(values) = params {
        if values.len() != chain.len() {
            return Err(Error::Pdf("DecodeParms"));
        }
        let (last, prior) = values.split_last().ok_or(Error::Pdf("DecodeParms"))?;
        own = last;
        filters.insert(b"DecodeParms".to_vec(), Value::Array(prior.to_vec()));
    } else if chain.len() > 1 && *params != Value::Null {
        return Err(Error::Pdf("DecodeParms"));
    }
    if chain.len() < 2 {
        return Ok((source.into(), own));
    }
    let prior = chain[..chain.len() - 1].to_vec();
    filters.insert(b"Filter".to_vec(), Value::Array(prior));
    let remaining = doc
        .0
        .options
        .decoded_bytes
        .saturating_sub(stats.bytes_decoded);
    let budget = limit.min(usize::try_from(remaining).unwrap_or(usize::MAX));
    let prefix = doc.decode(&filters, source, budget)?;
    stats.bytes_decoded += prefix.len() as u64;
    Ok((prefix.into(), own))
}

/// Imagen JPEG 2000. Sus datos describen el color y pueden traer opacidad.
#[cfg(feature = "jpeg2000")]
pub(super) struct Jpx {
    pub size: [usize; 2],
    pub samples: Vec<u8>,
    pub alpha: Option<JpxAlpha>,
    pub channels: usize,
    pub depth: usize,
    #[cfg_attr(not(feature = "icc"), allow(dead_code))]
    pub profile: Option<Vec<u8>>,
}

#[cfg(feature = "jpeg2000")]
pub(super) struct JpxAlpha {
    pub samples: Vec<u8>,
    pub premultiplied: bool,
}

/// `wanted` son los componentes del ColorSpace de la imagen, que tiene
/// prioridad sobre el de los datos (ISO 32000-2, 7.4.9).
#[cfg(feature = "jpeg2000")]
pub(super) fn jpx(
    doc: &Document,
    d: &Dict,
    source: &[u8],
    [w, h, tw, th]: [usize; 4],
    (wanted, indexed): (Option<usize>, bool),
    stats: &mut super::Stats,
    stop: &super::Cancel,
) -> Result<Jpx> {
    use centollo_jpeg2000::{CancelHandle, ColorSpace, DecodeSettings, DecoderContext, Image};
    let limit = doc.0.options.surface_bytes;
    let (source, _) = encoded(doc, d, source, limit, stats)?;
    let check = stop.clone();
    let settings = DecodeSettings {
        cancel: Some(CancelHandle::new(move || check())),
        resolve_palette_indices: !indexed,
        ..Default::default()
    };
    let image = Image::new(&source, &settings).map_err(|_| Error::Pdf("JPEG 2000"))?;
    if image.width() as usize != w || image.height() as usize != h {
        return Err(Error::Pdf("dimensiones JPEG 2000"));
    }
    let own = image.color_space().num_channels() as usize;
    let total = own + usize::from(image.has_alpha());
    // Validar primero la cabecera a escala completa. Si la superficie
    // no cabe, pedir al códec un nivel de resolución ya presente en JPX.
    // El nivel disponible puede seguir siendo mayor que el solicitado.
    let full = w.checked_mul(h).and_then(|n| n.checked_mul(total));
    let image = if full.is_none_or(|n| n > limit)
        && tw > 0
        && th > 0
        && tw <= w / 2
        && th <= h / 2
        && !indexed
    {
        let settings = DecodeSettings {
            target_resolution: Some((tw as u32, th as u32)),
            ..settings
        };
        let smaller = Image::new(&source, &settings).map_err(|_| Error::Pdf("JPEG 2000"))?;
        if smaller.width() as usize > w
            || smaller.height() as usize > h
            || smaller.width() == 0
            || smaller.height() == 0
            || smaller.color_space().num_channels() as usize != own
            || smaller.has_alpha() != image.has_alpha()
        {
            return Err(Error::Pdf("dimensiones JPEG 2000"));
        }
        smaller
    } else {
        image
    };
    let size = [image.width() as usize, image.height() as usize];
    let len = size[0]
        .checked_mul(size[1])
        .and_then(|n| n.checked_mul(total));
    let len = len
        .filter(|n| *n <= limit)
        .ok_or(Error::Limit("códec de imagen"))?;
    if len as u64
        > doc
            .0
            .options
            .decoded_bytes
            .saturating_sub(stats.bytes_decoded)
    {
        return Err(Error::Limit("imagen decodificada"));
    }
    // Un canal de más es la opacidad.
    let channels = wanted.unwrap_or(own);
    if channels == 0 || total < channels || total > channels + 1 {
        return Err(Error::Pdf("componentes JPEG 2000"));
    }
    let mut context = DecoderContext::default();
    context.set_workers(stats.max_workers);
    let decoded = image.decode(&mut context);
    if stop() {
        return Err(Error::Cancelled);
    }
    let decoded = decoded.map_err(|_| Error::Pdf("JPEG 2000"))?;
    if decoded.components().len() != total
        || decoded
            .components()
            .iter()
            .any(|c| c.samples().len() != len / total)
    {
        return Err(Error::Pdf("muestras de imagen"));
    }
    // Conservar la opacidad en su propio plano sin intercalarla para retirarla después.
    let (samples, alpha) = if total > channels {
        let mode = d
            .opt("SMaskInData")
            .map(Value::uint)
            .transpose()?
            .unwrap_or(0);
        let colors = decoded
            .data_u8_without_last()
            .map_err(|_| Error::Cancelled)?;
        let alpha = if mode == 0 {
            None
        } else {
            Some(JpxAlpha {
                samples: decoded.last_u8().map_err(|_| Error::Cancelled)?,
                premultiplied: mode == 2,
            })
        };
        (colors, alpha)
    } else {
        (decoded.data_u8().map_err(|_| Error::Cancelled)?, None)
    };
    Ok(Jpx {
        size,
        samples,
        alpha,
        channels,
        depth: image.original_bit_depth() as usize,
        profile: match image.color_space() {
            ColorSpace::Icc { profile, .. } => Some(profile.clone()),
            _ => None,
        },
    })
}

/// Entrega franjas de un JPEG secuencial directamente al reductor. Si la
/// sesión no se puede completar, el llamante descarta las filas provisionales
/// y utiliza el decodificador de imagen completa con su tolerancia habitual.
#[cfg(feature = "jpeg")]
pub(super) fn jpeg_rows(
    source: &[u8],
    [w, h, channels]: [usize; 3],
    workers: usize,
    stop: &super::Cancel,
    mut accept: impl FnMut(&[u8]) -> Result<()>,
) -> Result<bool> {
    use zune_jpeg::{
        JpegDecoder, ScanlineReadStatus, ScanlineStatus,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };
    let cs = match channels {
        1 => ColorSpace::Luma,
        3 => ColorSpace::RGB,
        _ => return Ok(false),
    };
    if workers > 1
        && let Some(stripes) = stripes::Stripes::new(source, [w, h], cs, workers)
    {
        // Si ya ha entregado filas, no se puede volver a empezar aquí.
        let mut started = false;
        let done = stripes.run(workers, stop, |rows| {
            started = true;
            accept(&rows)?;
            Ok(rows)
        })?;
        if done || started {
            return Ok(done);
        }
    }
    let options = DecoderOptions::default()
        .set_max_width(w)
        .set_max_height(h)
        .jpeg_set_out_colorspace(cs);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(source), options);
    let check = stop.clone();
    decoder.set_cancel(move || check());
    if decoder.decode_headers().is_err()
        || !decoder.info().is_some_and(|info| {
            info.sof.is_sequential_dct()
                && (usize::from(info.width), usize::from(info.height)) == (w, h)
        })
    {
        return Ok(false);
    }
    let stride = w * channels;
    let mut scan = decoder.scanline_output();
    if !matches!(scan.start(), Ok(ScanlineStatus::Ready)) || scan.output_row_bytes() != Some(stride)
    {
        return Ok(false);
    }
    // Varias filas de MCU por franja para repartir la conversión de color
    // entre hilos sin volver a copiar las muestras.
    let rows = ((2 << 20) / stride / 16 * 16).max(16).min(h);
    let mut block = vec![0; rows * stride];
    let mut next = 0;
    while next < h {
        let count = rows.min(h - next);
        let mut filled = 0;
        while filled < count {
            if stop() {
                return Err(Error::Cancelled);
            }
            let dst = &mut block[filled * stride..count * stride];
            match scan.read_scanlines(dst, stride) {
                Ok(ScanlineReadStatus::RowsProcessed { rows }) if rows > 0 => filled += rows,
                _ => return Ok(false),
            }
        }
        accept(&block[..count * stride])?;
        next += count;
    }
    Ok(matches!(scan.finish(), Ok(ScanlineStatus::Complete)))
}

#[test]
#[cfg(feature = "jpeg")]
fn jpeg_stripes_match_whole_output_and_propagate_consumer_errors() {
    use zune_jpeg::{JpegDecoder, zune_core::bytestream::ZCursor};
    let data = &include_bytes!("../../tests/data/rgb.jpg")[..];
    let expected = JpegDecoder::new(ZCursor::new(data)).decode().unwrap();
    let stop: super::Cancel = std::sync::Arc::new(|| false);
    let mut actual = Vec::new();
    assert!(
        jpeg_rows(data, [4, 3, 3], 1, &stop, |rows| {
            actual.extend_from_slice(rows);
            Ok(())
        })
        .unwrap()
    );
    assert_eq!(actual, expected);
    assert!(!jpeg_rows(data, [4, 5, 3], 1, &stop, |_| panic!()).unwrap());
    assert!(matches!(
        jpeg_rows(data, [4, 3, 3], 1, &stop, |_| Err(Error::Cancelled)),
        Err(Error::Cancelled)
    ));
}

#[cfg(any(feature = "jpeg", feature = "ccitt", feature = "jbig2"))]
pub(super) fn expand(
    doc: &Document,
    d: &Dict,
    source: &[u8],
    [w, h, channels, bits]: [usize; 4],
    len: usize,
    stats: &mut super::Stats,
    stop: &super::Cancel,
) -> Result<Option<Vec<u8>>> {
    let Some(key) = last(d) else {
        return Ok(None);
    };
    if !matches!(
        key,
        b"DCTDecode" | b"DCT" | b"CCITTFaxDecode" | b"CCF" | b"JBIG2Decode"
    ) {
        return Ok(None);
    }
    let limit = doc.0.options.surface_bytes;
    if len > limit {
        return Err(Error::Limit("códec de imagen"));
    }
    let empty = Dict::new();
    let (source, params) = encoded(doc, d, source, limit - len, stats)?;
    let source = &source[..];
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
            use std::num::NonZeroU32;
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
                // Dos tintas de un DeviceN, sin convertir.
                (2, 8) => ColorSpace::MultiBand(NonZeroU32::new(2).ok_or(Error::Pdf("JPEG"))?),
                _ => return Err(Error::Unsupported("color JPEG")),
            };
            let options = DecoderOptions::default()
                .set_max_width(w)
                .set_max_height(h)
                .jpeg_set_out_colorspace(cs);
            let mut decoder = JpegDecoder::new_with_options(ZCursor::new(source), options);
            let check = stop.clone();
            decoder.set_cancel(move || check());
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
            // ColorTransform solo cuenta si los datos no traen la marca de Adobe.
            let transform = p.opt("ColorTransform").map(Value::uint).transpose()?;
            let stored = decoder.input_colorspace().unwrap_or(ColorSpace::Unknown);
            let transform = transform.filter(|_| channels > 1 && !adobe(source));
            if transform == Some(0) && stored == ColorSpace::YCbCr {
                let raw = decoder.options().jpeg_set_out_colorspace(stored);
                decoder.set_options(raw);
            }
            // Con marcas de reinicio, varios hilos reparten las filas.
            let mut split = None;
            if stats.max_workers > 1
                && transform.is_none()
                && let Some(stripes) = stripes::Stripes::new(source, [w, h], cs, stats.max_workers)
            {
                let mut whole = Vec::new();
                let done = stripes.run(stats.max_workers, stop, |mut rows| {
                    if whole.is_empty() && rows.len() == len {
                        return Ok(std::mem::replace(&mut whole, rows));
                    }
                    whole.reserve_exact(len.saturating_sub(whole.len()));
                    whole.append(&mut rows);
                    Ok(rows)
                })?;
                split = done.then_some(whole);
            }
            let mut samples = match split {
                Some(samples) => samples,
                None => decoder.decode().map_err(|_| Error::Pdf("JPEG"))?,
            };
            if transform.is_some_and(|t| t != 0)
                && matches!(stored, ColorSpace::RGB | ColorSpace::CMYK)
            {
                untransform(&mut samples, channels);
            }
            samples
        }
        #[cfg(feature = "jbig2")]
        b"JBIG2Decode" if bits == 1 && channels == 1 => {
            use centollo_jbig2::{DecodeSettings, Globals, Page};
            let check = stop.clone();
            let settings = DecodeSettings {
                cancel: Some(centollo_jbig2::CancelHandle::new(move || check())),
                memory_limit: Some(limit),
                ..Default::default()
            };
            let globals = if let Some(g) = p.opt("JBIG2Globals") {
                let obj = doc.object(g.id()?)?;
                let data = doc.decode(
                    obj.value.dict()?,
                    &doc.stream(g.id()?, &obj, "JBIG2Globals")?,
                    limit,
                )?;
                Some(Globals::new(&data, &settings).map_err(|_| Error::Pdf("JBIG2Globals"))?)
            } else {
                None
            };
            // Algunos generadores incrustan el archivo JBIG2 completo. El
            // contenedor debe describir una sola página, sin globals externos.
            let file;
            let page = if globals.is_none() && source.starts_with(b"\x97JB2\r\n\x1a\n") {
                file = centollo_jbig2::File::new(source, &settings)
                    .map_err(|_| Error::Pdf("JBIG2"))?;
                if file.page_count() != 1 {
                    return Err(Error::Pdf("páginas JBIG2"));
                }
                file.page(0).ok_or(Error::Pdf("JBIG2"))?
            } else {
                Page::new_embedded(source, globals.as_ref(), &settings)
                    .map_err(|_| Error::Pdf("JBIG2"))?
            };
            if page.width() as usize != w || page.height() as usize != h {
                return Err(Error::Pdf("dimensiones JBIG2"));
            }
            let bitmap = page.decode().map_err(|e| match e {
                centollo_jbig2::DecodeError::Cancelled => Error::Cancelled,
                _ => Error::Pdf("JBIG2"),
            })?;
            if bitmap.width() as usize != w || bitmap.height() as usize != h {
                return Err(Error::Pdf("dimensiones JBIG2"));
            }
            let mut output = monochrome(w, h)?;
            bitmap
                .store_packed_into(&mut output)
                .map_err(|_| Error::Cancelled)?;
            output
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
    let expected = if bits == 1 { w.div_ceil(8) * h } else { len };
    if output.len() != expected {
        return Err(Error::Pdf("muestras de imagen"));
    }
    Ok(Some(output))
}
/// Indica si los datos traen el segmento APP14 de Adobe.
#[cfg(feature = "jpeg")]
fn adobe(data: &[u8]) -> bool {
    let mut rest = data.get(2..).unwrap_or(&[]);
    // Cada segmento anterior a los datos comprimidos declara su longitud.
    while let [0xff, marker, tail @ ..] = rest {
        match (marker, tail) {
            (0xff, _) => rest = &rest[1..],
            (0xda | 0xd9, _) => return false,
            (0xee, [_, _, b'A', b'd', b'o', b'b', b'e', ..]) => return true,
            (_, [a, b, ..]) => {
                let len = usize::from(u16::from_be_bytes([*a, *b]));
                rest = tail.get(len.max(2)..).unwrap_or(&[]);
            }
            _ => return false,
        }
    }
    false
}

/// Deshace YCbCr o, con cuatro componentes, YCbCrK.
#[cfg(feature = "jpeg")]
fn untransform(samples: &mut [u8], channels: usize) {
    for p in samples.chunks_exact_mut(channels) {
        let [y, b, r] = [p[0], p[1], p[2]].map(f32::from);
        let (b, r) = (b - 128., r - 128.);
        let rgb = [
            y + 1.402 * r,
            y - 0.344136 * b - 0.714136 * r,
            y + 1.772 * b,
        ];
        for (dst, v) in p.iter_mut().zip(rgb) {
            let v = v.round().clamp(0., 255.) as u8;
            *dst = if channels == 4 { 255 - v } else { v };
        }
    }
}
/// Muestras de un bit alineadas por filas. Se sigue limitando la imagen
/// por su tamaño expandido antes de llamar al decodificador.
#[cfg(any(feature = "ccitt", feature = "jbig2"))]
fn monochrome(w: usize, h: usize) -> Result<Vec<u8>> {
    let len = w.div_ceil(8).checked_mul(h).ok_or(Error::TooLarge)?;
    centollo_raster::zeroed(len).map_err(|_| Error::Limit("códec de imagen"))
}

#[cfg(feature = "ccitt")]
fn fax(bytes: &[u8], p: &Dict, w: usize, h: usize, stop: super::Cancel) -> Result<Vec<u8>> {
    use centollo_ccitt::{DecodeSettings, EncodingMode::*};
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
        cancel: Some(centollo_ccitt::CancelHandle::new(move || stop())),
    };
    let black_is_one = flag("BlackIs1", false)?;
    let mut output = monochrome(w, h)?;
    centollo_ccitt::decode_packed_into(bytes, &config, black_is_one, &mut output).map_err(|e| {
        match e {
            centollo_ccitt::DecodeError::Cancelled => Error::Cancelled,
            _ => Error::Pdf("CCITT"),
        }
    })?;
    Ok(output)
}
