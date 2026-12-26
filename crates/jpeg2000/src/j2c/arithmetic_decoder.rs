// Modified for Centollo. Precompute the two complete MQ context transitions.
// INITDEC, BYTEIN and DECODE follow the T.88 Annex G variant.
pub(crate) struct ArithmeticDecoder<'a> {
    data: &'a [u8],
    c: u32,
    a: u32,
    base_pointer: u32,
    shift_count: u32,
}

impl<'a> ArithmeticDecoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        let mut decoder = ArithmeticDecoder {
            data,
            c: 0,
            a: 0,
            base_pointer: 0,
            shift_count: 0,
        };

        decoder.initialize();

        decoder
    }

    fn initialize(&mut self) {
        self.c = ((self.current_byte() as u32) ^ 0xff) << 16;
        self.read_byte();

        self.c <<= 7;
        self.shift_count -= 7;
        self.a = 0x8000;
    }

    #[inline(always)]
    fn read_byte(&mut self) {
        if self.current_byte() == 0xff {
            let b1 = self.next_byte();

            if b1 > 0x8f {
                self.shift_count = 8;
            } else {
                self.base_pointer += 1;
                self.c = self
                    .c
                    .wrapping_add(0xfe00)
                    .wrapping_sub((self.current_byte() as u32) << 9);
                self.shift_count = 7;
            }
        } else {
            self.base_pointer += 1;
            self.c = self
                .c
                .wrapping_add(0xff00)
                .wrapping_sub((self.current_byte() as u32) << 8);
            self.shift_count = 8;
        }
    }

    #[inline(always)]
    fn renormalize(&mut self) {
        while self.a & 0x8000 == 0 {
            if self.shift_count == 0 {
                self.read_byte();
            }

            let shifts_needed = self.a.leading_zeros() - 16;
            let batch = shifts_needed.min(self.shift_count);
            self.a <<= batch;
            self.c <<= batch;
            self.shift_count -= batch;
        }
    }

    #[inline(always)]
    pub(crate) fn read_bit(&mut self, context: &mut ArithmeticDecoderContext) -> u32 {
        let state = context.0;
        let entry = &TRANSITIONS[state as usize];
        let qe = u32::from(entry.qe);
        self.a -= qe;
        let upper = (self.c >> 16) >= self.a;
        if !upper && self.a & 0x8000 != 0 {
            return u32::from(state >> 7);
        }

        // Conditional exchange swaps the two symbols when A - Qe < Qe.
        let lps = upper ^ (self.a < qe);
        if upper {
            self.c -= self.a << 16;
            self.a = qe;
        }
        let d = u32::from(state >> 7) ^ u32::from(lps);
        context.0 = entry.next[usize::from(lps)];

        self.renormalize();

        d
    }

    #[inline(always)]
    fn current_byte(&self) -> u8 {
        self.data
            .get(self.base_pointer as usize)
            .copied()
            .unwrap_or(0xFF)
    }

    #[inline(always)]
    fn next_byte(&self) -> u8 {
        self.data
            .get((self.base_pointer + 1) as usize)
            .copied()
            .unwrap_or(0xFF)
    }
}

#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct ArithmeticDecoderContext(u8);

impl ArithmeticDecoderContext {
    #[inline(always)]
    pub(crate) fn reset(&mut self) {
        self.0 = 0;
    }

    #[inline(always)]
    pub(crate) fn reset_with_index(&mut self, index: u8) {
        debug_assert!(usize::from(index) < QE_TABLE.len());
        self.0 = index;
    }
}

#[derive(Debug, Clone, Copy)]
struct QeData {
    qe: u16,
    nmps: u8,
    nlps: u8,
    switch: bool,
}

macro_rules! qe {
    ($($qe:expr, $nmps:expr, $nlps:expr, $switch:expr),+ $(,)?) => {
        [
            $(
                QeData {
                    qe: $qe,
                    nmps: $nmps,
                    nlps: $nlps,
                    switch: $switch,
                }
            ),+
        ]
    };
}

