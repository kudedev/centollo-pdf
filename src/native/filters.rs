mod paeth;

use crate::limits;
use crate::trace::{Stage, stage};
use centollo_syntax::{Dict, Error::*, Keys, Result, Value, space};
use std::borrow::Cow;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

#[cfg(feature = "flate")]
use scan_inflate::Part;

#[cfg(feature = "flate")]
pub(super) fn run(parts: &mut [Part], op: &(dyn Fn(usize, &mut Part) + Sync)) {
    std::thread::scope(|scope| {
        let Some((head, others)) = parts.split_first_mut() else {
            return;
        };
        let mut jobs = Vec::new();
        for (i, p) in others.iter_mut().enumerate() {
            jobs.push(scope.spawn(move || {
                let _stage = stage(Stage::Inflate);
                op(i + 1, p)
            }));
        }
        op(0, head);
        for job in jobs {
            if let Err(e) = job.join() {
                std::panic::resume_unwind(e);
            }
        }
    });
}

pub fn decode(d: &Dict, source: &[u8], limit: usize) -> Result<Vec<u8>> {
    #[cfg(feature = "flate")]
    if flate_only(d) && d.opt("F").is_none() {
        return inflate_whole(source, limit);
    }
    let mut out = Vec::new();
    visit(d, source, limit, |part| {
        out.try_reserve(part.len()).map_err(|_| Limit("flujo"))?;
        out.extend_from_slice(part);
        Ok(())
    })?;
    Ok(out)
}
pub fn flate_only(d: &Dict) -> bool {
    d.opt("DecodeParms").is_none()
        && d.opt("DP").is_none()
        && match d.opt("Filter") {
            Some(Value::Array(a)) if a.len() == 1 => a[0].name().ok() == Some(b"FlateDecode"),
            Some(Value::Name(n)) => n == b"FlateDecode",
            _ => false,
        }
}
// Algunos generadores terminan con Z_SYNC_FLUSH. En vista previa se permite
// ese cierre solo si zlib confirma el bloque vacío completo. La tabla de
// referencias sigue comprobando además el tamaño exacto de todas las filas.
#[cfg(feature = "flate")]
fn sync_end(d: &Dict, src: &[u8]) -> bool {
    src.ends_with(&[0, 0, 255, 255]) && d.opt("F").is_none() && flate_only(d)
}

pub(super) fn preview_xref(d: &Dict, src: &[u8], limit: usize, expected: usize) -> Result<Vec<u8>> {
    #[cfg(feature = "flate")]
    if sync_end(d, src) {
        let mut out = Vec::new();
        let max = limit.min(expected);
        inflate_stream(src, max, true, |part| extend(&mut out, part, max))?;
        return Ok(out);
    }
    let _ = expected;
    decode(d, src, limit)
}

