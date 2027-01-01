//! Follow the real block chain across a missing or unusable speculative cut.
//! Only the coordinator has the verified dictionary. Use the failed slot's
//! existing buffers and join the workers again at a real block boundary.
use super::{Decoder, Finish, InflateFlush, Part, ReadAt, WINDOW, adler32};

/// State shared by consecutive blocks in the verified prefix.
pub(super) struct Prefix<'a> {
    pub bit: &'a mut usize,
    pub placed: &'a mut usize,
    pub history: &'a mut [u8],
}

impl Prefix<'_> {
    pub fn bridge(
        &mut self,
        part: &mut Part,
        end: usize,
        input: usize,
        expected: usize,
        read: ReadAt<'_>,
        finish: Finish<'_>,
    ) -> Option<()> {
        // A single large block can cover several planned cuts.
        part.folded = Some((1, 0));
        if *self.bit >= end {
            return Some(());
        }
        let mut origin = *self.bit / 8;
        let window = &mut part.window;
        let size = (128 << 10).min(input.checked_sub(origin)?);
        window
            .try_reserve_exact(size.saturating_sub(window.len()))
            .ok()?;
        window.resize(size, 0);
        read(origin, window)?;
        let dict = if *self.bit == 16 {
            &[][..]
        } else {
            &*self.history
        };
        let mut decoder = Decoder::raw(window, *self.bit % 8, dict)?;
        decoder.consumed += origin;
        let mut count = 0;
        let mut checksum = 1;
        let start = *self.placed;
        // Bound the overhead of Z_BLOCK on a chain of empty blocks.
        for _ in 0..4096 {
            let at = decoder.consumed;
            if at == origin + window.len() {
                origin = at;
                window.truncate(input.checked_sub(origin)?);
                if window.is_empty() {
                    return None;
                }
                read(origin, window)?;
            }
            let left = expected.checked_sub(*self.placed)?;
            let room = part.maximum.min(left.saturating_add(1));
            let dst = part.bytes.get_mut(count..room)?;
            let (_, n, last) =
                decoder.pump_window(&window[at - origin..], dst, InflateFlush::Block)?;
            count += n;
            if count > left {
                return None;
            }
            let reached = if last {
                if decoder.consumed.checked_add(4)? != input {
                    return None;
                }
                Some(input * 8)
            } else {
                let (bit, boundary) = decoder.position()?;
                (boundary && bit >= end && *self.placed + count >= WINDOW).then_some(bit)
            };
            // A long block can cross many output windows. The predictor may
            // mutate its input, so retain the original dictionary and sum first.
            if count > 0 && (count == room || reached.is_some()) {
                let bytes = &mut part.bytes[..count];
                remember(self.history, bytes);
                checksum = adler32(checksum, bytes);
                finish(*self.placed, bytes)?;
                *self.placed += count;
                count = 0;
            }
            if let Some(bit) = reached {
                *self.bit = bit;
                part.folded = Some((checksum, *self.placed - start));
                return Some(());
            }
        }
        None
    }
}

fn remember(history: &mut [u8], bytes: &[u8]) {
    if bytes.len() < WINDOW {
        history.copy_within(bytes.len().., 0);
    }
    let n = WINDOW.min(bytes.len());
    history[WINDOW - n..].copy_from_slice(&bytes[bytes.len() - n..]);
}
