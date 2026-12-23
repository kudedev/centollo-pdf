//! Acumula primero columnas RGB de hasta 128 filas. El único redondeo
//! se hace al cerrar cada celda de salida, igual que en el camino escalar.
use super::*;
use scan_inflate::{Part, accumulate, rgb_totals};

pub(super) fn preview(
    doc: &Document,
    input: &Input<'_>,
    predictor: Option<filters::Predictor>,
    [w, h, tw, th]: [usize; 4],
    cancelled: &(dyn Fn() -> bool + Sync),
    workers: usize,
    cache: &mut Cache,
) -> Option<Image> {
    let opts = &doc.0.options;
    let plain = (w * 3).checked_mul(h)?;
    let expected = predictor.map_or(Some(plain), |p| p.input_len(plain).ok())?;
    let stride = w * 3;
    let encoded = input.data(doc);
    if expected < 64 << 20
        || tw > w / 2
        || th > h / 2
        || w.div_ceil(tw) > 128
        || h.div_ceil(th) > 128
    {
        return None;
    }
    let extra = if predictor.is_some() {
        BAND + stride
    } else {
        0
    };
    let overhead = tw * th * 4 + stride * 2 + (12 << 20) + extra;
    // Para muchas franjas los segmentos se acortan. Reservar este
    // reparto solo cuando la superficie cubre toda la cola acotada.
    let available = opts.surface_bytes.saturating_sub(overhead);
    let mut threads =
        if expected >= 512 << 20 && available >= 232 << 20 && matches!(input, Input::Object(..)) {
            workers.min(27)
        } else {
            workers.min(24).min(available / (10 << 20))
        };
    if threads < 4 || encoded.len() > expected {
        return None;
    }
    // Las imágenes de gran tamaño mantienen la expansión y la reparación
    // en curso mientras el llamador reduce una sola franja, en orden.
    let pipeline = expected >= 256 << 20 && threads >= 8 && matches!(input, Input::Object(..));
    let mut png = if let Some(pred) = predictor {
        // El coordinador reconstruye en paralelo las filas independientes
        // mientras los demás hilos siguen descomprimiendo.
        if !pipeline {
            return None;
        }
        // Dejar dos tercios de los puestos para DEFLATE y la entrega
        // ordenada. El coordinador también restaura filas del predictor.
        let helpers = (threads / 3).min(7).min(threads - 4);
        threads -= helpers;
        Some(PngBand::new(pred, stride, 1 + helpers)?)
    } else {
        None
    };
    let _reservation = if png.is_some() {
        doc.reserve(extra + (threads * (10 << 20))).ok()?
    } else {
        None
    };
    let mut rows = Rows::new([w, h, tw, th], if pipeline { 1 } else { threads })?;
    let emit = |offset: usize, parts: &[Part]| {
        if cancelled() {
            return None;
        }
        if let Some(band) = &mut png {
            for part in parts {
                band.feed(part.bytes(), &mut rows, cancelled)?;
            }
            return Some(());
        }
        let mut data = [&[][..]; 24];
        let data = data.get_mut(..parts.len())?;
        for (dst, part) in data.iter_mut().zip(parts) {
            *dst = part.bytes();
        }
        rows.push(offset, data)
    };
    #[cfg(all(feature = "mapped", any(target_os = "linux", target_os = "macos")))]
    let mapped = matches!(&*doc.0.bytes, crate::source::Bytes::Mapped(..));
    #[cfg(not(all(feature = "mapped", any(target_os = "linux", target_os = "macos"))))]
    let mapped = false;
    let points = if let Input::Object(_, range) = input
        && (pipeline || mapped)
    {
        let read = |offset: usize, buf: &mut [u8]| {
            if cancelled() {
                return None;
            }
            doc.0
                .bytes
                .read_exact_at(buf, (range.start + offset) as u64)
                .ok()
        };
        if pipeline {
            scan_inflate::pipeline_at(encoded, expected, threads, &read, emit)
        } else {
            scan_inflate::parallel_at(encoded, expected, threads, &read, filters::run, emit)
        }
    } else {
        scan_inflate::parallel(encoded, expected, threads, filters::run, emit)
    }?;
    if let Some(band) = &mut png {
        band.finish(&mut rows, cancelled)?;
    }
    if rows.next != th {
        return None;
    }
    // Con predictor los desplazamientos incluyen los selectores y la
    // reconstrucción puede depender de filas anteriores.
    if png.is_none() {
        cache.save_scan(input, [w, h], points, opts.cache_bytes / 3);
    }
    Some(rows.image)
}

