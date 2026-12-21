//! Composición horizontal y vertical en coordenadas locales del objeto original.
use super::*;
use harfrust::{Buffer, Direction, ShaperFont};
use std::sync::OnceLock;
use unicode_bidi::ParagraphBidiInfo;
use unicode_segmentation::UnicodeSegmentation;

const FACES: [&str; 4] = [
    "LiberationSans",
    "NotoSansArabic-Regular",
    "DroidSansFallback",
    "DejaVuSans",
];
fn bytes(face: usize) -> Result<&'static [u8]> {
    match face {
        0 => Ok(include_bytes!(
            "../../../../assets/liberation/LiberationSans-Regular.ttf"
        )),
        1 => Ok(include_bytes!(
            "../../../../assets/arabic/NotoSansArabic-Regular.ttf"
        )),
        3 => Ok(include_bytes!("../../../../assets/symbols/DejaVuSans.ttf")),
        _ => crate::native::text::cjk::font_bytes(),
    }
}

fn font(face: usize) -> Result<&'static harfrust::Font> {
    static FONTS: [std::sync::OnceLock<Option<harfrust::Font>>; 4] =
        [const { std::sync::OnceLock::new() }; 4];
    FONTS[face]
        .get_or_init(|| harfrust::Font::new(bytes(face).ok()?, 0))
        .as_ref()
        .ok_or(Error::Pdf("fuente de composición"))
}

fn family(c: char) -> usize {
    match c as u32 {
        0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff | 0xfb50..=0xfdff | 0xfe70..=0xfefc => 1,
        0x2e80..=0x9fff
        | 0xac00..=0xd7af
        | 0xf900..=0xfaff
        | 0xff00..=0xffef
        | 0x20000..=0x323af => 2,
        _ => 0,
    }
}

fn select_face(c: char) -> Result<usize> {
    use skrifa::MetadataProvider;
    let preferred = family(c);
    // Las caras ya están incluidas en la distribución. No depender de las
    // fuentes del sistema para la cobertura de símbolos y escritura mixta.
    if c.is_ascii() {
        return Ok(preferred);
    }
    for index in [preferred, 3, 0, 2, 1] {
        static MAPS: [OnceLock<Option<skrifa::charmap::Charmap<'static>>>; 4] =
            [const { OnceLock::new() }; 4];
        let map = MAPS[index]
            .get_or_init(|| Some(skrifa::FontRef::new(bytes(index).ok()?).ok()?.charmap()))
            .as_ref()
            .ok_or(Error::Pdf("fuente de sustitución"))?;
        if map.map(c).is_some_and(|id| id.to_u32() != 0) {
            return Ok(index);
        }
    }
    Err(Error::Unsupported("carácter sin fuente de sustitución"))
}

fn register_subset(
    rev: &mut Revision,
    page: &mut Page,
    face: usize,
    glyphs: &[PositionedGlyph],
    vertical: bool,
) -> Result<(String, Vec<usize>)> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut ids = subsetter::GlyphRemapper::new();
    let mapped: Vec<_> = glyphs
        .iter()
        .map(|g| PositionedGlyph {
            id: ids.remap(g.id),
            unicode: g.unicode.clone(),
            baseline: g.baseline,
        })
        .collect();
    let data =
        subsetter::subset(bytes(face)?, 0, &ids).map_err(|_| Error::Pdf("subconjunto TrueType"))?;
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    let prefix: String = h.finish().to_le_bytes()[..6]
        .iter()
        .map(|v| char::from(b'A' + v % 26))
        .collect();
    glyphs::register(
        rev,
        page,
        &data,
        &format!("{prefix}+{}", FACES[face]),
        &mapped,
        vertical,
    )
}

struct Placed {
    face: usize,
    start: usize,
    advance: f64,
    glyph: PositionedGlyph,
}

