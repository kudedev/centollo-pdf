// Modified for Centollo. Decode two-dimensional prefixes with one lookup.
use crate::bit_reader::BitReader;
use crate::context::Color;
use crate::tables::{BLACK_LOOKUP, LOOKUP_BITS, LOOKUP_INVALID, WHITE_LOOKUP};
use crate::{DecodeError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Pass,
    Horizontal,
    Vertical(i8),
}

// T.4 two-dimensional codes use at most seven bits. The two unused
// prefixes begin with six zeros, which are consumed before reporting an error.
static MODES: [(Mode, u8); 128] = {
    let mut table = [(Mode::Pass, 0); 128];
    let mut i = 2;
    while i < 128 {
        table[i] = match i {
            2 => (Mode::Vertical(-3), 7),
            3 => (Mode::Vertical(3), 7),
            4..=5 => (Mode::Vertical(-2), 6),
            6..=7 => (Mode::Vertical(2), 6),
            8..=15 => (Mode::Pass, 4),
            16..=31 => (Mode::Horizontal, 3),
            32..=47 => (Mode::Vertical(-1), 3),
            48..=63 => (Mode::Vertical(1), 3),
            _ => (Mode::Vertical(0), 1),
        };
        i += 1;
    }
    table
};

impl BitReader<'_> {
    #[inline(always)]
    pub(crate) fn decode_run(&mut self, color: Color) -> Result<u32> {
        match color {
            Color::White => self.decode_run_inner(&WHITE_LOOKUP),
            Color::Black => self.decode_run_inner(&BLACK_LOOKUP),
        }
    }

    #[inline(always)]
    pub(crate) fn decode_mode(&mut self) -> Result<Mode> {
        let (mode, len) = MODES[(self.peek_u32() >> 25) as usize];
        if len == 0 {
            self.consume(6)?;
            return Err(DecodeError::InvalidCode);
        }
        self.consume(usize::from(len))?;
        Ok(mode)
    }

    pub(crate) fn read_eol_if_available(&mut self) -> usize {
        self.read_eols(usize::MAX)
    }

    pub(crate) fn read_eols(&mut self, max: usize) -> usize {
        let mut count = 0;

        while count < max
            && let (zeros, Some(after)) = self.zero_run()
        {
            if zeros < 11 {
                break;
            }

            *self = after;
            count += 1;
        }

        count
    }

    pub(crate) fn skip_to_eol(&mut self) -> bool {
        let mut reader = self.clone();

        while let (zeros, Some(after)) = reader.zero_run() {
            if zeros >= 11 {
                *self = reader;
                return true;
            }

            reader = after;
        }

        false
    }

    #[inline(always)]
    fn decode_run_inner(&mut self, lookup: &[u16; 1 << LOOKUP_BITS]) -> Result<u32> {
        let mut total: u32 = 0;

        loop {
            let entry = lookup[(self.peek_u32() >> (32 - LOOKUP_BITS)) as usize];
            self.consume((entry >> 12) as usize)?;

            let len = entry & 0xFFF;

            if len == LOOKUP_INVALID {
                return Err(DecodeError::InvalidCode);
            }

            total = total.checked_add(len as u32).ok_or(DecodeError::Overflow)?;

            if len < 64 {
                return Ok(total);
            }
        }
    }

    fn zero_run(&self) -> (usize, Option<Self>) {
        let mut reader = self.clone();
        let mut zeros = 0;

        loop {
            match reader.read_bit() {
                Ok(0) => zeros += 1,
                Ok(_) => return (zeros, Some(reader)),
                Err(_) => return (zeros, None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_dimensional_prefixes_consume_only_their_bits() {
        for (prefix, len, mode) in [
            (0b1, 1, Mode::Vertical(0)),
            (0b010, 3, Mode::Vertical(-1)),
            (0b011, 3, Mode::Vertical(1)),
            (0b001, 3, Mode::Horizontal),
            (0b0001, 4, Mode::Pass),
            (0b000010, 6, Mode::Vertical(-2)),
            (0b000011, 6, Mode::Vertical(2)),
            (0b0000010, 7, Mode::Vertical(-3)),
            (0b0000011, 7, Mode::Vertical(3)),
        ] {
            for rest in 0..1 << (8 - len) {
                let data = [(prefix << (8 - len)) | rest];
                let mut r = BitReader::new(&data);
                assert_eq!(r.decode_mode(), Ok(mode));
                assert_eq!(r.peek_u32(), u32::from(rest) << (24 + len));
            }
        }
        let mut r = BitReader::new(&[0b0000_0011]);
        assert_eq!(r.decode_mode(), Err(DecodeError::InvalidCode));
        assert_eq!(r.peek_u32(), 3 << 30);
        let mut r = BitReader::new(&[1]);
        r.consume(2).unwrap();
        assert_eq!(r.decode_mode(), Err(DecodeError::UnexpectedEof));
    }
}