#[rustfmt::skip]
const QE_TABLE: [QeData; 47] = qe!(
    0x5601, 1, 1, true,
    0x3401, 2, 6, false,
    0x1801, 3, 9, false,
    0x0AC1, 4, 12, false,
    0x0521, 5, 29, false,
    0x0221, 38, 33, false,
    0x5601, 7, 6, true,
    0x5401, 8, 14, false,
    0x4801, 9, 14, false,
    0x3801, 10, 14, false,
    0x3001, 11, 17, false,
    0x2401, 12, 18, false,
    0x1C01, 13, 20, false,
    0x1601, 29, 21, false,
    0x5601, 15, 14, true,
    0x5401, 16, 14, false,
    0x5101, 17, 15, false,
    0x4801, 18, 16, false,
    0x3801, 19, 17, false,
    0x3401, 20, 18, false,
    0x3001, 21, 19, false,
    0x2801, 22, 19, false,
    0x2401, 23, 20, false,
    0x2201, 24, 21, false,
    0x1C01, 25, 22, false,
    0x1801, 26, 23, false,
    0x1601, 27, 24, false,
    0x1401, 28, 25, false,
    0x1201, 29, 26, false,
    0x1101, 30, 27, false,
    0x0AC1, 31, 28, false,
    0x09C1, 32, 29, false,
    0x08A1, 33, 30, false,
    0x0521, 34, 31, false,
    0x0441, 35, 32, false,
    0x02A1, 36, 33, false,
    0x0221, 37, 34, false,
    0x0141, 38, 35, false,
    0x0111, 39, 36, false,
    0x0085, 40, 37, false,
    0x0049, 41, 38, false,
    0x0025, 42, 39, false,
    0x0015, 43, 40, false,
    0x0009, 44, 41, false,
    0x0005, 45, 42, false,
    0x0001, 45, 43, false,
    0x5601, 46, 46, false,
);

// The high bit of a context stores the most probable symbol. Index by the
// complete byte so decoding needs no separate sign switch or index update.
#[derive(Clone, Copy)]
struct Transition {
    qe: u16,
    next: [u8; 2],
}

static TRANSITIONS: [Transition; 256] = {
    let mut table = [Transition {
        qe: 0,
        next: [0; 2],
    }; 256];
    let mut i = 0;
    while i < QE_TABLE.len() {
        let q = QE_TABLE[i];
        let mut sign = 0;
        while sign <= 128 {
            let mps = sign as u8;
            table[i + sign] = Transition {
                qe: q.qe,
                next: [q.nmps | mps, q.nlps | (mps ^ ((q.switch as u8) << 7))],
            };
            sign += 128;
        }
        i += 1;
    }
    table
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_symbols_and_every_mq_state_match_conditional_exchange() {
        for (index, q) in QE_TABLE.iter().enumerate() {
            for sign in [0_u8, 1] {
                for interval in [0x8000, 0x9001, 0xffff] {
                    let qe = u32::from(q.qe);
                    let split = interval - qe;
                    for code in [0, split - 1, split, interval - 1] {
                        let mut decoder = ArithmeticDecoder::new(&[0x4a, 0xff, 0x3c, 0x5a]);
                        decoder.a = interval;
                        decoder.c = code << 16;
                        let mut ctx = ArithmeticDecoderContext(index as u8 | (sign << 7));
                        let bit = decoder.read_bit(&mut ctx);

                        let (symbol, next) = if code < split && split >= 0x8000 {
                            (sign, index as u8 | (sign << 7))
                        } else if (code < split && split < qe) || (code >= split && split >= qe) {
                            (1 - sign, q.nlps | ((sign ^ u8::from(q.switch)) << 7))
                        } else {
                            (sign, q.nmps | (sign << 7))
                        };
                        assert_eq!((bit, ctx.0), (u32::from(symbol), next));
                        assert!((0x8000..=0xffff).contains(&decoder.a));
                    }
                }
            }
        }
    }
}
