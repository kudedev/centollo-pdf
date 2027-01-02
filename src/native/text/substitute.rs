//! Sustitutos con métricas de las familias latinas de uso habitual en PDF.
//! No se consulta el sistema de fuentes del dispositivo.
#[cfg(all(feature = "font-styles", feature = "flate"))]
use super::Error;
use super::{Dict, Keys, Result, Value};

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
                        super::filters::decode(&d, bytes, crate::limits::FACE).ok()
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

fn base_name(name: &[u8]) -> &[u8] {
    // Etiqueta de subconjunto de seis mayúsculas seguida de '+'.
    match name.split_at_checked(7) {
        Some((tag, base)) if tag[6] == b'+' && tag[..6].iter().all(u8::is_ascii_uppercase) => base,
        _ => name,
    }
}

/// La cara estándar y sus alias PostScript comparten métricas y contornos.
/// Limitar este recurso a las fuentes simples de tipo 1 sin incrustar.
pub(super) fn standard_roman(name: &[u8]) -> Option<&'static [u8]> {
    match base_name(name) {
        b"Times-Roman" | b"TimesNewRomanPSMT" | b"TimesNewRoman" | b"Times-Regular" => {
            Some(include_bytes!("../../../assets/chromserif/ChromSerif.cff"))
        }
        _ => None,
    }
}

/// Caracteres de Arial, Times New Roman y Courier New a partir del glifo 98. Los
/// anteriores son los de ASCII desde el glifo 3.
const WINDOWS_ORDER: &str = "\
    ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\
    ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔÒÚÛÙ";

/// Carácter de un glifo en las fuentes de Windows. Un PDF que no las incrusta ni
/// da su texto solo dice el número.
pub(super) fn windows_glyph(glyph: u32) -> Option<char> {
    match glyph {
        3..=97 => char::from_u32(glyph + 29),
        98.. => WINDOWS_ORDER.chars().nth(glyph as usize - 98),
        _ => None,
    }
}

/// Si una fuente ordena sus glifos como las de Windows.
pub(super) fn is_windows(name: &[u8]) -> bool {
    let families = [b"Arial".as_slice(), b"TimesNewRoman", b"CourierNew"];
    is_standard(name) && families.iter().any(|f| base_name(name).starts_with(f))
}

/// Nombre de una de las catorce fuentes estándar, o de un alias habitual.
pub(super) fn is_standard(name: &[u8]) -> bool {
    let name = base_name(name);
    let families = [
        b"Helvetica".as_slice(),
        b"ArialMT",
        b"Arial",
        b"Times-Roman",
        b"TimesNewRomanPSMT",
        b"TimesNewRomanPS",
        b"TimesNewRoman",
        b"Times",
        b"CourierNewPSMT",
        b"CourierNewPS",
        b"CourierNew",
        b"Courier",
        b"Symbol",
        b"ZapfDingbats",
    ];
    let style = families
        .iter()
        .find_map(|family| name.strip_prefix(*family));
    style.is_some_and(|style| {
        let style = style.strip_suffix(b"MT").unwrap_or(style);
        if style.is_empty() {
            return true;
        }
        let style = style.strip_prefix(b",").or(style.strip_prefix(b"-"));
        matches!(
            style.unwrap_or_default(),
            b"Bold" | b"Italic" | b"Oblique" | b"BoldItalic" | b"BoldOblique"
        )
    })
}

/// La cara que suple a una fuente sin programa, por su nombre. Sin nombre,
/// para mostrar la página vale Helvetica. Una Type 1 simple con el nombre de
/// una romana estándar lleva la suya; las demás, la de su familia.
pub(super) fn face(
    d: &Dict,
    descriptor: Option<&Dict>,
    simple: bool,
    serif: bool,
    preview: bool,
) -> Result<Option<skrifa::Font>> {
    let name = match d.opt("BaseFont").map(Value::name) {
        Some(Ok(name)) => name,
        _ if preview => b"Helvetica",
        _ => d.req("BaseFont")?.name()?,
    };
    let bytes = if simple
        && d.req("Subtype")?.name()? == b"Type1"
        && let Some(bytes) = standard_roman(name)
    {
        bytes
    } else {
        lookup(name, descriptor, serif)?
    };
    Ok(skrifa::Font::new(bytes, 0))
}

