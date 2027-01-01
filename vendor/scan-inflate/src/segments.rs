//! Speculative DEFLATE decoding of large, single zlib streams.
//!
//! A candidate can never establish a boundary by itself. Each preceding
//! decoder must reach that exact bit at the end of a block.
//! Represent literals and history references directly for internal dynamic
//! blocks. Otherwise decode with two synthetic histories. A literal then
//! produces equal bytes and a reference produces a unique pair of unequal
//! bytes. Resolve the last window in order, then all other bytes in parallel.
//! Fall back to the normal decoder on any mismatch.
#[cfg(test)]
mod cases;
mod recover;
pub(crate) mod symbols;
use super::{Decoder, InflateFlush, adler32, adler32_combine};
use crate::blocks::{Blocks, Filler, Targets};
use crate::pipeline::Gate;
use std::sync::OnceLock;

const WINDOW: usize = 32768;
const PREFIX: usize = 4;
const MAX_SEARCH: usize = 131072;
const VALIDATION: usize = 16384;
// Size thresholds of the parallel path. Fuzzing builds (`--cfg fuzzing`)
// divide them by 16 so that one case takes milliseconds instead of seconds.
// With 32, parts become shorter than one flate2 block and never split.
// The DEFLATE window and the code paths stay the same.
#[cfg(not(fuzzing))]
const SCALE: usize = 1;
#[cfg(fuzzing)]
const SCALE: usize = 16;
const MIB: usize = 1024 * 1024 / SCALE;
const KIB: usize = 1024 / SCALE;
const TARGET: usize = 2 * MIB;

const HISTORY: &[u8; WINDOW] = &[0; WINDOW];

/// Reusable storage for one lane. Its results are provisional until parallel returns.
#[derive(Default)]
pub struct Part {
    bytes: Vec<u8>,
    /// Position of the final bytes in the buffer.
    base: usize,
    window: Vec<u8>,
    start: usize,
    end: usize,
    history: Vec<u8>,
    pub(super) len: usize,
    pub(super) checksum: u32,
    symbolic: Option<symbols::Output>,
    symbol_limit: usize,
    maximum: usize,
    /// Position in the uncompressed stream, known once connected.
    offset: usize,
    rejected: bool,
    /// Checksum and length already consumed when a fold crossed a gap.
    folded: Option<(u32, usize)>,
    /// Where the final bytes go, if the output is assembled in blocks.
    pub(super) targets: Targets,
}
/// Extra work on a finished part, given its position and its final bytes.
/// It runs on the worker that finished it, in no particular order.
type Finish<'a> = &'a (dyn Fn(usize, &mut [u8]) -> Option<()> + Sync);

// Four 3-bit code lengths at a time. Zero is an unused symbol.
// Each nonzero length consumes 128 >> length leaves of the prefix tree.
const WEIGHTS: [u16; 4096] = {
    let mut weights = [0; 4096];
    let mut index = 0;
    while index < 4096 {
        let mut lengths = index;
        let mut sum = 0;
        while lengths != 0 {
            if lengths & 7 != 0 {
                sum += 128 >> (lengths & 7);
            }
            lengths >>= 3;
        }
        weights[index] = sum;
        index += 1;
    }
    weights
};

/// Bits where a dynamic, non-final block can start. Only the low 48 are
/// meaningful. The first bits in wire order must be 0,0,1. Two alphabet sizes
/// follow, five bits each, and neither can have its four high bits set.
#[inline(always)]
fn starts(word: u64) -> u64 {
    let run = word & (word >> 1);
    let run = run & (run >> 2);
    !word & !(word >> 1) & (word >> 2) & !(run >> 4) & !(run >> 9)
}
/// Whether the code lengths of the block that starts here form a full tree.
#[inline(always)]
fn header(bits: u128) -> bool {
    let n = 4 + ((bits >> 13) & 15) as usize;
    let codes = (bits >> 17) as u64 & ((1u64 << (3 * n)) - 1);
    let at = |i: usize| WEIGHTS[((codes >> i) & 4095) as usize];
    at(0) + at(12) + at(24) + at(36) + at(48) == 128
}

fn locate(data: &[u8], start: usize) -> Option<usize> {
    let mut trials = 0;
    let end = start
        .saturating_add(131072)
        .min(data.len().saturating_sub(16));
    // Check 48 possible starts per load, leaving room even for a full
    // 19-symbol alphabet.
    for byte in (start..end).step_by(6) {
        let bits = u128::from_le_bytes(data[byte..byte + 16].try_into().ok()?);
        let word = bits as u64;
        let mut candidates = starts(word) & ((1 << (8 * (end - byte).min(6))) - 1);
        while candidates != 0 {
            let shift = candidates.trailing_zeros() as usize;
            candidates &= candidates - 1;
            if header(bits >> shift) {
                let bit = byte * 8 + shift;
                trials += 1;
                if trials > 1024 {
                    return None;
                }
                if let Some(mut decoder) = Decoder::raw(data, bit, HISTORY)
                    && decoder.read(&data[..(byte + 16384).min(data.len())], &mut [0; 2048])
                        == Some((2048, false))
                {
                    return Some(bit);
                }
            }
        }
    }
    None
}

