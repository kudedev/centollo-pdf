//! Selección de glifos en fuentes simples. ToUnicode sirve para extraer
//! texto y puede representar varias letras con un único contorno.
use super::*;
use skrifa::GlyphId;
use skrifa::font::charmap::EncodingKind;
use skrifa::raw::ps::{PredefinedEncoding, agl};

/// Nombres de MacExpertEncoding desde el código 32 (ISO 32000-2, tabla D.4). Un
/// guion marca un código sin carácter.
const MAC_EXPERT: &str = "\
    space exclamsmall Hungarumlautsmall centoldstyle dollaroldstyle dollarsuperior \
    ampersandsmall Acutesmall parenleftsuperior parenrightsuperior twodotenleader \
    onedotenleader comma hyphen period fraction zerooldstyle oneoldstyle twooldstyle \
    threeoldstyle fouroldstyle fiveoldstyle sixoldstyle sevenoldstyle eightoldstyle \
    nineoldstyle colon semicolon - threequartersemdash - questionsmall - - - - Ethsmall - - \
    onequarter onehalf threequarters oneeighth threeeighths fiveeighths seveneighths \
    onethird twothirds - - - - - - ff fi fl ffi ffl parenleftinferior - parenrightinferior \
    Circumflexsmall hypheninferior Gravesmall Asmall Bsmall Csmall Dsmall Esmall Fsmall \
    Gsmall Hsmall Ismall Jsmall Ksmall Lsmall Msmall Nsmall Osmall Psmall Qsmall Rsmall \
    Ssmall Tsmall Usmall Vsmall Wsmall Xsmall Ysmall Zsmall colonmonetary onefitted rupiah \
    Tildesmall - - asuperior centsuperior - - - - Aacutesmall Agravesmall Acircumflexsmall \
    Adieresissmall Atildesmall Aringsmall Ccedillasmall Eacutesmall Egravesmall \
    Ecircumflexsmall Edieresissmall Iacutesmall Igravesmall Icircumflexsmall Idieresissmall \
    Ntildesmall Oacutesmall Ogravesmall Ocircumflexsmall Odieresissmall Otildesmall \
    Uacutesmall Ugravesmall Ucircumflexsmall Udieresissmall - eightsuperior fourinferior \
    threeinferior sixinferior eightinferior seveninferior Scaronsmall - centinferior \
    twoinferior - Dieresissmall - Caronsmall osuperior fiveinferior - commainferior \
    periodinferior Yacutesmall - dollarinferior - - Thornsmall - nineinferior zeroinferior \
    Zcaronsmall AEsmall Oslashsmall questiondownsmall oneinferior Lslashsmall - - - - - - \
    Cedillasmall - - - - - OEsmall figuredash hyphensuperior - - - - exclamdownsmall - \
    Ydieresissmall - onesuperior twosuperior threesuperior foursuperior fivesuperior \
    sixsuperior sevensuperior ninesuperior zerosuperior - esuperior rsuperior tsuperior - - \
    isuperior ssuperior dsuperior - - - - - lsuperior Ogoneksmall Brevesmall Macronsmall \
    bsuperior nsuperior msuperior commasuperior periodsuperior Dotaccentsmall Ringsmall \
";

/// Nombre de un carácter en MacExpertEncoding.
pub(super) fn expert(code: u8) -> Option<&'static str> {
    let index = usize::from(code).checked_sub(32)?;
    MAC_EXPERT
        .split_ascii_whitespace()
        .nth(index)
        .filter(|name| *name != "-")
}

#[derive(Default)]
pub(super) struct Simple {
    // Los códigos de una fuente simple ocupan un byte. Dejar vacía
    // la tabla cuando basta la codificación de la propia fuente.
    ids: Vec<Option<GlyphId>>,
    // Códigos sin nombre explícito ni entrada en cmap, en orden creciente.
    // Hasta consultar post, ids contiene la alternativa de cada uno.
    post: Vec<(u8, char)>,
    /// La primera llamada a `glyph_by_name` crea un índice en la cara,
    /// incluso si no encuentra el nombre. Recorrer `glyph_names` no lo crea.
    pub(super) name_index: bool,
}

impl Simple {
    fn by_name(&mut self, face: &skrifa::Font, name: &str) -> Option<GlyphId> {
        self.name_index = true;
        face.glyph_by_name(name)
    }

    pub fn insert(&mut self, code: u8, id: GlyphId) {
        if self.ids.is_empty() {
            self.ids.resize(256, None);
        }
        self.ids[usize::from(code)] = Some(id);
    }

    pub fn get(&self, code: u8) -> Option<GlyphId> {
        self.ids.get(usize::from(code)).copied().flatten()
    }

