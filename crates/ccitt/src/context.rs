// Modified for Centollo. Batch aligned transitions in two-dimensional rows.
use crate::bit_reader::BitReader;
use crate::codes::Mode;
use crate::{DecodeError, DecodeSettings, Decoder, Result};
use alloc::vec;
use alloc::vec::Vec;

pub(crate) struct DecoderContext<'a> {
    // Even indices are changes to black, odd ones to white.
    ref_changes: Vec<u32>,
    ref_pos: u32,
    b1_idx: u32,
    coding_changes: Vec<u32>,
    pub(crate) pixels_decoded: u32,
    pub(crate) line_width: u32,
    pub(crate) color: Color,
    pub(crate) decoded_rows: u32,
    pub(crate) settings: &'a DecodeSettings,
    pub(crate) has_eols: bool,
}

impl<'a> DecoderContext<'a> {
    pub(crate) fn new(settings: &'a DecodeSettings) -> Self {
        Self {
            ref_changes: vec![],
            ref_pos: 0,
            b1_idx: 0,
            coding_changes: Vec::new(),
            pixels_decoded: 0,
            line_width: settings.columns,
            color: Color::White,
            decoded_rows: 0,
            settings,
            has_eols: false,
        }
    }

    #[inline(always)]
    pub(crate) fn push_pixels(&mut self, count: u32) -> Result<()> {
        let remaining = self.line_width - self.pixels_decoded;

        if count > remaining && self.settings.strict {
            return Err(DecodeError::InvalidCode);
        }

        let count = count.min(remaining);

        if count > 0 {
            let last_is_white = self.coding_changes.len().is_multiple_of(2);

            if last_is_white != self.color.is_white() {
                self.coding_changes.push(self.pixels_decoded);
            }

            self.pixels_decoded += count;
        }

        Ok(())
    }

    #[inline(always)]
    pub(crate) fn next_line(&mut self, decoder: &mut impl Decoder) {
        decoder.push_row(&self.coding_changes);
        core::mem::swap(&mut self.ref_changes, &mut self.coding_changes);
        self.coding_changes.clear();
        self.pixels_decoded = 0;
        self.ref_pos = 0;
        self.b1_idx = 0;
        self.color = Color::White;
        self.decoded_rows += 1;

        self.update_b();
    }

    #[inline(always)]
    fn a0(&self) -> Option<u32> {
        if self.pixels_decoded == 0 {
            None
        } else {
            Some(self.pixels_decoded)
        }
    }

    #[inline(always)]
    fn b1(&self) -> u32 {
        self.ref_changes
            .get(self.b1_idx as usize)
            .copied()
            .unwrap_or(self.line_width)
    }

    #[inline(always)]
    fn b2(&self) -> u32 {
        self.ref_changes
            .get(self.b1_idx as usize + 1)
            .copied()
            .unwrap_or(self.line_width)
    }

    #[inline(always)]
    fn update_b(&mut self) {
        let min_idx = self.a0().map_or(0, |a| a + 1);
        let mut idx = self.ref_pos as usize;

        while self.ref_changes.get(idx).is_some_and(|&c| c < min_idx) {
            idx += 1;
        }

        self.ref_pos = idx as u32;

        if idx.is_multiple_of(2) != self.color.is_white() {
            idx += 1;
        }

        self.b1_idx = idx as u32;
    }

    #[inline(always)]
    fn at_eol(&self) -> bool {
        self.a0().unwrap_or(0) == self.line_width
    }
}

#[inline(always)]
pub(crate) fn decode_1d_line(
    ctx: &mut DecoderContext<'_>,
    reader: &mut BitReader<'_>,
) -> Result<()> {
    while !ctx.at_eol() {
        let run_length = reader.decode_run(ctx.color)?;
        ctx.push_pixels(run_length)?;
        ctx.color = ctx.color.opposite();
    }

    Ok(())
}