impl Part {
    /// Portion of a provisional batch, in uncompressed byte order.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[self.base..self.base + self.len]
    }

    fn decode(&mut self, data: &[u8], history: &[u8]) -> Option<usize> {
        self.decode_at(data, history, 0)
    }

    fn decode_at(&mut self, data: &[u8], history: &[u8], base: usize) -> Option<usize> {
        let limit = base + self.maximum;
        let mut decoder = Decoder::raw(data, self.start, history)?;
        let final_part = self.end == data.len() * 8;
        let stop = if final_part {
            data.len()
        } else {
            self.end / 8 - 1
        };
        if decoder.consumed >= stop {
            return None;
        }
        let mut written = 0;
        loop {
            let end = self.bytes.len().min(limit);
            let (n, last) = decoder.read(&data[..stop], &mut self.bytes[base + written..end])?;
            written += n;
            if last {
                return (final_part && decoder.consumed + 4 == data.len()).then_some(written);
            }
            if end - (base + written) >= 512 || end == limit {
                break;
            }
            self.bytes.resize((end + 128 * KIB).min(limit), 0);
            if decoder.consumed == stop {
                break;
            }
        }
        if final_part {
            return None;
        }
        self.finish_block(data, decoder, written, base)
    }
    fn finish_block(
        &mut self,
        data: &[u8],
        mut decoder: Decoder,
        mut written: usize,
        base: usize,
    ) -> Option<usize> {
        // A block boundary can fall between bytes. Verify the bit index
        // explicitly after the final byte has become available.
        for _ in 0..4 {
            let end = self.bytes.len().min(base + self.maximum);
            let (n, last) = decoder.pump(
                data,
                &mut self.bytes[base + written..end],
                InflateFlush::Block,
            )?;
            written += n;
            let (pos, boundary) = decoder.position()?;
            if !boundary || last || pos > self.end {
                return None;
            }
            if pos == self.end {
                return Some(written);
            }
        }
        None
    }

    fn expand_range(
        &mut self,
        data: &[u8],
        range: std::ops::Range<usize>,
        found: [&OnceLock<usize>; 2],
        read: Option<ReadAt<'_>>,
        window: &mut Vec<u8>,
        limit: usize,
    ) -> Option<usize> {
        // Keep bit 16 reserved for the first block after rebasing.
        let origin = if read.is_some() {
            range.start.saturating_sub(PREFIX)
        } else {
            0
        };
        // Neighboring parts share a boundary. Whichever gets there first
        // searches for it, and the other one takes it if it is ready.
        let boundary = |bytes: &[u8], pos: usize, found: &OnceLock<usize>| {
            if pos == 0 {
                Some(16)
            } else if pos == data.len() {
                Some(bytes.len() * 8)
            } else if let Some(bit) = found.get() {
                bit.checked_sub(origin * 8)
            } else {
                let bit = locate(bytes, pos.checked_sub(origin)?)?;
                let _ = found.set(bit + origin * 8);
                Some(bit)
            }
        };
        let mut available = 0;
        // Only extend the overlap to the whole search distance if the
        // ordinary lookahead does not suffice for the trial decoder.
        for search in [32768, MAX_SEARCH] {
            let bytes = if let Some(load) = read {
                let end = range
                    .end
                    .saturating_add(search + VALIDATION)
                    .min(data.len());
                let len = end.checked_sub(origin)?;
                if len > limit || len == available {
                    return None;
                }
                window
                    .try_reserve_exact(len.saturating_sub(window.len()))
                    .ok()?;
                window.resize(len, 0);
                if load(origin + available, &mut window[available..]).is_none() {
                    self.rejected = true;
                    return None;
                }
                available = len;
                window.as_slice()
            } else {
                data
            };
            self.start = boundary(bytes, range.start, found[0])?;
            let Some(bit) = boundary(bytes, range.end, found[1]) else {
                if read.is_some() {
                    continue;
                }
                return None;
            };
            if read.is_some()
                && origin + available < data.len()
                && bit / 8 >= range.end - origin + search
            {
                continue;
            }
            self.end = bit;
            if self.start >= self.end {
                return None;
            }
            let n = self.expand(bytes)?;
            self.start += origin * 8;
            self.end += origin * 8;
            return Some(n);
        }
        None
    }

    fn expand(&mut self, data: &[u8]) -> Option<usize> {
        self.symbolic = None;
        self.base = 0;
        if self.start == 16 {
            return self.decode(data, &[]);
        }
        if self.symbol_limit > 0 && self.end / 8 + 8 <= data.len() {
            if self.bytes.len() < self.symbol_limit {
                self.bytes.resize(self.symbol_limit, 0);
            }
            if let Some(output) = symbols::expand(
                data,
                self.start,
                self.end,
                &mut self.bytes[..self.symbol_limit],
            ) {
                self.symbolic = Some(output);
                self.base = output.symbols.map_or(0, symbols::bytes_at);
                return Some(output.count);
            }
        }
        let mut history = [0; WINDOW];
        for (i, p) in history.iter_mut().enumerate() {
            *p = i as u8;
        }
        let count = self.decode(data, &history)?;
        // Both histories produce exactly the same number of symbols.
        // Leave enough slack for the decoder to finish the boundary read.
        let need = self.maximum + (count + 512).min(self.maximum);
        if self.bytes.len() < need {
            self.bytes.resize(need, 0);
        }
        for (i, p) in history.iter_mut().enumerate() {
            *p = 1 + (i >> 8) as u8;
            *p ^= i as u8;
        }
        let second = self.decode_at(data, &history, self.maximum)?;
        (count == second).then_some(count)
    }
    fn patch_range(&mut self, range: std::ops::Range<usize>) {
        let (first, second) = self.bytes.split_at_mut(self.maximum);
        patch(&mut first[range.clone()], &second[range], &self.history);
    }

    pub(super) fn repair(&mut self) {
        if let Some(output) = self.symbolic {
            let table = self.history.as_slice().try_into().unwrap();
            match output.symbols {
                Some(count) => symbols::complete(&mut self.bytes, count, table),
                None => symbols::pack(&mut self.bytes, output.count, table),
            }
        } else if self.start != 16 {
            self.patch_range(0..self.len - WINDOW);
        }
        self.checksum = adler32(1, self.bytes());
    }
    /// Repairs the part and writes it to its targets, if any.
    fn settle(&mut self) {
        // Pending symbols can be resolved straight into their final place.
        if self.symbolic.is_some_and(|output| output.symbols.is_none()) && self.targets.any() {
            let symbols = &self.bytes[symbols::bytes_at(0)..symbols::bytes_at(self.len)];
            let table = self.history.as_slice().try_into().unwrap();
            self.checksum = self.targets.resolve(symbols, table);
            return;
        }
        self.repair();
        self.deliver();
    }
}

