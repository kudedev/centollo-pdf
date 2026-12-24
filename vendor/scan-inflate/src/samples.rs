//! Sum vertical strip totals without rounding intermediate samples.

/// Sum RGB columns of a single downsampling cell. A cell covers at most
/// 256 × 256 eight-bit samples per channel, so each sum fits into a u32.
#[inline]
pub fn rgb_totals(pixels: &[[u16; 3]]) -> [u32; 3] {
    assert!(pixels.len() <= 256);
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    let (mut sums, pixels) = {
        use std::arch::aarch64::{vaddlvq_u16, vld3q_u16};
        let (blocks, tail) = pixels.as_chunks::<8>();
        let mut sums = [0u32; 3];
        for block in blocks {
            // SAFETY: each block is exactly 8 contiguous RGB triples (48
            // bytes). LD3 accepts unaligned data. NEON is enabled above.
            unsafe {
                let rgb = vld3q_u16(block.as_ptr().cast());
                sums[0] += vaddlvq_u16(rgb.0);
                sums[1] += vaddlvq_u16(rgb.1);
                sums[2] += vaddlvq_u16(rgb.2);
            }
        }
        (sums, tail)
    };
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    let mut sums = [0u32; 3];
    for &[r, g, b] in pixels {
        sums[0] += u32::from(r);
        sums[1] += u32::from(g);
        sums[2] += u32::from(b);
    }
    sums
}

/// Add a contiguous span starting at a column in a partial row.
/// Each column accumulates at most 256 input rows per destination pixel.
/// The caller clears the sums when that pixel row is complete.
pub fn accumulate(sums: &mut [u16], cursor: usize, bytes: &[u8]) {
    assert!(cursor < sums.len());
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        #[target_feature(enable = "avx2")]
        unsafe fn accel(sums: &mut [u16], cursor: usize, bytes: &[u8]) {
            add_rows(sums, cursor, bytes)
        }
        // SAFETY: this call is guarded by the runtime AVX2 check above.
        return unsafe { accel(sums, cursor, bytes) };
    }
    add_rows(sums, cursor, bytes);
}

/// Add several whole rows, `line` bytes apart. Each one keeps its last
/// `sums.len()` bytes, so a leading filter selector is skipped. Works by
/// strips of columns whose sums stay in the innermost cache. As in
/// `accumulate`, a column holds at most 256 rows.
pub fn accumulate_lines(sums: &mut [u16], rows: &[u8], line: usize) {
    assert!(!sums.is_empty() && sums.len() <= line && rows.len().is_multiple_of(line));
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        #[target_feature(enable = "avx2")]
        unsafe fn accel(sums: &mut [u16], rows: &[u8], line: usize) {
            add_lines(sums, rows, line)
        }
        // SAFETY: this call is guarded by the runtime AVX2 check above.
        return unsafe { accel(sums, rows, line) };
    }
    add_lines(sums, rows, line);
}

#[inline(always)]
fn add_lines(sums: &mut [u16], rows: &[u8], line: usize) {
    const STRIP: usize = 2048;
    let skip = line - sums.len();
    for (i, sums) in sums.chunks_mut(STRIP).enumerate() {
        let first = skip + i * STRIP;
        let width = sums.len();
        let strip = |row: usize| &rows[row * line + first..][..width];
        let count = rows.len() / line;
        let whole = count / 8 * 8;
        // Eight bytes add up to less than 2^11. One update per eight rows.
        for row in (0..whole).step_by(8) {
            let [a, b, c, d] = [0, 1, 2, 3].map(|k| strip(row + k));
            let [e, f, g, h] = [4, 5, 6, 7].map(|k| strip(row + k));
            let near = a.iter().zip(b).zip(c).zip(d);
            let far = e.iter().zip(f).zip(g).zip(h);
            let add = |(((a, b), c), d): (((&u8, &u8), &u8), &u8)| {
                (u16::from(*a) + u16::from(*b)) + (u16::from(*c) + u16::from(*d))
            };
            for ((sum, near), far) in sums.iter_mut().zip(near).zip(far) {
                *sum += add(near) + add(far);
            }
        }
        for row in whole..count {
            for (sum, &v) in sums.iter_mut().zip(&rows[row * line + first..]) {
                *sum += u16::from(v);
            }
        }
    }
}