/// Como `decode`, pero un flujo dañado da lo que se haya podido leer de él.
/// Solo para mostrar. Los límites siguen siendo errores.
pub(super) fn decode_view(d: &Dict, source: &[u8], limit: usize) -> Result<Vec<u8>> {
    match decode(d, source, limit) {
        Err(Invalid(_) | Incomplete) => {}
        result => return result,
    }
    collect(d, source, limit, Reading::Damaged)
}
/// Los primeros `len` bytes de un flujo que puede traer de más o de menos.
pub(super) fn decode_prefix(d: &Dict, source: &[u8], len: usize) -> Result<Vec<u8>> {
    // Con sitio para los selectores del predictor.
    let limit = len.saturating_mul(2).saturating_add(65536);
    let mut out = collect(d, source, limit, Reading::Prefix)?;
    out.truncate(len);
    Ok(out)
}
fn collect(d: &Dict, source: &[u8], limit: usize, how: Reading) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    chain(d, source, limit, how, 65536, |part| {
        out.try_reserve(part.len()).map_err(|_| Limit("flujo"))?;
        out.extend_from_slice(part);
        Ok(())
    })?;
    Ok(out)
}
/// Si las muestras no pasan por un códec de imagen.
pub(super) fn is_plain(d: &Dict) -> bool {
    let last = match d.opt("Filter") {
        Some(Value::Array(a)) => a.last(),
        v => v,
    };
    !matches!(
        last.and_then(|v| v.name().ok()),
        Some(b"DCTDecode" | b"DCT" | b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF")
    )
}

/// Qué se hace con un flujo que no termina bien.
#[derive(Clone, Copy, PartialEq)]
enum Reading {
    /// Es un error.
    Strict,
    /// Vale lo leído antes del daño, dentro del límite.
    Damaged,
    /// Vale lo leído hasta el daño o hasta el límite.
    Prefix,
}
impl Reading {
    fn settle(self, result: Result<()>) -> Result<()> {
        match result {
            Err(Invalid(_) | Incomplete) if self != Self::Strict => Ok(()),
            Err(Limit("bytes decodificados")) if self == Self::Prefix => Ok(()),
            result => result,
        }
    }
}

pub fn visit(
    d: &Dict,
    source: &[u8],
    limit: usize,
    emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    chain(d, source, limit, Reading::Strict, 65536, emit)
}
fn chain(
    d: &Dict,
    source: &[u8],
    limit: usize,
    how: Reading,
    chunk: usize,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let _stage = stage(Stage::Inflate);
    let partial = how != Reading::Strict;
    if d.opt("F").is_some() {
        return Err(Unsupported("flujo externo"));
    }
    if flate_only(d) && !partial {
        return inflate(source, limit, emit);
    }
    let Some(filter) = d.opt("Filter") else {
        let source = match how {
            Reading::Prefix => &source[..source.len().min(limit)],
            _ if source.len() > limit => return Err(Limit("flujo")),
            _ => source,
        };
        for part in source.chunks(65536) {
            emit(part)?
        }
        return Ok(());
    };
    let filters = if let Value::Array(a) = filter {
        a.as_slice()
    } else {
        std::slice::from_ref(filter)
    };
    if filters.len() > 16 {
        return Err(Limit("filtros"));
    }
    let mut buf = Cow::Borrowed(source);
    for (i, key) in filters.iter().enumerate() {
        let params = match d.opt("DecodeParms").or_else(|| d.opt("DP")) {
            Some(Value::Array(a)) => a.get(i),
            p => p,
        };
        let empty = Dict::new();
        let p = match params {
            Some(Value::Null) | None => &empty,
            Some(Value::Dict(x)) => x,
            Some(_) if partial => &empty,
            Some(x) => x.dict()?,
        };
        let name = key.name()?;
        // El índice ya ha entregado los datos descifrados.
        if name == b"Crypt" && i == 0 {
            continue;
        }
        let mut out = Vec::new();
        how.settle(step(name, p, &buf, &mut out, limit, how))?;
        buf = Cow::Owned(out);
    }
    if buf.len() > limit {
        return Err(Limit("flujo"));
    }
    for b in buf.chunks(chunk) {
        emit(b)?
    }
    Ok(())
}
/// Aplica un filtro de texto o de compresión. Si falla, `out` conserva lo que ya
/// se había leído.
fn step(
    name: &[u8],
    p: &Dict,
    buf: &[u8],
    out: &mut Vec<u8>,
    limit: usize,
    how: Reading,
) -> Result<()> {
    let partial = how != Reading::Strict;
    match name {
        b"FlateDecode" | b"Fl" => {
            let mut keep = |bytes: &[u8]| extend(out, bytes, limit);
            #[cfg(feature = "flate")]
            let read = match how {
                Reading::Strict => inflate(buf, limit, &mut keep),
                Reading::Damaged => inflate_part(buf, limit, &mut keep),
                Reading::Prefix => inflate_part(buf, usize::MAX, &mut keep),
            };
            #[cfg(not(feature = "flate"))]
            let read = inflate(buf, limit, &mut keep);
            how.settle(read)?;
            predict(out, p, partial)?
        }
        #[cfg(feature = "brotli")]
        b"BrotliDecode" => {
            how.settle(brotli(buf, p, |bytes| extend(out, bytes, limit)))?;
            predict(out, p, partial)?
        }
        b"ASCIIHexDecode" | b"AHx" => {
            let mut high = None;
            for &b in buf.iter() {
                if b == b'>' {
                    break;
                }
                if space(b) {
                    continue;
                }
                let Some(v) = (b as char).to_digit(16) else {
                    if partial {
                        continue;
                    }
                    return Err(Invalid("ASCIIHex"));
                };
                let v = v as u8;
                if let Some(h) = high.take() {
                    extend(out, &[h | v], limit)?
                } else {
                    high = Some(v << 4)
                }
            }
            if let Some(h) = high {
                extend(out, &[h], limit)?
            }
        }
        b"ASCII85Decode" | b"A85" => {
            let mut n = 0u64;
            let mut len = 0;
            let mut it = buf.iter().copied().filter(|&b| !space(b));
            while let Some(c) = it.next() {
                if c == b'~' {
                    if it.next() != Some(b'>') {
                        return Err(Invalid("ASCII85"));
                    }
                    break;
                }
                if c == b'z' && len == 0 {
                    extend(out, &[0; 4], limit)?;
                    continue;
                }
                if !(b'!'..=b'u').contains(&c) {
                    return Err(Invalid("ASCII85"));
                }
                n = n * 85 + u64::from(c - b'!');
                len += 1;
                if len == 5 {
                    extend(
                        out,
                        &u32::try_from(n)
                            .map_err(|_| Invalid("ASCII85"))?
                            .to_be_bytes(),
                        limit,
                    )?;
                    n = 0;
                    len = 0;
                }
            }
            if len == 1 {
                return Err(Invalid("ASCII85"));
            }
            if len > 1 {
                for _ in len..5 {
                    n = n * 85 + 84
                }
                extend(
                    out,
                    &u32::try_from(n)
                        .map_err(|_| Invalid("ASCII85"))?
                        .to_be_bytes()[..len - 1],
                    limit,
                )?
            }
        }
        b"RunLengthDecode" | b"RL" => {
            let mut data = buf;
            while let Some((&n, rest)) = data.split_first() {
                if n == 128 {
                    break;
                }
                if n < 128 {
                    let (head, tail) = rest.split_at_checked(n as usize + 1).ok_or(Incomplete)?;
                    extend(out, head, limit)?;
                    data = tail
                } else {
                    let (&b, tail) = rest.split_first().ok_or(Incomplete)?;
                    extend(out, &[b; 128][..257 - n as usize], limit)?;
                    data = tail
                }
            }
        }
        b"LZWDecode" | b"LZW" => {
            how.settle(lzw(buf, out, param(p, "EarlyChange", 1)?, limit))?;
            predict(out, p, partial)?
        }
        _ => return Err(Unsupported("filtro de flujo")),
    }
    Ok(())
}
/// Extensión de ISO 32000-2 de la PDF Association. Admite los predictores de
/// Flate. Un diccionario compartido queda pendiente.
#[cfg(feature = "brotli")]
fn brotli(src: &[u8], p: &Dict, mut emit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    use std::io::Read;
    if p.opt("D").is_some() {
        return Err(Unsupported("diccionario Brotli"));
    }
    // RFC 7932 reserva esta cabecera. Una extensión ajena la usa para ventanas
    // de hasta 1 GiB.
    if src.first().is_some_and(|b| b & 0x7f == 0x11) {
        return Err(Invalid("Brotli"));
    }
    let mut reader = brotli_decompressor::Decompressor::new(src, 0);
    let mut block = vec![0; 65536];
    loop {
        match reader.read(&mut block) {
            Ok(0) => return Ok(()),
            Ok(n) => emit(&block[..n])?,
            Err(_) => return Err(Invalid("Brotli")),
        }
    }
}
/// Añade lo que quepa hasta `max`, y falla si no cabe todo.
fn extend(out: &mut Vec<u8>, b: &[u8], max: usize) -> Result<()> {
    let fit = &b[..b.len().min(max.saturating_sub(out.len()))];
    out.try_reserve(fit.len())
        .map_err(|_| Limit("bytes decodificados"))?;
    out.extend_from_slice(fit);
    if fit.len() < b.len() {
        return Err(Limit("bytes decodificados"));
    }
    Ok(())
}
#[cfg(not(feature = "flate"))]
pub(super) fn inflate(_: &[u8], _: usize, _: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    Err(Unsupported("Flate"))
}
#[cfg(feature = "flate")]
pub(super) fn inflate(
    src: &[u8],
    limit: usize,
    emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    inflate_stream(src, limit, false, emit)
}

/// Descomprime sobre el propio resultado, sin pasar por un bloque intermedio.
#[cfg(feature = "flate")]
fn inflate_whole(src: &[u8], limit: usize) -> Result<Vec<u8>> {
    const SMALL: usize = 4 << 10;
    const FIRST: usize = 64 << 10;
    let _stage = stage(Stage::Inflate);
    let mut decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
    let mut out = Vec::new();
    let mut filled = 0;
    // El texto suele ocupar menos de cuatro veces su tamaño comprimido.
    // Evita que cada flujo corto conserve un bloque de 64 KiB.
    let estimate = src.len().saturating_mul(4);
    let mut size = if estimate <= SMALL {
        SMALL
    } else {
        estimate.clamp(FIRST, limits::GUESS)
    };
    loop {
        // Un byte de más distingue un flujo que llega justo al límite.
        size = size.min(limit.saturating_add(1));
        out.try_reserve_exact(size - filled)
            .map_err(|_| Limit("flujo"))?;
        out.resize(size, 0);
        let room = &mut out[filled..];
        let (n, end) = decoder.read(src, room).ok_or(Invalid("Flate"))?;
        // La misma condición que en `inflate_stream`.
        let cut = n == 0 || (n < room.len() && decoder.input_offset() == src.len());
        filled += n;
        if filled > limit {
            return Err(Limit("bytes decodificados"));
        }
        if end {
            out.truncate(filled);
            return Ok(out);
        }
        if cut {
            return Err(Incomplete);
        }
        if filled == size {
            // Si el primer bloque se llena justo al agotarse la entrada,
            // otra lectura sin datos puede convertir un corte en Invalid.
            // Resuelve ese caso ambiguo con el tamaño original.
            if size == SMALL && decoder.input_offset() == src.len() {
                decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
                out.clear();
                filled = 0;
            }
            size = size.saturating_mul(2).max(FIRST);
        }
    }
}
#[cfg(feature = "flate")]
fn inflate_stream(
    src: &[u8],
    mut limit: usize,
    sync: bool,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
    // Muchos contenidos ocupan unos cientos de bytes. Se llega a los 64 KiB
    // solo si el flujo puede llenarlos.
    let mut block = vec![0; src.len().saturating_mul(16).clamp(4096, 65536)];
    loop {
        let (n, end) = if sync {
            decoder.read_to_sync(src, &mut block)
        } else {
            decoder.read(src, &mut block)
        }
        .ok_or(Invalid("Flate"))?;
        limit = limit.checked_sub(n).ok_or(Limit("bytes decodificados"))?;
        if n > 0 {
            emit(&block[..n])?
        }
        if end {
            break;
        }
        // Z_OK sin más entrada y con espacio libre indica que se ha
        // truncado el flujo. Un error de formato o de suma de control
        // ya ha salido como Invalid. No confundirlo con este caso.
        if n == 0 || (!sync && n < block.len() && decoder.input_offset() == src.len()) {
            return Err(Incomplete);
        }
    }
    Ok(())
}
/// Entrega hasta el último byte legible antes de devolver el error.
#[cfg(feature = "flate")]
fn inflate_part(src: &[u8], limit: usize, mut emit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut sent = 0;
    let result = inflate_stream(src, limit, false, |part| {
        sent += part.len();
        emit(part)
    });
    if !matches!(result, Err(Invalid(_))) {
        return result;
    }
    // El decodificador no entrega el bloque en el que falla. Volver a leerlo
    // hasta ese punto y desde ahí byte a byte.
    let mut decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
    let mut block = vec![0; 65536];
    while sent > 0 {
        let want = sent.min(block.len());
        match decoder.read(src, &mut block[..want]) {
            Some((n, false)) if n > 0 => sent -= n,
            _ => return result,
        }
    }
    let mut filled = 0;
    while let Some((1, _)) = decoder.read(src, &mut block[filled..=filled]) {
        filled += 1;
        if filled == block.len() {
            break;
        }
    }
    emit(&block[..filled])?;
    result
}
fn param(p: &Dict, key: &str, default: usize) -> Result<usize> {
    Ok(p.opt(key).map(Value::uint).transpose()?.unwrap_or(default))
}
fn lzw(src: &[u8], out: &mut Vec<u8>, early: usize, limit: usize) -> Result<()> {
    if early > 1 {
        return Err(Invalid("EarlyChange"));
    }
    const FIRST: usize = 258;
    // Cada entrada es una palabra ya escrita más el primer byte de la
    // siguiente. Bastan dos posiciones consecutivas, incluso si crece out.
    let mut starts = Vec::new();
    let mut input = src.iter();
    let (mut width, mut available, mut bits) = (9, 0, 0usize);
    loop {
        while available < width {
            bits = bits << 8 | usize::from(*input.next().ok_or(Incomplete)?);
            available += 8;
        }
        available -= width;
        let code = (bits >> available) & ((1 << width) - 1);
        match code {
            256 => {
                starts.clear();
                width = 9;
                continue;
            }
            257 => return Ok(()),
            _ => {}
        }
        // Para las 4096 - FIRST entradas se guarda un inicio más.
        if starts.len() <= 4096 - FIRST {
            starts
                .try_reserve(1)
                .map_err(|_| Limit("diccionario LZW"))?;
            starts.push(out.len());
            if width < 12 && FIRST + starts.len() - 1 + early == 1 << width {
                width += 1
            }
        }
        if code < 256 {
            extend(out, &[code as u8], limit)?;
            continue;
        }
        let i = code - FIRST;
        let Some(&[start, end]) = starts.get(i..i + 2) else {
            return Err(Invalid("LZW"));
        };
        // Si el código nombra la entrada que estamos formando, el byte
        // siguiente aún no existe y coincide con el primero de la palabra.
        let last = out.get(end).copied().unwrap_or(out[start]);
        let fit = (end - start).min(limit.saturating_sub(out.len()));
        out.try_reserve(fit)
            .map_err(|_| Limit("bytes decodificados"))?;
        out.extend_from_within(start..start + fit);
        extend(out, &[last], limit)?;
    }
}
// Una fila del predictor puede tener una anchura distinta de la fila de
// imagen. Las dos se validan en bytes, con el relleno de bits de cada fila.
#[derive(Clone, Copy)]
pub(super) struct Predictor {
    line: usize,
    stride: usize,
    bits: usize,
    colors: usize,
    columns: usize,
    png: bool,
}
#[inline]
fn nearest(left: u8, up: u8, diag: u8) -> u8 {
    // Paeth elige el vecino más cercano a left + up - diag.
    // El diagonal gana solo en el tercio central abierto entre los
    // otros dos. Los extremos de ese intervalo favorecen al vecino.
    let low = left.min(up);
    let high = left.max(up);
    let t = 3 * i16::from(diag) - i16::from(up) - i16::from(left);
    if t <= i16::from(low) {
        high
    } else if t >= i16::from(high) {
        low
    } else {
        diag
    }
}

/// Sub suma las diferencias de cada canal módulo 256. Dentro del bloque,
/// duplicar en cada paso la distancia de la suma parcial. El último píxel
/// del bloque anterior aporta el acumulado, incluso si un RGB queda partido.
#[cfg(feature = "simd")]
#[inline(always)]
fn sub_blocks<const N: usize>(simd: impl fearless_simd::Simd, row: &mut [u8]) {
    use fearless_simd::{prelude::*, u8x16};
    let start = row.len() / 16 * 16;
    let (blocks, _) = row.as_chunks_mut::<16>();
    let prior: [u8; 16] = std::array::from_fn(|i| (16 - N + i % N) as u8);
    let shift = |n: usize| -> [u8; 16] {
        std::array::from_fn(|i| i.checked_sub(n).map_or(255, |j| j as u8))
    };
    let mut carry = u8x16::splat(simd, 0);
    for block in blocks {
        let mut v = u8x16::from_slice(simd, block);
        let mut n = N;
        while n < 16 {
            v += v.swizzle_dyn_precise(shift(n));
            n *= 2;
        }
        v += carry;
        v.store_slice(block);
        carry = v.swizzle_dyn_precise(prior);
    }
    for i in start..row.len() {
        row[i] = row[i].wrapping_add(row[i - N]);
    }
}

// Cada canal depende solo de su propio valor anterior. Con un acumulador por
// canal el bucle no vuelve a leer los bytes recién escritos.
fn png_pixels<const N: usize>(row: &mut [u8], previous: &[u8], filter: u8) {
    if filter == 4 && !previous.is_empty() {
        return paeth::restore::<N>(row, previous);
    }
    #[cfg(feature = "simd")]
    if filter == 1 && row.len() >= 256 && !fearless_simd::Level::new().is_fallback() {
        return fearless_simd::dispatch!(fearless_simd::Level::new(), level => sub_blocks::<N>(level, row));
    }
    let (pixels, _) = row.as_chunks_mut::<N>();
    let mut left = [0u8; N];
    if filter == 1 || previous.is_empty() {
        for p in pixels {
            for c in 0..N {
                let v = if filter == 3 { left[c] / 2 } else { left[c] };
                left[c] = p[c].wrapping_add(v);
            }
            *p = left;
        }
    } else {
        for (p, up) in pixels.iter_mut().zip(previous.as_chunks::<N>().0) {
            for c in 0..N {
                let v = (u16::from(left[c]) + u16::from(up[c])) / 2;
                left[c] = p[c].wrapping_add(v as u8);
            }
            *p = left;
        }
    }
}

impl Predictor {
    fn parse(p: &Dict) -> Result<Option<Self>> {
        let kind = param(p, "Predictor", 1)?;
        if kind == 1 {
            return Ok(None);
        }
        let bits = param(p, "BitsPerComponent", 8)?;
        let colors = param(p, "Colors", 1)?;
        let columns = param(p, "Columns", 1)?;
        if !matches!(bits, 1 | 2 | 4 | 8 | 16)
            || !(1..=32).contains(&colors)
            || !(1..=16777216).contains(&columns)
        {
            return Err(Invalid("predictor"));
        }
        if !matches!(kind, 2 | 10..=15) {
            return Err(Unsupported("predictor"));
        }
        let line = (bits * colors)
            .checked_mul(columns)
            .ok_or(Limit("fila"))?
            .div_ceil(8);
        Ok(Some(Self {
            line,
            stride: (bits * colors).div_ceil(8),
            bits,
            colors,
            columns,
            png: kind != 2,
        }))
    }

    /// Solo cuando Flate es el único filtro se conoce de antemano el número
    /// de bytes que deben producir las filas reconstruidas.
    pub(super) fn image(d: &Dict) -> Result<Option<Self>> {
        let filter = match d.opt("Filter") {
            Some(Value::Array(a)) if a.len() == 1 => &a[0],
            Some(v @ Value::Name(_)) => v,
            _ => return Ok(None),
        };
        if !matches!(filter.name()?, b"FlateDecode" | b"Fl") || d.opt("F").is_some() {
            return Ok(None);
        }
        let params = match d.opt("DecodeParms").or_else(|| d.opt("DP")) {
            Some(Value::Array(a)) => a.first(),
            p => p,
        };
        match params {
            Some(Value::Null) | None => Ok(None),
            Some(p) => Self::parse(p.dict()?),
        }
    }

    fn encoded(self) -> usize {
        self.line + usize::from(self.png)
    }

    pub(super) fn input_len(self, bytes: usize) -> Result<usize> {
        if !bytes.is_multiple_of(self.line) {
            return Err(Incomplete);
        }
        (bytes / self.line)
            .checked_mul(self.encoded())
            .ok_or(Limit("fila"))
    }

    pub(super) fn scratch(self) -> usize {
        self.encoded() * if self.png { 2 } else { 1 }
    }

    #[cfg(feature = "flate")]
    pub(super) fn png_rgb8(self, width: usize) -> bool {
        self.png && self.bits == 8 && self.colors == 3 && self.columns == width
    }
    pub(super) fn restore(self, row: &mut [u8], previous: &[u8]) -> Result<()> {
        let Self {
            stride,
            bits,
            colors,
            columns,
            line,
            ..
        } = self;
        if !self.png {
            match bits {
                8 => {
                    for i in stride..line {
                        row[i] = row[i].wrapping_add(row[i - stride]);
                    }
                }
                16 => {
                    for i in (stride..line).step_by(2) {
                        let x = u16::from_be_bytes([row[i], row[i + 1]]);
                        let p = u16::from_be_bytes([row[i - stride], row[i - stride + 1]]);
                        row[i..i + 2].copy_from_slice(&x.wrapping_add(p).to_be_bytes());
                    }
                }
                _ => {
                    let mask = (1u8 << bits) - 1;
                    let mut prior = [0u8; 32];
                    for i in 0..columns * colors {
                        let shift = 8 - bits - (i * bits % 8);
                        let v = &mut row[i * bits / 8];
                        let prev = &mut prior[i % colors];
                        *prev = ((*v >> shift) & mask).wrapping_add(*prev) & mask;
                        *v = (*v & !(mask << shift)) | (*prev << shift);
                    }
                }
            }
            return Ok(());
        }
        let (&mut filter, row) = row.split_first_mut().ok_or(Incomplete)?;
        match filter {
            1 | 3 | 4 if bits == 8 && colors == 1 => png_pixels::<1>(row, previous, filter),
            1 | 3 | 4 if bits == 8 && colors == 3 => png_pixels::<3>(row, previous, filter),
            1 | 3 | 4 if bits == 8 && colors == 4 => png_pixels::<4>(row, previous, filter),
            0 => (),
            1 => {
                for i in stride..line {
                    row[i] = row[i].wrapping_add(row[i - stride]);
                }
            }
            2 => {
                for (dst, up) in row.iter_mut().zip(previous) {
                    *dst = dst.wrapping_add(*up);
                }
            }
            3 | 4 => {
                for i in 0..line {
                    let left = if i >= stride { row[i - stride] } else { 0 };
                    let up = previous.get(i).copied().unwrap_or(0);
                    let value = if filter == 3 {
                        ((u16::from(left) + u16::from(up)) / 2) as u8
                    } else {
                        let diag = if i >= stride {
                            previous.get(i - stride).copied().unwrap_or(0)
                        } else {
                            0
                        };
                        nearest(left, up, diag)
                    };
                    row[i] = row[i].wrapping_add(value);
                }
            }
            _ => return Err(Invalid("predictor PNG")),
        }
        Ok(())
    }

    /// Reconstrucción incremental incluso si Flate corta en mitad de un píxel.
    pub(super) fn stream(
        self,
        read: impl FnOnce(&mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()>,
        emit: &mut impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut current = Vec::new();
        let mut prior = Vec::new();
        let prefix = usize::from(self.png);
        current
            .try_reserve_exact(self.encoded())
            .map_err(|_| Limit("fila"))?;
        if self.png {
            prior
                .try_reserve_exact(self.encoded())
                .map_err(|_| Limit("fila"))?;
        }
        read(&mut |mut input| {
            while !input.is_empty() {
                let take = input.len().min(self.encoded() - current.len());
                current.extend_from_slice(&input[..take]);
                input = &input[take..];
                if current.len() == self.encoded() {
                    self.restore(&mut current, prior.get(prefix..).unwrap_or_default())?;
                    emit(&current[prefix..])?;
                    if self.png {
                        std::mem::swap(&mut current, &mut prior);
                    }
                    current.clear();
                }
            }
            Ok(())
        })?;
        if !current.is_empty() {
            return Err(Incomplete);
        }
        Ok(())
    }
}

fn predict(data: &mut Vec<u8>, p: &Dict, partial: bool) -> Result<()> {
    let Some(pred) = Predictor::parse(p)? else {
        return Ok(());
    };
    let encoded = pred.encoded();
    if !data.len().is_multiple_of(encoded) {
        if !partial {
            return Err(Incomplete);
        }
        // La última fila está cortada. Se completa con ceros.
        data.resize(data.len().next_multiple_of(encoded), 0);
    }
    let mut dst: usize = 0;
    for off in (0..data.len()).step_by(encoded) {
        let (before, tail) = data.split_at_mut(off);
        let prior = &before[dst.saturating_sub(pred.line)..dst];
        pred.restore(&mut tail[..encoded], prior)?;
        if pred.png {
            data.copy_within(off + 1..off + encoded, dst);
        }
        dst += pred.line;
    }
    data.truncate(dst);
    Ok(())
}
#[cfg(feature = "flate")]
pub(super) fn window(
    doc: &super::Document,
    range: std::ops::Range<usize>,
    limit: usize,
    consume: impl FnMut(&mut Vec<u8>) -> Result<()>,
) -> Result<()> {
    blocks(doc, range, limit, BLOCK, consume)
}

/// Descomprime filas completas, con dos búferes si la reducción puede
/// trabajar a la vez. El consumidor devuelve el bloque antes de reutilizarlo.
#[cfg(feature = "flate")]
pub(super) fn image_rows(
    doc: &super::Document,
    range: std::ops::Range<usize>,
    expected: usize,
    line: usize,
    parallel: bool,
    mut consume: impl FnMut(&mut [u8]) -> Option<()> + Send,
) -> Option<()> {
    let size = (BLOCK / line).max(1) * line;
    if !parallel {
        return blocks(doc, range, expected, size, |part| {
            consume(part).ok_or(Incomplete)
        })
        .ok();
    }
    std::thread::scope(|scope| {
        let (send, ready) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let (free, buffers) = std::sync::mpsc::sync_channel(2);
        free.send(vec![0; size]).ok()?;
        let worker = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                for mut part in ready {
                    consume(&mut part)?;
                    free.send(part).ok()?;
                }
                Some(())
            })
            .ok()?;
        let result = blocks(doc, range, expected, size, |part| {
            send.send(std::mem::take(part)).map_err(|_| Incomplete)?;
            *part = buffers.recv().map_err(|_| Incomplete)?;
            Ok(())
        });
        drop(send);
        worker.join().unwrap()?;
        result.ok()
    })
}

