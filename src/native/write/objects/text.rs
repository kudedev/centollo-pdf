//! Selección conservadora de operadores de texto. La sustitución conserva el
//! estado original de fuente y pintura y no inventa códigos de fuentes parciales.
use super::super::super::text::{FontKey, Fonts, Text, unicode};
use super::{Dict, Document, Error, Keys, Matrix, ObjectKind, Page, Result, Value, scan::numbers};

#[derive(Clone, Default)]
pub(super) struct State {
    params: Text,
    pub(super) font: Option<Vec<u8>>,
}
impl State {
    #[cfg(all(feature = "arabic", feature = "cjk"))]
    pub(super) fn horizontal(&self) -> f64 {
        self.params.horizontal * 100.
    }
    #[cfg(all(feature = "arabic", feature = "cjk"))]
    pub(super) fn spacing(&self) -> f64 {
        self.params.spacing
    }
    pub fn clips(&self) -> bool {
        self.params.mode >= 4
    }
}

#[derive(Default)]
pub(super) struct Lines {
    active: bool,
    positioned: bool,
    pub(super) line: Matrix,
    sources: std::collections::BTreeMap<Vec<u8>, Option<Source>>,
}

struct Source {
    name: String,
    id: FontKey,
    encoding: Encoding,
}

fn load_font(doc: &Document, page: &Page, fonts: &mut Fonts, key: &[u8]) -> Result<Option<Source>> {
    let res = doc.resolve(page.resources.req("Font")?)?;
    let source = res.dict()?.get(key).ok_or(Error::Pdf("fuente"))?;
    let d = doc.resolve(source)?;
    let dict = d.dict()?;
    let standard = base_font(dict);
    if standard.is_none()
        && !(dict.opt("ToUnicode").is_some()
            && dict.opt("Subtype").and_then(|v| v.name().ok()) == Some(b"Type0")
            && matches!(dict.opt("Encoding"), Some(Value::Ref(_))))
    {
        return Ok(None);
    }
    let id = match fonts.select(doc, &page.resources, key) {
        Ok(id) => id,
        Err(Error::Unsupported(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let (font, encoding) = if let Some(known) = standard {
        known
    } else if let Some((wide, vertical)) = fonts.custom_format(id) {
        let font = std::str::from_utf8(dict.req("BaseFont")?.name()?)
            .map_err(|_| Error::Pdf("nombre de fuente"))?;
        (
            font,
            Encoding::Subset {
                wide,
                vertical,
                codes: Default::default(),
            },
        )
    } else {
        return Ok(None);
    };
    if font.len() > 512 {
        return Err(Error::Limit("nombre de fuente"));
    }
    Ok(Some(Source {
        name: font.to_owned(),
        id,
        encoding,
    }))
}

fn allowed(b: u8, win: bool) -> bool {
    if win {
        unicode(b, false) != '\u{fffd}'
    } else {
        (32..=126).contains(&b) && !matches!(b, b'\'' | b'`')
    }
}

#[derive(Debug, Clone)]
pub(super) enum Encoding {
    Simple(bool),
    // Reconstruir únicamente códigos cuyo uso ha quedado demostrado en este fragmento.
    Subset {
        wide: bool,
        vertical: bool,
        codes: std::collections::BTreeMap<char, u32>,
    },
}
impl Encoding {
    pub fn encode(&self, value: &str) -> Result<Vec<u8>> {
        if value.is_empty() || value.len() > 4096 {
            return Err(Error::Limit("texto de sustitución"));
        }
        let win = match self {
            Self::Subset { wide, codes, .. } => {
                let mut bytes = Vec::new();
                for ch in value.chars() {
                    let code = codes
                        .get(&ch)
                        .ok_or(Error::Unsupported("glifo ausente del fragmento"))?;
                    if *code > u16::MAX as u32 {
                        bytes.extend_from_slice(&code.to_be_bytes());
                    } else if *wide {
                        bytes.extend_from_slice(&(*code as u16).to_be_bytes());
                    } else {
                        bytes.push(*code as u8);
                    }
                }
                return Ok(bytes);
            }
            Self::Simple(win) => *win,
        };
        value
            .chars()
            .map(|ch| {
                let byte = if ch.is_ascii() {
                    Some(ch as u8)
                } else if win {
                    (128..=255).find(|b| unicode(*b, false) == ch)
                } else {
                    None
                };
                byte.filter(|&b| allowed(b, win))
                    .ok_or(Error::Unsupported("carácter no representable en la fuente"))
            })
            .collect()
    }
}
pub(super) fn base_font(d: &Dict) -> Option<(&str, Encoding)> {
    let font = std::str::from_utf8(d.req("BaseFont").ok()?.name().ok()?).ok()?;
    #[cfg(feature = "cjk")]
    if d.req("Subtype").ok()?.name().ok()? == b"Type0"
        && let Ok(cmap) = d.req("Encoding").ok()?.name()
        && cmap.starts_with(b"Uni")
        && (cmap.ends_with(b"-V") || cmap.ends_with(b"-H"))
    {
        // Fonts::select valida el mapa nombrado y carga las métricas CID.
        return Some((
            font,
            Encoding::Subset {
                wide: true,
                vertical: cmap.ends_with(b"-V"),
                codes: Default::default(),
            },
        ));
    }
    if d.opt("ToUnicode").is_some() {
        let wide = match d.req("Subtype").ok()?.name().ok()? {
            b"Type1" | b"TrueType" => false,
            b"Type0"
                if matches!(
                    d.req("Encoding").ok()?.name().ok()?,
                    b"Identity-H" | b"Identity-V"
                ) =>
            {
                true
            }
            _ => return None,
        };
        return Some((
            font,
            Encoding::Subset {
                wide,
                vertical: wide && d.req("Encoding").ok()?.name().ok()? == b"Identity-V",
                codes: Default::default(),
            },
        ));
    }
    if d.req("Subtype").ok()?.name().ok()? != b"Type1"
        || ["ToUnicode", "FontDescriptor", "Widths"]
            .iter()
            .any(|k| d.opt(k).is_some())
    {
        return None;
    }
    if matches!(font, "Symbol" | "ZapfDingbats") && d.opt("Encoding").is_none() {
        return Some((
            font,
            Encoding::Subset {
                wide: false,
                vertical: false,
                codes: Default::default(),
            },
        ));
    }
    if !matches!(
        font,
        "Helvetica"
            | "Helvetica-Bold"
            | "Helvetica-Oblique"
            | "Helvetica-BoldOblique"
            | "Times-Roman"
            | "Times-Bold"
            | "Times-Italic"
            | "Times-BoldItalic"
            | "Courier"
            | "Courier-Bold"
            | "Courier-Oblique"
            | "Courier-BoldOblique"
    ) {
        return None;
    }
    let win = match d.opt("Encoding").map(Value::name).transpose().ok()? {
        Some(b"WinAnsiEncoding") => true,
        None | Some(b"StandardEncoding") => false,
        _ => return None,
    };
    Some((font, Encoding::Simple(win)))
}

impl Lines {
    pub(super) fn step(&mut self, state: &mut State, op: &[u8], args: &[Value]) -> Result<bool> {
        let t = &mut state.params;
        match op {
            b"BT" => {
                self.active = true;
                self.positioned = true;
                self.line = Matrix::default();
            }
            b"ET" => self.active = false,
            b"gs" => state.font = None,
            b"Tf" => {
                let [Value::Name(key), size] = args else {
                    return Err(Error::Pdf("Tf"));
                };
                if key.len() > 512 {
                    return Err(Error::Limit("nombre de fuente"));
                }
                state.font = Some(key.clone());
                t.size = size.number()?;
            }
            b"TL" => t.lead = numbers::<1>(args)?[0],
            b"Tm" => {
                self.line = Matrix(numbers(args)?);
                self.positioned = true;
            }
            b"Td" | b"TD" | b"T*" | b"'" | b"\"" => {
                let [x, y] = if matches!(op, b"Td" | b"TD") {
                    numbers(args)?
                } else {
                    [0., -t.lead]
                };
                if op == b"TD" {
                    t.lead = -y;
                }
                self.line = self.line.concat(Matrix([1., 0., 0., 1., x, y]));
                self.positioned = !matches!(op, b"'" | b"\"");
                if op == b"\"" {
                    let [word, spacing, _] = args else {
                        return Err(Error::Pdf("espaciado"));
                    };
                    t.word = word.number()?;
                    t.spacing = spacing.number()?;
                }
            }
            b"Tw" => t.word = numbers::<1>(args)?[0],
            b"Tc" => t.spacing = numbers::<1>(args)?[0],
            b"Ts" => t.rise = numbers::<1>(args)?[0],
            b"Tz" => t.horizontal = numbers::<1>(args)?[0] / 100.,
            b"Tr" => {
                let [mode] = args else {
                    return Err(Error::Pdf("Tr"));
                };
                t.mode = mode.uint()?;
            }
            b"Tj" | b"TJ" => {
                let ready = self.positioned;
                self.positioned = false;
                return Ok(self.active && ready && t.mode <= 2 && t.size > 0.);
            }
            _ => {}
        }
        Ok(false)
    }

    pub(super) fn describe(
        &mut self,
        doc: &Document,
        page: &Page,
        fonts: &mut Fonts,
        state: &State,
        matrix: Matrix,
        args: &[Value],
    ) -> Result<Option<(ObjectKind, Matrix, Encoding)>> {
        let Some(key) = state.font.as_ref() else {
            return Ok(None);
        };
        if !self.sources.contains_key(key) {
            if self.sources.len() >= 128 {
                return Err(Error::Limit("fuentes de edición"));
            }
            self.sources
                .insert(key.clone(), load_font(doc, page, fonts, key)?);
        }
        let Some(source) = &self.sources[key] else {
            return Ok(None);
        };
        let id = source.id;
        let mut encoding = source.encoding.clone();
        let wide = matches!(encoding, Encoding::Subset { wide: true, .. });
        let vertical = matches!(encoding, Encoding::Subset { vertical: true, .. });
        let mut origin = None;
        let values = match args {
            [Value::Array(items)] => items.as_slice(),
            [Value::Bytes(_)] => args,
            _ => return Ok(None),
        };
        let t = &state.params;
        let mut value = String::new();
        let mut advance = 0.;
        for item in values {
            match item {
                Value::Bytes(bytes) => {
                    if wide && !bytes.len().is_multiple_of(2) {
                        return Ok(None);
                    }
                    let mut rest = bytes.as_slice();
                    while !rest.is_empty() {
                        let head = rest;
                        let glyph = rest
                            .split_off(..if wide { 2 } else { 1 })
                            .ok_or(Error::Pdf("cadena de edición"))?;
                        if value.len() >= 4096 {
                            return Ok(None);
                        }
                        let code = if wide {
                            u16::from_be_bytes([glyph[0], glyph[1]])
                        } else {
                            u16::from(glyph[0])
                        };
                        let (code, mapped, mut width) = fonts.editing_glyph(id, code, &mut rest)?;
                        // Conservar los bytes del CMap, no el CID interno. Un
                        // carácter suplementario UTF-16 ocupa cuatro bytes.
                        let raw = head[..head.len() - rest.len()]
                            .iter()
                            .fold(0u32, |n, &b| n << 8 | u32::from(b));
                        if vertical {
                            let [dy, vx, vy] = fonts.editing_vertical_metrics(id, code)?;
                            origin.get_or_insert([vx, vy]);
                            width = dy;
                        }
                        let ch = match &mut encoding {
                            Encoding::Simple(win) if allowed(glyph[0], *win) => {
                                unicode(glyph[0], false)
                            }
                            Encoding::Simple(_) => return Ok(None),
                            Encoding::Subset { codes, .. } => {
                                let Some(ch) = mapped else {
                                    return Ok(None);
                                };
                                if ch.is_control()
                                    || ch == char::REPLACEMENT_CHARACTER
                                    || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                                    || codes.insert(ch, raw).is_some_and(|v| v != raw)
                                {
                                    return Ok(None);
                                }
                                ch
                            }
                        };
                        value.push(ch);
                        advance += width * t.size
                            + t.spacing
                            + if !wide && glyph[0] == 32 { t.word } else { 0. };
                    }
                }
                Value::Num(k) if !value.is_empty() || *k == 0. => advance -= k * t.size / 1000.,
                _ => return Ok(None),
            }
        }
        let local = if let Some([vx, vy]) = origin {
            Matrix([
                t.size * t.horizontal,
                0.,
                0.,
                advance,
                -vx * t.size * t.horizontal,
                t.rise + (1. - vy) * t.size,
            ])
        } else {
            Matrix([
                advance * t.horizontal,
                0.,
                0.,
                t.size,
                0.,
                t.rise - 0.2 * t.size,
            ])
        };
        let map = matrix.concat(self.line).concat(local);
        if value.is_empty() || map.inverse().is_none() {
            return Ok(None);
        }
        Ok(Some((
            ObjectKind::Text {
                value,
                font: source.name.clone(),
                size: t.size,
            },
            map,
            encoding,
        )))
    }
}
