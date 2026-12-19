// Added for Centollo PDF. See vendor/README.md.
//! Bounded CPU work for independent parts of a large render. A host that
//! never calls `prepare` retains synchronous, single-threaded execution.
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};
use std::sync::OnceLock;

static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();

/// Start and synchronise all render threads before the host restricts the
/// process. Never start threads on demand or use the global Rayon pool.
pub fn prepare(limit: usize) {
    POOL.get_or_init(|| {
        let cpus = std::thread::available_parallelism().ok()?.get().min(limit);
        if cpus < 2 {
            return None;
        }
        let pool = ThreadPoolBuilder::new()
            .num_threads(cpus.min(24))
            .thread_name(|i| format!("pdf-paint-{i}"))
            .stack_size(2 * 1024 * 1024)
            .build()
            .ok()?;
        pool.broadcast(|_| ());
        Some(pool)
    });
}

/// Number of available threads, including the serial fallback.
pub fn threads() -> usize {
    POOL.get()
        .and_then(Option::as_ref)
        .map_or(1, ThreadPool::current_num_threads)
}

/// Visit disjoint regions, preserving the original index of each region.
pub fn for_chunks<T: Send>(
    items: &mut [T],
    size: usize,
    op: impl Fn(usize, &mut [T]) + Sync + Send,
) {
    if items.len() > size
        && let Some(Some(pool)) = POOL.get()
    {
        pool.install(|| {
            items
                .par_chunks_mut(size)
                .enumerate()
                .for_each(|(i, part)| op(i, part))
        });
    } else {
        for (i, part) in items.chunks_mut(size).enumerate() {
            op(i, part);
        }
    }
}

/// Access the pool prepared by the host without initializing a global one.
pub fn pool() -> Option<&'static ThreadPool> {
    POOL.get().and_then(Option::as_ref)
}