    pub fn glyph(&mut self, face: &skrifa::Font, code: u16) -> Option<GlyphId> {
        let code = u8::try_from(code).ok()?;
        // En muchas fuentes faltan códigos de control que nadie dibuja.
        // Solo recorrer los nombres si se pide un código pendiente.
        if !self.post.is_empty() && self.post.binary_search_by_key(&code, |p| p.0).is_ok() {
            // Una sola pasada para todos los pendientes. Guardar a lo sumo
            // 256 resultados, aunque la fuente tenga miles de nombres.
            let mut named: HashMap<_, _> = self
                .post
                .iter()
                .map(|&(_, ch)| (ch, GlyphId::NOTDEF))
                .collect();
            for (id, name) in face.glyph_names() {
                if id != GlyphId::NOTDEF
                    && let Some(ch) = agl::name_to_char(name.as_str())
                    && let Some(found) = named.get_mut(&ch)
                {
                    *found = id;
                }
            }
            for (key, ch) in std::mem::take(&mut self.post) {
                if let Some(&id) = named.get(&ch)
                    && id != GlyphId::NOTDEF
                {
                    self.insert(key, id);
                }
            }
        }
        self.get(code)
    }

    pub fn bytes(&self) -> usize {
        self.ids.capacity() * size_of::<Option<GlyphId>>()
            + self.post.capacity() * size_of::<(u8, char)>()
    }
}