// El estado entre dos lotes contiene únicamente la suma de las filas
// que todavía no completan un píxel vertical de destino.
struct Rows {
    height: usize,
    stride: usize,
    scratch: Vec<u16>,
    image: Image,
    next: usize,
    offset: usize,
}
impl Rows {
    fn new([w, h, tw, th]: [usize; 4], threads: usize) -> Option<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact(tw * th).ok()?;
        data.resize(tw * th, [0; 4]);
        let stride = w * 3;
        let lanes = threads.min(6).min(1 + (4 << 20) / (stride * 2));
        let mut scratch = Vec::new();
        scratch.try_reserve_exact(stride * lanes).ok()?;
        scratch.resize(stride * lanes, 0);
        Some(Self {
            height: h,
            stride,
            scratch,
            image: Image::new(tw, th, data),
            next: 0,
            offset: 0,
        })
    }

    fn push(&mut self, offset: usize, parts: &[&[u8]]) -> Option<()> {
        let stride = self.stride;
        let tw = self.image.w;
        let th = self.image.h;
        let rows = self.height;
        let row_at = |i: usize| (i as u64 * rows as u64 / th as u64) as usize;
        let end = parts
            .iter()
            .try_fold(offset, |a, b| a.checked_add(b.len()))?;
        if self.offset != offset || end > rows * stride || end == offset {
            return None;
        }
        let y = self.next;
        let mut stop = y;
        while stop < th && row_at(stop) * stride < end {
            stop += 1;
        }
        let partial = row_at(stop) * stride > end;
        let lanes = self.scratch.len() / stride;
        let grain = (stop - y).div_ceil(lanes);
        let last = (stop - y - 1) / grain;
        let band = |first: usize, sums: &mut [u16], dest: &mut [[u8; 4]]| {
            let mut start = offset.max(row_at(first) * stride);
            let mut pos = offset;
            let mut part = 0;
            for (i, pixels) in dest.chunks_exact_mut(tw).enumerate() {
                let top = row_at(first + i);
                let bottom = row_at(first + i + 1);
                let limit = end.min(bottom * stride);
                while start < limit {
                    let bytes = parts[part];
                    if pos + bytes.len() <= start {
                        pos += bytes.len();
                        part += 1;
                        continue;
                    }
                    let count = (pos + bytes.len()).min(limit) - start;
                    let data = &bytes[start - pos..start - pos + count];
                    accumulate(sums, start % stride, data);
                    start += count;
                }
                if limit < bottom * stride {
                    break;
                }
                finish_row(sums, pixels, bottom - top);
            }
        };
        if last == 0 {
            band(
                y,
                &mut self.scratch[..stride],
                &mut self.image.data[y * tw..stop * tw],
            );
        } else {
            std::thread::scope(|scope| {
                let mut work = self
                    .scratch
                    .chunks_exact_mut(stride)
                    .zip(self.image.data[y * tw..stop * tw].chunks_mut(tw * grain));
                let (sums, head) = work.next()?;
                let draw = &band;
                let mut jobs = Vec::new();
                for (i, (sums, pixels)) in work.enumerate() {
                    let first = y + (i + 1) * grain;
                    jobs.push(scope.spawn(move || draw(first, sums, pixels)));
                }
                band(y, sums, head);
                for job in jobs {
                    if let Err(e) = job.join() {
                        std::panic::resume_unwind(e);
                    }
                }
                Some(())
            })?;
        }
        // Solo la última banda puede acabar en mitad de una celda.
        // La primera la continuará cuando llegue el siguiente lote.
        if partial && last > 0 {
            let (head, rest) = self.scratch.split_at_mut(stride * last);
            head[..stride].swap_with_slice(&mut rest[..stride]);
        }
        self.next = stop - usize::from(partial);
        self.offset = end;
        Some(())
    }
}
fn finish_row(sums: &mut [u16], pixels: &mut [[u8; 4]], height: usize) {
    let mut x0 = 0;
    let cols = sums.as_chunks::<3>().0;
    let tw = pixels.len();
    for (x, pixel) in pixels.iter_mut().enumerate() {
        let x1 = ((x + 1) as u64 * cols.len() as u64 / tw as u64) as usize;
        let count = ((x1 - x0) * height) as u32;
        let [r, g, b] = rgb_totals(&cols[x0..x1]).map(|v| ((v + count / 2) / count) as u8);
        *pixel = [r, g, b, 255];
        x0 = x1;
    }
    sums.fill(0);
}

const BAND: usize = 8 << 20;
struct PngBand {
    predictor: filters::Predictor,
    line: usize,
    size: usize,
    workers: usize,
    data: Vec<u8>,
    prior: Vec<u8>,
}

impl PngBand {
    fn new(predictor: filters::Predictor, stride: usize, workers: usize) -> Option<Self> {
        let line = stride + 1;
        let size = (BAND / line).min(512) * line;
        if size == 0 {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size).ok()?;
        let mut prior = Vec::new();
        prior.try_reserve_exact(stride).ok()?;
        Some(Self {
            predictor,
            line,
            size,
            workers,
            data,
            prior,
        })
    }

