//! Sum vertical strip totals without rounding intermediate samples.

/// Sum RGB columns of a single downsampling cell. A cell covers at most
/// 128 × 128 eight-bit samples per channel, so each sum fits into a u32.
#[inline]
pub fn rgb_totals(pixels: &[[u16; 3]]) -> [u32; 3] {
    assert!(pixels.len() <= 128);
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
/// Each column accumulates at most 128 input rows per destination pixel.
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
        let data: Vec<_> = (0..136u16)
            .map(|i| [i * 211, u16::MAX, i ^ 0x7ffc])
            .collect();
        for start in 0..8 {
            for width in 0..=128 {
                let pixels = &data[start..start + width];
                let expected =
                    std::array::from_fn(|c| pixels.iter().map(|p| u32::from(p[c])).sum());
                assert_eq!(rgb_totals(pixels), expected);
            }
        }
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