pub(super) fn simple(
    doc: &Document,
    d: &Dict,
    face: &skrifa::Font,
    embedded: bool,
    unicode_map: &mut HashMap<u32, String>,
) -> Result<Simple> {
    let mut ids = Simple::default();
    let enc = d.opt("Encoding").map(|v| doc.resolve(v)).transpose()?;
    let (base, changes) = match &enc {
        None => (None, None),
        Some(Value::Dict(dict)) => (dict.opt("BaseEncoding"), dict.opt("Differences")),
        Some(name) => (Some(name), None),
    };
    let standard = base.is_none()
        && d.opt("Subtype").and_then(|v| v.name().ok()) == Some(b"Type1")
        && d.opt("BaseFont")
            .and_then(|v| v.name().ok())
            .is_some_and(|name| {
                [b"Helvetica".as_slice(), b"Times", b"Courier"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
            })
        && d.opt("FontDescriptor").is_none()
        || base.is_none() && !embedded && !symbolic(doc, d)?;
    let cmap = face.charmap();
    let mut builtin_text = HashMap::new();
    let mut names = HashMap::<u8, String>::new();
    match base.map(Value::name).transpose()? {
        Some(b"WinAnsiEncoding") => {
            // WinAnsi no asigna el código cero. Para una Type 1 de base
            // sin métricas, usar el avance del espacio y no el de .notdef
            // de la sustituta. Differences, si existe, se aplica después.
            if !embedded
                && d.opt("Subtype").and_then(|v| v.name().ok()) == Some(b"Type1")
                && d.opt("BaseFont")
                    .and_then(|v| v.name().ok())
                    .is_some_and(substitute::is_standard)
                && d.opt("Widths").is_none()
                && d.opt("FontDescriptor").is_none()
                && !unicode_map.contains_key(&0)
                && let Some(space) = cmap.map_unicode(' ')
            {
                ids.insert(0, space);
            }
        }
        Some(b"MacRomanEncoding") => {
            use skrifa::raw::tables::name::MacRomanMapping;
            // ASCII coincide con WinAnsi. Para los demás códigos separamos
            // la selección del contorno del texto que puede aportar ToUnicode.
            for code in 128..=255u8 {
                let ch = if code == 0xdb {
                    '¤'
                } else {
                    MacRomanMapping.decode(code)
                };
                let key = u16::from(code);
                ids.insert(code, cmap.map_unicode(ch).unwrap_or(GlyphId::NOTDEF));
                builtin_text.insert(key, ch.to_string());
            }
        }
        Some(b"MacExpertEncoding") => {
            for code in 32..=255 {
                if let Some(name) = expert(code) {
                    names.insert(code, name.to_owned());
                }
            }
        }
        _ if standard || base.and_then(|v| v.name().ok()) == Some(b"StandardEncoding") => {
            for code in 0..=255 {
                let name = PredefinedEncoding::Standard.name(code);
                if name != ".notdef" && !name.is_empty() {
                    names.insert(code, name.to_owned());
                }
            }
        }
        None | Some(b"NULL" | b"Identity-H") => {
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
                // Los huecos de StandardEncoding no son códigos WinAnsi.
                // Una entrada del programa o de Differences tiene prioridad.
                if enc.kind() == EncodingKind::AdobeStandard {
                    for code in 0..=255u8 {
                        if PredefinedEncoding::Standard.name(code) == ".notdef" {
                            ids.insert(code, GlyphId::NOTDEF);
                        }
                    }
                }
                for (key, id) in cmap.codes(enc) {
                    if key > 255 {
                        continue;
                    }
                    let code = key as u16;
                    ids.insert(code as u8, id);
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
                names.insert(code as u8, name.to_owned());
                code += 1;
            }
        }
    }
    let sfnt = match embedded {
        true => embedded_truetype(doc, d)?,
        false => None,
    };
    for (&code, name) in &names {
        let chars: String = agl::name_to_chars(name).collect();
        if !chars.is_empty() {
            unicode_map
                .entry(code.into())
                .or_insert_with(|| chars.clone());
        }
        if sfnt.is_none() {
            let id = ids
                .by_name(face, name)
                .or_else(|| chars.chars().next().and_then(|ch| cmap.map_unicode(ch)));
            ids.insert(code, id.unwrap_or(GlyphId::NOTDEF));
        }
    }
    for (code, text) in builtin_text {
        unicode_map.entry(code.into()).or_insert(text);
    }
    match sfnt {
        Some(flags) => truetype(face, enc.as_ref(), &names, flags),
        None => Ok(ids),
    }
}

/// Si una fuente usa sus propios códigos en vez de los del alfabeto latino. Lo
/// tiene que negar su descriptor.
fn symbolic(doc: &Document, d: &Dict) -> Result<bool> {
    let Some(descriptor) = d.opt("FontDescriptor") else {
        return Ok(true);
    };
    let known = d.opt("BaseFont").and_then(|v| v.name().ok());
    if known.is_some_and(|name| symbols::family(name).is_some()) {
        return Ok(true);
    }
    let descriptor = doc.resolve(descriptor)?;
    let flags = descriptor.dict()?.opt("Flags").and_then(|v| v.uint().ok());
    Ok(flags.is_none_or(|flags| flags & 0b10_0100 != 0b10_0000))
}

/// Flags de una fuente simple TrueType que trae su archivo.
fn embedded_truetype(doc: &Document, d: &Dict) -> Result<Option<usize>> {
    let Some(descriptor) = d.opt("FontDescriptor") else {
        return Ok(None);
    };
    let descriptor = doc.resolve(descriptor)?;
    let descriptor = descriptor.dict()?;
    let embedded = ["FontFile2", "FontFile3"].iter();
    let embedded = embedded.filter_map(|key| descriptor.opt(key)).count() != 0;
    if !embedded || d.req("Subtype")?.name()? != b"TrueType" {
        return Ok(None);
    }
    let flags = descriptor.opt("Flags").and_then(|v| v.uint().ok());
    Ok(Some(flags.unwrap_or(0)))
}

/// Glifo de un nombre que solo dice su número, como `g5167`. Lo escriben
/// algunos generadores cuando la fuente no trae los nombres.
fn numbered(name: &str, face: &skrifa::Font) -> Option<GlyphId> {
    let digits = ["glyph", "gid", "g"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))?;
    let id: u32 = digits.parse().ok()?;
    (id != 0 && id < face.num_glyphs()).then(|| GlyphId::new(id))
}

