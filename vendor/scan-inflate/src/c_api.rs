//! The decoder through zlib's documented C API, as exported by libz-rs-sys
//!. It relies only on what the zlib manual
//! promises for `inflateCopy`, `inflatePrime`, `inflateSetDictionary` and
//! `data_type`, so any compatible zlib-rs 0.6 release can be used.
use libz_rs_sys::{
    Z_BLOCK, Z_NO_FLUSH, Z_OK, Z_STREAM_END, inflate, inflateCopy, inflateEnd, inflateInit2_,
    inflatePrime, inflateSetDictionary, z_stream, zlibVersion,
};
use std::ffi::c_int;

#[derive(Clone, Copy)]
pub(crate) enum Flush {
    NoFlush,
    Block,
}

pub struct Decoder {
    // zlib may keep the stream's address in its state: it never moves.
    stream: Box<z_stream>,
    pub(crate) consumed: usize,
}

// SAFETY: each instance owns a separate inflate state and only exclusive
// methods use it. No borrowed buffer is kept between calls.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new() -> Option<Self> {
        Self::init(15)
    }

    fn init(window_bits: c_int) -> Option<Self> {
        let mut stream = Box::new(z_stream::default());
        let size = c_int::try_from(size_of::<z_stream>()).ok()?;
        // SAFETY: the stream is zeroed with null allocators, as the manual
        // requires before inflateInit2. The version string is the library's.
        let status = unsafe { inflateInit2_(&mut *stream, window_bits, zlibVersion(), size) };
        // Between calls the output cursor is non-null and empty: zlib-rs
        // checks it when copying the state.
        stream.next_out = std::ptr::NonNull::<u8>::dangling().as_ptr();
        (status == Z_OK).then_some(Self {
            stream,
            consumed: 0,
        })
    }

    /// Take an independent snapshot after a successful read.
    pub fn checkpoint(&self) -> Option<Self> {
        let mut copy = Box::new(z_stream::default());
        // SAFETY: both streams are valid and distinct. On failure the copy
        // holds no state and is dropped without inflateEnd.
        if unsafe { inflateCopy(&mut *copy, &*self.stream) } != Z_OK {
            return None;
        }
        Some(Self {
            stream: copy,
            consumed: self.consumed,
        })
    }

    /// Continue with the same compressed slice. Return (bytes written, end).
    pub fn read(&mut self, data: &[u8], out: &mut [u8]) -> Option<(usize, bool)> {
        self.pump(data, out, Flush::NoFlush)
    }

    /// Also accept an omitted zlib trailer after a complete sync flush.
    /// A matching byte suffix alone is insufficient. Verify both boundaries
    /// of the final empty stored block with the decoder.
    pub fn read_to_sync(&mut self, data: &[u8], out: &mut [u8]) -> Option<(usize, bool)> {
        loop {
            let (start, boundary) = self.position()?;
            let (n, end) = self.pump(data, out, Flush::Block)?;
            if end || n > 0 {
                return Some((n, end));
            }
            let (next, between) = self.position()?;
            if next <= start {
                return None;
            }
            if boundary
                && between
                && next == data.len().checked_mul(8)?
                && start.checked_add(3)?.div_ceil(8) + 4 == data.len()
                && data.ends_with(&[0, 0, 255, 255])
            {
                return Some((0, true));
            }
        }
    }

    /// First unread byte in the original compressed input.
    pub fn input_offset(&self) -> usize {
        self.consumed
    }

    /// Decode from a sliding input window starting at the first unread
    /// byte. Returns consumed input, written output and end-of-stream.
    pub fn read_window(&mut self, input: &[u8], out: &mut [u8]) -> Option<(usize, usize, bool)> {
        self.pump_window(input, out, Flush::NoFlush)
    }

    pub(crate) fn pump_window(
        &mut self,
        input: &[u8],
        out: &mut [u8],
        flush: Flush,
    ) -> Option<(usize, usize, bool)> {
        let start = std::mem::take(&mut self.consumed);
        let result = self.pump(input, out, flush);
        let used = self.consumed;
        self.consumed = start.checked_add(used)?;
        result.map(|(written, end)| (used, written, end))
    }

    pub(crate) fn raw(data: &[u8], bit: usize, history: &[u8]) -> Option<Self> {
        let mut decoder = Self::init(-15)?;
        decoder.consumed = bit.div_ceil(8);
        let stream = &mut *decoder.stream;
        // SAFETY: a raw inflate accepts a dictionary at any time and copies
        // it into its window before the call returns.
        if !history.is_empty()
            && unsafe {
                inflateSetDictionary(stream, history.as_ptr(), u32::try_from(history.len()).ok()?)
            } != Z_OK
        {
            return None;
        }
        let shift = bit % 8;
        if shift != 0 {
            let value = c_int::from(*data.get(bit / 8)? >> shift);
            // SAFETY: the stream is initialized; prime only touches its state.
            if unsafe { inflatePrime(stream, (8 - shift) as c_int, value) } != Z_OK {
                return None;
            }
        }
        Some(decoder)
    }

    pub(crate) fn position(&self) -> Option<(usize, bool)> {
        // data_type: unused bits of the last input byte, plus 64 in the
        // last block, plus 128 right after an end-of-block code.
        let flags = self.stream.data_type;
        let bit = self
            .consumed
            .checked_mul(8)?
            .checked_sub((flags & 63) as usize)?;
        Some((bit, flags & (128 | 64) == 128))
    }

    pub(crate) fn pump(
        &mut self,
        data: &[u8],
        out: &mut [u8],
        flush: Flush,
    ) -> Option<(usize, bool)> {
        let input = data.get(self.consumed..)?;
        let n = u32::try_from(input.len()).ok()?;
        let size = u32::try_from(out.len()).ok()?;
        let s = &mut *self.stream;
        s.next_in = input.as_ptr();
        s.avail_in = n;
        s.next_out = out.as_mut_ptr();
        s.avail_out = size;
        let flush = match flush {
            Flush::NoFlush => Z_NO_FLUSH,
            Flush::Block => Z_BLOCK,
        };
        // SAFETY: both buffers are live, distinct and valid for exactly the
        // lengths passed. The cursors are cleared before they can dangle.
        let result = unsafe { inflate(s, flush) };
        s.next_in = std::ptr::null();
        s.next_out = std::ptr::NonNull::<u8>::dangling().as_ptr();
        self.consumed += (n - s.avail_in) as usize;
        let written = (size - s.avail_out) as usize;
        s.avail_in = 0;
        s.avail_out = 0;
        match result {
            Z_OK => Some((written, false)),
            Z_STREAM_END => Some((written, true)),
            _ => None,
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: only init() and successful copies construct Self.
        unsafe { inflateEnd(&mut *self.stream) };
    }
}