#[cfg(feature = "flate")]
fn blocks(
    doc: &super::Document,
    range: std::ops::Range<usize>,
    limit: usize,
    size: usize,
    mut consume: impl FnMut(&mut Vec<u8>) -> Result<()>,
) -> Result<()> {
    let _stage = stage(Stage::Inflate);
    let mut decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
    let mut input = vec![0; BLOCK];
    let mut remaining = limit;
    let (mut offset, mut cursor, mut available) = (range.start, 0, 0);
    let mut chunk = vec![0; size];
    let mut filled = 0;
    loop {
        if cursor == available && offset < range.end {
            available = input.len().min(range.end - offset);
            doc.bytes()
                .read_exact_at(&mut input[..available], offset as u64)
                .map_err(|_| Incomplete)?;
            offset += available;
            cursor = 0;
        }
        let Some((used, n, end)) =
            decoder.read_window(&input[cursor..available], &mut chunk[filled..])
        else {
            chunk.truncate(filled);
            consume(&mut chunk)?;
            return Err(Invalid("Flate"));
        };
        remaining = remaining
            .checked_sub(n)
            .ok_or(Limit("bytes decodificados"))?;
        cursor += used;
        filled += n;
        if filled == size || end {
            chunk.truncate(filled);
            if filled > 0 {
                consume(&mut chunk)?;
            }
            if end {
                return Ok(());
            }
            chunk.resize(size, 0);
            filled = 0;
        } else if used == 0 && n == 0 {
            // Quien tolera un flujo cortado aprovecha lo que hay antes.
            chunk.truncate(filled);
            consume(&mut chunk)?;
            return Err(Incomplete);
        }
    }
}
/// Bytes comprimidos desde los que compensa descomprimir por zonas.
const LONG: usize = 2 << 20;
// La expansión se descuenta del cupo de la vista, incluido el productor.
// La reserva opcional cubre los dos búferes de hasta 4 MiB por puesto, las
// ventanas de entrada, el historial de los bloques especulativos y la cola.
const SPACE: usize = 100 << 20;
pub(super) fn producers(
    d: &Dict,
    doc: &super::Document,
    len: usize,
    workers: usize,
) -> (usize, Option<super::budget::Reservation>) {
    if !cfg!(feature = "flate")
        || doc.access().is_some()
        || len < limits::CONTENT
        || workers < 4
        || !flate_only(d)
        || d.opt("F").is_some()
    {
        return (0, None);
    }
    if (LONG..=limits::LONGEST).contains(&len)
        && workers >= 8
        && doc.options().surface_bytes >= SPACE
        && let Ok(space) = doc.reserve(SPACE)
    {
        // El decodificador paralelo necesita al menos cuatro puestos.
        // Mantener cuatro o más para interpretar y dibujar al mismo tiempo.
        return (
            workers
                .saturating_sub(10)
                .clamp(if workers >= 10 { 5 } else { 4 }, 7),
            space,
        );
    }
    (1, None)
}

