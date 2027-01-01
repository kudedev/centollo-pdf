//! Lectura y escritura de PDF con rasterización en CPU.
//!
//! Los números de página empiezan en 1. Un renderizador conserva su caché
//! durante toda la sesión y nunca la comparte entre documentos.
//!
//! ```no_run
//! use centollo_pdf::Document;
//! let document = Document::open("ejemplo.pdf")?;
//! let mut renderer = document.renderer();
//! let image = renderer.render(1, 1000)?;
//! println!("{} × {} px", image.width(), image.height());
//! # Ok::<(), centollo_pdf::Error>(())
//! ```
#![deny(unsafe_code)]
#![cfg_attr(
    not(all(feature = "mapped", any(target_os = "linux", target_os = "macos"))),
    forbid(unsafe_code)
)]

#[cfg(all(target_os = "linux", feature = "mapped"))]
mod linux;

#[cfg(all(target_os = "macos", feature = "mapped"))]
mod macos;
pub use native::{Document, Error, Renderer, RgbImage};

pub mod native;
#[cfg(feature = "write")]
pub use native::write;
// Cada perfil usa los de sus opciones. Con todas no puede sobrar ninguno.
#[cfg_attr(
    not(all(
        feature = "codecs",
        feature = "verification",
        feature = "offload",
        target_os = "linux"
    )),
    allow(dead_code)
)]
mod limits;
mod source;
#[cfg(feature = "trace")]
pub mod trace;
#[cfg(not(feature = "trace"))]
mod trace;
mod workers;

/// Límite del lado de una superficie de salida en píxeles.
pub const MAX_SIDE: u32 = 4096;
const MAX_PAGES: usize = 1_000_000;
const MAX_FILE: u64 = 2816 * 1024 * 1024;
