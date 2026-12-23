//! Cálculo en GPU para el motor de PDF.
//!
//! El motor entrega lotes de una operación fija y recibe enteros. No comparte
//! código, rutas ni contenido del PDF. La parte sin dependencias define la
//! operación, el contrato del ejecutor y el formato binario para enviarla a
//! otro proceso. La característica `device` añade el ejecutor sobre wgpu.
#![forbid(unsafe_code)]

#[cfg(feature = "device")]
mod device;
mod executor;
mod remote;
mod rounds;
pub mod simulated;
pub mod wire;

/// Tipos que necesita quien entrega su propio dispositivo.
#[cfg(feature = "device")]
pub use wgpu;

#[cfg(feature = "device")]
pub use device::{Choice, Device, Host};
pub use executor::{
    Batch, Capacity, Executor, Failure, Info, Kind, Outcome, Policy, Reason, Reply, Startup,
    Status, Times,
};
pub use remote::{Remote, Server};
pub use rounds::{Invalid, MAX_ROUNDS, MAX_SAMPLES, MODULUS, Rounds, Term, pack, unpack};
