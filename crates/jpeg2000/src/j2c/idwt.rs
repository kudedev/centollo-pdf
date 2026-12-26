// Modified for Centollo. Reconstruct into a caller-provided plane.
use alloc::vec;
use alloc::vec::Vec;

use super::build::Decomposition;
use super::codestream::WaveletTransform;
use super::decode::DecompositionStorage;
use super::rect::IntRect;
use crate::cancel::{CHUNK, Cancel};
use crate::error::Result;
use crate::math::{self, Level, SIMD_WIDTH, Simd, dispatch, f32x8};

/// The retained resolution levels of one tile component, from coarse to fine.
pub(crate) struct Inverse<'a> {
    pub(crate) rect: IntRect,
    low: &'a [f32],
    levels: &'a [Decomposition],
    storage: &'a DecompositionStorage<'a>,
}

impl<'a> Inverse<'a> {
    pub(crate) fn new(
        storage: &'a DecompositionStorage<'a>,
        component_idx: usize,
        skipped: u8,
    ) -> Self {
        let bands = &storage.tile_decompositions[component_idx];
        let levels = &storage.decompositions[bands.decompositions.clone()];
        let levels = &levels[..levels.len().saturating_sub(skipped as usize)];
        let low = &storage.sub_bands[bands.first_ll_sub_band];
        Self {
            rect: levels.last().map_or(low.rect, |level| level.rect),
            low: &storage.coefficients[low.coefficients.clone()],
            levels,
            storage,
        }
    }

    pub(crate) fn write(
        &self,
        output: &mut [f32],
        scratch: &mut Vec<f32>,
        transform: WaveletTransform,
        cancel: Cancel<'_>,
    ) -> Result<()> {
        debug_assert_eq!(output.len() as u64, self.rect.area());
        if self.levels.is_empty() {
            for (dst, src) in output.chunks_mut(CHUNK).zip(self.low.chunks(CHUNK)) {
                cancel.check()?;
                dst.copy_from_slice(src);
            }
            return Ok(());
        }
        // Alternate between the final plane and a buffer no larger than the
        // penultimate level. Each level reads only the prefix just written.
        if self.levels.len() > 1 {
            let previous = &self.levels[self.levels.len() - 2];
            cancel.resize(scratch, previous.rect.area() as usize)?;
        }
        let (mut dst, mut prev) = if self.levels.len().is_multiple_of(2) {
            (scratch.as_mut_slice(), output)
        } else {
            (output, scratch.as_mut_slice())
        };
        for (i, level) in self.levels.iter().enumerate() {
            let input = if i == 0 { self.low } else { &*prev };
            let current = &mut dst[..level.rect.area() as usize];
            if !current.is_empty() {
                dispatch!(Level::new(), simd => {
                    filter_2d(simd, input, current, level, transform, self.storage, cancel)
                })?;
            }
            core::mem::swap(&mut dst, &mut prev);
        }
        Ok(())
    }
}

#[inline(always)]
fn filter_2d<S: Simd>(
    simd: S,
    ll: &[f32],
    coefficients: &mut [f32],
    decomposition: &Decomposition,
    transform: WaveletTransform,
    storage: &DecompositionStorage<'_>,
    cancel: Cancel<'_>,
) -> Result<()> {
    let IntRect {
        x0: u0,
        x1: u1,
        y0: v0,
        ..
    } = decomposition.rect;
    let width = decomposition.rect.width() as usize;

    let [hl, lh, hh] = decomposition
        .sub_bands
        .map(|idx| &storage.coefficients[storage.sub_bands[idx].coefficients.clone()]);

    let num_low = (u1.div_ceil(2) - u0.div_ceil(2)) as usize;
    let num_high = (u1 / 2 - u0 / 2) as usize;
    let mut filter = HorizontalFilter::new(transform, u0.is_multiple_of(2), num_low, num_high);

    let height = decomposition.rect.height() as usize;
    let first_high = usize::from(v0.is_multiple_of(2));
    // Each vertical lifting step needs the two neighboring rows from the
    // preceding step. Once high row h is available, we can update low h-1,
    // high h-2 and (for 9/7) low h-3 and high h-4 while still in cache.
    // Drain the pending steps at the bottom, mirroring the real edge.
    let delay = match transform {
        WaveletTransform::Reversible53 => 2,
        WaveletTransform::Irreversible97 => 4,
    };
    for high in (first_high..height + delay).step_by(2) {
        if high > 0 && high - 1 < height {
            cancel.check()?;
            let start = (high - 1) * width;
            filter.row(
                simd,
                ll,
                hl,
                (high - 1) / 2,
                &mut coefficients[start..start + width],
            )?;
        }
        if high < height {
            cancel.check()?;
            let start = high * width;
            filter.row(
                simd,
                lh,
                hh,
                high / 2,
                &mut coefficients[start..start + width],
            )?;
        }
        let mut vertical = VerticalFilter {
            cancel,
            coefficients,
            width,
            height,
            high,
            stage: 0,
        };
        filter_1d(simd, transform, &mut vertical)?;
    }
    Ok(())
}

