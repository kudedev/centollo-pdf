//! Decodificación de bloques DEFLATE internos (RFC 1951, §3.2).
//! Un literal se representa con 0..=255. Cada muestra de la ventana
//! anterior se identifica con 256 + su posición. Copiar una coincidencia
//! propaga esos identificadores aunque aún no se conozca la ventana.
//! Los identificadores se extinguen poco a poco. Cuando una ventana entera
//! solo contiene literales, los bloques siguientes producen bytes finales.
use super::WINDOW;

/// Celda de salida: un símbolo, o un byte cuando la ventana ya se conoce.
trait Cell: Copy {
    fn literal(value: u16) -> Self;
}
type Symbol = [u8; 2];
impl Cell for Symbol {
    #[inline(always)]
    fn literal(value: u16) -> Self {
        value.to_le_bytes()
    }
}
impl Cell for u8 {
    #[inline(always)]
    fn literal(value: u16) -> Self {
        value as u8
    }
}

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

/// Marca de los códigos que siguen en otra página: así, un valor menor que 256
/// en la primera tabla siempre es un literal completo.
const LONG: u16 = 1 << 15;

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
                    ptr.value = LONG | self.more.len() as u16;
                    ptr.extra = 1;
                    self.more.resize(self.more.len() + page, Code::default());
                }
                let base = (ptr.value ^ LONG) as usize;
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
            self.more[(code.value ^ LONG) as usize + (word as usize & 32767) / N]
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
fn repeat<T: Cell>(buf: &mut [T], pos: usize, dist: usize, len: usize) {
    let from = pos - dist;
    // El decodificador reserva al menos 259 símbolos. Si toda la
    // coincidencia ya existe, se pueden copiar dieciséis de una vez incluso
    // con distancias menores que dieciséis. Solo se consumen los primeros
    // len símbolos y la siguiente operación sobrescribe el resto.
    if len <= 16 && dist >= len {
        let block = *buf[from..].first_chunk::<16>().unwrap();
        *buf[pos..].first_chunk_mut::<16>().unwrap() = block;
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

// Una entrada combina un código de longitud con el prefijo de distancia
// que lo sigue. La longitud ya incluye sus bits extra. Los de distancia
// se toman de la palabra original. Una anchura cero exige la vía general.
#[derive(Clone, Copy, Default)]
struct Pair {
    length: u16,
    base: u16,
    width: u8,
    shift: u8,
    mask: u16,
}

/// Literales que se leen de una sola palabra.
const RUN: usize = 5;
const PREFIX: usize = 10;
const ENTRIES: usize = 1 << PREFIX;

impl Pair {
    #[inline]
    fn new(index: usize, code: Code, dist: &Table<512>) -> Self {
        if code.bits == 0 || code.width() > PREFIX || code.value == 256 {
            return Self::default();
        }
        // Un literal no necesita segundo código.
        if code.value < 256 {
            return Self {
                base: code.value,
                width: code.bits,
                ..Self::default()
            };
        }
        let d = dist.first[(index >> code.width()) & 511];
        let shift = code.width() + d.bits as usize;
        if d.bits == 0 || shift > PREFIX {
            return Self::default();
        }
        Self {
            length: (code.read(index as u64) - 256) as u16,
            base: d.value,
            width: (shift + d.extra as usize) as u8,
            shift: shift as u8,
            mask: (1 << d.extra) - 1,
        }
    }
}

#[inline(always)]
fn paired_block<T: Cell>(
    bits: &mut Bits<'_>,
    end: usize,
    lit: &Table<ENTRIES>,
    dist: &Table<512>,
    out: &mut [T],
    mut pos: usize,
) -> Option<usize> {
    let mut pairs = [Pair::default(); ENTRIES];
    for (index, slot) in pairs.iter_mut().enumerate() {
        *slot = Pair::new(index, lit.first[index], dist);
    }
    let token = |word: u64| pairs[word as usize & (ENTRIES - 1)];
    let mut next = token(bits.word()?);
    loop {
        if out.len() - pos < 259 || bits.at >= end {
            return None;
        }
        let word = bits.word()?;
        let a = next;
        if a.width == 0 {
            let code = lit.lookup(word);
            bits.at += code.width();
            if code.value == 256 {
                return Some(pos);
            }
            if code.value < 256 {
                out[pos] = T::literal(code.value);
                pos += 1;
            } else {
                let tail = word >> code.width();
                let b = dist.lookup(tail);
                bits.at += b.width();
                let len = code.read(word) - 256;
                repeat(out, pos, b.read(tail), len);
                pos += len;
            }
            next = token(bits.word()?);
            continue;
        }
        // Hay al menos 57 bits disponibles. El par consume como máximo
        // 10 + 13, por lo que también cabe el siguiente prefijo.
        bits.at += a.width as usize;
        next = token(word >> a.width);
        if a.length == 0 {
            out[pos] = T::literal(a.base);
            pos += 1;
        } else {
            let len = a.length as usize;
            let distance = a.base as usize + ((word >> a.shift) as u16 & a.mask) as usize;
            repeat(out, pos, distance, len);
            pos += len;
        }
    }
}

/// Resultado de una expansión, con las posiciones de sus celdas en el búfer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Output {
    pub count: usize,
    /// Símbolos anteriores a los bytes finales, si se llegó a ellos. La salida
    /// empieza entonces en bytes_at(símbolos) y solo falta resolver estos.
    pub symbols: Option<usize>,
}
/// Principio de la salida que sigue a un número dado de símbolos.
pub(super) fn bytes_at(symbols: usize) -> usize {
    2 * (WINDOW + symbols)
}

pub(super) fn expand(data: &[u8], start: usize, end: usize, buf: &mut [u8]) -> Option<Output> {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("bmi2") {
        #[target_feature(enable = "avx2,bmi2")]
        unsafe fn accel(data: &[u8], start: usize, end: usize, buf: &mut [u8]) -> Option<Output> {
            inner(data, start, end, buf)
        }
        // SAFETY: the two required features were checked above.
        return unsafe { accel(data, start, end, buf) };
    }
    inner(data, start, end, buf)
}

/// Ningún identificador entre estos símbolos. Los que quedan suelen estar
/// repartidos, así que casi siempre basta con mirar unos pocos.
#[inline(always)]
fn known(symbols: &[Symbol]) -> bool {
    let mut blocks = symbols.rchunks(64);
    blocks.all(|block| block.iter().fold(0, |high, s| high | s[1]) == 0)
}

#[inline(always)]
fn inner(data: &[u8], start: usize, end: usize, buf: &mut [u8]) -> Option<Output> {
    // Solo bloques dinámicos interiores. La cola de lectura se debe poder
    // consultar aun cuando el último símbolo ocupe un único bit.
    if end / 8 + 8 > data.len() || end >= usize::MAX - 64 || start >= end {
        return None;
    }
    let out = buf.as_chunks_mut::<2>().0;
    for (i, word) in out.get_mut(..WINDOW)?.iter_mut().enumerate() {
        *word = ((i + 256) as u16).to_le_bytes();
    }
    // Dejar sitio detrás para la misma salida que cabría en símbolos.
    let last = out.len() / 3;
    let mut pos = WINDOW;
    let mut bits = Bits {
        src: data,
        at: start,
    };
    let mut trees = (Table::new(), Table::new());
    while bits.at < end {
        if (2 * WINDOW..=last).contains(&pos) && known(&out[pos - WINDOW..pos]) {
            let symbols = pos - WINDOW;
            // La salida final empieza en 2 * pos. Los últimos símbolos ya
            // son literales y pasan a ser la ventana de los bytes.
            let (head, bytes) = buf.split_at_mut(bytes_at(symbols));
            let window = head[2 * symbols..].as_chunks::<2>().0;
            for (byte, symbol) in bytes[symbols - WINDOW..symbols].iter_mut().zip(window) {
                *byte = symbol[0];
            }
            let mut count = symbols;
            while bits.at < end {
                count = block(&mut bits, end, &mut trees, bytes, count)?;
            }
            return (bits.at == end).then_some(Output {
                count,
                symbols: Some(symbols),
            });
        }
        pos = block(&mut bits, end, &mut trees, out, pos)?;
    }
    (bits.at == end).then_some(Output {
        count: pos - WINDOW,
        symbols: None,
    })
}

/// Descomprime un bloque dinámico y devuelve la nueva posición de salida.
#[inline(always)]
fn block<T: Cell>(
    bits: &mut Bits<'_>,
    end: usize,
    (lit, dist): &mut (Table<ENTRIES>, Table<512>),
    out: &mut [T],
    mut pos: usize,
) -> Option<usize> {
    if bits.take(3)? != 4 {
        return None;
    }
    tables(bits, lit, dist)?;
    // Reservar la tabla conjunta para árboles dominados por
    // coincidencias. En bloques de literales se conserva el bucle doble.
    if lit
        .first
        .iter()
        .filter(|c| c.value > 256 && c.bits != 0)
        .count()
        >= ENTRIES / 2
    {
        return paired_block(bits, end, lit, dist, out, pos);
    }
    let short = |word: u64| lit.first[word as usize & (ENTRIES - 1)];
    loop {
        if out.len() - pos < 259 + RUN || bits.at >= end {
            return None;
        }
        // Una palabra trae al menos 57 bits: cinco literales cortos.
        let mut word = bits.word()?;
        let from = bits.at;
        let mut a = short(word);
        let run: &mut [T; RUN] = out[pos..].first_chunk_mut().unwrap();
        let mut count = 0;
        while a.value < 256 {
            run[count] = T::literal(a.value);
            count += 1;
            bits.at += a.bits as usize;
            word >>= a.bits;
            if count == RUN {
                break;
            }
            a = short(word);
        }
        pos += count;
        if count == RUN {
            continue;
        }
        // Un par longitud/distancia requiere como máximo 48 bits.
        if bits.at - from > 9 {
            word = bits.word()?;
        }
        let a = lit.lookup(word);
        bits.at += a.width();
        if a.value < 256 {
            out[pos] = T::literal(a.value);
            pos += 1;
        } else if a.value == 256 {
            return Some(pos);
        } else {
            let len = a.read(word) - 256;
            let tail = word >> a.width();
            let b = dist.lookup(tail);
            bits.at += b.width();
            repeat(out, pos, b.read(tail), len);
            pos += len;
        }
    }
}

pub(super) fn resolve(src: &[u8], table: &[u8; 65536], dst: &mut [u8]) {
    resolve_into(src, table, dst, |byte| byte);
}
/// As in `resolve`. `put` wraps each byte, in case `dst` is not initialized.
pub(crate) fn resolve_into<T>(
    src: &[u8],
    table: &[u8; 65536],
    dst: &mut [T],
    put: impl Fn(u8) -> T,
) {
    let ids = src.as_chunks::<2>().0;
    debug_assert_eq!(ids.len(), dst.len());
    // The first 256 entries map literals to themselves. A run of literals
    // only needs the low bytes, with no dependent reads from the history.
    let unpack = |dst: &mut [T], ids: &[[u8; 2]]| {
        for (pixel, &id) in dst.iter_mut().zip(ids) {
            *pixel = put(table[u16::from_le_bytes(id) as usize]);
        }
    };
    let (blocks, tail) = dst.as_chunks_mut::<32>();
    let (codes, rest) = ids.as_chunks::<32>();
    for (block, codes) in blocks.iter_mut().zip(codes) {
        if codes.iter().fold(0u8, |high, s| high | s[1]) == 0 {
            *block = codes.map(|s| put(s[0]));
        } else {
            unpack(block, codes);
        }
    }
    unpack(tail, rest);
}
/// Resuelve los símbolos que preceden a una salida ya escrita en bytes.
pub(super) fn complete(buf: &mut [u8], symbols: usize, table: &[u8; 65536]) {
    // Los de la última ventana eran literales y ya están copiados.
    let count = symbols - WINDOW;
    let (head, bytes) = buf.split_at_mut(bytes_at(symbols));
    let head = &head[bytes_at(0)..bytes_at(count)];
    resolve(head, table, &mut bytes[..count]);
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
        for distance in (1..=17).chain([23, 127, 256, WINDOW]) {
            for length in [3, 4, 8, 9, 15, 16, 17, 24, 128, 258] {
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
        let mut modes = [0; 2];
        let mut buf = vec![0; 1 << 20];
        let mut start = locate(data, 4096).unwrap();
        for i in 0..5 {
            // Con un búfer justo no hay sitio para cambiar de modo.
            buf.resize(if i % 2 == 0 { 1 << 20 } else { 390_000 }, 0);
            let end = locate(data, start / 8 + 32768).unwrap();
            let mut portable = buf.clone();
            let output = expand(data, start, end, &mut buf).unwrap();
            assert_eq!(inner(data, start, end, &mut portable), Some(output));
            let count = output.count;
            modes[usize::from(output.symbols.is_some())] += 1;
            let used = match output.symbols {
                Some(symbols) => bytes_at(symbols) + count,
                None => bytes_at(count),
            };
            let written = bytes_at(0)..used;
            assert_eq!(portable[written.clone()], buf[written]);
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
            let expected = &reference.bytes[..count];
            if let Some(symbols) = output.symbols {
                let base = bytes_at(symbols);
                // La última ventana ya es definitiva antes de resolver nada.
                let tail = count - WINDOW..count;
                assert_eq!(buf[base..][tail.clone()], expected[tail]);
                complete(&mut buf, symbols, &history);
                assert_eq!(&buf[base..][..count], expected);
            } else {
                let mut tail = vec![0; WINDOW];
                resolve(&buf[2 * count..2 * (count + WINDOW)], &history, &mut tail);
                pack(&mut buf, count, &history);
                assert_eq!(&buf[..count], expected);
                assert_eq!(tail, buf[count - WINDOW..count]);
            }
            assert!(expand(data, start, end - 1, &mut buf).is_none());
            assert!(expand(data, start, end + 1, &mut buf).is_none());
            assert!(expand(data, start, end, &mut buf[..WINDOW * 2 + 32]).is_none());
            assert!(expand(&data[..end / 8], start, end, &mut buf).is_none());
            start = end;
        }
        assert!(modes.iter().all(|&n| n > 0), "{modes:?}");
    }

    #[test]
    fn short_pairs_match_two_huffman_lookups() {
        // Árboles completos, con un literal, fin de bloque, códigos
        // secundarios y distancias tanto mínimas como máximas.
        let widths: Vec<_> = (1..=15).chain([15]).collect();
        let mut lit = Table::<ENTRIES>::new();
        lit.build(&widths, |i| match i {
            0 => (259, 0),
            1 => (267, 1),
            2 => (42, 0),
            3 => (514, 0),
            4 => (256, 0),
            _ => (450, 5),
        })
        .unwrap();
        let mut dist = Table::<512>::new();
        dist.build(&widths, |i| match i {
            0 => (24577, 13),
            1 => (1, 0),
            _ => (17, 3),
        })
        .unwrap();
        for index in 0..ENTRIES {
            let pair = Pair::new(index, lit.first[index], &dist);
            for high in [0, 0x5a5a, u32::MAX as u64] {
                let word = index as u64 | (high << PREFIX);
                let a = lit.lookup(word);
                let b = dist.lookup(word >> a.width());
                if a.value == 256
                    || a.width() > PREFIX
                    || (a.value > 256 && a.width() + b.bits as usize > PREFIX)
                {
                    assert_eq!(pair.width, 0);
                } else if a.value < 256 {
                    assert_eq!((pair.width, pair.length, pair.base), (a.bits, 0, a.value));
                } else {
                    assert_eq!(pair.width as usize, a.width() + b.width());
                    assert_eq!(pair.length as usize, a.read(word) - 256);
                    let d = pair.base as usize + ((word >> pair.shift) as u16 & pair.mask) as usize;
                    assert_eq!(d, b.read(word >> a.width()));
                }
            }
        }
    }

    #[test]
    fn paired_blocks_match_zlib_and_preserve_boundaries() {
        // El compresor puede optar por códigos fijos. Construir un bloque
        // dinámico con un literal, fin de bloque y longitudes de 3 y 11–12.
        let mut wire = vec![false; 16];
        let mut put = |v: u32, n: u32| {
            wire.extend((0..n).map(|k| (v >> k) & 1 != 0));
        };
        put(4, 3);
        put(9, 5);
        put(29, 5);
        put(14, 4);
        for id in [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1] {
            put(if id <= 3 { 2 } else { 0 }, 3);
        }
        // El alfabeto de anchos usa dos bits, en orden inverso.
        for id in 0..266 {
            put(
                match id {
                    65 => 1,
                    257 => 2,
                    256 | 265 => 3,
                    _ => 0,
                },
                2,
            );
        }
        for id in 0..30 {
            put(
                match id {
                    0 => 2,
                    5 | 29 => 1,
                    _ => 0,
                },
                2,
            );
        }
        for _ in 0..24 {
            put(1, 2); // literal
            put(0, 2); // longitud 3, distancia 1 (solapamiento)
            put(15, 4); // longitud 12
            put(3, 2); // distancia 32768, con 13 bits extra
            put(8191, 13);
            put(7, 4); // longitud 11
            put(5, 3); // distancia 8
        }
        put(3, 3); // fin
        let end = wire.len();
        let mut encoded = vec![0; end.div_ceil(8) + 8];
        for (i, b) in wire.into_iter().enumerate() {
            encoded[i / 8] |= u8::from(b) << (i % 8);
        }
        let mut bits = Bits {
            src: &encoded,
            at: 19,
        };
        let mut lit = Table::new();
        let mut dist = Table::new();
        tables(&mut bits, &mut lit, &mut dist).unwrap();
        assert!(
            lit.first
                .iter()
                .filter(|c| c.bits != 0 && c.value > 256)
                .count()
                >= ENTRIES / 2
        );
        let mut buf = vec![0; 2 * (WINDOW + 1024)];
        let output = inner(&encoded, 16, end, &mut buf).unwrap();
        let n = output.count;
        assert_eq!((n, output.symbols), (24 * 27, None));
        let mut simd = vec![0; buf.len()];
        assert_eq!(expand(&encoded, 16, end, &mut simd), Some(output));
        assert_eq!(simd[..2 * (WINDOW + n)], buf[..2 * (WINDOW + n)]);
        let mut dict = vec![0; 65536];
        for (i, b) in dict.iter_mut().enumerate() {
            *b = if i < 256 { i as u8 } else { (i / 31) as u8 };
        }
        let mut reference = Part {
            start: 16,
            end,
            bytes: vec![0; 1024],
            maximum: 1024,
            ..Part::default()
        };
        assert_eq!(
            reference.decode(&encoded, &dict[256..256 + WINDOW]),
            Some(n)
        );
        pack(&mut buf, n, dict.as_slice().try_into().unwrap());
        assert_eq!(buf[..n], reference.bytes[..n]);
        assert!(expand(&encoded, 16, end - 1, &mut buf).is_none());
        assert!(expand(&encoded, 16, end + 1, &mut buf).is_none());
        assert!(expand(&encoded, 16, end, &mut buf[..2 * (WINDOW + n - 1)]).is_none());
    }
}
