//! Acumula primero columnas RGB de hasta 128 filas. El único redondeo
//! se hace al cerrar cada celda de salida, igual que en el camino escalar.
use super::*;
use scan_inflate::{Part, accumulate, rgb_totals};

pub(super) fn preview(
    doc: &Document,
    input: &Input<'_>,
    predictor: Option<filters::Predictor>,
    ([w, h, tw, th], frame): ([usize; 4], Option<&Frame>),
    cancelled: &(dyn Fn() -> bool + Sync),
    workers: usize,
    cache: &mut Cache,
) -> Option<Image> {
    let opts = doc.options();
    let plain = (w * 3).checked_mul(h)?;
    let expected = predictor.map_or(Some(plain), |p| p.input_len(plain).ok())?;
    let stride = w * 3;
    let encoded = input.data(doc);
    if expected < limits::HUGE
        || tw > w / 2
        || th > h / 2
        || w.div_ceil(tw) > 128
        || h.div_ceil(th) > 128
    {
        return None;
    }
    let object = matches!(input, Input::Object(..));
    let overhead = tw * th * 4 + stride * 2 + limits::REDUCTION;
    // Para muchas franjas los segmentos se acortan. Reservar este
    // reparto solo cuando la superficie cubre toda la cola acotada.
    let available = opts.surface_bytes.saturating_sub(overhead);
    let threads = if expected >= limits::COLOSSAL && available >= limits::QUEUE && object {
        workers.min(27)
    } else {
        workers.min(24).min(available / limits::REDUCER)
    };
    // Sin predictor la caché guarda puntos de acceso y las demás escalas salen
    // de ellos con celdas uniformes. Mantener aquí las mismas.
    let frame = frame.filter(|_| predictor.is_some());
    // Con celdas ajustadas a los píxeles la imagen debe ser la misma con
    // cualquier número de hilos.
    let least = if frame.is_some() { 1 } else { 4 };
    if threads < least || encoded.len() > expected {
        return None;
    }
    // En las imágenes de gran tamaño cada hilo reduce lo que descomprime.
    let read = |offset: usize, buf: &mut [u8]| {
        if cancelled() {
            return None;
        }
        let Input::Object(_, range) = input else {
            return None;
        };
        doc.bytes()
            .read_exact_at(buf, (range.start + offset) as u64)
            .ok()
    };
    if expected >= limits::GIANT && object && (threads >= 8 || frame.is_some()) {
        // Sumas de 16 bits por columna y costuras de cada parte.
        let extra = threads * (stride * 6 + limits::FOLDER) + (tw + 1) * (th + 1) * 16;
        if extra > available {
            return None;
        }
        let grid = match frame {
            Some(frame) => {
                let [columns, lines] = frame.cuts(w, h);
                fold::Grid { columns, lines }
            }
            None => fold::Grid::uniform([w, h, tw, th]),
        };
        if grid.widest() > 256 {
            return None;
        }
        let parts = predictor.map_or(0, |_| threads * limits::REDUCER);
        let _reservation = doc.reserve(extra + parts).ok()?;
        let mut fold = fold::Fold::new(&grid, predictor);
        let ordered = frame.is_some()
            && (threads < 4 || scan_inflate::sparse(encoded.len(), expected, &read)?);
        let finish = |at, bytes: &mut [u8]| {
            if cancelled() {
                return None;
            }
            fold.part(at, bytes)
        };
        let points = if ordered {
            None
        } else if predictor.is_some() {
            scan_inflate::fold_once_at(encoded, expected, threads, &read, &finish)
                .map(|_| Vec::new())
        } else {
            scan_inflate::fold_at(encoded, expected, threads, &read, &finish)
        };
        let points = match points {
            Some(points) => points,
            None if cancelled() => return None,
            None => {
                let Input::Object(_, range) = input else {
                    return None;
                };
                frame?;
                if !ordered {
                    fold = fold::Fold::new(&grid, predictor);
                }
                fold.ordered(doc, range.clone(), expected, threads > 1, cancelled)?;
                Vec::new()
            }
        };
        // Con predictor los desplazamientos incluyen los selectores y la
        // reconstrucción puede depender de filas anteriores.
        if predictor.is_none() {
            cache.save_scan(input, [w, h], points, opts.cache_bytes / 3);
        }
        let mut image = fold.image()?;
        image.frame = frame.copied();
        return Some(image);
    }
    if predictor.is_some() {
        return None;
    }
    let mut rows = Rows::new([w, h, tw, th], threads)?;
    let emit = |offset: usize, parts: &[Part]| {
        if cancelled() {
            return None;
        }
        let mut data = [&[][..]; 24];
        let data = data.get_mut(..parts.len())?;
        for (dst, part) in data.iter_mut().zip(parts) {
            *dst = part.bytes();
        }
        rows.push(offset, data)
    };
    #[cfg(all(feature = "mapped", any(target_os = "linux", target_os = "macos")))]
    let mapped = matches!(&**doc.bytes(), crate::source::Bytes::Mapped(..));
    #[cfg(not(all(feature = "mapped", any(target_os = "linux", target_os = "macos"))))]
    let mapped = false;
    let points = if mapped && matches!(input, Input::Object(..)) {
        scan_inflate::parallel_at(encoded, expected, threads, &read, filters::run, emit)
    } else {
        scan_inflate::parallel(encoded, expected, threads, filters::run, emit)
    }?;
    if rows.next != th {
        return None;
    }
    cache.save_scan(input, [w, h], points, opts.cache_bytes / 3);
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
        let data = centollo_raster::zeroed(tw * th).ok()?;
        let stride = w * 3;
        let lanes = threads.min(6).min(1 + limits::SUMS / (stride * 2));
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
}