pub(crate) fn adler32(start: u32, data: &[u8]) -> u32 {
    // SAFETY: the slice is valid for its length.
    unsafe { libz_rs_sys::adler32_z(start.into(), data.as_ptr(), data.len()) as u32 }
}

pub(crate) fn adler32_combine(first: u32, second: u32, len: u64) -> u32 {
    // On Windows GNU even z_off64_t is 32 bits. Adler combination
    // uses only the length modulo BASE. Reduce before converting.
    let reduced = (len % 65521) as libz_rs_sys::z_off64_t;
    libz_rs_sys::adler32_combine64(first.into(), second.into(), reduced) as u32
}

#[cfg(test)]
// Moved from the removed internal backend (9.1): the copy must not depend on
// the buffers or the original state.
mod tests {
    use super::*;
    #[test]
    fn combination_across_the_signed_32_bit_boundary() {
        let first = adler32(1, b"prefix");
        let bytes = vec![45u8; 100_000];
        let second = adler32(1, &bytes);
        let length = bytes.len() as u64 + 65521 * 65536;
        assert!(length > i32::MAX as u64);
        assert_eq!(
            adler32_combine(first, second, length),
            adler32(first, &bytes)
        );
    }

    #[test]
    fn copied_windows_survive_dropped_buffers_and_divergent_reads() {
        // Under Miri the stream stays small, but the cut still follows a
        // full 32 KiB window, so the checkpoint copies all of it.
        let (len, cut) = if cfg!(miri) {
            (49_152, 37_137)
        } else {
            (524_288, 113_137)
        };
        let input: Vec<u8> = (0..len).map(|i| ((i % 255) ^ (i / 4096)) as u8).collect();
        let mut buffer = vec![0; zlib_rs::compress_bound(input.len())];
        let (encoded, _) = zlib_rs::compress_slice(&mut buffer, &input, Default::default());
        let mut original = Decoder::new().unwrap();
        let mut first = vec![0; cut];
        let transient = encoded.to_vec();
        assert_eq!(original.read(&transient, &mut first), Some((cut, false)));
        assert_eq!(first, &input[..cut]);
        drop(first);
        drop(transient);
        let snapshot = original.checkpoint().unwrap();
        drop(original);
        let mut resumed = snapshot.checkpoint().unwrap();
        let mut broken = snapshot.checkpoint().unwrap();
        drop(snapshot);
        let mut bad = encoded.to_vec();
        *bad.last_mut().unwrap() ^= 1;
        let mut rest = vec![0; input.len() - cut + 1];
        assert!(broken.read(&bad, &mut rest).is_none());
        rest.fill(0);
        let (n, done) = resumed.read(encoded, &mut rest).unwrap();
        assert!(done);
        assert_eq!(&rest[..n], &input[cut..]);
    }
}