pub(super) fn lookup(
    name: &[u8],
    descriptor: Option<&Dict>,
    prefer_serif: bool,
) -> Result<&'static [u8]> {
    let name = base_name(name);
    if let Some(program) = super::symbols::program(name) {
        return Ok(program);
    }
    // Las anchuras de la fuente de origen se conservan al avanzar el texto.
    // Para el contorno, respetar primero las familias de métricas conocidas.
    let flags = descriptor
        .and_then(|d| d.opt("Flags"))
        .and_then(|v| v.uint().ok())
        .unwrap_or(0);
    let has = |s: &[u8]| {
        name.windows(s.len())
            .any(|part| part.eq_ignore_ascii_case(s))
    };
    let family = if name.starts_with(b"Helvetica") || name.starts_with(b"Arial") {
        SANS
    } else if name.starts_with(b"Times") {
        SERIF
    } else if name.starts_with(b"Courier") {
        MONO
    } else if prefer_serif {
        // Los CID usan sus propios contornos CJK. Mantener la cara de
        // apoyo de métricas latinas, aunque el nombre CID incluya un estilo.
        return Ok(SERIF.regular);
    } else if flags & 1 != 0 || has(b"Mono") || has(b"Consolas") || has(b"Monaco") {
        MONO
    } else if flags & 2 != 0 || has(b"Minion") || has(b"Georgia") || has(b"Garamond") {
        SERIF
    } else {
        SANS
    };
    #[cfg(feature = "font-styles")]
    {
        let metric = |key| {
            descriptor
                .and_then(|d| d.opt(key))
                .and_then(|v| v.number().ok())
        };
        let bold = has(b"Bold")
            || flags & (1 << 18) != 0
            || metric("FontWeight").is_some_and(|v| v >= 700.);
        let italic = has(b"Italic")
            || has(b"Oblique")
            || flags & 64 != 0
            || metric("ItalicAngle").is_some_and(|v| v != 0.);
        match (bold, italic) {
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
    // En Android se copia el ejecutable de prueba sin el árbol de fuentes.
    macro_rules! faces {
        ($family:literal) => {
            faces!($family, "Bold", "Italic", "BoldItalic")
        };
        ($family:literal, $($style:literal),+) => {
            [$(($style, include_bytes!(concat!(
                "../../../assets/liberation/", $family, "-", $style, ".ttf"
            )).as_slice())),+]
        };
    }
    for (name, originals) in [
        ("Helvetica", faces!("LiberationSans")),
        ("Times", faces!("LiberationSerif")),
        ("Courier", faces!("LiberationMono")),
    ] {
        for (style, original) in originals {
            let bytes = lookup(format!("{name}-{style}").as_bytes(), None, false).unwrap();
            assert!(bytes == original, "{name}-{style}");
            assert!(std::ptr::eq(
                bytes,
                lookup(format!("ABCXYZ+{name}-{style}").as_bytes(), None, false).unwrap()
            ));
        }
    }
}

#[cfg(all(test, feature = "font-styles"))]
#[test]
fn descriptor_drives_the_fallback_face() {
    use centollo_syntax::Value;
    let descriptor = Dict::from([(b"Flags".to_vec(), Value::Num(65.))]);
    assert!(std::ptr::eq(
        lookup(b"Unlisted", Some(&descriptor), false).unwrap(),
        lookup(b"Courier-Italic", None, false).unwrap()
    ));
    let descriptor = Dict::from([
        (b"Flags".to_vec(), Value::Num(2.)),
        (b"FontWeight".to_vec(), Value::Num(700.)),
    ]);
    assert!(std::ptr::eq(
        lookup(b"Unlisted", Some(&descriptor), false).unwrap(),
        lookup(b"Times-Bold", None, false).unwrap()
    ));
}
