// Modified for Centollo. Use the same MQ transitions as Centollo JPEG 2000.

pub(crate) struct ArithmeticDecoder<'a> {
    data: &'a [u8],
    c: u32,
    a: u32,
    base_pointer: u32,
    shift_count: u32,
    markers_seen: u32,
}

// Encoders may trim trailing 0xFF 0x7F pairs, so valid data can hit the end marker many times.
const MAX_MARKERS: u32 = 65_536;

impl<'a> ArithmeticDecoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        let mut decoder = ArithmeticDecoder {
            data,
            c: 0,
            a: 0,
            base_pointer: 0,
            shift_count: 0,
            markers_seen: 0,
        };

        decoder.initialize();

        decoder
    }

    #[inline(always)]
    pub(crate) fn is_exhausted(&self) -> bool {
        self.markers_seen > MAX_MARKERS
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
                self.markers_seen = self.markers_seen.saturating_add(1);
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

    // Decodes `count` MPS at once if none would renormalize; otherwise decodes nothing and returns false.
    #[inline(always)]
    pub(crate) fn decode_mps_run(&mut self, context: ArithmeticDecoderContext, count: u32) -> bool {
        let total_qe = u32::from(TRANSITIONS[context.0 as usize].qe) * count;
        let floor = ((self.c >> 16) + 1).max(0x8000);

        if self.a >= floor + total_qe {
            self.a -= total_qe;
            true
        } else {
            false
        }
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
    pub(crate) fn mps(self) -> u32 {
        (self.0 >> 7) as u32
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
    fn run_stops_before_a_symbol_change_or_renormalization() {
        for (index, q) in QE_TABLE.iter().enumerate() {
            for sign in [0, 0x80] {
                for code in [0, 0x9000, 0xfffe] {
                    let mut batch = ArithmeticDecoder::new(&[0x0f; 32]);
                    batch.a = 0xffff;
                    batch.c = code << 16;
                    let mut ctx = ArithmeticDecoderContext(index as u8 | sign);
                    let mut scalar = ArithmeticDecoder::new(batch.data);
                    scalar.a = batch.a;
                    scalar.c = batch.c;
                    let n = (batch.a - 0x8000.max(code + 1)) / u32::from(q.qe);
                    assert!(!batch.decode_mps_run(ctx, n + 1));
                    assert_eq!((batch.a, batch.c), (scalar.a, scalar.c));
                    assert!(batch.decode_mps_run(ctx, n));
                    for _ in 0..n {
                        assert_eq!(scalar.read_bit(&mut ctx), u32::from(sign >> 7));
                    }
                    assert_eq!((batch.a, batch.c), (scalar.a, scalar.c));
                    assert_eq!(ctx.0, index as u8 | sign);
                }
            }
        }
    }
}
