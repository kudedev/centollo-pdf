//! Output of a content stream in blocks of a fixed size. The workers write
//! their parts straight into them, so that no thread has to copy it all.
use crate::{Part, adler32, resolve_into};
use std::alloc::Layout;
use std::collections::VecDeque;
use std::mem::MaybeUninit;

/// Shape of the output blocks.
pub struct Blocks {
    /// Decoded bytes of every block but the last.
    pub size: usize,
    /// Free bytes that precede them, set to zero.
    pub prefix: usize,
    /// Most bytes that the stream may decode to.
    pub limit: usize,
}

/// Range of a block that belongs to one part.
struct Target {
    start: *mut u8,
    len: usize,
    /// Number of the block, counted from the first one.
    block: usize,
}
/// Ranges assigned to a part, in order.
#[derive(Default)]
pub(crate) struct Targets(Vec<Target>);
// SAFETY: every target is a distinct range of the spare capacity of a block.
// Only the worker that holds the part writes to it.
unsafe impl Send for Targets {}

impl Targets {
    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }
    /// Writes the bytes of a run of symbols and returns their checksum.
    pub fn resolve(&self, mut symbols: &[u8], table: &[u8; 65536]) -> u32 {
        // Small steps keep the bytes in cache for the checksum.
        const STEP: usize = 16 << 10;
        let mut checksum = 1;
        for target in &self.0 {
            let mut at = 0;
            while at < target.len {
                let len = STEP.min(target.len - at);
                let (piece, rest) = symbols.split_at(2 * len);
                // SAFETY: `Filler` keeps the allocation alive and does not
                // touch this range until the part has been noted as delivered.
                // No other part has it. `MaybeUninit` allows for new blocks.
                let output = unsafe {
                    let start = target.start.add(at).cast::<MaybeUninit<u8>>();
                    std::slice::from_raw_parts_mut(start, len)
                };
                resolve_into(piece, table, output, MaybeUninit::new);
                // SAFETY: the previous call has written every byte, as there
                // is a symbol for each one.
                let bytes = unsafe { output.assume_init_ref() };
                checksum = adler32(checksum, bytes);
                symbols = rest;
                at += len;
            }
        }
        checksum
    }
}
/// Zeroed buffer whose pages are not touched. `None` without enough memory.
pub(crate) fn zeroed(len: usize) -> Option<Vec<u8>> {
    let layout = Layout::array::<u8>(len).ok().filter(|_| len > 0)?;
    // SAFETY: the layout is not empty.
    let start = unsafe { std::alloc::alloc_zeroed(layout) };
    // SAFETY: the global allocator returned this block for `len` bytes of
    // alignment one, all of them initialized.
    (!start.is_null()).then(|| unsafe { Vec::from_raw_parts(start, len, len) })
}

impl Part {
    /// Copies the final bytes into the assigned blocks, if any.
    pub(crate) fn deliver(&mut self) {
        let mut bytes = self.bytes();
        for target in &self.targets.0 {
            let (piece, rest) = bytes.split_at(target.len);
            // SAFETY: `Filler` keeps the allocation alive and does not touch
            // this range until the part has been noted as delivered. It never overlaps
            // the buffer of a part.
            unsafe {
                std::ptr::copy_nonoverlapping(piece.as_ptr(), target.start, target.len);
            }
            bytes = rest;
        }
    }
}

struct Block {
    bytes: Vec<u8>,
    /// First decoded byte, after the prefix.
    start: *mut u8,
    filled: usize,
    /// Assigned bytes whose part has not been delivered yet.
    pending: usize,
}
/// Blocks in progress. Parts are assigned in stream order, and delivered in
/// any order. Finished blocks are passed on in order.
pub(crate) struct Filler {
    shape: Blocks,
    open: VecDeque<Block>,
    /// Number of the first open block.
    first: usize,
    spare: Vec<Vec<u8>>,
    assigned: usize,
}
impl Filler {
    pub fn new(shape: Blocks) -> Self {
        Self {
            shape,
            open: VecDeque::new(),
            first: 0,
            spare: Vec::new(),
            assigned: 0,
        }
    }
    /// Reserves the place of the next part.
    pub fn assign(&mut self, part: &mut Part) -> Option<()> {
        let Blocks {
            size,
            prefix,
            limit,
        } = self.shape;
        self.assigned = self.assigned.checked_add(part.len)?;
        if self.assigned > limit {
            return None;
        }
        part.targets.0.clear();
        let mut left = part.len;
        while left > 0 {
            if self.open.back().is_none_or(|block| block.filled == size) {
                let mut bytes = self.spare.pop().unwrap_or_default();
                bytes.clear();
                bytes.try_reserve_exact(prefix + size).ok()?;
                bytes.resize(prefix, 0);
                // SAFETY: the prefix lies within the reserved capacity.
                let start = unsafe { bytes.as_mut_ptr().add(prefix) };
                self.open.push_back(Block {
                    bytes,
                    start,
                    filled: 0,
                    pending: 0,
                });
            }
            let number = self.first + self.open.len() - 1;
            let block = self.open.back_mut()?;
            let len = left.min(size - block.filled);
            part.targets.0.push(Target {
                // SAFETY: `filled + len` never exceeds the size of the block.
                start: unsafe { block.start.add(block.filled) },
                len,
                block: number,
            });
            block.filled += len;
            block.pending += len;
            left -= len;
        }
        Some(())
    }
    /// Notes that a part has been delivered, and passes on the blocks that are
    /// ready. `consume` may keep a block and leave another in its place.
    pub fn complete(
        &mut self,
        part: &Part,
        consume: &mut impl FnMut(&mut Vec<u8>) -> Option<()>,
    ) -> Option<()> {
        for target in &part.targets.0 {
            let block = self.open.get_mut(target.block.checked_sub(self.first)?)?;
            block.pending = block.pending.checked_sub(target.len)?;
        }
        let size = self.shape.size;
        while let Some(block) = self.open.front()
            && block.filled == size
        {
            if !self.release(consume)? {
                break;
            }
        }
        Some(())
    }
    /// Passes on the last block, usually shorter.
    pub fn finish(&mut self, consume: &mut impl FnMut(&mut Vec<u8>) -> Option<()>) -> Option<()> {
        while !self.open.is_empty() {
            if !self.release(consume)? {
                return None;
            }
        }
        Some(())
    }
    /// Passes on the first block, unless some part has not been delivered.
    fn release(&mut self, consume: &mut impl FnMut(&mut Vec<u8>) -> Option<()>) -> Option<bool> {
        if self.open.front()?.pending > 0 {
            return Some(false);
        }
        let Block {
            mut bytes, filled, ..
        } = self.open.pop_front()?;
        self.first += 1;
        // SAFETY: the parts assigned to these bytes have been delivered, so
        // their workers have written the whole range and no longer use it.
        unsafe { bytes.set_len(self.shape.prefix + filled) };
        consume(&mut bytes)?;
        self.spare.push(bytes);
        Some(true)
    }
}
