//! Operandos de un operador de contenido, para quien los interpreta: el
//! dibujo y el color de dispositivo.
use super::{Error, Result};
use centollo_syntax::Value;

/// Los `N` operandos numéricos de un operador, ni uno más ni uno menos.
pub(super) fn nums<const N: usize>(args: &[Value]) -> Result<[f64; N]> {
    if args.len() != N {
        return Err(Error::Pdf("operandos"));
    }
    let mut a = [0.; N];
    for (v, n) in args.iter().zip(&mut a) {
        *n = v.number()?
    }
    Ok(a)
}