#[inline(always)]
pub(crate) fn decode_2d_line(
    ctx: &mut DecoderContext<'_>,
    reader: &mut BitReader<'_>,
) -> Result<()> {
    while !ctx.at_eol() {
        // Each V(0) is a single one bit. After the first run, all changes
        // up to the last run start at the corresponding reference positions.
        // Count the implicit right edge once, leaving the next row untouched.
        let aligned = reader.peek_u32().leading_ones() as usize;
        let first = ctx.b1_idx as usize;
        if aligned >= 3 && first < ctx.ref_changes.len() {
            let last = (first + aligned - 1).min(ctx.ref_changes.len());
            let count = last - first + 1;
            reader.consume(count)?;
            ctx.push_pixels(ctx.ref_changes[first] - ctx.pixels_decoded)?;
            ctx.coding_changes
                .extend_from_slice(&ctx.ref_changes[first..last]);
            ctx.pixels_decoded = ctx.ref_changes.get(last).copied().unwrap_or(ctx.line_width);
            if !count.is_multiple_of(2) {
                ctx.color = ctx.color.opposite();
            }
            ctx.b1_idx = (last + 1) as u32;
            ctx.ref_pos = ctx.b1_idx;
            continue;
        }
        let mode = reader.decode_mode()?;

        match mode {
            Mode::Pass => {
                ctx.push_pixels(ctx.b2() - ctx.a0().unwrap_or(0))?;
                ctx.update_b();
            }
            Mode::Vertical(i) => {
                let b1 = ctx.b1();
                let a1 = if i >= 0 {
                    b1.checked_add(i as u32).ok_or(DecodeError::Overflow)?
                } else {
                    b1.checked_sub((-i) as u32).ok_or(DecodeError::Overflow)?
                };

                let a0 = ctx.a0().unwrap_or(0);

                ctx.push_pixels(a1.checked_sub(a0).ok_or(DecodeError::Overflow)?)?;
                ctx.color = ctx.color.opposite();

                ctx.update_b();
            }
            Mode::Horizontal => {
                let a0a1 = reader.decode_run(ctx.color)?;
                ctx.push_pixels(a0a1)?;
                ctx.color = ctx.color.opposite();

                let a1a2 = reader.decode_run(ctx.color)?;
                ctx.push_pixels(a1a2)?;
                ctx.color = ctx.color.opposite();

                ctx.update_b();
            }
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Color {
    White,
    Black,
}

impl Color {
    #[inline(always)]
    fn opposite(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }

    #[inline(always)]
    fn is_white(self) -> bool {
        matches!(self, Self::White)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EncodingMode;

    fn settings() -> DecodeSettings {
        DecodeSettings {
            columns: 128,
            rows: 1,
            encoding: EncodingMode::Group4,
            end_of_block: false,
            end_of_line: false,
            rows_are_byte_aligned: false,
            strict: true,
            cancel: None,
        }
    }

    #[test]
    fn aligned_changes_stop_at_the_edge_even_across_refills() {
        let settings = settings();
        for start in [0, 1] {
            for len in 0..=96 {
                let mut ctx = DecoderContext::new(&settings);
                ctx.ref_changes = (start..start + len).collect();
                let mut bits = BitReader::new(&[0xff; 16]);
                decode_2d_line(&mut ctx, &mut bits).unwrap();
                assert_eq!(ctx.coding_changes, ctx.ref_changes);
                assert_eq!(ctx.pixels_decoded, settings.columns);
                // One bit per change and one for the end of the row.
                for _ in len + 1..128 {
                    assert_eq!(bits.read_bit(), Ok(1));
                }
                assert!(bits.at_end());
            }
        }
    }

    #[test]
    fn shifted_change_between_aligned_runs() {
        let settings = settings();
        // Three V(0), then V(-1) or V(+1), then four V(0) across the byte boundary.
        for (code, shifted) in [(0b1110_1011, 11), (0b1110_1111, 13)] {
            let data = [code, 0b1100_0000];
            let mut bits = BitReader::new(&data);
            let mut ctx = DecoderContext::new(&settings);
            ctx.ref_changes = vec![0, 4, 8, 12, 16, 20, 24];
            decode_2d_line(&mut ctx, &mut bits).unwrap();
            assert_eq!(ctx.coding_changes, [0, 4, 8, shifted, 16, 20, 24]);
            assert_eq!(bits.peek_u32(), 0);
        }
    }
}