// Indices 0..256 preserve literals, higher indices point into the previous
// window. XOR cancels the low byte, leaving 1 + the original high byte.
fn patch(bytes: &mut [u8], other: &[u8], history: &[u8]) {
    let table: &[u8; 65536] = history.try_into().unwrap();
    for (xs, ys) in bytes.chunks_mut(64).zip(other.chunks(64)) {
        if xs == ys {
            continue;
        }
        for (x, y) in xs.iter_mut().zip(ys) {
            *x = table[usize::from(u16::from_le_bytes([*x, *x ^ *y]))];
        }
    }
}

/// Run bounded batches in the caller's existing pool. Discard all provisional
/// pixels and checkpoints unless the complete stream passes verification.
pub fn parallel(
    data: &[u8],
    expected: usize,
    threads: usize,
    run: impl Fn(&mut [Part], &(dyn Fn(usize, &mut Part) + Sync)),
    consume: impl FnMut(usize, &[Part]) -> Option<()>,
) -> Option<Vec<(usize, Decoder)>> {
    decode_batches(
        data,
        expected,
        Stream::Exact,
        threads,
        None,
        Runner::Pool(&run),
        consume,
    )
}

/// Decode a large content stream with unknown uncompressed length. The
/// estimate determines capacity and concurrency only. Every block and the
/// trailer are verified. Failure restores the caller's original contents.
pub fn append_stream(
    output: &mut Vec<u8>,
    data: &[u8],
    threads: usize,
    run: impl Fn(&mut [Part], &(dyn Fn(usize, &mut Part) + Sync)),
) -> Option<()> {
    if threads < 4 || !(16 * MIB..=128 * MIB).contains(&data.len()) {
        return None;
    }
    let saved = output.len();
    let estimate = data.len() * 5;
    // Cover the full fivefold estimate even at the 128 MiB input cap.
    let limit = estimate.max(512 * MIB);
    output.try_reserve_exact(estimate).ok()?;
    let result = decode_batches(
        data,
        estimate,
        Stream::Content,
        threads,
        None,
        Runner::Pool(&run),
        |_, parts| {
            for p in parts {
                if output.len() - saved + p.len > limit {
                    return None;
                }
                output.try_reserve(p.len).ok()?;
                output.extend_from_slice(p.bytes());
            }
            Some(())
        },
    );
    if result.is_none() {
        output.truncate(saved);
        output.shrink_to_fit();
    }
    result.map(|_| ())
}

pub type ReadAt<'a> = &'a (dyn Fn(usize, &mut [u8]) -> Option<()> + Sync);

/// Decode the same immutable stream via positional reads for the working
/// set. Only the header, trailer and checkpoint bytes touch the mapping.
/// Each lane reads its own span of the same snapshot, possibly concurrently.
/// Ranges can overlap in the lookahead needed to verify a block boundary.
/// As in parallel(), the caller must discard tentative output on failure.
pub fn parallel_at(
    data: &[u8],
    expected: usize,
    threads: usize,
    read_at: ReadAt<'_>,
    run: impl Fn(&mut [Part], &(dyn Fn(usize, &mut Part) + Sync)),
    consume: impl FnMut(usize, &[Part]) -> Option<()>,
) -> Option<Vec<(usize, Decoder)>> {
    decode_batches(
        data,
        expected,
        Stream::Exact,
        threads,
        Some(read_at),
        Runner::Pool(&run),
        consume,
    )
}

/// Read a dense Flate stream of unknown decoded length from an immutable
/// snapshot. No output escapes if the size, boundaries or trailer fail.
pub fn dense_at(
    data: &[u8],
    limit: usize,
    threads: usize,
    read_at: ReadAt<'_>,
    run: impl Fn(&mut [Part], &(dyn Fn(usize, &mut Part) + Sync)),
) -> Option<Vec<u8>> {
    if !(16 * MIB..=128 * MIB).contains(&data.len()) || threads < 4 {
        return None;
    }
    let estimate = (data.len() + data.len() / 4).min(limit);
    let mut output = Vec::new();
    output.try_reserve_exact(estimate).ok()?;
    decode_batches(
        data,
        estimate,
        Stream::Dense,
        threads,
        Some(read_at),
        if threads >= 8 {
            Runner::Own(None, None)
        } else {
            Runner::Pool(&run)
        },
        |_, parts| {
            for p in parts {
                let end = output.len().checked_add(p.len)?;
                if end > limit {
                    return None;
                }
                if end > output.capacity() {
                    let cap = end.max(output.capacity().saturating_mul(2)).min(limit);
                    output.try_reserve_exact(cap - output.len()).ok()?;
                }
                output.extend_from_slice(p.bytes());
            }
            Some(())
        },
    )?;
    Some(output)
}

