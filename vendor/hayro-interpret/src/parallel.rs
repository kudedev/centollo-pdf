//! Added for Centollo PDF. Share the sandbox's private pool with syntax parsing.
pub use hayro_syntax::parallel::*;
/// Alternate two small buffers so the sequential decoder can produce the
/// next strip while the previous strip is being downsampled.
pub fn pipeline(
    len: usize,
    block: usize,
    mut read: impl FnMut(usize, &mut [u8]) -> Option<()> + Send,
    mut consume: impl FnMut(usize, &[u8]) + Send,
) -> Option<()> {
    if len == 0 {
        return Some(());
    }
    if block == 0 {
        return None;
    }
    let mut buffer = vec![0; block.min(len)];
    let Some(pool) = pool() else {
        for start in (0..len).step_by(block) {
            let buf = &mut buffer[..block.min(len - start)];
            read(start, buf)?;
            consume(start, buf);
        }
        return Some(());
    };
    pool.install(|| {
        let mut next = vec![0; buffer.len()];
        read(0, &mut buffer)?;
        for start in (block..len).step_by(block) {
            let n = block.min(len - start);
            let (result, ()) = rayon::join(
                || read(start, &mut next[..n]),
                || consume(start - block, &buffer),
            );
            result?;
            std::mem::swap(&mut buffer, &mut next);
        }
        let last = (len - 1) / block * block;
        consume(last, &buffer[..len - last]);
        Some(())
    })
}