struct HorizontalFilter {
    transform: WaveletTransform,
    low_first: bool,
    num_low: usize,
    num_high: usize,
    low: Vec<f32>,
    high: Vec<f32>,
}

impl HorizontalFilter {
    fn new(transform: WaveletTransform, low_first: bool, num_low: usize, num_high: usize) -> Self {
        Self {
            transform,
            low_first,
            num_low,
            num_high,
            low: vec![0.0; num_low + 2],
            high: vec![0.0; num_high + 2],
        }
    }

    #[inline(always)]
    fn row<S: Simd>(
        &mut self,
        simd: S,
        low_band: &[f32],
        high_band: &[f32],
        v: usize,
        row: &mut [f32],
    ) -> Result<()> {
        self.low[1..=self.num_low].copy_from_slice(&low_band[v * self.num_low..][..self.num_low]);
        self.high[1..=self.num_high]
            .copy_from_slice(&high_band[v * self.num_high..][..self.num_high]);

        filter_1d(simd, self.transform, self)?;

        let low = &self.low[1..=self.num_low];
        let high = &self.high[1..=self.num_high];

        if self.low_first {
            interleave_row(simd, low, high, row);
        } else {
            interleave_row(simd, high, low, row);
        }
        Ok(())
    }
}

impl<S: Simd> Lifting<S> for HorizontalFilter {
    #[inline(always)]
    fn num_samples(&self) -> usize {
        self.num_low + self.num_high
    }

    #[inline(always)]
    fn scale_low(&mut self, simd: S, factor: f32) -> Result<()> {
        scale(simd, &mut self.low[1..=self.num_low], factor);

        Ok(())
    }

    #[inline(always)]
    fn scale_high(&mut self, simd: S, factor: f32) -> Result<()> {
        scale(simd, &mut self.high[1..=self.num_high], factor);

        Ok(())
    }

    #[inline(always)]
    fn lift_low(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        let offset = usize::from(self.low_first);
        lift_band(
            simd,
            &mut self.low,
            &mut self.high,
            offset,
            f_simd,
            f_scalar,
        );

        Ok(())
    }

    #[inline(always)]
    fn lift_high(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        let offset = usize::from(!self.low_first);
        lift_band(
            simd,
            &mut self.high,
            &mut self.low,
            offset,
            f_simd,
            f_scalar,
        );

        Ok(())
    }
}

// Both bands have one sample of padding on each side.
#[inline(always)]
fn lift_band<S: Simd>(
    simd: S,
    target: &mut [f32],
    source: &mut [f32],
    offset: usize,
    f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
    f_scalar: impl Fn(f32, f32, f32) -> f32,
) {
    let last = source.len() - 1;
    source[0] = source[1];
    source[last] = source[last - 1];

    let len = target.len() - 2;
    let target = &mut target[1..][..len];
    let left = &source[1 - offset..][..len];
    let right = &source[2 - offset..][..len];

    lift_samples(simd, target, left, right, f_simd, f_scalar);
}

#[inline(always)]
fn interleave_row<S: Simd>(simd: S, first: &[f32], second: &[f32], output: &mut [f32]) {
    let num_pairs = first.len().min(second.len());
    let (first_chunks, first_rest) = first[..num_pairs].as_chunks::<SIMD_WIDTH>();
    let (second_chunks, second_rest) = second[..num_pairs].as_chunks::<SIMD_WIDTH>();
    let (output_chunks, output_rest) =
        output[..num_pairs * 2].as_chunks_mut::<{ 2 * SIMD_WIDTH }>();

    for ((f, s), out) in first_chunks.iter().zip(second_chunks).zip(output_chunks) {
        let f = f32x8::from_slice(simd, f);
        let s = f32x8::from_slice(simd, s);
        let (low, high) = out.split_at_mut(SIMD_WIDTH);
        f.zip_low(s).store(low);
        f.zip_high(s).store(high);
    }

    let (output_pairs, _) = output_rest.as_chunks_mut::<2>();
    for ((f, s), out) in first_rest.iter().zip(second_rest).zip(output_pairs) {
        *out = [*f, *s];
    }

    if first.len() > num_pairs {
        output[num_pairs * 2] = first[num_pairs];
    }
}

