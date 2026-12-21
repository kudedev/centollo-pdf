//! Decodificación de bloques DEFLATE internos (RFC 1951, §3.2).
//! Un literal se representa con 0..=255. Cada muestra de la ventana
//! anterior se identifica con 256 + su posición. Copiar una coincidencia
//! propaga esos identificadores aunque aún no se conozca la ventana.
use super::WINDOW;
type Symbol = [u8; 2];

struct Bits<'a> {
    src: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    #[inline(always)]
    fn word(&self) -> Option<u64> {
        let i = self.at >> 3;
        let bytes = self.src.get(i..i + 8)?.try_into().ok()?;
        Some(u64::from_le_bytes(bytes) >> (self.at & 7))
    }
    fn take(&mut self, n: usize) -> Option<usize> {
        let word = self.word()?;
        self.at = self.at.checked_add(n)?;
        Some((word as usize) & ((1 << n) - 1))
    }
}

#[derive(Clone, Copy, Default)]
struct Code {
    value: u16,
    bits: u8,
    extra: u8,
}

impl Code {
    #[inline(always)]
    fn read(self, word: u64) -> usize {
        self.value as usize + ((word as usize >> self.bits) & ((1 << self.extra) - 1))
    }
    #[inline(always)]
    fn width(self) -> usize {
        self.bits as usize + self.extra as usize
    }
}

// La primera tabla cubre los códigos cortos. Solo se crea una página
// adicional para cada prefijo que realmente tenga códigos largos.
struct Table<const N: usize> {
    first: [Code; N],
    more: Vec<Code>,
}
impl<const N: usize> Table<N> {
    fn new() -> Self {
        Self {
            first: [Code::default(); N],
            more: Vec::new(),
        }
    }

    fn build(&mut self, lengths: &[u8], entry: impl Fn(usize) -> (u16, u8)) -> Option<()> {
        let mut next = [0usize; 16];
        for &bits in lengths {
            *next.get_mut(bits as usize)? += 1;
        }
        let mut used = 0;
        for n in &mut next[1..] {
            let count = *n;
            *n = used * 2;
            used = *n + count;
        }
        // Un árbol incompleto (incluido un único símbolo) se deriva a zlib.
        if used != 1 << 15 {
            return None;
        }
        self.more.clear();
        self.first.fill(Code::default());
        let page = 32768 / N;
        for (i, &bits) in lengths.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            let key = &mut next[bits as usize];
            let rev = key.reverse_bits() >> (usize::BITS - u32::from(bits));
            *key += 1;
            let (value, extra) = entry(i);
            let code = Code { value, bits, extra };
            let step = 1 << bits;
            if step <= N {
                for j in (rev..N).step_by(step) {
                    self.first[j] = code;
                }
            } else {
                let ptr = &mut self.first[rev & (N - 1)];
                if ptr.extra == 0 {
                    ptr.value = self.more.len() as u16;
                    ptr.extra = 1;
                    self.more.resize(self.more.len() + page, Code::default());
                }
                let base = ptr.value as usize;
                for j in (rev / N..page).step_by(step / N) {
                    self.more[base + j] = code;
                }
            }
        }
        Some(())
    }

    #[inline(always)]
    fn lookup(&self, word: u64) -> Code {
        let code = self.first[word as usize & (N - 1)];
        if code.bits != 0 {
            code
        } else {
            self.more[code.value as usize + (word as usize & 32767) / N]
        }
    }
}

