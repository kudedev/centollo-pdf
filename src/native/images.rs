use super::{Document, Error, Result, Stats, filters};
use centollo_raster::{Canvas, Matrix};
use centollo_syntax::{Dict, Error as Syntax, Keys, Value};

#[cfg(feature = "icc")]
mod icc;
pub(super) mod palette;
#[cfg(feature = "flate")]
mod reduce;
#[cfg(feature = "flate")]
mod window;
pub(super) enum Input<'a> {
    Object(std::ops::Range<usize>),
    Inline(&'a [u8]),
}
impl Input<'_> {
    fn data<'a>(&'a self, doc: &'a Document) -> &'a [u8] {
        match self {
            Self::Object(range) => &doc.0.bytes[range.clone()],
            Self::Inline(bytes) => bytes,
        }
    }
}
#[derive(PartialEq)]
struct Key {
    offset: usize,
    size: [usize; 2],
    tint: [u8; 3],
}
#[derive(Default)]
pub(super) struct Cache {
    #[cfg(feature = "flate")]
    scan: Option<window::Scan>,
    images: std::collections::VecDeque<(Key, Image)>,
    pub(super) bytes: usize,
}
impl Cache {
    fn take(&mut self, key: &Key) -> Option<Image> {
        let pos = self.images.iter().position(|(k, _)| k == key)?;
        let (_, img) = self.images.remove(pos)?;
        self.bytes -= img.data.len() * 4;
        Some(img)
    }
    pub(super) fn trim(&mut self, limit: usize) {
        #[cfg(feature = "flate")]
        self.trim_scan(limit);
        while self.bytes > limit {
            if let Some((_, last)) = self.images.pop_back() {
                self.bytes -= last.data.len() * 4
            } else {
                break;
            }
        }
    }
    fn put(&mut self, key: Key, mut img: Image, limit: usize) {
        let cost = img.data.len() * 4;
        if cost > limit {
            return;
        }
        self.trim(limit - cost);
        while self.images.len() >= 256 {
            if let Some((_, last)) = self.images.pop_back() {
                self.bytes -= last.data.len() * 4
            } else {
                break;
            }
        }
        img.data.shrink_to_fit();
        self.bytes += cost;
        self.images.push_front((key, img))
    }
}
struct Image {
    w: usize,
    h: usize,
    data: Vec<[u8; 4]>,
}
impl Image {
    fn bilinear(&self, u: f64, v: f64) -> [u8; 4] {
        let x = (u * self.w as f64 - 0.5).clamp(0., (self.w - 1) as f64);
        let y = ((1. - v) * self.h as f64 - 0.5).clamp(0., (self.h - 1) as f64);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (u, v) = (x.fract(), y.fract());
        let mut result = [0.; 4];
        for (x, y, w) in [
            (x0, y0, (1. - u) * (1. - v)),
            (x1, y0, u * (1. - v)),
            (x0, y1, (1. - u) * v),
            (x1, y1, u * v),
        ] {
            let pixel = self.data[y * self.w + x];
            let alpha = pixel[3] as f64 * w;
            for k in 0..3 {
                result[k] += pixel[k] as f64 * alpha;
            }
            result[3] += alpha;
        }
        let alpha = result[3];
        if alpha > 0. {
            for c in &mut result[..3] {
                *c /= alpha
            }
        }
        result.map(|v| v.round() as u8)
    }
    fn pixel(&self, u: f64, v: f64) -> [u8; 4] {
        let x = ((u * self.w as f64) as usize).min(self.w - 1);
        let y = (((1. - v) * self.h as f64) as usize).min(self.h - 1);
        self.data[y * self.w + x]
    }
}
pub(super) fn draw(
    doc: &Document,
    target: &mut Canvas,
    d: &Dict,
    raw: Input,
    (matrix, fill): (Matrix, centollo_raster::Ink),
    cancelled: &(dyn Fn() -> bool + Sync),
    (stats, cache): (&mut Stats, &mut Cache),
) -> Result<()> {
    if target.outside(matrix, [0., 0., 1., 1.]) {
        stats.culled += 1;
        return Ok(());
    }
    let Some(inverse) = matrix.inverse() else {
        return Ok(());
    };
    let [a, b, c, e, ..] = matrix.0;
    let size = [a.hypot(b).ceil() as usize, c.hypot(e).ceil() as usize];
    let key = if let Input::Object(range) = &raw {
        let w = doc.resolve(d.req("Width")?)?.uint()?;
        let h = doc.resolve(d.req("Height")?)?.uint()?;
        let tint = if d.opt("ImageMask") == Some(&Value::Bool(true)) {
            fill.map(|v| v.round() as u8)
        } else {
            [0; 3]
        };
        Some(Key {
            offset: range.start,
            size: [size[0].min(w), size[1].min(h)],
            tint,
        })
    } else {
        None
    };
    let image = if let Some(hit) = key.as_ref().and_then(|k| cache.take(k)) {
        stats.image_hits += 1;
        hit
    } else {
        #[cfg(feature = "flate")]
        if let (Some(scan), Some(key)) = (&cache.scan, &key)
            && (size == key.size || d.opt("Interpolate") != Some(&Value::Bool(true)))
            && d.opt("Mask").is_none()
            && d.opt("SMask").is_none()
            && scan.draw(doc, &raw, key, target, inverse, (stats, cancelled))?
        {
            return Ok(());
        }
        let mut image = read(doc, d, raw, size, cancelled, stats, cache)?;
        if d.opt("ImageMask") == Some(&Value::Bool(true)) {
            let [r, g, b] = fill.map(|v| v.round() as u8);
            for p in &mut image.data {
                *p = [r, g, b, 255 - p[0]]
            }
        }
        let soft = d.opt("SMask").filter(|v| v.name().ok() != Some(b"None"));
        if let Some(mask) = soft.or_else(|| d.opt("Mask").filter(|m| matches!(m, Value::Ref(_)))) {
            let mask = doc.object(mask.id()?)?;
            let dict = mask.value.dict()?;
            let matte = if let Some(v) = dict.opt("Matte") {
                Some(match v.array()? {
                    [g] => [g.number()?; 3],
                    [r, g, b] => [r.number()?, g.number()?, b.number()?],
                    _ => return Err(Error::Unsupported("color de Matte")),
                })
            } else {
                None
            };
            let alpha = read(
                doc,
                dict,
                Input::Object(mask.stream.ok_or(Error::Pdf("SMask"))?),
                size,
                cancelled,
                stats,
                cache,
            )?;
            for (i, p) in image.data.iter_mut().enumerate() {
                let x = (i % image.w) as f64 + 0.5;
                let y = (i / image.w) as f64 + 0.5;
                p[3] = alpha.pixel(x / image.w as f64, 1. - y / image.h as f64)[0];
                if soft.is_none() {
                    p[3] = 255 - p[3]
                }
                if let Some(matte) = matte
                    && p[3] != 0
                {
                    let f = p[3] as f64 / 255.;
                    for i in 0..3 {
                        p[i] = ((p[i] as f64 - (1. - f) * matte[i] * 255.) / f).round() as u8
                    }
                }
            }
        }
        image
    };
    let filter = d.opt("Interpolate") == Some(&Value::Bool(true))
        && (size[0] > image.w || size[1] > image.h);
    if filter || !target.blit_nearest(&image.data, image.w, inverse) {
        target.shade(|p| {
            let [u, v] = inverse.map(p);
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                return None;
            }
            Some(if filter {
                image.bilinear(u, v)
            } else {
                image.pixel(u, v)
            })
        });
    }
    if let Some(k) = key {
        cache.put(k, image, doc.0.options.cache_bytes / 3)
    }
    Ok(())
}
fn read(
    doc: &Document,
    d: &Dict,
    raw: Input,
    size: [usize; 2],
    cancelled: &(dyn Fn() -> bool + Sync),
    stats: &mut Stats,
    _cache: &mut Cache,
) -> Result<Image> {
    let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
    let w = doc.resolve(d.req("Width")?)?.uint()?;
    let h = doc.resolve(d.req("Height")?)?.uint()?;
    if w == 0 || h == 0 || w.max(h) > 262144 {
        return Err(Error::Limit("dimensiones de imagen"));
    }
    let bits = if stencil {
        1
    } else {
        d.req("BitsPerComponent")?.uint()?
    };
    if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
        return Err(Error::Unsupported("profundidad de imagen"));
    }
    let mut palette = None;
    #[cfg(feature = "icc")]
    let mut conversion = None;
    let tw = w.min(size[0].max(1));
    let channels = if stencil {
        1
    } else {
        let space = doc.resolve(d.req("ColorSpace")?)?;
        if let Value::Array(values) = space {
            if let [kind, profile] = values.as_slice()
                && kind.name()? == b"ICCBased"
            {
                #[cfg(feature = "icc")]
                {
                    let transform = icc::Conversion::new(doc, profile, tw, stats)?;
                    let n = transform.channels();
                    conversion = Some(transform);
                    n
                }
                #[cfg(not(feature = "icc"))]
                {
                    let _ = profile;
                    return Err(Error::Unsupported("ICC"));
                }
            } else {
                palette = Some(palette::indexed(doc, d, &values, bits)?);
                1
            }
        } else {
            match space.name()? {
                b"DeviceGray" => 1,
                b"DeviceRGB" => 3,
                b"DeviceCMYK" => 4,
                _ => return Err(Error::Unsupported("color de imagen")),
            }
        }
    };
    let transparent = if let Some(Value::Array(a)) = d.opt("Mask") {
        if a.len() != 2 * channels || bits != 8 {
            return Err(Error::Unsupported("rango de máscara"));
        }
        let mut bounds = [[0; 2]; 4];
        for (p, n) in bounds.iter_mut().zip(a.chunks_exact(2)) {
            *p = [n[0].uint()?, n[1].uint()?]
        }
        Some(bounds)
    } else {
        None
    };
    let mut ranges = [[0., 1.]; 4];
    if palette.is_none()
        && let Some(v) = d.opt("Decode")
    {
        let a = v.array()?;
        if a.len() != channels * 2 {
            return Err(Error::Pdf("Decode"));
        }
        for (dest, src) in ranges.iter_mut().zip(a.chunks_exact(2)) {
            *dest = [src[0].number()?, src[1].number()?]
        }
    }
    let stride = w * channels;
    let len = stride.checked_mul(h).ok_or(Error::TooLarge)?;
    let opts = &doc.0.options;
    stats.bytes_decoded = stats
        .bytes_decoded
        .checked_add(len as u64)
        .filter(|n| *n <= opts.decoded_bytes)
        .ok_or(Error::Limit("imagen decodificada"))?;
    let row_bytes = (stride * bits).div_ceil(8);
    let packed = row_bytes.checked_mul(h).ok_or(Error::TooLarge)?;
    if d.opt("Filter").is_none() && raw.data(doc).len() != packed {
        return Err(Error::Pdf("longitud de imagen"));
    }

    let th = h.min(size[1].max(1));
    let count = tw
        .checked_mul(th)
        .filter(|&v| v <= opts.surface_bytes / 4)
        .ok_or(Error::Limit("superficie de imagen"))?;
    #[cfg(feature = "flate")]
    if channels == 3
        && d.req("ColorSpace")?.name().ok() == Some(b"DeviceRGB")
        && bits == 8
        && transparent.is_none()
        && ranges == [[0., 1.]; 4]
        && filters::flate_only(d)
        && d.opt("F").is_none()
        && let Some(image) = reduce::preview(
            doc,
            &raw,
            [w, h, tw, th],
            cancelled,
            stats.max_workers,
            _cache,
        )
    {
        return Ok(image);
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut data = Vec::new();
    data.try_reserve_exact(count)
        .map_err(|_| Error::Limit("imagen"))?;
    let mut row = Vec::with_capacity(stride);
    let mut totals = vec![[0u64; 4]; tw];
    let (mut rows, mut base, mut y) = (0, 0, 0);
    let mut consume = |mut part: &[u8]| {
        if cancelled() {
            return Err(Syntax::Limit("cancelación"));
        }
        while !part.is_empty() {
            let n = (stride - row.len()).min(part.len());
            row.extend_from_slice(&part[..n]);
            part = &part[n..];
            if row.len() != stride {
                continue;
            }
            if rows >= h {
                return Err(Syntax::Invalid("exceso de filas"));
            }
            let mut start = 0;
            for (x, sum) in totals.iter_mut().enumerate() {
                let end = ((x + 1) as u64 * w as u64 / tw as u64) as usize;
                let slice = &row[start * channels..end * channels];
                match channels {
                    1 if palette.is_some() => {
                        let map = palette.as_ref().ok_or(Syntax::Invalid("paleta"))?;
                        for &v in slice {
                            for (s, c) in sum.iter_mut().zip(map[v as usize]) {
                                *s += c as u64
                            }
                            sum[3] += u64::from(v)
                        }
                    }
                    1 => sum[0] += slice.iter().map(|&v| v as u64).sum::<u64>(),
                    3 => {
                        let mut rgb = [0u32; 3];
                        for p in slice.as_chunks::<3>().0 {
                            for i in 0..3 {
                                rgb[i] += p[i] as u32
                            }
                        }
                        for i in 0..3 {
                            sum[i] += rgb[i] as u64
                        }
                    }
                    _ => {
                        for p in slice.as_chunks::<4>().0 {
                            for i in 0..4 {
                                sum[i] += p[i] as u64
                            }
                        }
                    }
                }
                start = end;
            }
            row.clear();
            rows += 1;
            if rows as u64 == (y + 1) as u64 * h as u64 / th as u64 {
                for (x, sums) in totals.iter_mut().enumerate() {
                    let dx =
                        (x + 1) as u64 * w as u64 / tw as u64 - x as u64 * w as u64 / tw as u64;
                    let div = (rows - base) as f64 * dx as f64;
                    let sample = |i: usize| {
                        let [a, b] = ranges[i];
                        (a * 255. + (b - a) * sums[i] as f64 / div)
                            .round()
                            .clamp(0., 255.) as u8
                    };
                    #[cfg(feature = "icc")]
                    if let Some(t) = &mut conversion {
                        t.add(sample);
                    }
                    let [r, g, b] = match channels {
                        1 if palette.is_some() => [sample(0), sample(1), sample(2)],
                        1 => [sample(0); 3],
                        3 => [sample(0), sample(1), sample(2)],
                        _ => [sample(0), sample(1), sample(2)]
                            .map(|c| 255 - c.saturating_add(sample(3))),
                    };
                    let alpha = if let Some(bounds) = transparent
                        && (0..channels).all(|k| {
                            let v = (sums[if palette.is_some() { 3 } else { k }] as f64 / div)
                                .round() as usize;
                            (bounds[k][0]..=bounds[k][1]).contains(&v)
                        }) {
                        0
                    } else {
                        255
                    };
                    data.push([r, g, b, alpha]);
                    *sums = [0; 4];
                }
                #[cfg(feature = "icc")]
                if let Some(t) = &mut conversion {
                    t.finish(&mut data[y * tw..])?;
                }
                base = rows;
                y += 1;
            }
        }
        Ok(())
    };

    #[cfg(any(
        feature = "jpeg",
        feature = "jpeg2000",
        feature = "ccitt",
        feature = "jbig2"
    ))]
    let decoded = super::codecs::expand(
        doc,
        d,
        raw.data(doc),
        [w, h, channels, bits],
        len,
        &mut stats.bytes_decoded,
    )?;
    #[cfg(not(any(
        feature = "jpeg",
        feature = "jpeg2000",
        feature = "ccitt",
        feature = "jbig2"
    )))]
    let decoded: Option<Vec<u8>> = None;
    let result = if let Some(buf) = decoded {
        consume(&buf).map_err(Error::from)
    } else if bits == 8 {
        visit_image(doc, d, raw, len, &mut consume)
    } else {
        let mut tmp = Vec::with_capacity(row_bytes);
        let mut expanded = vec![0; stride];
        visit_image(doc, d, raw, packed, &mut |mut src| {
            while !src.is_empty() {
                let take = src.len().min(row_bytes - tmp.len());
                tmp.extend_from_slice(&src[..take]);
                src = &src[take..];
                if tmp.len() == row_bytes {
                    for (i, dst) in expanded.iter_mut().enumerate() {
                        *dst = if bits == 16 {
                            tmp[2 * i]
                        } else {
                            let mask = (1u8 << bits) - 1;
                            let sample = (tmp[i * bits / 8] >> (8 - bits - i * bits % 8)) & mask;
                            sample * (255 / mask)
                        }
                    }
                    consume(&expanded)?;
                    tmp.clear()
                }
            }
            Ok(())
        })
    };
    if cancelled() {
        return Err(Error::Cancelled);
    }
    result?;
    if data.len() != count || !row.is_empty() || rows != h {
        return Err(Error::Pdf("datos de imagen incompletos"));
    }
    Ok(Image { w: tw, h: th, data })
}