struct VerticalFilter<'a> {
    cancel: Cancel<'a>,
    coefficients: &'a mut [f32],
    width: usize,
    height: usize,
    high: usize,
    stage: usize,
}

impl VerticalFilter<'_> {
    #[inline(always)]
    fn scale_row<S: Simd>(&mut self, simd: S, delay: usize, factor: f32) -> Result<()> {
        if let Some(row) = self.high.checked_sub(delay).filter(|&r| r < self.height) {
            self.cancel.check()?;
            let start = row * self.width;
            scale(
                simd,
                &mut self.coefficients[start..start + self.width],
                factor,
            );
        }
        Ok(())
    }

    #[inline(always)]
    fn lift_row<S: Simd>(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        let width = self.width;
        let height = self.height;

        self.stage += 1;
        if let Some(row) = self.high.checked_sub(self.stage).filter(|&r| r < height) {
            self.cancel.check()?;

            let above = if row == 0 { 1 } else { row - 1 };
            let below = if row == height - 1 {
                height - 2
            } else {
                row + 1
            };

            let (rows_before, rest) = self.coefficients.split_at_mut(row * width);
            let (current, rows_after) = rest.split_at_mut(width);
            let neighbor = |r: usize| {
                if r < row {
                    &rows_before[r * width..][..width]
                } else {
                    &rows_after[(r - row - 1) * width..][..width]
                }
            };

            lift_samples(
                simd,
                current,
                neighbor(above),
                neighbor(below),
                &f_simd,
                &f_scalar,
            );
        }

        Ok(())
    }
}

impl<S: Simd> Lifting<S> for VerticalFilter<'_> {
    #[inline(always)]
    fn num_samples(&self) -> usize {
        self.height
    }

    #[inline(always)]
    fn scale_low(&mut self, simd: S, factor: f32) -> Result<()> {
        self.scale_row(simd, 1, factor)
    }

    #[inline(always)]
    fn scale_high(&mut self, simd: S, factor: f32) -> Result<()> {
        self.scale_row(simd, 0, factor)
    }

    #[inline(always)]
    fn lift_low(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        self.lift_row(simd, f_simd, f_scalar)
    }

    #[inline(always)]
    fn lift_high(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        self.lift_row(simd, f_simd, f_scalar)
    }
}

trait Lifting<S: Simd> {
    fn num_samples(&self) -> usize;

    fn scale_low(&mut self, simd: S, factor: f32) -> Result<()>;

    fn scale_high(&mut self, simd: S, factor: f32) -> Result<()>;

    fn lift_low(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()>;

    fn lift_high(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()>;
}

#[inline(always)]
fn filter_1d<S: Simd>(
    simd: S,
    transform: WaveletTransform,
    signal: &mut impl Lifting<S>,
) -> Result<()> {
    if signal.num_samples() == 1 {
        return signal.scale_high(simd, 0.5);
    }

    match transform {
        WaveletTransform::Reversible53 => filter_53r(simd, signal),
        WaveletTransform::Irreversible97 => filter_97i(simd, signal),
    }
}

#[inline(always)]
fn filter_53r<S: Simd>(simd: S, signal: &mut impl Lifting<S>) -> Result<()> {
    signal.lift_low(
        simd,
        #[inline(always)]
        |s, left, right| s - ((left + right + 2.0) * 0.25).floor(),
        #[inline(always)]
        |s, left, right| s - math::floor_f32(math::mul_add(left + right, 0.25, 0.5)),
    )?;

    signal.lift_high(
        simd,
        #[inline(always)]
        |s, left, right| s + ((left + right) * 0.5).floor(),
        #[inline(always)]
        |s, left, right| s + math::floor_f32((left + right) * 0.5),
    )?;

    Ok(())
}

#[inline(always)]
fn filter_97i<S: Simd>(simd: S, signal: &mut impl Lifting<S>) -> Result<()> {
    const NEG_ALPHA: f32 = 1.586_134_3;
    const NEG_BETA: f32 = 0.052_980_117;
    const NEG_GAMMA: f32 = -0.882_911_1;
    const NEG_DELTA: f32 = -0.443_506_87;
    const KAPPA: f32 = 1.230_174_1;
    const INV_KAPPA: f32 = 1.0 / KAPPA;

    let neg_alpha = f32x8::splat(simd, NEG_ALPHA);
    let neg_beta = f32x8::splat(simd, NEG_BETA);
    let neg_gamma = f32x8::splat(simd, NEG_GAMMA);
    let neg_delta = f32x8::splat(simd, NEG_DELTA);

    signal.scale_low(simd, KAPPA)?;
    signal.scale_high(simd, INV_KAPPA)?;

    signal.lift_low(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_delta, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_DELTA, s),
    )?;

    signal.lift_high(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_gamma, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_GAMMA, s),
    )?;