const LENGTHS: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
fn tables(bits: &mut Bits<'_>, lit: &mut Table<1024>, dist: &mut Table<512>) -> Option<()> {
    let n = 257 + bits.take(5)?;
    let m = 1 + bits.take(5)?;
    if n > 286 || m > 30 {
        return None;
    }
    let mut meta = [0u8; 19];
    let order = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    for &i in &order[..4 + bits.take(4)?] {
        meta[i] = bits.take(3)? as u8;
    }
    let mut codes = Table::<128>::new();
    codes.build(&meta, |i| (i as u16, 0))?;
    let mut widths = [0; 316];
    let mut i = 0;
    while i < n + m {
        let code = codes.lookup(bits.word()?);
        bits.at = bits.at.checked_add(code.bits as usize)?;
        let (width, repeats) = match code.value {
            16 if i > 0 => (widths[i - 1], 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            v @ 0..=15 => (v as u8, 1),
            _ => return None,
        };
        if i + repeats > n + m {
            return None;
        }
        widths[i..i + repeats].fill(width);
        i += repeats;
    }
    if widths[256] == 0 {
        return None;
    }
    lit.build(&widths[..n], |i| match i {
        0..=256 => (i as u16, 0),
        285 => (514, 0),
        _ => (
            256 + LENGTHS[i - 257],
            ((i - 257) / 4).saturating_sub(1) as u8,
        ),
    })?;
    dist.build(&widths[n..n + m], |i| {
        if i < 4 {
            return ((i + 1) as u16, 0);
        }
        let extra = i / 2 - 1;
        (1 + ((2 + (i & 1)) << extra) as u16, extra as u8)
    })
}

#[inline(always)]
fn repeat(buf: &mut [Symbol], pos: usize, dist: usize, len: usize) {
    let from = pos - dist;
    // El decodificador reserva al menos 259 símbolos. Si toda la
    // coincidencia ya existe, se pueden copiar ocho de una vez incluso
    // con distancias menores que ocho. Solo se consumen los primeros
    // len símbolos y la siguiente operación sobrescribe el resto.
    if len <= 8 && dist >= len {
        buf.copy_within(from..from + 8, pos);
    } else if len <= dist {
        buf.copy_within(from..from + len, pos);
    } else if dist == 1 {
        let v = buf[from];
        buf[pos..pos + len].fill(v);
    } else {
        for i in 0..len {
            buf[pos + i] = buf[from + i];
        }
    }
}

pub(super) fn expand(data: &[u8], start: usize, end: usize, buf: &mut [u8]) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("bmi2") {
        #[target_feature(enable = "avx2,bmi2")]
        unsafe fn accel(data: &[u8], start: usize, end: usize, buf: &mut [u8]) -> Option<usize> {
            inner(data, start, end, buf)
        }
        // SAFETY: the two required features were checked above.
        return unsafe { accel(data, start, end, buf) };
    }
    inner(data, start, end, buf)
}

#[inline(always)]
fn inner(data: &[u8], start: usize, end: usize, buf: &mut [u8]) -> Option<usize> {
    // Solo bloques dinámicos interiores. La cola de lectura se debe poder
    // consultar aun cuando el último símbolo ocupe un único bit.
    if end / 8 + 8 > data.len() || end >= usize::MAX - 64 || start >= end {
        return None;
    }
    let out = buf.as_chunks_mut::<2>().0;
    for (i, word) in out.get_mut(..WINDOW)?.iter_mut().enumerate() {
        *word = ((i + 256) as u16).to_le_bytes();
    }
    let mut pos = WINDOW;
    let mut bits = Bits {
        src: data,
        at: start,
    };
    let mut lit = Table::new();
    let mut dist = Table::new();
    while bits.at < end {
        if bits.take(3)? != 4 {
            return None;
        }
        tables(&mut bits, &mut lit, &mut dist)?;
        let mut next = lit.lookup(bits.word()?);
        loop {
            if out.len() - pos < 259 || bits.at >= end {
                return None;
            }
            // Un par longitud/distancia requiere como máximo 48 bits.
            let mut word = bits.word()?;
            let mut a = next;
            if a.value < 256 && a.bits <= 9 {
                out[pos] = a.value.to_le_bytes();
                pos += 1;
                word >>= a.bits;
                bits.at += a.width();
                a = lit.lookup(word);
            }
            bits.at += a.width();
            if a.value < 256 {
                out[pos] = a.value.to_le_bytes();
                pos += 1;
                next = lit.lookup(word >> a.width());
            } else if a.value == 256 {
                break;
            } else {
                let len = a.read(word) - 256;
                let tail = word >> a.width();
                let b = dist.lookup(tail);
                bits.at += b.width();
                // Con desalineación quedan al menos 57 bits. Tras
                // adelantar un literal de hasta 9, reservar otros 15 para
                // el código siguiente deja 33 para longitud y distancia.
                next = if a.width() + b.width() <= 33 {
                    lit.lookup(tail >> b.width())
                } else {
                    lit.lookup(bits.word()?)
                };
                repeat(out, pos, b.read(tail), len);
                pos += len;
            }
        }
    }
    (bits.at == end).then_some(pos - WINDOW)
}

