use crate::trace::{Stage, stage};
use centollo_syntax::{Dict, Error::*, Keys, Result, Value, space};
use std::borrow::Cow;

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
pub fn visit(
    d: &Dict,
    source: &[u8],
    limit: usize,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let _stage = stage(Stage::Inflate);
    if d.opt("F").is_some() {
        return Err(Unsupported("flujo externo"));
    }
    if flate_only(d) {
        return inflate(source, limit, emit);
    }
    let Some(filter) = d.opt("Filter") else {
        if source.len() > limit {
            return Err(Limit("flujo"));
        }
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
            Some(x) => x.dict()?,
        };
        let mut out = Vec::new();
        match key.name()? {
            b"FlateDecode" | b"Fl" => {
                inflate(&buf, limit, |bytes| extend(&mut out, bytes, limit))?;
                predict(&mut out, p)?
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
                    let v = (b as char).to_digit(16).ok_or(Invalid("ASCIIHex"))? as u8;
                    if let Some(h) = high.take() {
                        extend(&mut out, &[h | v], limit)?
                    } else {
                        high = Some(v << 4)
                    }
                }
                if let Some(h) = high {
                    extend(&mut out, &[h], limit)?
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
                        extend(&mut out, &[0; 4], limit)?;
                        continue;
                    }
                    if !(b'!'..=b'u').contains(&c) {
                        return Err(Invalid("ASCII85"));
                    }
                    n = n * 85 + u64::from(c - b'!');
                    len += 1;
                    if len == 5 {
                        extend(
                            &mut out,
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
                        &mut out,
                        &u32::try_from(n)
                            .map_err(|_| Invalid("ASCII85"))?
                            .to_be_bytes()[..len - 1],
                        limit,
                    )?
                }
            }
            b"RunLengthDecode" | b"RL" => {
                let mut data = &buf[..];
                while let Some((&n, rest)) = data.split_first() {
                    if n == 128 {
                        break;
                    }
                    if n < 128 {
                        let (head, tail) =
                            rest.split_at_checked(n as usize + 1).ok_or(Incomplete)?;
                        extend(&mut out, head, limit)?;
                        data = tail
                    } else {
                        let (&b, tail) = rest.split_first().ok_or(Incomplete)?;
                        extend(&mut out, &[b; 128][..257 - n as usize], limit)?;
                        data = tail
                    }
                }
            }
            b"LZWDecode" | b"LZW" => {
                lzw(&buf, &mut out, param(p, "EarlyChange", 1)?, limit)?;
                predict(&mut out, p)?
            }
            _ => return Err(Unsupported("filtro de flujo")),
        }
        buf = Cow::Owned(out);
    }
    if buf.len() > limit {
        return Err(Limit("flujo"));
    }
    for b in buf.chunks(65536) {
        emit(b)?
    }
    Ok(())
}
fn extend(out: &mut Vec<u8>, b: &[u8], max: usize) -> Result<()> {
    if b.len() > max.saturating_sub(out.len()) {
        return Err(Limit("bytes decodificados"));
    }
    out.try_reserve(b.len())
        .map_err(|_| Limit("bytes decodificados"))?;
    out.extend_from_slice(b);
    Ok(())
}
#[cfg(not(feature = "flate"))]
fn inflate(_: &[u8], _: usize, _: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    Err(Unsupported("Flate"))
}
#[cfg(feature = "flate")]
fn inflate(src: &[u8], mut limit: usize, mut emit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
    let mut block = vec![0; 65536];
    loop {
        let (n, end) = decoder.read(src, &mut block).ok_or(Invalid("Flate"))?;
        limit = limit.checked_sub(n).ok_or(Limit("bytes decodificados"))?;
        if n > 0 {
            emit(&block[..n])?
        }
        if end {
            break;
        }
        if n == 0 {
            return Err(Incomplete);
        }
    }
    Ok(())
}
fn param(p: &Dict, key: &str, default: usize) -> Result<usize> {
    Ok(p.opt(key).map(Value::uint).transpose()?.unwrap_or(default))
}
fn lzw(src: &[u8], out: &mut Vec<u8>, early: usize, limit: usize) -> Result<()> {
    if early > 1 {
        return Err(Invalid("EarlyChange"));
    }
    let mut table: Vec<Vec<u8>> = (0..=255).map(|x| vec![x]).collect();
    table.resize(258, vec![]);
    let (mut width, mut bit) = (9, 0);
    let mut last: Option<usize> = None;
    loop {
        let mut code = 0;
        for _ in 0..width {
            code =
                (code << 1) | ((src.get(bit / 8).ok_or(Incomplete)? >> (7 - bit % 8)) & 1) as usize;
            bit += 1;
        }
        match code {
            256 => {
                table.truncate(258);
                last = None;
                width = 9;
                continue;
            }
            257 => return Ok(()),
            _ => {}
        }
        if code > table.len() {
            return Err(Invalid("LZW"));
        }
        if let Some(prev) = last
            && table.len() < 4096
        {
            let mut s = table[prev].clone();
            let first = table.get(code).map_or(s[0], |t| t[0]);
            s.push(first);
            table.push(s);
            if width < 12 && table.len() + early == (1 << width) {
                width += 1
            }
        }
        extend(out, table.get(code).ok_or(Invalid("LZW"))?, limit)?;
        last = Some(code);
    }
}
fn predict(data: &mut Vec<u8>, p: &Dict) -> Result<()> {
    let kind = param(p, "Predictor", 1)?;
    if kind == 1 {
        return Ok(());
    }
    let (b, c, w) = (
        param(p, "BitsPerComponent", 8)?,
        param(p, "Colors", 1)?,
        param(p, "Columns", 1)?,
    );
    if !matches!(b, 1 | 2 | 4 | 8 | 16) || !(1..=32).contains(&c) || !(1..=16777216).contains(&w) {
        return Err(Invalid("predictor"));
    }
    let line = (b * c).checked_mul(w).ok_or(Limit("fila"))?.div_ceil(8);
    let stride = (b * c).div_ceil(8);
    if kind == 2 {
        if !data.len().is_multiple_of(line) {
            return Err(Incomplete);
        }
        for row in data.chunks_exact_mut(line) {
            match b {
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
                    let mask = (1u8 << b) - 1;
                    let mut previous = [0u8; 32];
                    for i in 0..w * c {
                        let shift = 8 - b - (i * b % 8);
                        let v = &mut row[i * b / 8];
                        let prev = &mut previous[i % c];
                        *prev = ((*v >> shift) & mask).wrapping_add(*prev) & mask;
                        *v = (*v & !(mask << shift)) | (*prev << shift);
                    }
                }
            }
        }
        return Ok(());
    }
    if !(10..=15).contains(&kind) {
        return Err(Unsupported("predictor"));
    }
    if !data.len().is_multiple_of(line + 1) {
        return Err(Incomplete);
    }
    let mut dst = 0;
    for off in (0..data.len()).step_by(line + 1) {
        let t = data[off];
        for i in 0..line {
            let a = if i >= stride { data[dst - stride] } else { 0 };
            let u = if dst >= line { data[dst - line] } else { 0 };
            let l = if i >= stride && dst >= line {
                data[dst - line - stride]
            } else {
                0
            };
            let value = match t {
                0 => 0,
                1 => a,
                2 => u,
                3 => ((u16::from(a) + u16::from(u)) / 2) as u8,
                4 => {
                    let x = a as i32 - l as i32;
                    let y = u as i32 - l as i32;
                    if y.abs() <= x.abs().min((x + y).abs()) {
                        a
                    } else if x.abs() <= (x + y).abs() {
                        u
                    } else {
                        l
                    }
                }
                _ => return Err(Invalid("predictor PNG")),
            };
            data[dst] = data[off + 1 + i].wrapping_add(value);
            dst += 1;
        }
    }
    data.truncate(dst);
    Ok(())
}
#[cfg(feature = "flate")]
pub(super) fn window(
    doc: &super::Document,
    range: std::ops::Range<usize>,
    limit: usize,
    mut consume: impl FnMut(&mut Vec<u8>) -> Result<()>,
) -> Result<()> {
    let _stage = stage(Stage::Inflate);
    let mut decoder = scan_inflate::Decoder::new().ok_or(Limit("Flate"))?;
    let mut input = vec![0; BLOCK];
    let mut remaining = limit;
    let (mut offset, mut cursor, mut available) = (range.start, 0, 0);
    let mut chunk = vec![0; BLOCK];
    let mut filled = 0;
    loop {
        if cursor == available && offset < range.end {
            available = input.len().min(range.end - offset);
            doc.0
                .bytes
                .read_exact_at(&mut input[..available], offset as u64)
                .map_err(|_| Incomplete)?;
            offset += available;
            cursor = 0;
        }
        let (used, n, end) = decoder
            .read_window(&input[cursor..available], &mut chunk[filled..])
            .ok_or(Invalid("Flate"))?;
        remaining = remaining
            .checked_sub(n)
            .ok_or(Limit("bytes decodificados"))?;
        cursor += used;
        filled += n;
        if filled == BLOCK || end {
            chunk.truncate(filled);
            if filled > 0 {
                consume(&mut chunk)?;
            }
            if end {
                return Ok(());
            }
            chunk.resize(BLOCK, 0);
            filled = 0;
        } else if used == 0 && n == 0 {
            return Err(Incomplete);
        }
    }
}
// La expansión se descuenta del cupo de la vista, incluido el productor.
// La reserva opcional cubre los dos búferes de hasta 4 MiB por puesto, las
// ventanas de entrada y el historial de los bloques especulativos.
pub(super) fn producers(
    d: &Dict,
    doc: &super::Document,
    len: usize,
    workers: usize,
) -> (usize, Option<super::budget::Reservation>) {
    if !cfg!(feature = "flate")
        || doc.access().is_some()
        || len < 4 << 20
        || workers < 4
        || !flate_only(d)
        || d.opt("F").is_some()
    {
        return (0, None);
    }
    const SPACE: usize = 80 << 20;
    if (32 << 20..=128 << 20).contains(&len)
        && workers >= 8
        && doc.0.options.surface_bytes >= SPACE
        && let Ok(space) = doc.reserve(SPACE)
    {
        // El decodificador paralelo necesita al menos cuatro puestos.
        // Mantener cuatro o más para interpretar y dibujar al mismo tiempo.
        return (
            workers
                .saturating_sub(10)
                .clamp(if workers >= 12 { 5 } else { 4 }, 7),
            space,
        );
    }
    (1, None)
}

