//! Lo que convierte componentes en colores. Lo usan el dibujo, las imágenes y
//! los sombreados, y no usa a ninguno de los tres.
pub(super) mod function;
#[cfg(feature = "icc")]
pub(super) mod icc;
#[cfg(feature = "icc")]
mod inks;
/// Sin perfiles de color: los mismos nombres que `color/icc.rs`. Leer un perfil
/// siempre da el mismo error, y CMYK se convierte restando la tinta.
#[cfg(not(feature = "icc"))]
pub(super) mod icc {
    use super::{Intent, channel, function::byte};
    use crate::native::{Document, Error, Result, Stats};
    use centollo_raster::Ink as Color;
    use centollo_syntax::Value;
    use std::sync::Arc;

    pub(in crate::native) const ENABLED: bool = false;
    /// No hay ninguno: `load` y `parse` nunca lo dan.
    pub(in crate::native) enum Profile {}
    impl Profile {
        pub fn load(_: &Document, _: &Value, _: &mut Stats) -> Result<Arc<Self>> {
            Err(Error::Unsupported("ICC"))
        }
        #[cfg(feature = "jpeg2000")]
        pub fn parse(_: &[u8], _: usize) -> Result<Self> {
            Err(Error::Unsupported("ICC"))
        }
        // Una fórmula por precisión: con decimales, redondeada y desde bytes.
        pub fn device([c, m, y, k]: [f64; 4]) -> Result<Color> {
            Ok([c, m, y].map(|v| channel(1. - (v + k).min(1.))))
        }
        pub fn cmyk([c, m, y, k]: [f64; 4]) -> Result<[u8; 3]> {
            Ok([c, m, y].map(|v| byte(1. - (v + k))))
        }
        pub fn bytes(ink: &[u8]) -> Result<[u8; 3]> {
            Ok([ink[0], ink[1], ink[2]].map(|v| 255 - v.saturating_add(ink[3])))
        }
        pub fn samples(_: [f64; 4]) -> Option<[u8; 4]> {
            None
        }
        pub fn print_row(_: &Document, _: usize, _: Intent) -> Result<Option<Conversion>> {
            Ok(None)
        }
        pub fn row(&self, _: &Document, _: usize, _: Intent) -> Result<Conversion> {
            match *self {}
        }
        pub fn color(&self, _: &[u8], _: Intent) -> Result<[u8; 3]> {
            match *self {}
        }
        pub fn single(&self, _: &[u8]) -> Result<[u8; 3]> {
            match *self {}
        }
        pub fn channels(&self) -> usize {
            match *self {}
        }
        pub fn range(&self, _: usize) -> [f64; 2] {
            match *self {}
        }
    }
    #[derive(Clone)]
    pub(in crate::native) enum Conversion {}
    impl Conversion {
        pub fn convert(&mut self, _: &[u8], _: &mut [[u8; 4]]) -> centollo_syntax::Result<()> {
            match *self {}
        }
    }
    pub(in crate::native) fn print_black(
        _: &Document,
        _: &mut Stats,
    ) -> Option<Box<[[u8; 3]; 256]>> {
        None
    }
}
pub(super) mod palette;
mod space;
pub(super) use space::{
    LastProfile, Space, blank, channel, charge, count, device, load, paint, sampled, select,
};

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