pub(super) fn resolve(src: &[u8], table: &[u8; 65536], dst: &mut [u8]) {
    for (pixel, &id) in dst.iter_mut().zip(src.as_chunks::<2>().0) {
        *pixel = table[u16::from_le_bytes(id) as usize];
    }
}
pub(super) fn pack(buf: &mut [u8], n: usize, table: &[u8; 65536]) {
    // Leer desde el doble del desplazamiento de salida permite comprimir
    // en el mismo búfer sin pisar valores aún pendientes.
    let mut i = 0;
    while i < n {
        let start = 2 * (WINDOW + i);
        let (dst, src) = buf.split_at_mut(start);
        let end = n.min(start);
        resolve(&src[..2 * (end - i)], table, &mut dst[i..end]);
        i = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segments::{Part, locate};

    #[test]
    fn rejects_invalid_and_incomplete_trees() {
        let mut table = Table::<128>::new();
        for bad in [&[1, 1, 1][..], &[0, 2, 2], &[0, 0], &[16], &[255]] {
            assert!(table.build(bad, |_| (0, 0)).is_none());
        }
        let mut lengths: Vec<u8> = (1..=15).collect();
        lengths.push(15);
        table.build(&lengths, |i| (i as u16, 0)).unwrap();
        for word in 0..32768u64 {
            let code = table.lookup(word);
            assert_eq!(u32::from(code.value), word.trailing_ones());
            assert_eq!(code.bits, lengths[code.value as usize]);
        }
    }

    #[test]
    fn overlapping_matches_preserve_history_and_literals() {
        for distance in (1..=9).chain([23, 127, 256, WINDOW]) {
            for length in [3, 4, 8, 9, 16, 24, 128, 258] {
                let mut a: Vec<_> = (0..WINDOW + 258)
                    .map(|i| (i as u16).to_le_bytes())
                    .collect();
                let mut b = a.clone();
                repeat(&mut a, WINDOW, distance, length);
                for i in WINDOW..WINDOW + length {
                    b[i] = b[i - distance];
                }
                assert_eq!(&a[WINDOW..WINDOW + length], &b[WINDOW..WINDOW + length]);
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "large stream")]
    fn interior_blocks_match_raw_decoder_with_arbitrary_history() {
        let mut state = 1u32;
        let mut raw = Vec::new();
        for _ in 0..320 {
            let start = raw.len();
            for _ in 0..2048 {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                raw.push((state >> 26) as u8);
            }
            raw.extend_from_within(start..);
        }
        let mut compressed = vec![0; zlib_rs::compress_bound(raw.len())];
        let (data, _) = zlib_rs::compress_slice(&mut compressed, &raw, Default::default());
        let mut history = [0u8; 65536];
        for (i, b) in history.iter_mut().enumerate() {
            *b = if i < 256 { i as u8 } else { (i / 131) as u8 };
        }
        let mut buf = vec![0; 1 << 20];
        let mut start = locate(data, 4096).unwrap();
        for _ in 0..5 {
            let end = locate(data, start / 8 + 32768).unwrap();
            let mut portable = buf.clone();
            let count = expand(data, start, end, &mut buf).unwrap();
            assert_eq!(inner(data, start, end, &mut portable), Some(count));
            let used = 2 * (WINDOW + count);
            assert_eq!(portable[..used], buf[..used]);
            let mut reference = Part {
                bytes: vec![0; buf.len()],
                maximum: buf.len(),
                start,
                end,
                ..Default::default()
            };
            assert_eq!(
                reference.decode(data, &history[256..256 + WINDOW]),
                Some(count)
            );
            let mut tail = vec![0; WINDOW];
            resolve(&buf[2 * count..2 * (count + WINDOW)], &history, &mut tail);
            pack(&mut buf, count, &history);
            assert_eq!(buf[..count], reference.bytes[..count]);
            assert_eq!(tail, buf[count - WINDOW..count]);
            assert!(expand(data, start, end - 1, &mut buf).is_none());
            assert!(expand(data, start, end + 1, &mut buf).is_none());
            assert!(expand(data, start, end, &mut buf[..WINDOW * 2 + 32]).is_none());
            assert!(expand(&data[..end / 8], start, end, &mut buf).is_none());
            start = end;
        }
    }
}