/// As in parallel_at, but uses its own scoped workers (including the
/// caller in the thread budget). Output is provisional until the trailer
/// passes. Consume one part at a time without spawning further workers.
pub fn pipeline_at(
    data: &[u8],
    expected: usize,
    threads: usize,
    read_at: ReadAt<'_>,
    consume: impl FnMut(usize, &[Part]) -> Option<()>,
) -> Option<Vec<(usize, Decoder)>> {
    decode_batches(
        data,
        expected,
        Stream::Exact,
        threads,
        Some(read_at),
        Runner::Own(None, None),
        consume,
    )
}

/// Sample a few possible restart windows before scheduling a large image.
/// This only selects the schedule. Every actual restart must still be verified.
pub fn sparse(input: usize, expected: usize, read: ReadAt<'_>) -> Option<bool> {
    let count = expected.div_ceil(TARGET);
    if count < 8 || input < MAX_SEARCH + VALIDATION || input > u32::MAX as usize {
        return Some(true);
    }
    let mut sample = vec![0; MAX_SEARCH + VALIDATION];
    for i in [1, 2, count / 8, count / 4, count / 2, count * 3 / 4] {
        let at = (input as u128 * i as u128 / count as u128) as usize;
        let size = (input - at).min(sample.len());
        let bytes = &mut sample[..size];
        read(at, bytes)?;
        if locate(bytes, 0).is_none() {
            return Some(true);
        }
    }
    Some(false)
}

/// As in pipeline_at, but the workers also consume their own parts. Results
/// stay provisional until this returns, as the trailer is checked last.
pub fn fold_at(
    data: &[u8],
    expected: usize,
    threads: usize,
    read_at: ReadAt<'_>,
    finish: Finish<'_>,
) -> Option<Vec<(usize, Decoder)>> {
    decode_batches(
        data,
        expected,
        Stream::Exact,
        threads,
        Some(read_at),
        Runner::Own(Some(finish), None),
        |_, _| Some(()),
    )
}

/// Like fold_at for consumers that cannot reuse a DEFLATE dictionary alone
/// to seek (e.g. PNG predictors also require the preceding unfiltered row).
pub fn fold_once_at(
    data: &[u8],
    expected: usize,
    threads: usize,
    read_at: ReadAt<'_>,
    finish: Finish<'_>,
) -> Option<()> {
    decode_batches(
        data,
        expected,
        Stream::Once,
        threads,
        Some(read_at),
        Runner::Own(Some(finish), None),
        |_, _| Some(()),
    )
    .map(|_| ())
}

/// As in dense_at, but the workers consume their own parts, in any order. The
/// decoded length is not known in advance: `finish` rejects what does not fit.
pub fn dense_fold_at(
    data: &[u8],
    threads: usize,
    read_at: ReadAt<'_>,
    finish: Finish<'_>,
) -> Option<()> {
    if !(16 * MIB..=128 * MIB).contains(&data.len()) || threads < 8 {
        return None;
    }
    decode_batches(
        data,
        data.len() + data.len() / 4,
        Stream::Dense,
        threads,
        Some(read_at),
        Runner::Own(Some(finish), None),
        |_, _| Some(()),
    )
    .map(|_| ())
}

/// Stream a large content object whose decoded length is not known, in blocks
/// connected to the initial zlib header. As with streaming inflate, the
/// trailer is checked at the end. On failure discard tentative output or
/// validate the immutable input with the serial decoder before publishing any
/// result. `gate` can share the processor with other work.
pub fn content_at(
    data: &[u8],
    threads: usize,
    gate: Option<&dyn Gate>,
    read_at: ReadAt<'_>,
    shape: Blocks,
    mut consume: impl FnMut(&mut Vec<u8>) -> Option<()>,
) -> Option<()> {
    if !(2 * MIB..=1024 * MIB).contains(&data.len()) {
        return None;
    }
    let mut filler = Filler::new(shape);
    decode_into(
        data,
        data.len() * 5,
        Stream::Content,
        threads.min(8),
        Some(read_at),
        Runner::Own(None, gate),
        &mut Blocked(&mut filler, &mut consume),
    )?;
    filler.finish(&mut consume)
}