fn visit_image(
    doc: &Document,
    d: &Dict,
    source: Input,
    len: usize,
    emit: &mut impl FnMut(&[u8]) -> centollo_syntax::Result<()>,
) -> Result<()> {
    #[cfg(all(
        feature = "flate",
        feature = "mapped",
        any(target_os = "linux", target_os = "macos")
    ))]
    if let crate::source::Bytes::Mapped(_, _) = &*doc.0.bytes
        && let Input::Object(range) = &source
        && filters::flate_only(d)
        && range.len() >= 8 << 20
    {
        // Leer el descriptor privado por ventanas deja intacta la instantánea
        // y evita incorporar el flujo entero al conjunto de páginas residentes.
        let mut decoder = scan_inflate::Decoder::new().ok_or(Error::Limit("Flate"))?;
        let mut input = vec![0; 1 << 20];
        let mut out = vec![0; 256 << 10];
        let (mut offset, mut available, mut cursor, mut remaining) = (range.start, 0, 0, len);
        loop {
            if cursor == available && offset < range.end {
                available = input.len().min(range.end - offset);
                doc.read_at(offset as u64, &mut input[..available])?;
                offset += available;
                cursor = 0;
            }
            let (used, n, end) = decoder
                .read_window(&input[cursor..available], &mut out)
                .ok_or(Error::Pdf("Flate"))?;
            cursor += used;
            remaining = remaining
                .checked_sub(n)
                .ok_or(Error::Pdf("longitud de imagen"))?;
            if n > 0 {
                emit(&out[..n])?
            }
            if end {
                return if remaining == 0 {
                    Ok(())
                } else {
                    Err(Error::Pdf("imagen incompleta"))
                };
            }
            if n == 0 && used == 0 {
                return Err(Error::Pdf("fin de flujo"));
            }
        }
    }
    let limit = if d.opt("DecodeParms").is_some() {
        len.saturating_mul(2).min(doc.0.options.surface_bytes)
    } else {
        len
    };
    Ok(filters::visit(d, source.data(doc), limit, emit)?)
}

