//! Lo que convierte componentes en colores. Lo usan el dibujo, las imágenes y
//! los sombreados, y no usa a ninguno de los tres.
pub(super) mod function;
#[cfg(feature = "icc")]
pub(super) mod icc;
#[cfg(feature = "icc")]
mod inks;
pub(super) mod palette;
mod space;
#[cfg(feature = "icc")]
pub(super) use space::print_black;
pub(super) use space::{
    LastProfile, Space, blank, channel, charge, count, device, load, paint, sampled, select,
};

/// Componentes de color por muestra, como máximo.
/// Componentes de un color. La norma no pone límite a DeviceN. El modelo de
/// Adobe, y con él los documentos reales, no pasa de 32.
pub(super) const INKS: usize = 32;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub(in crate::native) enum Intent {
    #[default]
    Relative,
    Absolute,
    Perceptual,
    Saturation,
}
impl Intent {
    pub(in crate::native) fn parse(name: &[u8]) -> Self {
        match name {
            b"Perceptual" => Self::Perceptual,
            b"Saturation" => Self::Saturation,
            b"AbsoluteColorimetric" => Self::Absolute,
            _ => Self::Relative,
        }
    }
}