#[cfg(feature = "flate")]
const BLOCK: usize = 1 << 20;

#[cfg(feature = "flate")]
fn produce(
    doc: &super::Document,
    range: std::ops::Range<usize>,
    limit: usize,
    threads: usize,
    mut send: impl FnMut(&mut Vec<u8>, usize) -> Result<()>,
) -> Result<()> {
    let mut sent = 0;
    if threads > 1 {
        let read = |offset: usize, buf: &mut [u8]| {
            doc.0
                .bytes
                .read_exact_at(buf, (range.start + offset) as u64)
                .ok()
        };
        let data = &doc.0.bytes[range.clone()];
        // Reservar el prefijo para el último token incompleto. El lector
        // puede quedarse con este bloque sin desplazar su contenido.
        const PREFIX: usize = 64;
        let mut block = Vec::with_capacity(BLOCK + PREFIX);
        block.resize(PREFIX, 0);
        let mut filled = 0;
        let mut failure = None;
        let complete = scan_inflate::content_at(data, threads, &read, |_, parts| {
            for part in parts {
                let mut bytes = part.bytes();
                if bytes.len() > limit - sent - filled {
                    failure = Some(Limit("bytes decodificados"));
                    return None;
                }
                while !bytes.is_empty() {
                    let n = (BLOCK - filled).min(bytes.len());
                    block.extend_from_slice(&bytes[..n]);
                    filled += n;
                    bytes = &bytes[n..];
                    if filled == BLOCK {
                        if let Err(e) = send(&mut block, PREFIX) {
                            failure = Some(e);
                            return None;
                        }
                        sent += BLOCK;
                        block.clear();
                        block.resize(PREFIX, 0);
                        filled = 0;
                    }
                }
            }
            Some(())
        });
        if let Some(e) = failure {
            return Err(e);
        }
        if complete.is_some() {
            if filled > 0 {
                send(&mut block, PREFIX)?;
            }
            return Ok(());
        }
    }
    // Una frontera no localizable permite volver a la lectura normal.
    // Verificar el flujo entero, saltando solo los bloques completos ya
    // enlazados en orden. El último bloque parcial aún no se ha entregado.
    window(doc, range, limit, |part| {
        if sent > 0 {
            if part.len() != BLOCK {
                return Err(Invalid("Flate"));
            }
            sent -= BLOCK;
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
/// Desacoplar la expansión de flujos largos del barrido de geometría.
/// La cola tiene capacidad fija y el productor se detiene al cancelar.
/// El segundo argumento de `emit` indica que los productores han terminado y
/// que sus puestos vuelven a estar libres.
pub(super) fn content(
    d: &Dict,
    doc: &super::Document,
    (id, range): (centollo_syntax::Id, std::ops::Range<usize>),
    limit: usize,
    workers: usize,
    mut emit: impl FnMut(Piece<'_>, bool) -> Result<()>,
) -> Result<()> {
    if doc.access().is_some() {
        let clear =
            doc.0
                .index
                .stream_data(&doc.0.bytes, id, d, range, doc.0.options.surface_bytes)?;
        return visit(d, &clear, limit, |p| emit(Piece::Slice(p), false));
    }
    let source = &doc.0.bytes[range.clone()];
    if workers == 0 {
        #[cfg(feature = "flate")]
        if source.len() >= 4 << 20 && flate_only(d) && d.opt("F").is_none() {
            return window(doc, range, limit, |part| emit(Piece::Slice(part), false));
        }
        return visit(d, source, limit, |part| emit(Piece::Slice(part), false));
    }
    #[cfg(not(feature = "flate"))]
    return visit(d, source, limit, |part| emit(Piece::Slice(part), false));
    #[cfg(feature = "flate")]
    std::thread::scope(|scope| {
        // El productor entrega el propio bloque de salida del decodificador.
        // Las lecturas posicionales evitan incorporar todo el PDF al RSS.
        use std::sync::mpsc::TryRecvError;
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let (recycle, free) = std::sync::mpsc::sync_channel(3);
        let producer = scope.spawn(move || {
            let _stage = stage(Stage::Inflate);
            produce(doc, range, limit, workers, |chunk, head| {
                let _stage = stage(Stage::Wait);
                tx.send((std::mem::take(chunk), head))
                    .map_err(|_| Incomplete)?;
                *chunk = free.try_recv().unwrap_or_default();
                Ok(())
            })
        });
        let receive = || {
            let _stage = stage(Stage::Wait);
            rx.recv().ok()
        };
        let mut next = receive();
        while let Some((mut part, head)) = next {
            // Con el canal cerrado y vacío este es el último bloque. Esperar
            // la salida del productor permite ceder ya todos sus puestos.
            let ahead = rx.try_recv();
            if matches!(ahead, Err(TryRecvError::Disconnected)) {
                let end = producer.join().map_err(|_| Incomplete)?;
                emit(Piece::Block(&mut part, head), true)?;
                return end;
            }
            emit(Piece::Block(&mut part, head), false)?;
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
        let normal = doc(80 << 20);
        for (workers, expected) in [
            (1, 0),
            (3, 0),
            (4, 1),
            (7, 1),
            (8, 4),
            (9, 4),
            (10, 4),
            (11, 4),
            (12, 5),
            (13, 5),
            (14, 5),
            (15, 5),
            (16, 6),
            (32, 7),
        ] {
            let count = producers(dict, &normal, 32 << 20, workers).0;
            assert_eq!(count, expected);
            assert!(count < workers);
        }
        assert_eq!(producers(dict, &normal, (32 << 20) - 1, 12).0, 1);
        assert_eq!(producers(dict, &normal, (128 << 20) + 1, 12).0, 1);
        assert_eq!(producers(dict, &doc((80 << 20) - 1), 32 << 20, 12).0, 1);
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
            predict(&mut rows, params.dict().unwrap()).unwrap();
            assert_eq!(rows, to.repeat(2));
            if from.len() > 1 {
                let mut short = from;
                short.pop();
                assert_eq!(predict(&mut short, params.dict().unwrap()), Err(Incomplete));
            }
        }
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
        predict(&mut data, v.dict().unwrap()).unwrap();
        assert_eq!(data, [1, 2, 3, 2, 4, 6]);
    }
}