/// Puestos de una página mientras se lee un contenido. Con varios productores
/// los comparten quienes descomprimen y quienes dibujan: cada uno ocupa el suyo
/// solo mientras trabaja, y nunca hay más ocupados que los de la página.
pub(super) struct Share {
    /// Como mucho descomprimen tantos a la vez.
    pub most: usize,
    /// Tantos no ceden el paso a los que dibujan.
    least: usize,
    /// Puestos de la página.
    pub all: usize,
    places: Mutex<Places>,
    decoders: Condvar,
    painters: Condvar,
    turns: Condvar,
}
struct Places {
    decoding: usize,
    /// Incluye al intérprete, salvo mientras espera.
    drawing: usize,
    /// Hilos de dibujo que esperan sitio.
    waiting: usize,
    /// Trabajos adelantados que se retuvieron, y los que ya pueden pedirlo.
    held: usize,
    released: usize,
}
impl Share {
    pub fn new(producers: usize, workers: usize) -> Self {
        // Con un solo productor no hay reparto que cambiar.
        let most = match producers {
            0 | 1 => producers,
            n => (workers - 2).clamp(n, 8),
        };
        Self {
            most,
            least: 2,
            all: workers,
            places: Mutex::new(Places {
                decoding: 0,
                drawing: 1,
                waiting: 0,
                held: 0,
                released: 0,
            }),
            decoders: Condvar::new(),
            painters: Condvar::new(),
            turns: Condvar::new(),
        }
    }
    /// Indica si los hilos piden sitio antes de trabajar.
    pub fn shared(&self) -> bool {
        self.most > 1
    }
    fn places(&self) -> MutexGuard<'_, Places> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Avisa a quien pueda ocupar un sitio libre.
    fn wake(&self, places: &Places) {
        if places.decoding + places.drawing < self.all {
            if places.waiting > 0 {
                self.painters.notify_one();
            }
            if places.waiting == 0 || places.decoding < self.least {
                self.decoders.notify_one();
            }
        }
    }
    /// Espera sitio para dibujar mientras `pending` indique que hace falta.
    pub fn join(&self, pending: impl Fn() -> bool) -> Option<Seat<'_>> {
        let mut places = self.places();
        places.waiting += 1;
        while pending() && places.decoding + places.drawing >= self.all {
            places = self
                .painters
                .wait(places)
                .unwrap_or_else(PoisonError::into_inner);
        }
        places.waiting -= 1;
        let seat = pending().then(|| {
            places.drawing += 1;
            Seat(self, 1)
        });
        self.wake(&places);
        seat
    }
    /// Retiene un trabajo adelantado hasta el próximo `release`. Devuelve su
    /// número para `wait_turn`.
    pub fn hold(&self) -> usize {
        let mut places = self.places();
        places.held += 1;
        places.held
    }
    /// Suelta los trabajos retenidos.
    pub fn release(&self) {
        let mut places = self.places();
        if places.released < places.held {
            places.released = places.held;
            self.turns.notify_all();
        }
    }
    /// Espera a que se suelte un trabajo retenido.
    pub fn wait_turn(&self, turn: usize) {
        let mut places = self.places();
        while places.released < turn {
            places = self
                .turns
                .wait(places)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
    /// Los que esperan vuelven a comprobar si hacen falta.
    pub fn recheck(&self) {
        if self.places().waiting > 0 {
            self.painters.notify_all();
        }
    }
    /// Ocupa los sitios libres, sin esperar.
    pub fn claim(&self) -> Seat<'_> {
        let mut places = self.places();
        let free = self.all.saturating_sub(places.decoding + places.drawing);
        places.drawing += free;
        Seat(self, free)
    }
    /// Reserva todos los puestos menos uno. Los que ya descomprimen terminan
    /// antes su parte, que es corta.
    pub fn pause(&self) -> Seat<'_> {
        let extra = self.all.saturating_sub(2);
        self.places().drawing += extra;
        Seat(self, extra)
    }
    /// Cede el puesto del intérprete mientras espera a otros.
    pub fn idle<T>(&self, wait: impl FnOnce() -> T) -> T {
        {
            let mut places = self.places();
            places.drawing -= 1;
            self.wake(&places);
        }
        let result = wait();
        self.places().drawing += 1;
        result
    }
}
/// Suelta al terminar los trabajos retenidos, también si algo falla. Sus hilos
/// no deben quedarse esperando.
pub(super) struct Release(pub std::sync::Arc<Share>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}
/// Puestos ocupados, además del que ya tenga el intérprete.
pub(super) struct Seat<'a>(&'a Share, pub usize);
impl Drop for Seat<'_> {
    fn drop(&mut self) {
        let mut places = self.0.places();
        places.drawing -= self.1;
        for _ in 0..self.1 {
            self.0.wake(&places);
        }
    }
}
impl centollo_raster::Crew for Share {
    fn join(&self, left: &dyn Fn() -> bool, work: &mut dyn FnMut()) {
        if let Some(_seat) = Share::join(self, left) {
            work();
        }
    }
    fn ready(&self) {
        self.release();
    }
    fn done(&self) {
        self.recheck();
    }
}
#[cfg(feature = "flate")]
impl scan_inflate::Gate for Share {
    fn enter(&self) {
        let mut places = self.places();
        while places.decoding + places.drawing >= self.all
            || places.waiting > 0 && places.decoding >= self.least
        {
            places = self
                .decoders
                .wait(places)
                .unwrap_or_else(PoisonError::into_inner);
        }
        places.decoding += 1;
        self.wake(&places);
    }
    fn leave(&self) {
        let mut places = self.places();
        places.decoding -= 1;
        self.wake(&places);
    }
}

