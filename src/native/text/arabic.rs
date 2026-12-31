//! Sustitución solo en texto árabe horizontal sin fuente incrustada.
//! La posición del siguiente tramo la decide el PDF, incluso con ligaduras.
use super::*;
use harfrust::{Buffer, Direction, ShaperFont};
use std::sync::LazyLock;
use unicode_segmentation::UnicodeSegmentation;

const BYTES: &[u8] = include_bytes!("../../../assets/arabic/NotoSansArabic-Regular.ttf");
static FACE: LazyLock<Option<harfrust::Font>> = LazyLock::new(|| harfrust::Font::new(BYTES, 0));
static OUTLINES: LazyLock<Option<skrifa::Font>> = LazyLock::new(|| skrifa::Font::new(BYTES, 0));

fn arabic(c: char) -> bool {
    matches!(u32::from(c), 0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff | 0xfb50..=0xfdff | 0xfe70..=0xfefc)
        && matches!(
            unicode_bidi::bidi_class(c),
            unicode_bidi::BidiClass::AL | unicode_bidi::BidiClass::NSM
        )
}

pub(super) fn mapped(s: &str) -> bool {
    !s.is_empty() && s.chars().all(arabic)
}

pub(super) struct Fallback {
    scaler: ScalerFont,
    paths: HashMap<u32, Outline>,
}

pub(super) struct Target<'a> {
    pub fill: Option<&'a mut Path>,
    pub clip: Option<&'a mut Path>,
}

impl Fallback {
    pub fn new() -> Result<Self> {
        let font = OUTLINES.as_ref().ok_or(Error::Render)?.clone();
        Ok(Self {
            scaler: ScalerFont::force_unhinted(font, Some(1.)),
            paths: HashMap::new(),
        })
    }

    /// La fuente de reserva de una fuente sin programa, horizontal, cuyo
    /// ToUnicode lleva letras árabes.
    pub fn wanted(
        embedded: bool,
        cid: Option<&cmap::Cid>,
        mapping: &cmap::Unicode,
    ) -> Result<Option<Self>> {
        if !embedded
            && cid.is_none_or(|c| c.vertical.is_none())
            && mapping.explicit.values().any(|s| mapped(s))
        {
            Ok(Some(Self::new()?))
        } else {
            Ok(None)
        }
    }

    fn width(&self, text: &str) -> f64 {
        let map = self.scaler.font().charmap();
        let metrics = self.scaler.linear_glyph_metrics();
        text.chars()
            .filter_map(|c| map.map_unicode(c))
            .map(|id| f64::from(metrics.h_advance(id)))
            .sum()
    }

    fn outline(&mut self, id: u32) -> Result<&Outline> {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.paths.entry(id) {
            let shape = self
                .scaler
                .outline(GlyphId::new(id))
                .ok_or(Error::Unsupported("glifo árabe"))?;
            let mut outline = Outline::default();
            shape
                .draw(DrawMemory::Scratch, &mut outline)
                .map_err(|_| Error::Pdf("contorno árabe"))?;
            slot.insert(outline);
        }
        self.paths.get(&id).ok_or(Error::Render)
    }

    fn draw(
        &mut self,
        visual: &str,
        width: f64,
        transform: Matrix,
        mut target: Target<'_>,
    ) -> Result<()> {
        // Los códigos han llegado de izquierda a derecha por posición.
        // HarfRust recibe la secuencia lógica sin separar los diacríticos.
        let logical: String = visual.graphemes(true).rev().collect();
        let font = FACE.as_ref().ok_or(Error::Render)?;
        let mut buf = Buffer::new();
        buf.push_str(&logical);
        buf.set_direction(Direction::RightToLeft);
        buf.guess_segment_properties();
        harfrust::shape(&ShaperFont::new(font), &mut buf, Default::default())
            .map_err(|_| Error::Pdf("composición árabe"))?;
        let em = f64::from(font.units_per_em());
        let total: f64 = buf
            .glyph_positions()
            .iter()
            .map(|pos| f64::from(pos.x_advance))
            .sum();
        let scale = if total > 0. && width > 0. {
            width * em / total
        } else {
            1.
        };
        let mut cursor = 0.;
        for (glyph, pos) in buf.glyph_infos().iter().zip(buf.glyph_positions()) {
            let offset = Matrix([
                scale,
                0.,
                0.,
                1.,
                scale * (cursor + f64::from(pos.x_offset)) / em,
                f64::from(pos.y_offset) / em,
            ]);
            let outline = self.outline(glyph.glyph_id)?;
            let m = transform.concat(offset);
            if let Some(p) = target.fill.as_deref_mut() {
                outline.append(p, m)?;
            }
            if let Some(p) = target.clip.as_deref_mut() {
                outline.append(p, m)?;
            }
            cursor += f64::from(pos.x_advance);
        }
        Ok(())
    }
}

impl Font {
    pub(super) fn arabic_width(&self, code: u32) -> Option<f64> {
        let s = self.mapping.explicit.get(&code).filter(|s| mapped(s))?;
        Some(self.arabic.as_ref()?.width(s))
    }

    // Procesar el tramo máximo dentro de una cadena, respetando los
    // desplazamientos TJ y la posición de las palabras latinas adyacentes.
    pub(super) fn arabic_run(
        &mut self,
        bytes: &mut &[u8],
        t: &Text,
        origin: Matrix,
        target: Target<'_>,
    ) -> Result<Option<f64>> {
        if self.arabic.is_none() {
            return Ok(None);
        }
        let mut visual = String::new();
        let mut width = 0.;
        let mut advance = 0.;
        while !bytes.is_empty() {
            let mut rest = *bytes;
            let code = self.next(&mut rest)?;
            let Some(s) = self
                .mapping
                .explicit
                .get(&code.source)
                .filter(|s| mapped(s))
            else {
                break;
            };
            if visual.len() + s.len() > 16384 {
                return Err(Error::Limit("tramo árabe"));
            }
            let w = self
                .width(code.cid)
                .or_else(|| self.arabic_width(code.source))
                .ok_or(Error::Render)?;
            width += w;
            advance += (w * t.size
                + t.spacing
                + if code.width == 1 && code.source == 32 {
                    t.word
                } else {
                    0.
                })
                * t.horizontal;
            visual.push_str(s);
            *bytes = rest;
            if t.spacing != 0. {
                break;
            }
        }
        if visual.is_empty() {
            return Ok(None);
        }
        if target.fill.is_some() || target.clip.is_some() {
            self.arabic
                .as_mut()
                .ok_or(Error::Render)?
                .draw(&visual, width, origin, target)?;
        }
        Ok(Some(advance))
    }
}
