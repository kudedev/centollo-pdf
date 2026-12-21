//! Reducción por área de imágenes de ocho bits ya decodificadas.
use super::{Error, Result};

pub(super) fn convert<const N: usize>(
    bytes: &[u8],
    pixels: &mut [[u8; 4]],
    [w, h, tw, th]: [usize; 4],
    workers: usize,
    cancelled: &super::super::Cancel,
) -> Result<()> {
    const { assert!(N == 1 || N == 3) }
    let rgba = |v: &[u8; N]| {
        if N == 1 {
            [v[0], v[0], v[0], 255]
        } else {
            [v[0], v[1], v[2], 255]
        }
    };
    // Mismas fronteras enteras que al procesar filas parciales. Las sumas
    // de los canales no se redondean hasta cerrar cada píxel.
    let boundary = |x: usize, n: usize, total: usize| (x as u64 * n as u64 / total as u64) as usize;
    let columns: Vec<_> = (1..=tw).map(|x| boundary(x, w, tw)).collect();
    let source = bytes.as_chunks::<N>().0;
    let check_rows = (65536 / w.div_ceil(tw)).max(1).next_power_of_two();
    let draw = |first: usize, rows: &mut [[u8; 4]]| -> Result<()> {
        for (dy, row) in rows.chunks_exact_mut(tw).enumerate() {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let top = boundary(first + dy, h, th);
            let end = boundary(first + dy + 1, h, th);
            if w == tw && end == top + 1 {
                for (pixel, sample) in row.iter_mut().zip(&source[top * w..end * w]) {
                    *pixel = rgba(sample);
                }
                continue;
            }
            let mut left = 0;
            for (dst, &right) in row.iter_mut().zip(&columns) {
                let mut sums = [0u64; N];
                for y in top..end {
                    if y > top && (y - top) & (check_rows - 1) == 0 && cancelled() {
                        return Err(Error::Cancelled);
                    }
                    for sample in &source[y * w + left..y * w + right] {
                        for i in 0..N {
                            sums[i] += u64::from(sample[i]);
                        }
                    }
                }
                let n = ((end - top) * (right - left)) as u64;
                let c = sums.map(|s| ((s + n / 2) / n) as u8);
                *dst = rgba(&c);
                left = right;
            }
        }
        Ok(())
    };
    let tasks = workers
        .clamp(1, 8)
        .min(source.len().div_ceil(512 * 1024))
        .min(th);
    if tasks <= 1 {
        return draw(0, pixels);
    }
    let step = th.div_ceil(tasks);
    std::thread::scope(|scope| {
        let mut bands = pixels.chunks_mut(step * tw);
        let first = bands.next().unwrap();
        let draw = &draw;
        let mut jobs = Vec::with_capacity(tasks - 1);
        for (i, dst) in bands.enumerate() {
            jobs.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || draw((i + 1) * step, dst))
                    .map_err(Error::Io)?,
            );
        }
        let result = draw(0, first);
        for job in jobs {
            job.join().unwrap()?;
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::Cancel;
    use super::*;
    use std::sync::Arc;

    fn compare<const N: usize>(w: usize, h: usize, tw: usize, th: usize) {
        let bytes: Vec<_> = (0..w * h * N).map(|i| (i * 7 + i / 31) as u8).collect();
        let mut actual = vec![[0; 4]; tw * th];
        let keep: Cancel = Arc::new(|| false);
        for workers in [1, 4] {
            convert::<N>(&bytes, &mut actual, [w, h, tw, th], workers, &keep).unwrap();
            for y in 0..th {
                for x in 0..tw {
                    let mut sum = [0.; 3];
                    let mut samples = 0.;
                    for j in y * h / th..(y + 1) * h / th {
                        for i in x * w / tw..(x + 1) * w / tw {
                            for (c, v) in sum.iter_mut().enumerate() {
                                *v += f64::from(bytes[(j * w + i) * N + c % N]);
                            }
                            samples += 1.;
                        }
                    }
                    let [r, g, b] = sum.map(|v| (v / samples).round() as u8);
                    assert_eq!(actual[y * tw + x], [r, g, b, 255]);
                }
            }
        }
        let cancel: Cancel = Arc::new(|| true);
        assert!(matches!(
            convert::<N>(&bytes, &mut actual, [w, h, tw, th], 4, &cancel),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn exact_area_and_cancellation_for_gray_and_rgb() {
        for [w, h, tw, th] in [
            [7, 9, 7, 9],
            [10, 4, 5, 4],
            [3, 11, 3, 7],
            [1073, 991, 301, 245],
            [1031, 589, 1, 1],
        ] {
            compare::<1>(w, h, tw, th);
            compare::<3>(w, h, tw, th);
        }
    }
}