    signal.lift_low(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_beta, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_BETA, s),
    )?;

    signal.lift_high(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_alpha, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_ALPHA, s),
    )?;

    Ok(())
}

#[inline(always)]
fn lift_samples<S: Simd>(
    simd: S,
    target: &mut [f32],
    left: &[f32],
    right: &[f32],
    f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
    f_scalar: impl Fn(f32, f32, f32) -> f32,
) {
    let (target_chunks, target_rest) = target.as_chunks_mut::<SIMD_WIDTH>();
    let (left_chunks, left_rest) = left.as_chunks::<SIMD_WIDTH>();
    let (right_chunks, right_rest) = right.as_chunks::<SIMD_WIDTH>();

    for ((t, l), r) in target_chunks.iter_mut().zip(left_chunks).zip(right_chunks) {
        let s = f32x8::from_slice(simd, t);
        let l = f32x8::from_slice(simd, l);
        let r = f32x8::from_slice(simd, r);
        f_simd(s, l, r).store(t);
    }

    for ((t, l), r) in target_rest.iter_mut().zip(left_rest).zip(right_rest) {
        *t = f_scalar(*t, *l, *r);
    }
}

#[inline(always)]
fn scale<S: Simd>(simd: S, samples: &mut [f32], factor: f32) {
    let factor_simd = f32x8::splat(simd, factor);
    let (chunks, rest) = samples.as_chunks_mut::<SIMD_WIDTH>();

    for chunk in chunks {
        (f32x8::from_slice(simd, chunk) * factor_simd).store(chunk);
    }

    for sample in rest {
        *sample *= factor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_steps_match_complete_columns_at_both_boundaries() {
        dispatch!(Level::new(), simd => check_columns(simd));
    }

    fn check_columns<S: Simd>(simd: S) {
        use WaveletTransform::{Irreversible97, Reversible53};
        for transform in [Reversible53, Irreversible97] {
            for first_high in 0..=1 {
                for height in 1..=35 {
                    // Include both a SIMD block and a scalar tail.
                    let width = 11;
                    let original: Vec<_> = (0..width * height)
                        .map(|i| ((i * 19 + i / 7) % 97) as f32 - 48.0)
                        .collect();
                    let mut data = original.clone();
                    for high in (first_high..height + 4).step_by(2) {
                        let mut vertical = VerticalFilter {
                            cancel: Cancel(None),
                            coefficients: &mut data,
                            width,
                            height,
                            high,
                            stage: 0,
                        };
                        filter_1d(simd, transform, &mut vertical).unwrap();
                    }
                    // Use the independent horizontal implementation on the
                    // transposed data, without any interleaving of steps.
                    for x in 0..width {
                        let column = original.iter().skip(x).step_by(width).copied();
                        let low: Vec<_> = column.clone().skip(1 - first_high).step_by(2).collect();
                        let high: Vec<_> = column.skip(first_high).step_by(2).collect();
                        let mut filter = HorizontalFilter::new(
                            transform,
                            first_high == 1,
                            low.len(),
                            high.len(),
                        );
                        let mut expected = vec![0.0; height];
                        filter.row(simd, &low, &high, 0, &mut expected).unwrap();
                        for (y, &value) in expected.iter().enumerate() {
                            let actual = data[y * width + x];
                            // Fused and scalar multiply-add may round differently.
                            if transform == Reversible53 {
                                assert_eq!(actual, value);
                            } else {
                                assert!((actual - value).abs() < 0.0001);
                            }
                        }
                    }
                }
            }
        }
    }
}