/// What happens to the parts, in stream order: once their history is known,
/// and once their bytes are final.
trait Output {
    /// Whether parts have to be taken in stream order. Otherwise a part can be
    /// reused as soon as it is finished.
    const ORDERED: bool = true;
    fn place(&mut self, _: &mut Part) -> Option<()> {
        Some(())
    }
    fn take(&mut self, offset: usize, batch: &[Part]) -> Option<()>;
}
impl<F: FnMut(usize, &[Part]) -> Option<()>> Output for F {
    fn take(&mut self, offset: usize, batch: &[Part]) -> Option<()> {
        self(offset, batch)
    }
}
struct Blocked<'a, F>(&'a mut Filler, &'a mut F);
impl<F: FnMut(&mut Vec<u8>) -> Option<()>> Output for Blocked<'_, F> {
    const ORDERED: bool = false;
    fn place(&mut self, part: &mut Part) -> Option<()> {
        self.0.assign(part)
    }
    fn take(&mut self, _: usize, batch: &[Part]) -> Option<()> {
        batch
            .iter()
            .try_for_each(|part| self.0.complete(part, self.1))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stream {
    Exact,
    Once,
    Dense,
    Content,
}

/// Work on each part of a batch.
type Job<'a> = &'a (dyn Fn(usize, &mut Part) + Sync);
enum Runner<'a> {
    /// The caller's pool, one batch at a time.
    Pool(&'a dyn Fn(&mut [Part], Job<'_>)),
    /// Scoped workers that overlap both phases.
    Own(Option<Finish<'a>>, Option<&'a dyn Gate>),
}
fn decode_batches(
    data: &[u8],
    expected: usize,
    kind: Stream,
    threads: usize,
    read_at: Option<ReadAt<'_>>,
    run: Runner<'_>,
    mut consume: impl FnMut(usize, &[Part]) -> Option<()>,
) -> Option<Vec<(usize, Decoder)>> {
    decode_into(data, expected, kind, threads, read_at, run, &mut consume)
}
fn decode_into<O: Output>(
    data: &[u8],
    expected: usize,
    kind: Stream,
    threads: usize,
    read_at: Option<ReadAt<'_>>,
    run: Runner<'_>,
    output: &mut O,
) -> Option<Vec<(usize, Decoder)>> {
    // Short, size-checked streams (e.g. dense cross-reference tables)
    // need finer partitions to use the pool without image-sized buffers.
    let own = matches!(run, Runner::Own(..));
    let ordered = match run {
        Runner::Pool(_) => true,
        Runner::Own(finish, _) => finish.is_none() && O::ORDERED,
    };
    let dense = kind == Stream::Dense;
    let exact = matches!(kind, Stream::Exact | Stream::Once);
    let small = dense || exact && expected <= 64 * MIB;
    let per_lane = if small { 2 * MIB } else { 24 * MIB };
    let wide = exact && expected >= 512 * MIB && own && threads >= 25;
    let lanes = threads
        .min(if dense {
            16
        } else if wide {
            27
        } else if own {
            22
        } else {
            21
        })
        .min(expected.div_ceil(per_lane).max(4));
    // Scale down large image buffers as more lanes share the working
    // set. Bound the total number of speculative boundaries per stream.
    let max_parts = if wide { 8192 } else { 5120 };
    let target = if small {
        TARGET / 4
    } else if exact && lanes > 12 {
        (TARGET * if wide { 11 } else { 12 } / lanes)
            .max(expected.div_ceil(max_parts))
            .min(TARGET)
    } else {
        TARGET
    };
    // Parallel scheduling and history repair cost more than serial decoding on
    // small pools. Keep the serial pipeline there.
    if lanes < 4
        || (kind != Stream::Content && expected < 32 * target)
        || data.len() < MIB
        || data.len() > u32::MAX as usize
        || data.len().checked_mul(8).is_none()
        || data[0] != 0x78
        || data[1] & 32 != 0
        || !u16::from_be_bytes([data[0], data[1]]).is_multiple_of(31)
    {
        return None;
    }
    // Vector streams mix short text with highly compressible repeated
    // geometry. Use smaller compressed spans to handle varying ratios.
    let count = if exact {
        expected.div_ceil(target)
    } else if dense {
        data.len().div_ceil(320 * KIB)
    } else {
        data.len().div_ceil(224 * KIB)
    };
    if count > max_parts || (exact && data.len() / count < target / 8) {
        return None;
    }
    // A small pipeline can afford a longer symbolic buffer per worker.
    // Avoid decoding a whole block twice just because one part has a
    // slightly higher expansion ratio. Reserve the full lookahead (four
    // bytes of prefix, 128 KiB search and 16 KiB validation) inside the
    // remaining MiB of the 10 MiB per-lane allowance for this path.
    let roomy = exact
        && !small
        && own
        && lanes <= 12
        && data.len().div_ceil(count) <= MIB.saturating_sub(PREFIX + MAX_SEARCH + VALIDATION);
    // Parts wait for the previous one to be linked. When nothing is emitted in
    // order, a few spare slots keep every worker busy meanwhile.
    let slots = if ordered {
        lanes
    } else if kind == Stream::Once && !small {
        // A window that crosses a long block can touch every page of the
        // working set. Limit lookahead to a quarter of the worker count.
        lanes + lanes / 4
    } else {
        lanes + lanes / 2
    };
    let span = 2 * target
        + if wide || roomy {
            512 * KIB
        } else if exact && !small {
            128 * KIB
        } else {
            0
        };
    let new_part = || Part {
        maximum: span,
        // A symbolic byte occupies two bytes and also needs a window.
        // Limit the working set when the content length is unknown.
        symbol_limit: if roomy || exact && small {
            // Use three quarters of the reserved space for symbols. Compact
            // tables, such as cross-references, barely vary in ratio. Keep the
            // remaining pages untouched unless zlib needs them.
            span + span / 2
        } else if kind == Stream::Content {
            // Parts of a content stream expand unevenly.
            span + span / 2
        } else {
            span
        },
        ..Default::default()
    };
    let mut parts: Vec<_> = (0..slots).map(|_| new_part()).collect();
    // The worker that first uses a part also allocates it. Touching all that
    // memory takes longer than decoding the first parts.
    let allocate = |p: &mut Part| {
        // A symbolic expansion and the two synthetic histories are
        // mutually exclusive. Share their allocation. In fallback mode
        // each decoder remains confined to its own half, even on reuse.
        // The pages of a fresh allocation are not touched until needed.
        p.bytes = crate::blocks::zeroed(2 * span)?;
        p.history = vec![0; 65536];
        for (i, x) in p.history[..256].iter_mut().enumerate() {
            *x = i as u8;
        }
        Some(())
    };
    let mut prev = vec![0; WINDOW];
    let mut bit = 16usize;
    let mut placed = 0usize;
    let mut done = 0usize;
    let mut checksum = 1;
    let interval = (32 * MIB).max(expected.div_ceil(192));
    let mut next = interval;
    let mut points = Vec::new();
    let offset = |index: usize| (data.len() as u64 * index as u64 / count as u64) as usize;
    let found: Vec<_> = (0..=count).map(|_| OnceLock::new()).collect();
    let expand = |at: usize, p: &mut Part| {
        if p.history.is_empty() && allocate(p).is_none() {
            p.len = 0;
            return;
        }
        p.folded = None;
        p.rejected = false;
        let mut window = std::mem::take(&mut p.window);
        p.len = p
            .expand_range(
                data,
                offset(at)..offset(at + 1),
                [&found[at], &found[at + 1]],
                read_at,
                &mut window,
                if roomy { MIB } else { (64 << 20) / lanes },
            )
            .unwrap_or(0);
        p.window = window;
    };
    // These two operations are ordered in both scheduling strategies. The
    // coordinator runs them one at a time.
    let output = std::cell::RefCell::new(output);
    let mut index = 0;
    let mut connect = |part: &mut Part| {
        index += 1;
        if part.rejected || part.history.is_empty() {
            return None;
        }
        if part.len < WINDOW || bit != part.start {
            // Ordered consumers and unknown lengths keep the existing fallback.
            let (true, Runner::Own(Some(finish), _)) = (exact, &run) else {
                return None;
            };
            let end = found[index]
                .get()
                .copied()
                .unwrap_or_else(|| offset(index) * 8);
            return recover::Prefix {
                bit: &mut bit,
                placed: &mut placed,
                history: &mut prev,
            }
            .bridge(part, end, data.len(), expected, read_at?, *finish);
        }
        bit = part.end;
        part.history[256..256 + WINDOW].copy_from_slice(&prev);
        if kind == Stream::Exact && placed >= next {
            next = placed.saturating_add(interval);
            points.push((placed, Decoder::raw(data, part.start, &prev)?));
        }
        part.offset = placed;
        placed = placed.checked_add(part.len)?;
        if exact && placed > expected {
            return None;
        }
        output.borrow_mut().place(part)?;
        // Once bytes are final, so is the last window.
        if part.symbolic.is_some_and(|output| output.symbols.is_some()) {
            prev.copy_from_slice(&part.bytes()[part.len - WINDOW..]);
            return Some(());
        }
        if part.symbolic.is_some() {
            symbols::resolve(
                &part.bytes[part.len * 2..(part.len + WINDOW) * 2],
                part.history.as_slice().try_into().unwrap(),
                &mut prev,
            );
            return Some(());
        }
        if part.start != 16 {
            part.patch_range(part.len - WINDOW..part.len);
        }
        prev.copy_from_slice(&part.bytes[part.len - WINDOW..part.len]);

        Some(())
    };
    let mut checksums = vec![(0, 0); if ordered { 0 } else { count }];
    let mut emit = |index: usize, batch: &[Part]| {
        if !ordered {
            let part = &batch[0];
            let (sum, len) = part.folded.unwrap_or((part.checksum, part.len));
            checksums[index] = (sum, len as u64);
            done = done.checked_add(len)?;
            if part.rejected || exact && done > expected {
                return None;
            }
            return output.borrow_mut().take(part.offset, batch);
        }
        let base = done;
        for part in batch.iter() {
            let end = done.checked_add(part.len)?;
            if end > expected && exact {
                return None;
            }
            checksum = adler32_combine(checksum, part.checksum, part.len as u64);
            done = end;
        }

        output.borrow_mut().take(base, batch)
    };
    match run {
        Runner::Pool(run) => {
            for first in (0..count).step_by(lanes) {
                let batch = &mut parts[..lanes.min(count - first)];
                run(batch, &|i, p| expand(first + i, p));
                for p in batch.iter_mut() {
                    connect(p)?;
                }
                run(batch, &|_, p| p.repair());
                emit(first, batch)?;
            }
        }
        Runner::Own(finish, gate) => {
            let repair = |part: &mut Part| {
                if part.folded.is_some() {
                    return;
                }
                part.settle();
                if let Some(finish) = finish {
                    let (offset, range) = (part.offset, part.base..part.base + part.len);
                    part.rejected = finish(offset, &mut part.bytes[range]).is_none();
                }
            };
            // The coordinator only links parts, so it is not worth a worker.
            let workers = (threads + usize::from(!ordered), ordered, gate);
            super::pipeline::run(parts, count, workers, expand, repair, connect, emit)?;
        }
    }
    for (part, len) in checksums {
        checksum = adler32_combine(checksum, part, len);
    }
    ((!exact || done == expected && bit == data.len() * 8)
        && checksum.to_be_bytes() == data[data.len() - 4..])
        .then_some(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_the_final_part_without_exceeding_the_limit() {
        let raw: Vec<u8> = (0..360_001).map(|i| (i % 193) as u8).collect();
        let mut buf = vec![0; zlib_rs::compress_bound(raw.len())];
        let (encoded, _) = zlib_rs::compress_slice(&mut buf, &raw, Default::default());
        let mut part = Part {
            start: 16,
            end: encoded.len() * 8,
            bytes: vec![0; 32768],
            maximum: raw.len() + 512,
            ..Part::default()
        };
        assert_eq!(part.expand(encoded), Some(raw.len()));
        assert_eq!(part.bytes[..raw.len()], raw);
        part.bytes.truncate(32768);
        part.maximum = raw.len() - 1;
        assert_eq!(part.expand(encoded), None);
        assert!(part.bytes.len() <= part.maximum);
    }

    #[test]
    fn header_lookup_matches_individual_code_lengths() {
        let mut state = 0x5d1e1258c345u128;
        for i in 0..if cfg!(miri) { 4096 } else { 65536 } {
            state = state.wrapping_mul(0xda942042e4dd58b5).wrapping_add(1);
            let bits = (state & !7) | 4;
            let n = 4 + ((bits >> 13) & 15);
            let sum: u32 = (0..n)
                .map(|k| (bits >> (17 + k * 3)) & 7)
                .filter(|&v| v != 0)
                .map(|v| 128 >> v)
                .sum();
            let valid = (bits >> 3) & 31 < 30 && (bits >> 8) & 31 < 30 && sum == 128;
            for shift in [0, 1, 47] {
                let start = starts((bits << shift) as u64) >> shift & 1 == 1;
                assert_eq!(start && header(bits), valid, "candidate {i}");
            }
        }
    }

    fn serial(parts: &mut [Part], op: &(dyn Fn(usize, &mut Part) + Sync)) {
        for (i, part) in parts.iter_mut().enumerate() {
            op(i, part);
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "large stream")]
    fn short_exact_stream_checks_length_and_checksum() {
        // Dense seven-byte records, with a different value in every row.
        let input: Vec<u8> = (0..2_500_001u32)
            .flat_map(|i| {
                let [a, b, c, d] = (i * 37).to_be_bytes();
                [1, a, b, c, d, 0, 0]
            })
            .collect();
        let mut buffer = vec![0; zlib_rs::compress_bound(input.len())];
        let (encoded, _) = zlib_rs::compress_slice(&mut buffer, &input, Default::default());
        let mut out = Vec::new();
        parallel(encoded, input.len(), 8, serial, |base, parts| {
            assert_eq!(base, out.len());
            for part in parts {
                out.extend_from_slice(part.bytes());
            }
            Some(())
        })
        .expect("short exact stream");
        assert!(out == input);
        assert!(parallel(encoded, input.len() + 1, 8, serial, |_, _| Some(())).is_none());
        *encoded.last_mut().unwrap() ^= 1;
        assert!(parallel(encoded, input.len(), 8, serial, |_, _| Some(())).is_none());
    }

    #[test]
    #[cfg_attr(miri, ignore = "66 MiB is too large for Miri")]
    fn resolves_history_across_batches_and_validates_the_trailer() {
        // Mix new literals and repeated strips. Copies cross block boundaries
        // and the unaligned final strip exercises both tails of patch().
        let mut input = vec![0u8; 66 * 1024 * 1024 + 71];
        let mut state = 0xada5189du32;
        for i in 0..input.len() {
            if i % 32768 >= 16384 {
                input[i] = input[i - 16384];
            } else {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                input[i] = (state & 15) as u8;
            }
        }
        let mut buffer = vec![0; zlib_rs::compress_bound(input.len())];
        let (encoded, _) = zlib_rs::compress_slice(
            &mut buffer,
            &input,
            zlib_rs::DeflateConfig {
                level: 6,
                ..Default::default()
            },
        );
        assert!(
            parallel(encoded, input.len(), 3, serial, |_, _| panic!(
                "insufficient parallelism"
            ))
            .is_none()
        );
        let mut done = 0;
        let points = parallel(encoded, input.len(), 4, serial, |base, parts| {
            assert_eq!(base, done);
            for p in parts {
                let end = done + p.bytes().len();
                assert!(p.bytes() == &input[done..end]);
                done = end;
            }
            Some(())
        })
        .expect("expected usable dynamic block boundaries");
        assert_eq!(done, input.len());
        assert!(!points.is_empty());
        let spans = std::sync::Mutex::new(Vec::new());
        let other = parallel_at(
            encoded,
            input.len(),
            4,
            &|offset, dst| {
                spans.lock().unwrap().push((offset, offset + dst.len()));
                dst.copy_from_slice(&encoded[offset..offset + dst.len()]);
                Some(())
            },
            |parts, job| {
                std::thread::scope(|scope| {
                    for (i, p) in parts.iter_mut().enumerate() {
                        scope.spawn(move || job(i, p));
                    }
                })
            },
            |mut start, parts| {
                for part in parts {
                    assert!(part.bytes() == &input[start..start + part.len]);
                    start += part.len;
                }
                Some(())
            },
        )
        .expect("windowed stream");
        let mut spans = spans.into_inner().unwrap();
        spans.sort_unstable();
        assert!(spans.len() > 1);
        let mut covered = 0;
        for (start, end) in spans {
            assert!(start <= covered && end > start);
            covered = covered.max(end);
        }
        assert_eq!(covered, encoded.len());
        assert!(
            parallel_at(
                encoded,
                input.len(),
                4,
                &|_, _| None,
                serial,
                |_, _| panic!("missing read")
            )
            .is_none()
        );
        assert_eq!(other.len(), points.len());
        let read = |offset: usize, dst: &mut [u8]| {
            dst.copy_from_slice(&encoded[offset..offset + dst.len()]);
            Some(())
        };
        let mut cursor = 0;
        // Blocks shorter and longer than a part, and one for everything.
        for size in [300_007, 5 << 20, input.len(), input.len() + 1] {
            let shape = |limit| Blocks {
                size,
                prefix: 77,
                limit,
            };
            let mut kept = Vec::new();
            cursor = 0;
            content_at(encoded, 6, None, &read, shape(input.len()), |block| {
                let (prefix, bytes) = block.split_at(77);
                assert_eq!(prefix, [0; 77]);
                assert_eq!(bytes.len(), size.min(input.len() - cursor));
                assert!(bytes == &input[cursor..cursor + bytes.len()]);
                cursor += bytes.len();
                // Keep some blocks, return others with foreign contents.
                if kept.len() < 2 {
                    kept.push(std::mem::replace(block, vec![7; 99]));
                }
                Some(())
            })
            .expect("streaming content with no declared length");
            assert_eq!(cursor, input.len());
            let mut calls = 0;
            let mut consume = |_: &mut Vec<u8>| {
                calls += 1;
                None
            };
            assert!(
                content_at(encoded, 6, None, &read, shape(input.len()), &mut consume).is_none()
            );
            assert_eq!(calls, 1);
            let short = shape(input.len() - 1);
            assert!(content_at(encoded, 6, None, &read, short, |_| Some(())).is_none());
        }
        assert_eq!(cursor, input.len());
        cursor = 0;
        let piped = pipeline_at(encoded, input.len(), 4, &read, |base, parts| {
            assert_eq!(parts.len(), 1);
            assert_eq!(base, cursor);
            cursor += parts[0].len;
            assert!(parts[0].bytes() == &input[base..cursor]);
            Some(())
        })
        .expect("ordered pipeline");
        assert_eq!(cursor, input.len());
        assert_eq!(piped.len(), points.len());
        let mut delivered = 0;
        assert!(
            pipeline_at(encoded, input.len(), 4, &read, |_, _| {
                delivered += 1;
                (delivered < 3).then_some(())
            })
            .is_none()
        );
        assert_eq!(delivered, 3);
        assert!(
            pipeline_at(encoded, input.len(), 4, &|_, _| None, |_, _| panic!(
                "missing read"
            ))
            .is_none()
        );
        let points = points.into_iter().chain(other).chain(piped);
        for (base, decoder) in points {
            let mut out = vec![0; 65537.min(input.len() - base)];
            let (n, _) = decoder
                .checkpoint()
                .unwrap()
                .read(encoded, &mut out)
                .unwrap();
            assert_eq!(n, out.len());
            assert!(out == input[base..base + n]);
        }
        assert!(parallel(encoded, input.len() - 1, 4, serial, |_, _| Some(())).is_none());
        assert!(
            parallel(
                &encoded[..encoded.len() - 1],
                input.len(),
                4,
                serial,
                |_, _| Some(())
            )
            .is_none()
        );
        let mut content = b"previous stream ".to_vec();
        let saved = content.len();
        append_stream(&mut content, encoded, 4, serial).expect("unknown length stream");
        assert!(content[saved..] == input);
        content.truncate(saved);
        *encoded.last_mut().unwrap() ^= 1;
        assert!(
            pipeline_at(
                encoded,
                input.len(),
                4,
                &|offset, dst| {
                    dst.copy_from_slice(&encoded[offset..offset + dst.len()]);
                    Some(())
                },
                |_, _| Some(())
            )
            .is_none()
        );
        assert!(append_stream(&mut content, encoded, 4, serial).is_none());
        assert_eq!(content, b"previous stream ");
        assert!(parallel(encoded, input.len(), 4, serial, |_, _| Some(())).is_none());
    }

    #[test]
    #[cfg_attr(miri, ignore = "large stream")]
    fn fallback_reuses_both_halves_without_overwriting_the_first() {
        let input: Vec<_> = (0..100_003).map(|i| (i % 173) as u8).collect();
        let mut buf = vec![0; zlib_rs::compress_bound(input.len())];
        let (data, _) = zlib_rs::compress_slice(&mut buf, &input, Default::default());
        let limit = input.len() + 512;
        let mut p = Part {
            start: 16,
            end: data.len() * 8,
            maximum: limit,
            bytes: vec![0x5a; limit * 2],
            ..Part::default()
        };
        let addr = p.bytes.as_ptr();
        assert_eq!(p.decode_at(data, &[], limit), Some(input.len()));
        assert!(p.bytes[..limit].iter().all(|&x| x == 0x5a));
        assert_eq!(&p.bytes[limit..limit + input.len()], input);
        assert_eq!(p.decode(data, &[]), Some(input.len()));
        assert_eq!(&p.bytes[..input.len()], input);
        assert_eq!(addr, p.bytes.as_ptr());

        // Capacidad física de sobra, pero cada mitad tiene su propio límite.
        p.maximum = input.len() - 1;
        p.bytes.fill(0x5a);
        assert_eq!(p.decode(data, &[]), None);
        assert!(p.bytes[p.maximum..].iter().all(|&x| x == 0x5a));
    }
}