/// En imágenes sin filtro, la longitud exacta evita interpretar píxeles
/// que contengan los bytes de «EI» como fin del operador.
pub(super) fn inline<'a>(cur: &mut centollo_syntax::Cursor<'a>) -> Result<(Dict, &'a [u8])> {
    use centollo_syntax::space;
    let mut d = Dict::new();
    loop {
        cur.skip();
        if !cur.rest().starts_with(b"/") {
            cur.expect(b"ID")?;
            break;
        }
        if d.len() >= 64 {
            return Err(Error::Limit("imagen en línea"));
        }
        let key = cur.name()?;
        let key: &[u8] = match key.as_slice() {
            b"W" => b"Width",
            b"H" => b"Height",
            b"BPC" => b"BitsPerComponent",
            b"CS" => b"ColorSpace",
            b"F" => b"Filter",
            b"DP" => b"DecodeParms",
            b"D" => b"Decode",
            b"IM" => b"ImageMask",
            b"I" => b"Interpolate",
            other => other,
        };
        let mut value = cur.operand()?;
        if key == b"ColorSpace" {
            value = Value::Name(match value.name()? {
                b"G" => b"DeviceGray".to_vec(),
                b"RGB" => b"DeviceRGB".to_vec(),
                b"CMYK" => b"DeviceCMYK".to_vec(),
                n => n.to_vec(),
            })
        }
        d.insert(key.to_vec(), value);
    }
    if !cur.rest().first().is_some_and(|&v| space(v)) {
        return Err(Error::Pdf("ID"));
    }
    cur.pos += if cur.rest().starts_with(b"\r\n") {
        2
    } else {
        1
    };
    let bytes = cur.rest();
    let n = if d.opt("Filter").is_none() {
        let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
        let (channels, bits) = if stencil {
            (1, 1)
        } else {
            let n = match d.req("ColorSpace")?.name()? {
                b"DeviceRGB" => 3,
                b"DeviceGray" => 1,
                b"DeviceCMYK" => 4,
                _ => return Err(Error::Unsupported("color en línea")),
            };
            (n, d.req("BitsPerComponent")?.uint()?)
        };
        let w = d.req("Width")?.uint()?;
        let h = d.req("Height")?.uint()?;
        w.checked_mul(channels)
            .and_then(|v| v.checked_mul(bits))
            .and_then(|v| v.div_ceil(8).checked_mul(h))
            .ok_or(Error::TooLarge)?
    } else {
        let i = bytes
            .windows(3)
            .enumerate()
            .find(|(i, w)| {
                space(w[0]) && &w[1..] == b"EI" && bytes.get(i + 3).is_none_or(|&b| space(b))
            })
            .ok_or(Error::Pdf("fin de imagen en línea"))?
            .0;
        if i > 0 && bytes[i] == 10 && bytes[i - 1] == 13 {
            i - 1
        } else {
            i
        }
    };
    let raw = bytes.get(..n).ok_or(Error::Pdf("longitud en línea"))?;
    cur.pos += n;
    cur.expect(b"EI")?;
    Ok((d, raw))
}
