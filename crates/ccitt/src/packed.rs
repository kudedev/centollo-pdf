// Centollo PDF. One bit per sample, with each scanline aligned to a byte.
use crate::{DecodeError, DecodeSettings, Decoder, Result, decode};

/// Decode an image of known height into exactly `ceil(columns / 8) * rows` bytes.
/// Pixels are MSB first. The last byte of each row has zero padding.
pub fn decode_packed_into(
    data: &[u8],
    settings: &DecodeSettings,
    black_is_one: bool,
    output: &mut [u8],
) -> Result<()> {
    let width = settings.columns as usize;
    let stride = width.div_ceil(8);
    let len = stride
        .checked_mul(settings.rows as usize)
        .ok_or(DecodeError::Overflow)?;
    if len == 0 || len != output.len() {
        return Err(DecodeError::InvalidCode);
    }
    let mut sink = Rows {
        width,
        black: if black_is_one { 255 } else { 0 },
        rows: output.chunks_exact_mut(stride),
    };
    decode(data, &mut sink, settings)?;
    if sink.rows.len() != 0 {
        return Err(DecodeError::UnexpectedEof);
    }
    Ok(())
}

struct Rows<'a> {
    width: usize,
    black: u8,
    rows: core::slice::ChunksExactMut<'a, u8>,
}

impl Decoder for Rows<'_> {
    fn push_row(&mut self, changes: &[u32]) {
        let Some(row) = self.rows.next() else { return };
        row.fill(!self.black);
        // Changes are ordered by the decoder. Only touch black intervals,
        // keeping other intervals that share a byte with either endpoint.
        for pair in changes.chunks(2) {
            let start = pair[0] as usize;
            let end = pair.get(1).map_or(self.width, |&x| x as usize);
            if start >= end {
                continue;
            }
            let first = start / 8;
            let last = (end - 1) / 8;
            let left = 255 >> (start % 8);
            let right = 255 << (7 - (end - 1) % 8);
            if first == last {
                row[first] ^= left & right;
            } else {
                row[first] ^= left;
                row[first + 1..last].fill(self.black);
                row[last] ^= right;
            }
        }
        if !self.width.is_multiple_of(8) {
            row[self.width / 8] &= 255 << (8 - self.width % 8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CancelHandle, EncodingMode};

    #[test]
    fn intervals_cross_byte_boundaries_in_both_polarities() {
        for width in 1usize..=35 {
            for black in [0, 255] {
                for start in 0..width {
                    for end in start + 1..=width {
                        let mut buf = [0x55; 5];
                        let buf = &mut buf[..width.div_ceil(8)];
                        let mut sink = Rows {
                            width,
                            black,
                            rows: buf.chunks_exact_mut(buf.len()),
                        };
                        let bounds = [start as u32, end as u32];
                        sink.push_row(if end == width { &bounds[..1] } else { &bounds });
                        for x in 0..buf.len() * 8 {
                            let expected =
                                x < width && ((start..end).contains(&x) == (black == 255));
                            assert_eq!(buf[x / 8] & (128 >> (x % 8)) != 0, expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn packed_rows_require_exact_size_and_observe_cancellation() {
        let mut settings = DecodeSettings {
            columns: 11,
            rows: 1,
            end_of_block: false,
            end_of_line: false,
            rows_are_byte_aligned: false,
            encoding: EncodingMode::Group4,
            strict: true,
            cancel: None,
        };
        let mut buf = [0; 2];
        decode_packed_into(&[0x80], &settings, false, &mut buf).unwrap();
        assert_eq!(buf, [255, 224]);
        assert!(decode_packed_into(&[0x80], &settings, false, &mut buf[..1]).is_err());
        assert!(decode_packed_into(&[], &settings, false, &mut buf).is_err());
        settings.cancel = Some(CancelHandle::new(|| true));
        assert_eq!(
            decode_packed_into(&[0x80], &settings, false, &mut buf),
            Err(DecodeError::Cancelled)
        );
    }
}
