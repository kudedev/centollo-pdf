//! Sólo reutiliza puntos obtenidos después de verificar longitud y Adler
//! del flujo completo. Las coordenadas de las cajas son de la imagen global.
use super::*;
use scan_inflate::Decoder;
use std::ops::Range;

const STATE: usize = 64 << 10;
pub(super) struct Scan {
    range: Range<usize>,
    shape: [usize; 2],
    points: Vec<(usize, Decoder)>,
}

impl Cache {
    pub(super) fn save_scan(
        &mut self,
        input: &Input,
        shape: [usize; 2],
        points: Vec<(usize, Decoder)>,
        limit: usize,
    ) {
        let Input::Object(_, range) = input else {
            return;
        };
        let limit = limit.saturating_sub(self.lent);
        let count = (limit / 2 / STATE).min(points.len());
        if count == 0 {
            return;
        }
        let step = points.len().div_ceil(count);
        let points: Vec<_> = points.into_iter().step_by(step).collect();
        let size = points.len() * STATE;
        self.bytes -= self.scan.take().map_or(0, |s| s.points.len() * STATE);
        self.trim(limit - size);
        self.bytes += size;
        self.scan = Some(Scan {
            range: range.clone(),
            shape,
            points,
        });
    }
    pub(super) fn trim_scan(&mut self, limit: usize) {
        if let Some(scan) = &self.scan
            && scan.points.len() * STATE > limit
        {
            self.bytes -= scan.points.len() * STATE;
            self.scan = None
        }
    }
}

