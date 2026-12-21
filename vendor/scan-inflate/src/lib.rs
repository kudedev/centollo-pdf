//! Owned, resumable zlib decoder for large Flate images.
//!
//! The decoder relies only on zlib's documented C API, as exported by
//! libz-rs-sys, so any compatible zlib-rs 0.6 release can be used.
mod pipeline;
mod segments;
pub use segments::{Part, append_stream, content_at, dense_at, parallel, parallel_at, pipeline_at};

mod c_api;
pub use c_api::Decoder;
use c_api::{Flush as InflateFlush, adler32, adler32_combine};

mod samples;
pub use samples::{accumulate, rgb_totals};