struct Row {
    width: f64,
    glyphs: Vec<Placed>,
}
impl Row {
    fn shape(text: &str, size: f64, base: unicode_bidi::Level, vertical: bool) -> Result<Self> {
        let mut row = Self {
            width: 0.,
            glyphs: Vec::new(),
        };
        if text.is_empty() {
            return Ok(row);
        }
        let bidi = ParagraphBidiInfo::new(text, Some(base));
        let (levels, ranges) = bidi.visual_runs(0..text.len());
        for range in ranges {
            let rtl = levels[range.start].is_rtl();
            let mut pieces: Vec<(usize, Range<usize>)> = Vec::new();
            for (i, g) in text[range.clone()].grapheme_indices(true) {
                let c = g.chars().next().ok_or(Error::Pdf("grafema"))?;
                let face = select_face(c)?;
                let start = i + range.start;
                if let Some((last, span)) = pieces.last_mut()
                    && *last == face
                {
                    span.end = start + g.len();
                } else {
                    pieces.push((face, start..start + g.len()));
                }
            }
            if rtl {
                pieces.reverse();
            }
            for (face, r) in pieces {
                let font = ShaperFont::new(font(face)?);
                let mut buf = Buffer::new();
                let s = &text[r.clone()];
                buf.push_str(s);
                buf.set_direction(if vertical {
                    Direction::TopToBottom
                } else if rtl {
                    Direction::RightToLeft
                } else {
                    Direction::LeftToRight
                });
                buf.guess_segment_properties();
                harfrust::shape(&font, &mut buf, Default::default())
                    .map_err(|_| Error::Pdf("composición Unicode"))?;
                let factor = size / f64::from(font.units_per_em());
                let infos = buf.glyph_infos();
                let mut ends: Vec<_> = infos.iter().map(|g| g.cluster as usize).collect();
                ends.push(s.len());
                ends.sort_unstable();
                ends.dedup();
                for (i, (info, p)) in infos.iter().zip(buf.glyph_positions()).enumerate() {
                    let id = u16::try_from(info.glyph_id).map_err(|_| Error::Pdf("glifo"))?;
                    if id == 0 {
                        return Err(Error::Unsupported(
                            "glifo ausente en la fuente de sustitución",
                        ));
                    }
                    let a = info.cluster as usize;
                    let unicode = if i > 0 && infos[i - 1].cluster == info.cluster {
                        String::new()
                    } else {
                        let b = *ends
                            .get(ends.partition_point(|v| *v <= a))
                            .ok_or(Error::Pdf("grupo de glifos"))?;
                        s.get(a..b).ok_or(Error::Pdf("grupo de glifos"))?.to_owned()
                    };
                    if unicode.len() > 256 {
                        return Err(Error::Limit("secuencia Unicode"));
                    }
                    let x = f64::from(p.x_offset) * factor;
                    let y = f64::from(p.y_offset) * factor;
                    let (advance, baseline) = if vertical {
                        // Las celdas CJK se alinean por el origen de Identity-V.
                        // Los centros de los contornos pueden variar mucho incluso
                        // entre dos ideogramas de la misma altura nominal.
                        if p.y_advance == 0 {
                            return Err(Error::Unsupported("marca vertical sin avance"));
                        }
                        (size, [0., -row.width])
                    } else {
                        (f64::from(p.x_advance) * factor, [row.width + x, y])
                    };
                    let glyph = PositionedGlyph {
                        id,
                        unicode,
                        baseline,
                    };
                    row.glyphs.push(Placed {
                        face,
                        start: r.start + a,
                        advance,
                        glyph,
                    });
                    row.width += advance;
                }
            }
        }
        // El flujo guarda el orden lógico y la matriz de cada glifo su lugar visual.
        row.glyphs.sort_by_key(|g| g.start);
        Ok(row)
    }
}

pub(in crate::native::write) struct Block {
    vertical: bool,
    angle: f64,
    size: f64,
    fonts: [Vec<PositionedGlyph>; 4],
    order: Vec<(usize, usize, usize)>,
    lines: usize,
}

impl Block {
    fn append(&mut self, row: Row, leading: f64, width: f64, rtl: bool) -> Result<()> {
        if row.width > width + 0.001 {
            return Err(Error::Unsupported("línea más ancha que el bloque"));
        }
        if self.lines >= 256 || self.order.len() + row.glyphs.len() > 16384 {
            return Err(Error::Limit("bloque compuesto"));
        }
        for Placed {
            face, mut glyph, ..
        } in row.glyphs
        {
            glyph.baseline[usize::from(!self.vertical)] -= self.lines as f64 * leading;
            if rtl {
                glyph.baseline[0] += width - row.width;
            }
            self.order.push((face, self.fonts[face].len(), self.lines));
            self.fonts[face].push(glyph);
        }
        self.lines += 1;
        Ok(())
    }