const BLOCK: usize = 1 << 20;
/// Tamaño de los bloques que recibe el intérprete. Con más texto a la vista
/// cada reparto entre hilos dura más y se crean menos veces.
fn block(len: usize) -> usize {
    match len {
        LONG.. => 4 * BLOCK,
        _ => BLOCK,
    }
}

#[cfg(feature = "flate")]
fn produce(
    doc: &super::Document,
    range: std::ops::Range<usize>,
    limit: usize,
    share: &Share,
    mut send: impl FnMut(&mut Vec<u8>, usize) -> Result<()>,
) -> Result<()> {
    let mut sent = 0;
    let size = block(range.len());
    if share.most > 1 {
        let read = |offset: usize, buf: &mut [u8]| {
            doc.bytes()
                .read_exact_at(buf, (range.start + offset) as u64)
                .ok()
        };
        let data = &doc.bytes()[range.clone()];
        // Reservar el prefijo para lo que el intérprete deje por leer. El lector
        // puede quedarse con este bloque sin desplazar su contenido.
        let prefix = 64 + (size >> 5);
        let shape = scan_inflate::Blocks {
            size,
            prefix,
            limit,
        };
        let mut failure = None;
        let complete =
            scan_inflate::content_at(data, share.most, Some(share), &read, shape, |block| {
                sent += block.len() - prefix;
                send(block, prefix).map_err(|e| failure = Some(e)).ok()
            });
        if let Some(e) = failure {
            return Err(e);
        }
        if complete.is_some() {
            return Ok(());
        }
    }
    // Una frontera no localizable permite volver a la lectura normal.
    // Verificar el flujo entero, saltando solo los bloques completos ya
    // enlazados en orden. El último bloque parcial aún no se ha entregado.
    blocks(doc, range, limit, size, |part| {
        if sent > 0 {
            if part.len() != size {
                return Err(Incomplete);
            }
            sent -= size;
            return Ok(());
        }
        send(part, 0)
    })?;
    if sent > 0 {
        return Err(Incomplete);
    }
    Ok(())
}
pub(super) enum Piece<'a> {
    Slice(&'a [u8]),
    #[cfg(feature = "flate")]
    Block(&'a mut Vec<u8>, usize),
}
impl Piece<'_> {
    /// Devolver dónde empieza el contenido unido y cuántos bytes nuevos
    /// se leyeron. El prefijo de reserva nunca se interpreta como PDF.
    pub fn append(self, tail: &mut Vec<u8>) -> (usize, usize) {
        let data = match self {
            Self::Slice(bytes) => bytes,
            #[cfg(feature = "flate")]
            Self::Block(block, head) => {
                if let Some(start) = head.checked_sub(tail.len()) {
                    let added = block.len() - head;
                    block[start..head].copy_from_slice(tail);
                    std::mem::swap(block, tail);
                    return (start, added);
                }
                &block[head..]
            }
        };
        tail.extend_from_slice(data);
        (0, data.len())
    }
}
/// Bytes comprimidos desde los que el contenido llega en bloques que se pueden
/// repartir entre hilos.
#[cfg(feature = "flate")]
const SPLIT: usize = 64 << 10;
/// Desacoplar la expansión de flujos largos del barrido de geometría.
/// La cola tiene capacidad fija y el productor se detiene al cancelar.
/// El segundo argumento de `emit` son los puestos que siguen ocupados. Ninguno
/// si los productores han terminado, o van por delante y esperan sitio en la
/// cola.
pub(super) fn content(
    d: &Dict,
    doc: &super::Document,
    (id, range): (centollo_syntax::Id, std::ops::Range<usize>),
    limit: usize,
    share: &Share,
    form: bool,
    mut emit: impl FnMut(Piece<'_>, usize) -> Result<()>,
) -> Result<()> {
    let busy = share.most;
    if doc.access().is_some() {
        let clear =
            doc.index()
                .stream_data(doc.bytes(), id, d, range, doc.options().surface_bytes)?;
        return visit(d, &clear, limit, |p| emit(Piece::Slice(p), busy));
    }
    let source = &doc.bytes()[range.clone()];
    #[cfg(feature = "flate")]
    if doc.preview() && source.len() < limits::UNFINISHED && sync_end(d, source) {
        return inflate_stream(source, limit, true, |p| emit(Piece::Slice(p), busy));
    }
    if share.most == 0 {
        #[cfg(feature = "flate")]
        if source.len() >= SPLIT && flate_only(d) && d.opt("F").is_none() {
            // Con cualquier número de hilos, los mismos bloques.
            let size = block(range.len());
            return blocks(doc, range, limit, size, |part| {
                emit(Piece::Slice(part), busy)
            });
        }
        // Sin comprimir ya está entero. Los bloques son los mismos que con Flate.
        if d.opt("Filter").is_none() && d.opt("F").is_none() && source.len() <= limit {
            return source
                .chunks(block(source.len()))
                .try_for_each(|part| emit(Piece::Slice(part), busy));
        }
        if !form {
            return visit(d, source, limit, |p| emit(Piece::Slice(p), busy));
        }
        // Una cadena de filtros ya tiene el flujo entero en memoria. Entregar
        // bloques como los de Flate permite repartir también estas series.
        return chain(
            d,
            source,
            limit,
            Reading::Strict,
            block(source.len()),
            |part| emit(Piece::Slice(part), busy),
        );
    }
    #[cfg(not(feature = "flate"))]
    return visit(d, source, limit, |part| emit(Piece::Slice(part), busy));
    #[cfg(feature = "flate")]
    std::thread::scope(|scope| {
        // El productor entrega el propio bloque de salida del decodificador.
        // Las lecturas posicionales evitan incorporar todo el PDF al RSS.
        use std::sync::mpsc::TryRecvError;
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let (recycle, free) = std::sync::mpsc::sync_channel(3);
        let producer = scope.spawn(move || {
            let _stage = stage(Stage::Inflate);
            produce(doc, range, limit, share, |chunk, head| {
                let _stage = stage(Stage::Wait);
                tx.send((std::mem::take(chunk), head))
                    .map_err(|_| Incomplete)?;
                *chunk = free.try_recv().unwrap_or_default();
                Ok(())
            })
        });
        let receive = || {
            let _stage = stage(Stage::Wait);
            share.idle(|| rx.recv().ok())
        };
        let mut next = receive();
        while let Some((mut part, head)) = next {
            // Con el canal cerrado y vacío este es el último bloque. Esperar
            // la salida del productor permite ceder ya todos sus puestos.
            let ahead = rx.try_recv();
            if matches!(ahead, Err(TryRecvError::Disconnected)) {
                let end = producer.join().map_err(|_| Incomplete)?;
                emit(Piece::Block(&mut part, head), 0)?;
                return end;
            }
            // Con varios productores `Share` limita a los que trabajan.
            let busy = match ahead {
                Ok(_) if !share.shared() => 0,
                _ => busy,
            };
            emit(Piece::Block(&mut part, head), busy)?;
            let _ = recycle.try_send(part);
            next = ahead.ok().or_else(receive);
        }
        producer.join().map_err(|_| Incomplete)?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use centollo_syntax::Cursor;

    #[cfg(feature = "flate")]
    #[test]
    fn short_flate_streams_keep_limits_and_errors_at_the_buffer_boundary() {
        use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};
        for len in [0, 1, 4095, 4096, 4097, 8192, 131072] {
            let raw = vec![b'x'; len];
            let mut storage = vec![0; compress_bound(len)];
            let (src, status) = compress_slice(&mut storage, &raw, DeflateConfig::new(6));
            assert_eq!(status, ReturnCode::Ok);
            assert!(src.len() <= 1024);
            let result = inflate_whole(src, usize::MAX).unwrap();
            assert_eq!(result, raw);
            if len <= 4096 {
                assert!(result.capacity() <= 4096);
            }
            assert_eq!(inflate_whole(src, len).unwrap(), raw);
            if len != 0 {
                assert_eq!(
                    inflate_whole(src, len - 1),
                    Err(Limit("bytes decodificados"))
                );
            }
            if len <= 8192 {
                assert_eq!(
                    inflate_whole(&src[..src.len() - 2], usize::MAX),
                    Err(Incomplete)
                );
            }
            *src.last_mut().unwrap() ^= 1;
            assert_eq!(inflate_whole(src, usize::MAX), Err(Invalid("Flate")));
        }
    }

    #[test]
    fn lzw_reuses_output_and_preserves_partial_words() {
        // Borrar, A, B, AB, ABA (la entrada que se está creando), fin.
        let data = b"\x80\x10\x48\x50\x28\x24\x04";
        let expected = b"ABABABA";
        for limit in 0..=expected.len() {
            let mut out = Vec::new();
            let result = lzw(data, &mut out, 1, limit);
            assert_eq!(out, expected[..limit]);
            if limit < expected.len() {
                assert_eq!(result, Err(Limit("bytes decodificados")));
            } else {
                result.unwrap();
            }
        }
        let filter = Cursor::new(b"<</Filter /LZWDecode>>").value().unwrap();
        let d = filter.dict().unwrap();
        let truncated = &data[..6];
        assert_eq!(decode(d, truncated, 7), Err(Incomplete));
        assert_eq!(decode_view(d, truncated, 7).unwrap(), expected);
        assert_eq!(decode_prefix(d, data, 5).unwrap(), b"ABABA");
        assert_eq!(decode_view(d, data, 6), Err(Limit("bytes decodificados")));
    }

    #[test]
    fn lzw_clear_discards_old_entries() {
        // A, AA, borrar, 258. No hay palabra anterior tras el borrado.
        let mut out = Vec::new();
        assert_eq!(
            lzw(b"\x20\xc0\xa0\x10\x20", &mut out, 1, 10),
            Err(Invalid("LZW"))
        );
        assert_eq!(out, b"AAA");
        // Borrar, A, 259. Se ha saltado la entrada 258.
        assert_eq!(
            lzw(b"\x80\x10\x60\x60", &mut out, 1, 10),
            Err(Invalid("LZW"))
        );
        assert_eq!(out, b"AAAA");
        assert_eq!(lzw(&[], &mut out, 2, 10), Err(Invalid("EarlyChange")));
    }

    #[test]
    fn lzw_widths_full_dictionary_and_reset() {
        for early in [0, 1] {
            let mut data = Vec::new();
            let mut bit = 0usize;
            let mut put = |code: usize, width| {
                for shift in (0..width).rev() {
                    if bit.is_multiple_of(8) {
                        data.push(0u8);
                    }
                    data[bit / 8] |= (((code >> shift) & 1) as u8) << (7 - bit % 8);
                    bit += 1;
                }
            };
            let mut expected = Vec::new();
            for i in 0..4000 {
                let width = match i + early {
                    0..=254 => 9,
                    255..=766 => 10,
                    767..=1790 => 11,
                    _ => 12,
                };
                put(i % 256, width);
                expected.push(i as u8);
            }
            put(4095, 12);
            expected.extend_from_within(3837..3839);
            put(256, 12);
            for code in [90, 258, 259, 257] {
                put(code, 9);
            }
            expected.extend_from_slice(b"ZZZZZZ");
            let mut out = Vec::new();
            lzw(&data, &mut out, early, expected.len()).unwrap();
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn paeth_thresholds_match_distances_and_ties() {
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                for c in [0, 1, 84, 85, 127, 170, 254, 255, a, b] {
                    let p = i16::from(a) + i16::from(b) - i16::from(c);
                    let distance = |v| (p - i16::from(v)).abs();
                    let expected = if distance(a) <= distance(b).min(distance(c)) {
                        a
                    } else if distance(b) <= distance(c) {
                        b
                    } else {
                        c
                    };
                    assert_eq!(nearest(a, b, c), expected);
                }
            }
        }
    }
    #[cfg(feature = "flate")]
    #[test]
    fn joined_blocks_keep_only_unfinished_tokens_and_never_count_padding() {
        for n in [0, 1, 63, 64, 65, 1234] {
            let mut old = vec![b'X'; n];
            let mut block = vec![0; 64];
            block.extend_from_slice(b"abc");
            let (start, added) = Piece::Block(&mut block, 64).append(&mut old);
            assert_eq!(added, 3);
            assert_eq!(start, 64usize.saturating_sub(n));
            assert_eq!(&old[start..start + n], vec![b'X'; n]);
            assert_eq!(&old[start + n..], b"abc");
        }
    }
    #[cfg(feature = "flate")]
    #[test]
    fn large_streams_share_workers_and_respect_the_surface_budget() {
        mod support {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
        }
        use super::super::{Document, Options};
        let filter = Cursor::new(b"<</Filter /FlateDecode>>").value().unwrap();
        let dict = filter.dict().unwrap();
        let doc = |surface_bytes| {
            Document::from_bytes_with(
                support::scene(&[support::PAINT], false),
                Options {
                    surface_bytes,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let normal = doc(SPACE);
        for (workers, expected) in [
            (1, 0),
            (3, 0),
            (4, 1),
            (7, 1),
            (8, 4),
            (9, 4),
            (10, 5),
            (15, 5),
            (16, 6),
            (17, 7),
            (32, 7),
        ] {
            let count = producers(dict, &normal, LONG, workers).0;
            assert_eq!(count, expected);
            assert!(count < workers);
        }
        assert_eq!(producers(dict, &normal, LONG - 1, 12).0, 1);
        assert_eq!(producers(dict, &normal, (1 << 30) + 1, 12).0, 1);
        assert_eq!(producers(dict, &doc(SPACE - 1), LONG, 12).0, 1);
    }
    #[test]
    fn tiff_components_packing_and_padding() {
        for (bits, colors, width, from, to) in [
            (1, 1, 5, vec![0b11010001], vec![0b10011001]),
            (2, 1, 3, vec![0b01110111], vec![0b01000111]),
            (4, 2, 2, vec![0x1f, 0x21], vec![0x1f, 0x30]),
            (8, 2, 2, vec![1, 255, 2, 1], vec![1, 255, 3, 0]),
            (16, 1, 2, vec![0, 255, 0, 3], vec![0, 255, 1, 2]),
        ] {
            let d = format!(
                "<< /Predictor 2 /Columns {width} /Colors {colors} /BitsPerComponent {bits} >>"
            );
            let params = Cursor::new(d.as_bytes()).value().unwrap();
            let mut rows = from.repeat(2);
            predict(&mut rows, params.dict().unwrap(), false).unwrap();
            assert_eq!(rows, to.repeat(2));
            if from.len() > 1 {
                let mut short = from;
                short.pop();
                assert_eq!(
                    predict(&mut short, params.dict().unwrap(), false),
                    Err(Incomplete)
                );
            }
        }
    }
    #[test]
    fn content_batches_chained_filters_without_changing_the_stream_limit() {
        let filter = Cursor::new(b"<</Filter [/ASCIIHexDecode /ASCIIHexDecode]>>")
            .value()
            .unwrap();
        let dict = filter.dict().unwrap();
        let bytes = b"3431".repeat(BLOCK + 13);
        let mut lengths = vec![];
        chain(
            dict,
            &bytes,
            bytes.len(),
            Reading::Strict,
            block(bytes.len()),
            |part| {
                assert!(part.iter().all(|&b| b == b'A'));
                lengths.push(part.len());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(lengths, [BLOCK + 13]);
        assert!(chain(dict, &bytes, BLOCK, Reading::Strict, BLOCK, |_| Ok(())).is_err());
    }
    #[test]
    fn chains() {
        let v = Cursor::new(b"<</Filter [/ASCIIHexDecode /RunLengthDecode]>>")
            .value()
            .unwrap();
        assert_eq!(
            decode(v.dict().unwrap(), b"FE41 0042 80>", 5).unwrap(),
            b"AAAB"
        );
        assert!(decode(v.dict().unwrap(), b"FE41004280>", 3).is_err());
    }
    #[test]
    fn rows() {
        let v = Cursor::new(b"<</Predictor 12 /Columns 3>>")
            .value()
            .unwrap();
        let mut data = vec![1, 1, 1, 1, 2, 1, 2, 3];
        predict(&mut data, v.dict().unwrap(), false).unwrap();
        assert_eq!(data, [1, 2, 3, 2, 4, 6]);
    }

    #[cfg(feature = "simd")]
    #[test]
    fn png_sub_preserves_each_channel_across_vector_boundaries() {
        fn check<const N: usize>() {
            for pixels in 125..=290 {
                let mut row: Vec<u8> = (0..pixels * N).map(|i| (i * 197 + i / 7) as u8).collect();
                let mut expected = row.clone();
                for i in N..expected.len() {
                    expected[i] = expected[i].wrapping_add(expected[i - N]);
                }
                super::png_pixels::<N>(&mut row, &[], 1);
                assert_eq!(row, expected);
            }
        }
        check::<1>();
        check::<3>();
        check::<4>();
    }

    #[test]
    fn predictors_survive_every_chunk_boundary() {
        let check = |params: &[u8], encoded: &[u8], plain: &[u8]| {
            let v = Cursor::new(params).value().unwrap();
            let params = v.dict().unwrap();
            let predictor = Predictor::parse(params).unwrap().unwrap();
            assert_eq!(predictor.input_len(plain.len()).unwrap(), encoded.len());
            assert!(predictor.input_len(plain.len() - 1).is_err());
            let mut buf = encoded.to_vec();
            predict(&mut buf, params, false).unwrap();
            assert_eq!(buf, plain);
            for n in 1..=encoded.len() {
                let mut out = Vec::new();
                predictor
                    .stream(|push| encoded.chunks(n).try_for_each(push), &mut |row| {
                        out.extend_from_slice(row);
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(out, plain);
            }
            assert!(
                predictor
                    .stream(|push| push(&encoded[1..]), &mut |_| Ok(()))
                    .is_err()
            );
            assert!(
                predictor
                    .stream(|push| push(encoded), &mut |_| Err(Limit("cancelado")))
                    .is_err()
            );
        };
        // None, Sub, Up, Average y Paeth. La primera columna carece de vecino izquierdo.
        check(
            b"<</Predictor 15 /Columns 3>>",
            &[0, 2, 4, 8, 1, 3, 2, 4, 2, 1, 1, 1, 3, 2, 1, 3, 4, 1, 2, 3],
            &[2, 4, 8, 3, 5, 9, 4, 6, 10, 4, 6, 11, 5, 8, 14],
        );
        check(
            b"<</Predictor 2 /Columns 2 /BitsPerComponent 16>>",
            &[0, 255, 0, 2, 255, 255, 0, 1],
            &[0, 255, 1, 1, 255, 255, 0, 0],
        );
        check(
            b"<</Predictor 2 /Columns 3 /BitsPerComponent 4>>",
            &[0x12, 0x3a, 0xf1, 0x1b],
            &[0x13, 0x6a, 0xf0, 0x1b],
        );
    }

    #[test]
    fn single_flate_predictor_rejects_bad_rows_and_skips_filter_chains() {
        let image = Cursor::new(b"<</Filter [/Fl] /DP [<</Predictor 12 /Columns 2>>]>>")
            .value()
            .unwrap();
        let p = Predictor::image(image.dict().unwrap()).unwrap().unwrap();
        assert!(p.stream(|push| push(&[5, 0, 0]), &mut |_| Ok(())).is_err());
        let chain = Cursor::new(b"<</Filter [/AHx /Fl] /DecodeParms [null <</Predictor 15>>]>>")
            .value()
            .unwrap();
        assert!(Predictor::image(chain.dict().unwrap()).unwrap().is_none());
    }
}
