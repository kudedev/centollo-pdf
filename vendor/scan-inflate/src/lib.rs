//! Owned, resumable zlib decoder for large Flate images.
//!
//! The decoder relies only on zlib's documented C API, as exported by
//! libz-rs-sys, so any compatible zlib-rs 0.6 release can be used.
mod blocks;
mod pipeline;
mod segments;
pub use blocks::Blocks;
pub use pipeline::Gate;
use segments::symbols::resolve_into;
pub use segments::{
    Part, ReadAt, append_stream, content_at, dense_at, dense_fold_at, fold_at, fold_once_at,
    parallel, parallel_at, pipeline_at, sparse,
};

mod c_api;
pub use c_api::Decoder;
use c_api::{Flush as InflateFlush, adler32, adler32_combine};

mod samples;
pub use samples::{accumulate, accumulate_lines, rgb_totals};