impl Scan {
    pub(super) fn draw(
        &self,
        doc: &Document,
        input: &Input,
        key: &Key,
        target: &mut Canvas,
        inv: Matrix,
        ctx: (&mut Stats, &(dyn Fn() -> bool + Sync)),
    ) -> Result<bool> {
        let Input::Object(_, range) = input else {
            return Ok(false);
        };
        let [w, h] = self.shape;
        let [tw, th] = key.size;
        let (stats, cancelled) = ctx;
        if range != &self.range
            || tw == 0
            || th == 0
            || h.div_ceil(th) > 128
            || w.div_ceil(tw) > 128
        {
            return Ok(false);
        }
        let (cw, ch) = target.dimensions();
        let corners = [
            [0., 0.],
            [cw as f64, 0.],
            [0., ch as f64],
            [cw as f64, ch as f64],
        ]
        .map(|p| inv.map(p));
        let axis = |coord: usize, steps: usize| {
            let mut range = steps..0;
            for p in corners {
                let value = if coord == 0 { p[0] } else { 1. - p[1] };
                let idx = ((value * steps as f64) as usize).min(steps - 1);
                range.start = range.start.min(idx.saturating_sub(1));
                range.end = range.end.max((idx + 2).min(steps));
            }
            range
        };
        let xs = axis(0, tw);
        let ys = axis(1, th);
        let stride = w * 3;
        let col = |x: usize| ((x as u64 * w as u64) / tw as u64) as usize;
        let line = |y: usize| ((y as u64 * h as u64) / th as u64) as usize;
        let Some(begin) = line(ys.start).checked_mul(stride) else {
            return Err(Error::TooLarge);
        };
        let end = line(ys.end).checked_mul(stride).ok_or(Error::TooLarge)?;
        let points = xs.len().checked_mul(ys.len()).ok_or(Error::TooLarge)?;
        let limit = doc.0.options.surface_bytes;
        if points > limit.saturating_sub(stride * 3) / 4 || ys.len() > th / 2 {
            return Ok(false);
        }
        let scratch = (512 << 10) + STATE + stride * 3;
        let jobs = stats.max_workers.min((limit - points * 4) / scratch);
        if jobs == 0 {
            return Ok(false);
        }
        let mut cuts = vec![ys.start];
        // Las bandas se cortan en la primera fila completa tras un punto
        // real. Dividir en partes iguales repetiría hasta una ventana por hilo.
        let mut next = begin;
        let spacing = (end - begin).div_ceil(jobs);
        for &(pos, _) in &self.points {
            if pos <= next || pos >= end || cuts.len() >= jobs {
                continue;
            }
            let y = (pos.div_ceil(stride) as u64 * th as u64).div_ceil(h as u64) as usize;
            if y >= ys.end {
                break;
            }
            if y > *cuts.last().unwrap() {
                cuts.push(y);
                next = pos + spacing * 3 / 4;
            }
        }
        cuts.push(ys.end);
        let mut parts = vec![];
        for pair in cuts.windows(2) {
            let rows = pair[0]..pair[1];
            let first = line(rows.start) * stride;
            let (offset, state) = if let Some((pos, state)) =
                self.points.iter().rev().find(|(pos, _)| *pos <= first)
            {
                (*pos, state.checkpoint().ok_or(Error::Render)?)
            } else {
                (0, Decoder::new().ok_or(Error::Render)?)
            };
            let amount = line(rows.end) * stride - offset;
            stats.bytes_decoded = stats
                .bytes_decoded
                .checked_add(amount as u64)
                .filter(|&v| v <= doc.0.options.decoded_bytes)
                .ok_or(Error::Limit("detalle"))?;
            parts.push((rows, offset, state))
        }
        let mut data = Vec::new();
        data.try_reserve_exact(points)
            .map_err(|_| Error::Limit("detalle"))?;
        data.resize(points, [0; 4]);
        let render = |(rows, mut offset, mut decoder): (Range<usize>, usize, Decoder),
                      out: &mut [[u8; 4]]|
         -> Result<()> {
            let mut row = vec![0; stride];
            let mut sums = vec![0u16; stride];
            let mut window = vec![0; 512 << 10];
            let (mut start, mut available) = (0, 0);
            let mut pump = |mut dst: &mut [u8]| -> Result<()> {
                while !dst.is_empty() {
                    if cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if start == available {
                        start = 0;
                        let at = decoder.input_offset();
                        available = window.len().min(range.len().saturating_sub(at));
                        if available != 0 {
                            doc.0.bytes.read_exact_at(
                                &mut window[..available],
                                (range.start + at) as u64,
                            )?;
                        }
                    }
                    let (used, n, _) = decoder
                        .read_window(&window[start..available], dst)
                        .ok_or(Error::Pdf("reinicio de imagen"))?;
                    if used + n == 0 {
                        return Err(Error::Pdf("fila de imagen"));
                    }
                    start += used;
                    dst = &mut dst[n..];
                }
                Ok(())
            };
            let first = line(rows.start) * stride;
            while offset < first {
                let count = stride.min(first - offset);
                pump(&mut row[..count])?;
                offset += count
            }
            let columns = 3 * col(xs.start)..3 * col(xs.end);
            for (y, output) in rows.zip(out.chunks_exact_mut(xs.len())) {
                let lines = line(y)..line(y + 1);
                let height = lines.len();
                sums[columns.clone()].fill(0);
                for _ in lines {
                    pump(&mut row)?;
                    for (sum, &v) in sums[columns.clone()].iter_mut().zip(&row[columns.clone()]) {
                        *sum += u16::from(v);
                    }
                }
                for (x, pixel) in xs.clone().zip(output) {
                    let range = col(x)..col(x + 1);
                    let count = (range.len() * height) as u32;
                    let [r, g, b] = scan_inflate::rgb_totals(&sums.as_chunks::<3>().0[range])
                        .map(|v| ((v + count / 2) / count) as u8);
                    *pixel = [r, g, b, 255];
                }
            }
            Ok(())
        };
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = Vec::new();
            let render = &render;
            let rest = &mut data[..];
            let mut iter = parts.into_iter().rev();
            let first = iter.next().unwrap();
            let (mut rest2, last) = rest.split_at_mut(rest.len() - first.0.len() * xs.len());
            for part in iter {
                let (prior, out) = rest2.split_at_mut(rest2.len() - part.0.len() * xs.len());
                rest2 = prior;
                workers.push(
                    std::thread::Builder::new().spawn_scoped(scope, move || render(part, out))?,
                );
            }
            render(first, last)?;
            for worker in workers {
                worker.join().map_err(|_| Error::Render)??
            }
            Ok(())
        })?;
        target.shade(|p| {
            let [u, v] = inv.map(p);
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                return None;
            }
            let x = ((u * tw as f64) as usize).min(tw - 1);
            let y = (((1. - v) * th as f64) as usize).min(th - 1);
            if !xs.contains(&x) || !ys.contains(&y) {
                return None;
            }
            Some(data[(y - ys.start) * xs.len() + x - xs.start])
        });
        stats.window_hits += 1;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod sample {
        #![allow(dead_code)]
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
    }
    #[test]
    fn resumed_crop_matches_full_decode_and_releases_windows() {
        let src: Vec<u8> = (0..128 * 128 * 3).map(|i| (i % 251) as u8).collect();
        let data = sample::stored(&src);
        let doc = Document::from_bytes(sample::scene(&[&data], false)).unwrap();
        let start = doc
            .0
            .bytes
            .windows(32)
            .position(|v| v == &data[..32])
            .unwrap();
        let input = Input::Object(centollo_syntax::Id(1, 0), start..start + data.len());
        let mut points = vec![];
        let mut decoder = Decoder::new().unwrap();
        let mut row = [0; 2003];
        for i in 1..=23 {
            let (n, _) = decoder.read(&data, &mut row).unwrap();
            assert_eq!(n, row.len());
            points.push((i * n, decoder.checkpoint().unwrap()))
        }
        let mut cache = Cache::default();
        cache.save_scan(&input, [128, 128], points, 4 << 20);
        let scan = cache.scan.as_ref().unwrap();
        let key = Key {
            offset: start,
            size: [64, 64],
            tint: [0; 3],
        };
        let inv = Matrix([1. / 64., 0., 0., -1. / 64., 0.25, 0.5]);
        for jobs in [1, 4] {
            let mut stats = Stats {
                max_workers: jobs,
                ..Default::default()
            };
            let mut target = Canvas::new(12, 13, 4, 8 << 20).unwrap();
            let checks = std::sync::atomic::AtomicUsize::new(0);
            let stop = || checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 3;
            assert!(matches!(
                scan.draw(&doc, &input, &key, &mut target, inv, (&mut stats, &stop)),
                Err(Error::Cancelled)
            ));
            assert!(
                scan.draw(
                    &doc,
                    &input,
                    &key,
                    &mut target,
                    inv,
                    (&mut stats, &|| false)
                )
                .unwrap()
            );
            for (i, p) in target.finish().iter().enumerate() {
                let a = 3 * (2 * (16 + i % 12) + 2 * (32 + i / 12) * 128);
                for c in 0..3 {
                    let sum = [a, a + 3, a + 384, a + 387]
                        .iter()
                        .map(|&v| src[v + c] as usize)
                        .sum::<usize>();
                    assert_eq!(p[c], ((sum + 2) / 4) as u8);
                }
            }
        }
        cache.trim(0);
        assert!(cache.scan.is_none());
        assert_eq!(cache.bytes, 0)
    }
}
