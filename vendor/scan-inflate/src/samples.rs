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
}
