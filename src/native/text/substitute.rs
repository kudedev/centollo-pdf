//! Sustitutos con métricas de las familias latinas de uso habitual en PDF.
//! No se consulta el sistema de fuentes del dispositivo.
use super::{Error, Result};

struct Family {
    regular: &'static [u8],
    #[cfg(feature = "font-styles")]
    bold: &'static [u8],
    #[cfg(feature = "font-styles")]
    italic: &'static [u8],
    #[cfg(feature = "font-styles")]
    bold_italic: &'static [u8],
}

macro_rules! family {
    ($prefix:literal) => {
        Family {
            regular: include_bytes!(concat!($prefix, "-Regular.ttf")),
            #[cfg(feature = "font-styles")]
            bold: include_bytes!(concat!($prefix, "-Bold.ttf")),
            #[cfg(feature = "font-styles")]
            italic: include_bytes!(concat!($prefix, "-Italic.ttf")),
            #[cfg(feature = "font-styles")]
            bold_italic: include_bytes!(concat!($prefix, "-BoldItalic.ttf")),
        }
    };
}

const SANS: Family = family!("../../../assets/liberation/LiberationSans");
const SERIF: Family = family!("../../../assets/liberation/LiberationSerif");
const MONO: Family = family!("../../../assets/liberation/LiberationMono");

pub(super) fn lookup(name: &[u8]) -> Result<&'static [u8]> {
    // Etiqueta de subconjunto de seis mayúsculas seguida de '+'.
    let name = match name.split_at_checked(7) {
        Some((tag, base)) if tag[6] == b'+' && tag[..6].iter().all(u8::is_ascii_uppercase) => base,
        _ => name,
    };
    if super::symbols::family(name).is_some() {
        return Ok(include_bytes!("../../../assets/symbols/DejaVuSans.ttf"));
    }
    let (family, _style) = if let Some(style) = name
        .strip_prefix(b"Helvetica")
        .or_else(|| name.strip_prefix(b"Arial"))
    {
        (SANS, style)
    } else if let Some(style) = name.strip_prefix(b"Times") {
        (SERIF, style)
    } else if let Some(style) = name.strip_prefix(b"Courier") {
        (MONO, style)
    } else {
        return Err(Error::Unsupported("fuente sin sustituto"));
    };
    #[cfg(feature = "font-styles")]
    {
        let has = |s: &[u8]| {
            _style
                .windows(s.len())
                .any(|part| part.eq_ignore_ascii_case(s))
        };
        Ok(match (has(b"Bold"), has(b"Italic") || has(b"Oblique")) {
            (true, true) => family.bold_italic,
            (true, false) => family.bold,
            (false, true) => family.italic,
            (false, false) => family.regular,
        })
    }
    #[cfg(not(feature = "font-styles"))]
    Ok(family.regular)
}