#[inline(always)]
fn add_rows(sums: &mut [u16], cursor: usize, mut bytes: &[u8]) {
    let stride = sums.len();
    let add = |out: &mut [u16], data: &[u8]| {
        for (sum, &v) in out.iter_mut().zip(data) {
            *sum += u16::from(v);
        }
    };
    if cursor != 0 {
        let n = (stride - cursor).min(bytes.len());
        add(&mut sums[cursor..], &bytes[..n]);
        bytes = &bytes[n..];
    }
    // Read and write the wider sums once per four complete source rows.
    while bytes.len() / 4 >= stride {
        let (part, tail) = bytes.split_at(4 * stride);
        let (a, t) = part.split_at(stride);
        let (b, t) = t.split_at(stride);
        let (c, d) = t.split_at(stride);
        for i in 0..stride {
            sums[i] += u16::from(a[i]) + u16::from(b[i]) + u16::from(c[i]) + u16::from(d[i]);
        }
        bytes = tail;
    }
    for chunk in bytes.chunks(stride) {
        add(sums, chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_totals_match_scalar_for_all_widths_and_tails() {
        let data: Vec<_> = (0..264u16)
            .map(|i| [i * 211, u16::MAX, i ^ 0x7ffc])
            .collect();
        for start in 0..8 {
            for width in (0..=128).chain([255, 256]) {
                let pixels = &data[start..start + width];
                let expected =
                    std::array::from_fn(|c| pixels.iter().map(|p| u32::from(p[c])).sum());
                assert_eq!(rgb_totals(pixels), expected);
            }
        }
    }

    #[test]
    fn strips_of_whole_rows_match_scalar_with_and_without_selector() {
        for width in [1, 3, 31, 96, 2047, 2048, 2049, 4099] {
            for skip in [0, 1] {
                for count in [0, 1, 7, 8, 9, 17] {
                    let line = width + skip;
                    let rows: Vec<_> = (0..line * count).map(|i| (i * 37 + 1) as u8).collect();
                    let mut expected = vec![9; width];
                    let mut portable = expected.clone();
                    let mut selected = expected.clone();
                    for row in rows.chunks_exact(line) {
                        for (sum, &v) in expected.iter_mut().zip(&row[skip..]) {
                            *sum += u16::from(v);
                        }
                    }
                    add_lines(&mut portable, &rows, line);
                    accumulate_lines(&mut selected, &rows, line);
                    assert!(portable == expected && selected == expected);
                }
            }
        }
        let mut sums = [0; 5];
        accumulate_lines(&mut sums, &[255; 6 * 256], 6);
        assert_eq!(sums, [255 * 256; 5]);
    }

    #[test]
    fn row_totals_match_scalar_across_fragment_boundaries() {
        for stride in [1, 3, 7, 16, 31, 32, 63, 96, 139] {
            let input: Vec<_> = (0..stride * 13 + 1).map(|i| (i * 37 + 1) as u8).collect();
            for offset in 0..stride {
                for n in [0, 1, stride - 1, 4 * stride, 13 * stride] {
                    let bytes = &input[1..=n];
                    let mut expected = vec![15; stride];
                    let mut portable = expected.clone();
                    let mut selected = expected.clone();
                    for (i, &v) in bytes.iter().enumerate() {
                        expected[(offset + i) % stride] += u16::from(v);
                    }
                    add_rows(&mut portable, offset, bytes);
                    let (a, b) = bytes.split_at(n / 3);
                    accumulate(&mut selected, offset, a);
                    accumulate(&mut selected, (offset + a.len()) % stride, b);
                    assert_eq!(portable, expected);
                    assert_eq!(selected, expected);
                }
            }
        }
        let mut sums = [0; 27];
        accumulate(&mut sums, 0, &[255; 27 * 128]);
        assert_eq!(sums, [255 * 128; 27]);
    }
}