    fn paragraph(&mut self, text: &str, leading: f64, width: f64) -> Result<()> {
        let base = ParagraphBidiInfo::new(text, None).paragraph_level;
        let row = Row::shape(text, self.size, base, self.vertical)?;
        if row.width <= width {
            return self.append(row, leading, width, base.is_rtl());
        }
        // Solo cortar en límites de palabra y de grupo de glifos. Las
        // ligaduras y las marcas no se dividen al cambiar de línea.
        let mut cuts = vec![0];
        let mut advance = 0.;
        let mut preferred = None;
        let mut emergency = None;
        let mut previous = None;
        let breakable = |c: char| c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{202f}');
        for group in row.glyphs.chunk_by(|a, b| a.start == b.start) {
            let at = group[0].start;
            let c = text[at..]
                .chars()
                .next()
                .ok_or(Error::Pdf("grupo de glifos"))?;
            // Evitar partir parejas inseparables, cerrar la línea con un
            // paréntesis de apertura o empezar la columna con puntuación.
            let fixed = |v| matches!(v, '\u{a0}' | '\u{202f}' | '\u{2011}');
            if let Some(prev) = previous
                && !fixed(prev)
                && !fixed(c)
                && !"([{«¿¡（「『【〈《〔〖‘“".contains(prev)
                && !")]}».,:;!?、。，；：！？）」』】〉》〕〗’”؛،؟٪٫٬ー々ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ".contains(c)
                && !(matches!(prev,'٫'|'٬') && c.is_numeric())
            {
                emergency = Some((at, advance));
                // Se puede dividir una cifra mayor que la línea, pero se
                // prefiere llevar el número completo a la siguiente.
                if (breakable(c) || group[0].face == 2 || matches!(prev, '-' | '‐'))
                    && !(prev.is_numeric() && c.is_numeric()) {
                    preferred = emergency;
                }
            }
            previous = Some(c);
            let delta = group.iter().map(|g| g.advance).sum::<f64>();
            if advance + delta > width && !breakable(c) {
                let after_last = |(i, used): &(usize, f64)| {
                    *i > *cuts.last().unwrap() && advance - used + delta <= width + 0.001
                };
                let (cut, used) = preferred
                    .take()
                    .filter(after_last)
                    .or_else(|| emergency.filter(after_last))
                    .ok_or(Error::Unsupported("ancho del bloque"))?;
                cuts.push(cut);
                advance -= used;
                emergency = emergency
                    .filter(|(i, _)| *i > cut)
                    .map(|(i, w)| (i, w - used));
            }
            advance += delta;
        }
        cuts.push(text.len());
        for span in cuts.windows(2) {
            let line = text[span[0]..span[1]].trim_matches(breakable);
            if !line.is_empty() {
                self.append(
                    Row::shape(line, self.size, base, self.vertical)?,
                    leading,
                    width,
                    base.is_rtl(),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn write(
        &self,
        rev: &mut Revision,
        page: &mut Page,
        site: &Site,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let Target::Text {
            key,
            line,
            horizontal,
            spacing,
            size,
            ..
        } = &site.target
        else {
            return Err(Error::Pdf("bloque de texto"));
        };
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let oriented = line.concat(Matrix([cos, sin, -sin, cos, 0., 0.]));
        let mut resources = [const { None }; 4];
        for (face, glyphs) in self.fonts.iter().enumerate() {
            if !glyphs.is_empty() {
                resources[face] = Some(register_subset(rev, page, face, glyphs, self.vertical)?);
            }
        }
        let matrix = |out: &mut Vec<u8>, m: Matrix| -> Result<()> {
            if m.0.iter().any(|v| !v.is_finite() || v.abs() > 1.1e9) {
                return Err(Error::Size);
            }
            let [a, b, c, d, e, f] = m.0;
            writeln!(out, "{a} {b} {c} {d} {e} {f} Tm")?;
            Ok(())
        };
        if !horizontal.is_finite() || horizontal.abs() > 1.1e9 {
            return Err(Error::Size);
        }
        if !spacing.is_finite() || spacing.abs() > 1.1e9 {
            return Err(Error::Size);
        }
        writeln!(out, "100 Tz 0 Tc")?;
        for run in self.order.chunk_by(|a, b| a.0 == b.0 && a.2 == b.2) {
            let face = run[0].0;
            let (label, codes) = resources[face].as_ref().ok_or(Error::Render)?;
            writeln!(out, "/{label} {} Tf", self.size)?;
            if self.vertical {
                let [x, y] = self.fonts[face][run[0].1].baseline;
                matrix(out, oriented.concat(Matrix([1., 0., 0., 1., x, y])))?;
                write!(out, "<")?;
                for &(_, i, _) in run {
                    write!(out, "{:04X}", codes[i])?;
                }
                writeln!(out, "> Tj")?;
                continue;
            }
            // La posición de cada marca árabe se fija por separado. Sin
            // ActualText algunos lectores añaden espacios dentro de la palabra.
            let rtl = face == 1;
            if rtl {
                let logical: String = run
                    .iter()
                    .map(|&(_, i, _)| self.fonts[face][i].unicode.as_str())
                    .collect();
                write!(out, "/Span << /ActualText ")?;
                encode::value(out, &string(&logical))?;
                writeln!(out, " >> BDC")?;
            }
            for &(_, i, _) in run {
                let [x, y] = self.fonts[face][i].baseline;
                matrix(out, oriented.concat(Matrix([1., 0., 0., 1., x, y])))?;
                if rtl {
                    writeln!(out, "<{:04X}> Tj", codes[i])?
                } else {
                    glyphs::show(out, &self.fonts[face][i], codes[i])?;
                }
            }
            if rtl {
                writeln!(out, "EMC")?;
            }
        }
        matrix(out, *line)?;
        encode::value(out, &Value::Name(key.clone()))?;
        writeln!(out, " {size} Tf {horizontal} Tz {spacing} Tc")?;
        Ok(())
    }
}

impl Editor {
    /// Compone párrafos horizontales con las fuentes incluidas. Devuelve
    /// el número de líneas. Medidas en unidades del espacio de texto.
    pub fn reflow_text(
        &mut self,
        obj: &PageObject,
        text: &str,
        size: f64,
        width: f64,
        leading: f64,
    ) -> Result<usize> {
        self.compose(obj, text, size, width, leading, (false, 0.))
    }

    /// Compone columnas CJK de arriba abajo y de derecha a izquierda. El
    /// origen de texto centra la primera columna en su extremo superior.
    /// Devuelve el número de columnas y respeta los saltos explícitos.
    pub fn reflow_vertical_text(
        &mut self,
        obj: &PageObject,
        text: &str,
        size: f64,
        height: f64,
        spacing: f64,
    ) -> Result<usize> {
        self.compose(obj, text, size, height, spacing, (true, 0.))
    }

    /// Gira un párrafo alrededor del origen del texto, en grados
    /// antihorarios en las coordenadas locales del PDF.
    pub fn reflow_text_rotated(
        &mut self,
        obj: &PageObject,
        text: &str,
        size: f64,
        width: f64,
        leading: f64,
        degrees: f64,
    ) -> Result<usize> {
        if !degrees.is_finite() {
            return Err(Error::Size);
        }
        self.compose(
            obj,
            text,
            size,
            width,
            leading,
            (false, degrees.rem_euclid(360.)),
        )
    }

    fn compose(
        &mut self,
        obj: &PageObject,
        text: &str,
        size: f64,
        width: f64,
        leading: f64,
        (vertical, angle): (bool, f64),
    ) -> Result<usize> {
        self.check_target(obj)?;
        if !matches!(obj.0.target, Target::Text { .. }) {
            return Err(Error::Unsupported("se requiere texto"));
        }
        if text.len() > 16384 {
            return Err(Error::Limit("bloque de texto"));
        }
        let normalized;
        let text = if text.contains('\r') {
            normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            text
        };
        if !(0.01..=4096.).contains(&size)
            || !(0.01..=16384.).contains(&leading)
            || !(0.01..=100000.).contains(&width)
            || text.trim().is_empty()
            || text.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(Error::Limit("bloque de texto"));
        }
        if vertical
            && text
                .chars()
                .any(|c| c != '\n' && family(c) != 2 && !c.is_ascii_alphanumeric() && c != ' ')
        {
            return Err(Error::Unsupported("columna vertical mixta"));
        }
        let mut block = Block {
            vertical,
            angle,
            size,
            fonts: Default::default(),
            order: Vec::new(),
            lines: 0,
        };
        for paragraph in text.split('\n') {
            block.paragraph(paragraph, leading, width)?;
        }
        let n = block.lines;
        self.modify(obj, Action::Reflow(block))?;
        Ok(n)
    }
}