    fn feed(
        &mut self,
        mut input: &[u8],
        rows: &mut Rows,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<()> {
        while !input.is_empty() {
            let n = input.len().min(self.size - self.data.len());
            self.data.extend_from_slice(&input[..n]);
            input = &input[n..];
            if self.data.len() == self.size {
                self.finish(rows, cancelled)?;
            }
        }
        Some(())
    }

    fn finish(&mut self, rows: &mut Rows, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<()> {
        if self.data.is_empty() {
            return Some(());
        }
        let line = self.line;
        if !self.data.len().is_multiple_of(line) || cancelled() {
            return None;
        }
        let pred = self.predictor;
        let restore = |data: &mut [u8], previous: &[u8]| {
            let mut up = previous;
            for row in data.chunks_exact_mut(line) {
                if cancelled() {
                    return None;
                }
                pred.restore(row, up).ok()?;
                up = &row[1..];
            }
            Some(())
        };
        // None y Sub reinician la dependencia vertical. Nunca partir antes
        // de Up, Average o Paeth, ni perder la última fila entre dos lotes.
        let n = self.data.len() / line;
        let grain = n.div_ceil(self.workers);
        std::thread::scope(|scope| {
            let mut jobs = Vec::new();
            let mut rest = self.data.as_mut_slice();
            let mut up = self.prior.as_slice();
            for target in (grain..n).step_by(grain) {
                let base = n - rest.len() / line;
                if target <= base {
                    continue;
                }
                let Some(split) = (target - base..rest.len() / line).find(|&j| rest[j * line] <= 1)
                else {
                    break;
                };
                let (head, tail) = rest.split_at_mut(split * line);
                let worker = &restore;
                jobs.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || worker(head, up))
                        .ok()?,
                );
                rest = tail;
                up = &[];
            }
            restore(rest, up)?;
            for handle in jobs {
                handle.join().ok()??;
            }
            Some(())
        })?;
        let parts: Vec<_> = self.data.chunks_exact(line).map(|p| &p[1..]).collect();
        rows.push(rows.offset, &parts)?;
        self.prior.clear();
        self.prior.extend_from_slice(parts.last()?);
        self.data.clear();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reduction_carries_partial_rgb_and_partial_rows_across_batches() {
        let [w, h, tw, th] = [113usize, 101, 17, 13];
        let raw: Vec<u8> = (0..3 * w * h).map(|i| (i * 37 + i / 47) as u8).collect();
        let mut reference = Vec::new();
        for y in 0..th {
            for x in 0..tw {
                let mut sums = [0u32; 3];
                let mut count = 0;
                for r in y * h / th..(y + 1) * h / th {
                    for c in x * w / tw..(x + 1) * w / tw {
                        for k in 0..3 {
                            sums[k] += u32::from(raw[3 * (r * w + c) + k]);
                        }
                        count += 1;
                    }
                }
                let [r, g, b] = sums.map(|v| ((v + count / 2) / count) as u8);
                reference.push([r, g, b, 255]);
            }
        }
        for workers in [1, 2, 6] {
            for size in [179, 3 * w, 7001, 11333, raw.len()] {
                let mut rows = Rows::new([w, h, tw, th], workers).unwrap();
                for (n, batch) in raw.chunks(size).enumerate() {
                    let pieces: Vec<_> = batch.chunks(137).collect();
                    rows.push(n * size, &pieces).unwrap();
                }
                assert_eq!(rows.next, th);
                assert_eq!(rows.image.data, reference);
                assert!(rows.push(raw.len(), &[&[0]]).is_none());
            }
        }
    }
    #[test]
    fn png_bands_preserve_prior_rows_and_check_truncated_or_cancelled_input() {
        let d = centollo_syntax::Cursor::new(
            b"<< /Filter /FlateDecode /DecodeParms << /Columns 2 /Predictor 15 /Colors 3 >> >>",
        )
        .value()
        .unwrap();
        let pred = filters::Predictor::image(d.dict().unwrap())
            .unwrap()
            .unwrap();
        // La última fila de la primera banda es la referencia de Up.
        // Sub permite partir el segundo bloque antes de Paeth.
        let raw = [
            [0, 10, 20, 30, 40, 50, 60],
            [3, 0, 0, 0, 0, 0, 0],
            [2, 1, 1, 1, 1, 1, 1],
            [2, 1, 1, 1, 1, 1, 1],
            [1, 3, 7, 9, 10, 10, 10],
            [4, 1, 1, 1, 1, 1, 1],
        ];
        for workers in [1, 3] {
            let mut rows = Rows::new([2, 6, 2, 6], 1).unwrap();
            let mut band = PngBand::new(pred, 6, workers).unwrap();
            band.size = 3 * 7;
            for part in raw.as_flattened().chunks(4) {
                band.feed(part, &mut rows, &|| false).unwrap();
            }
            band.finish(&mut rows, &|| false).unwrap();
            assert_eq!(rows.next, 6);
            assert_eq!(rows.image.data[6], [7, 12, 17, 255]);
            assert_eq!(rows.image.data[7], [24, 32, 39, 255]);
            assert_eq!(rows.image.data[11], [14, 18, 20, 255]);
        }
        for (data, stop) in [
            (&raw[0][..3], false),
            (&raw[0][..], true),
            (&[6; 7][..], false),
        ] {
            let mut rows = Rows::new([2, 1, 2, 1], 1).unwrap();
            let mut band = PngBand::new(pred, 6, 2).unwrap();
            band.feed(data, &mut rows, &|| stop).unwrap();
            assert!(band.finish(&mut rows, &|| stop).is_none());
            assert_eq!(rows.next, 0);
        }
    }
}
