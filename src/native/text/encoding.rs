//! Selección de glifos en fuentes simples. ToUnicode sirve para extraer
//! texto y puede representar varias letras con un único contorno.
use super::*;
use skrifa::GlyphId;
use skrifa::font::charmap::EncodingKind;
use skrifa::raw::ps::{PredefinedEncoding, agl};

pub(super) fn simple(
    doc: &Document,
    d: &Dict,
    face: &skrifa::Font,
    unicode_map: &mut HashMap<u16, String>,
) -> Result<HashMap<u16, GlyphId>> {
    let mut ids = HashMap::new();
    let enc = d.opt("Encoding").map(|v| doc.resolve(v)).transpose()?;
    let (base, changes) = match &enc {
        None => (None, None),
        Some(Value::Dict(dict)) => (dict.opt("BaseEncoding"), dict.opt("Differences")),
        Some(name) => (Some(name), None),
    };
    let cmap = face.charmap();
    let mut builtin_text = HashMap::new();
    let mut names = HashMap::<u16, String>::new();
    match base.map(Value::name).transpose()? {
        Some(b"WinAnsiEncoding") => {}
        Some(b"MacRomanEncoding") => {
            use skrifa::raw::tables::name::MacRomanMapping;
            // ASCII coincide con WinAnsi. Para los demás códigos separamos
            // la selección del contorno del texto que puede aportar ToUnicode.
            for code in 128..=255u8 {
                let ch = MacRomanMapping.decode(code);
                let key = u16::from(code);
                ids.insert(key, cmap.map_unicode(ch).unwrap_or(GlyphId::NOTDEF));
                builtin_text.insert(key, ch.to_string());
            }
        }
        Some(b"StandardEncoding") => {
            for code in 0..=255 {
                let name = PredefinedEncoding::Standard.name(code);
                if name != ".notdef" && !name.is_empty() {
                    names.insert(u16::from(code), name.to_owned());
                }
            }
        }
        None => {
            let builtin = cmap.encodings().find(|e| {
                matches!(
                    e.kind(),
                    EncodingKind::AdobeCustom
                        | EncodingKind::AdobeStandard
                        | EncodingKind::AdobeExpert
                        | EncodingKind::AdobeLatin1
                )
            });
            if let Some(enc) = builtin {
                for (key, id) in cmap.codes(enc) {
                    if key > 255 {
                        continue;
                    }
                    let code = key as u16;
                    ids.insert(code, id);
                    if let Some(name) = face.glyph_name(id) {
                        let text: String = agl::name_to_chars(name.as_str()).collect();
                        if !text.is_empty() {
                            builtin_text.insert(code, text);
                        }
                    }
                }
            }
        }
        _ => return Err(Error::Unsupported("codificación de fuente")),
    }
    if let Some(changes) = changes {
        let mut code = 256;
        for item in doc.resolve(changes)?.array()? {
            if matches!(item, Value::Num(_)) {
                code = item.uint()?;
            } else {
                if code > 255 {
                    return Err(Error::Pdf("índice de codificación"));
                }
                let name =
                    std::str::from_utf8(item.name()?).map_err(|_| Error::Pdf("nombre de glifo"))?;
                names.insert(code as u16, name.to_owned());
                code += 1;
            }
        }
    }
    for (code, name) in names {
        let chars: String = agl::name_to_chars(&name).collect();
        if !chars.is_empty() {
            unicode_map.entry(code).or_insert_with(|| chars.clone());
        }
        let id = face
            .glyph_by_name(&name)
            .or_else(|| chars.chars().next().and_then(|ch| cmap.map_unicode(ch)));
        ids.insert(code, id.unwrap_or(GlyphId::NOTDEF));
    }
    for (code, text) in builtin_text {
        unicode_map.entry(code).or_insert(text);
    }
    Ok(ids)
}