/// Selección de glifos de una fuente TrueType incrustada (ISO 32000-2, 9.6.5.4).
/// Recibe los nombres que fijan Encoding y Differences.
fn truetype(
    face: &skrifa::Font,
    encoding: Option<&Value>,
    names: &HashMap<u8, String>,
    flags: usize,
) -> Result<Simple> {
    use skrifa::raw::tables::name::MacRomanMapping;
    let cmap = face.charmap();
    let table = |ids| cmap.encodings().find(|e| e.sfnt_ids() == Some(ids));
    let (symbol, roman) = (table((3, 0)), table((1, 0)));
    let wide = [(3, 10), (3, 1), (0, 4), (0, 3), (0, 2), (0, 1), (0, 0)];
    let wide = wide.into_iter().find_map(table);
    let known = |id: GlyphId| (id != GlyphId::NOTDEF).then_some(id);
    // Las tablas (3, 0) y (1, 0) reciben el código sin traducir.
    let raw = |code: u16| {
        let symbol = symbol.and_then(|e| {
            let mut ranges = [0, 0xf000, 0xf100, 0xf200].into_iter();
            ranges.find_map(|high| cmap.map_code(e, high | u32::from(code)).and_then(known))
        });
        symbol.or_else(|| cmap.map_code(roman?, u32::from(code)).and_then(known))
    };
    // Si no hay ninguna de las dos, el código vale como carácter.
    let alone = |code: u16| match (symbol, roman) {
        (None, None) => cmap.map_code(wide?, u32::from(code)).and_then(known),
        _ => None,
    };
    let by_char = |ch: char| {
        if let Some(e) = wide {
            return cmap.map_code(e, u32::from(ch)).and_then(known);
        }
        let code = (0..=255u8).find(|&code| MacRomanMapping.decode(code) == ch)?;
        cmap.map_code(roman?, u32::from(code)).and_then(known)
    };
    let base = match encoding {
        Some(Value::Dict(dict)) => dict.opt("BaseEncoding"),
        other => other,
    };
    let base = base.map(Value::name).transpose()?;
    let named = matches!(encoding, Some(Value::Name(_)));
    let symbolic = flags & 4 != 0;
    // Con Symbolic se ignora Encoding, salvo que sea un nombre y la fuente
    // tenga una tabla Unicode a la que aplicarlo.
    let by_name = if symbolic {
        named && (wide.is_some() || symbol.is_none())
    } else {
        encoding.is_some() || flags & 32 != 0
    };
    let mut ids = Simple::default();
    for code in 0..=255u8 {
        let key = u16::from(code);
        let fill = match base {
            Some(b"MacRomanEncoding") => MacRomanMapping.decode(code),
            None if encoding.is_some() => {
                agl::name_to_char(PredefinedEncoding::Standard.name(code))
                    .unwrap_or_else(|| unicode(code, true))
            }
            _ => unicode(code, true),
        };
        let mut through_name = || match names.get(&code) {
            Some(name) => agl::name_to_chars(name)
                .next()
                .and_then(by_char)
                .or_else(|| ids.by_name(face, name))
                .or_else(|| numbered(name, face))
                // Un espacio que la fuente no trae no es otro carácter.
                .or_else(|| (name == "space").then_some(GlyphId::NOTDEF)),
            None => by_char(fill).or_else(|| {
                ids.post.push((code, fill));
                None
            }),
        };
        let id = if by_name {
            through_name().or_else(|| raw(key))
        } else {
            raw(key)
                .or_else(|| names.get(&code).and_then(|_| through_name()))
                .or_else(|| alone(key).or_else(|| by_char(fill)))
        };
        // WinAnsi repite el espacio y el guion en otros dos códigos (D.2).
        let twin = || match fill {
            '\u{a0}' => by_char(' '),
            '\u{ad}' => by_char('-'),
            _ => None,
        };
        ids.insert(code, id.or_else(twin).unwrap_or(GlyphId::NOTDEF));
    }
    Ok(ids)
}

#[test]
fn post_is_read_only_when_a_missing_code_is_requested() {
    let face =
        skrifa::Font::new(substitute::lookup(b"Helvetica", None, false).unwrap(), 0).unwrap();
    let win = Value::Name(b"WinAnsiEncoding".to_vec());
    let mut codes = truetype(&face, Some(&win), &HashMap::new(), 32).unwrap();
    let pending = codes.bytes();
    assert!(pending > 0);
    assert_eq!(codes.glyph(&face, 65), face.charmap().map_unicode('A'));
    assert_eq!(codes.bytes(), pending);
    let key = u16::from(codes.post[0].0);
    let glyph = codes.glyph(&face, key);
    assert!(codes.post.is_empty());
    assert!(!codes.name_index);
    assert!(codes.bytes() < pending);
    assert_eq!(codes.glyph(&face, key), glyph);
}

#[test]
fn only_a_name_lookup_builds_the_index_even_if_the_name_is_missing() {
    let face =
        skrifa::Font::new(substitute::lookup(b"Helvetica", None, false).unwrap(), 0).unwrap();
    let win = Value::Name(b"WinAnsiEncoding".to_vec());
    let mut names = HashMap::from([(65, "A".to_owned())]);
    // La tabla Unicode ya tiene la A. No hace falta buscarla por nombre.
    let mapped = truetype(&face, Some(&win), &names, 32).unwrap();
    assert!(!mapped.name_index);
    names.insert(65, "NombreInexistente".to_owned());
    let missing = truetype(&face, Some(&win), &names, 32).unwrap();
    assert!(missing.name_index);
}

#[test]
fn simple_codes_keep_missing_entries_distinct_from_notdef() {
    let mut codes = Simple::default();
    assert_eq!(codes.bytes(), 0);
    codes.insert(0, GlyphId::NOTDEF);
    codes.insert(255, GlyphId::new(9));
    assert_eq!(codes.get(0), Some(GlyphId::NOTDEF));
    assert_eq!(codes.get(1), None);
    assert_eq!(codes.get(255), Some(GlyphId::new(9)));
}
