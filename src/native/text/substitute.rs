//! Sustitutos con métricas de las familias latinas de uso habitual en PDF.
//! No se consulta el sistema de fuentes del dispositivo.
use super::{Error, Result};

#[cfg(feature = "font-styles")]
type Style = fn() -> Result<&'static [u8]>;

struct Family {
    regular: &'static [u8],
    #[cfg(feature = "font-styles")]
    bold: Style,
    #[cfg(feature = "font-styles")]
    italic: Style,
    #[cfg(feature = "font-styles")]
    bold_italic: Style,
}

// Las caras menos frecuentes se expanden una sola vez, incluso si hay
// varias pestañas solicitando el mismo estilo simultáneamente.
#[cfg(feature = "font-styles")]
macro_rules! style {
    ($face:literal, $style:literal) => {
        || {
            #[cfg(feature = "flate")]
            {
                static DATA: std::sync::LazyLock<Option<Vec<u8>>> =
                    std::sync::LazyLock::new(|| {
                        let d = super::Dict::from([(
                            b"Filter".to_vec(),
                            super::Value::Name(b"FlateDecode".to_vec()),
                        )]);
                        let bytes = include_bytes!(concat!(
                            env!("OUT_DIR"),
                            "/",
                            $face,
                            "-",
                            $style,
                            ".ttf.z"
                        ));
                        super::filters::decode(&d, bytes, 512 << 10).ok()
                    });
                DATA.as_deref().ok_or(Error::Pdf("estilo de fuente"))
            }
            #[cfg(not(feature = "flate"))]
            Ok(include_bytes!(concat!(
                "../../../assets/liberation/",
                $face,
                "-",
                $style,
                ".ttf"
            )))
        }
    };
}

macro_rules! family {
    ($face:literal) => {
        Family {
            regular: include_bytes!(concat!(
                "../../../assets/liberation/",
                $face,
                "-Regular.ttf"
            )),
            #[cfg(feature = "font-styles")]
            bold: style!($face, "Bold"),
            #[cfg(feature = "font-styles")]
            italic: style!($face, "Italic"),
            #[cfg(feature = "font-styles")]
            bold_italic: style!($face, "BoldItalic"),
        }
    };
}

const SANS: Family = family!("LiberationSans");
const SERIF: Family = family!("LiberationSerif");
const MONO: Family = family!("LiberationMono");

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
        match (has(b"Bold"), has(b"Italic") || has(b"Oblique")) {
            (true, true) => (family.bold_italic)(),
            (true, false) => (family.bold)(),
            (false, true) => (family.italic)(),
            (false, false) => Ok(family.regular),
        }
    }
    #[cfg(not(feature = "font-styles"))]
    Ok(family.regular)
}

#[cfg(all(test, feature = "font-styles"))]
#[test]
fn names_resolve_to_the_original_faces() {
    for (name, family) in [
        ("Helvetica", "Sans"),
        ("Times", "Serif"),
        ("Courier", "Mono"),
    ] {
        for style in ["Bold", "Italic", "BoldItalic"] {
            let bytes = lookup(format!("{name}-{style}").as_bytes()).unwrap();
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let file = root.join(format!("assets/liberation/Liberation{family}-{style}.ttf"));
            assert!(bytes == std::fs::read(file).unwrap());
            assert!(std::ptr::eq(
                bytes,
                lookup(format!("ABCXYZ+{name}-{style}").as_bytes()).unwrap()
            ));
        }
    }
}
