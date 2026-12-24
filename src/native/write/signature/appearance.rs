//! Aspecto de una firma visible. Es solo informativo: la validez depende del
//! mensaje firmado, nunca de lo que se dibuja.
use super::*;
#[cfg(feature = "fonts")]
use skrifa::{
    MetadataProvider,
    instance::{LocationRef, Size},
};
use std::io::Write;

const MARGIN: f64 = 2.;
#[cfg(feature = "fonts")]
const FONT: (&[u8], &str) = (
    include_bytes!("../../../../assets/liberation/LiberationSans-Regular.ttf"),
    "LiberationSans",
);

/// Contenido de una firma visible.
pub(super) enum Look<'a> {
    /// Titular y fecha. Omite lo que no se pueda escribir.
    Default(String),
    Chosen(&'a str, Option<&'a Image>),
}

impl Revision<'_> {
    /// Crea la apariencia con su tamaño en puntos, antes de girarla.
    pub(super) fn seal(&mut self, w: f64, h: f64, rotation: i32, look: &Look) -> Result<Id> {
        let (w, h) = if rotation % 180 == 0 { (w, h) } else { (h, w) };
        let (text, image) = match look {
            Look::Default(text) => (text.as_str(), None),
            Look::Chosen(text, image) => (*text, *image),
        };
        let mut resources = Dict::new();
        let mut ops = Vec::new();
        let mut area = [
            MARGIN,
            MARGIN,
            (w - 2. * MARGIN).max(1.),
            (h - 2. * MARGIN).max(1.),
        ];
        if let Some(image) = image {
            let id = self.picture(image, &|| false)?;
            put(
                &mut resources,
                "XObject",
                Value::Dict(dict([("Im0", Value::Ref(id))])),
            );
            // Con texto, la imagen ocupa el tercio izquierdo.
            let [x, y, width, height] = area;
            let share = if text.is_empty() { width } else { width / 3. };
            let ([a, b], [u, v, cw, ch]) = image.visible();
            let scale = (share / a).min(height / b);
            let (a, b) = (a * scale, b * scale);
            let (left, bottom) = (x + (share - a) / 2., y + (height - b) / 2.);
            let (sx, sy) = (a / cw, b / ch);
            writeln!(ops, "q {left} {bottom} {a} {b} re W n")?;
            writeln!(
                ops,
                "{sx} 0 0 {sy} {} {} cm /Im0 Do Q",
                left - u * sx,
                bottom - (1. - v - ch) * sy
            )?;
            if !text.is_empty() {
                let rest = (width - share - MARGIN).max(1.);
                area = [x + share + MARGIN, y, rest, height];
            }
        }
        if !text.is_empty() {
            #[cfg(feature = "fonts")]
            self.lines(&mut resources, &mut ops, area, text, look)?;
            #[cfg(not(feature = "fonts"))]
            if matches!(look, Look::Chosen(..)) && area[2] > 0. {
                return Err(Error::Unsupported("texto sin fuentes"));
            }
        }
        self.add(fields::appearance(w, h, resources, rotation), Some(ops))
    }

    #[cfg(feature = "fonts")]
    fn lines(
        &mut self,
        resources: &mut Dict,
        ops: &mut Vec<u8>,
        [x, y, w, h]: [f64; 4],
        text: &str,
        look: &Look,
    ) -> Result<()> {
        let face = skrifa::FontRef::new(FONT.0).map_err(|_| Error::Pdf("fuente de la firma"))?;
        let map = face.charmap();
        let metrics = face.glyph_metrics(Size::new(1.), LocationRef::default());
        // Las escrituras de derecha a izquierda exigen otra composición.
        let glyph = |c: char| {
            let known = !matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfeff);
            let id = map.map(c).filter(|id| known && id.to_u32() != 0)?;
            Some((id.to_u32() as u16, f64::from(metrics.advance_width(id)?)))
        };
        let mut paragraphs = Vec::new();
        for line in text.lines() {
            match line.chars().map(|c| Some((c, glyph(c)?))).collect() {
                Some::<Vec<_>>(line) => paragraphs.push(line),
                None if matches!(look, Look::Default(_)) => {}
                None => return Err(Error::Unsupported("texto de la firma visible")),
            }
        }
        // El mayor cuerpo con el que cabe todo, entre 4 y 12 puntos.
        const LEADING: f64 = 1.2;
        let mut size = 12.;
        let rows = loop {
            let rows: Vec<_> = paragraphs
                .iter()
                .flat_map(|line| wrap(line, w / size))
                .collect();
            if rows.len() as f64 * size * LEADING <= h || size <= 4. {
                break rows;
            }
            size -= 0.5;
        };
        let mut glyphs = Vec::new();
        for (n, row) in rows.iter().enumerate() {
            let baseline = y + h - size * (0.9 + LEADING * n as f64);
            let mut pen = x;
            for &(c, (id, advance)) in *row {
                glyphs.push(PositionedGlyph {
                    id,
                    unicode: c.into(),
                    baseline: [pen, baseline],
                });
                pen += advance * size;
            }
        }
        if glyphs.is_empty() {
            return Ok(());
        }
        let (label, codes) = glyphs::register_subset(self, resources, FONT, &glyphs, false)?;
        writeln!(ops, "q {x} {y} {w} {h} re W n 0 g BT /{label} {size} Tf")?;
        for (g, code) in glyphs.iter().zip(codes) {
            let [x, y] = g.baseline;
            writeln!(ops, "1 0 0 1 {x} {y} Tm <{code:04X}> Tj")?;
        }
        ops.extend_from_slice(b"ET Q\n");
        Ok(())
    }
}

#[cfg(feature = "fonts")]
type Letter = (char, (u16, f64));
/// Divide una línea por los espacios, o por cualquier letra si una palabra no
/// cabe sola. `width` se mide en cuerpos de letra.
#[cfg(feature = "fonts")]
fn wrap(line: &[Letter], width: f64) -> Vec<&[Letter]> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut space = None;
    let mut used = 0.;
    let mut at = 0;
    while at < line.len() {
        let (c, (_, advance)) = line[at];
        if used + advance > width && at > start {
            let end = space.unwrap_or(at);
            rows.push(&line[start..end]);
            start = end + usize::from(space.is_some());
            (at, used, space) = (start, 0., None);
            continue;
        }
        if c == ' ' {
            space = Some(at);
        }
        used += advance;
        at += 1;
    }
    rows.push(&line[start..]);
    rows
}
