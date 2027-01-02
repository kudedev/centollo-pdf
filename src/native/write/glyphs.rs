//! Texto Unicode compuesto por el cliente. Se guardan los glifos del
//! subconjunto TrueType, con posiciones y correspondencias independientes.
use super::{super::pages::Page, *};
use skrifa::{
    MetadataProvider,
    instance::{LocationRef, Size},
    raw::TableProvider,
};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;

/// Una aparición de un glifo ya compuesto en la vista, en puntos.
pub struct PositionedGlyph {
    pub id: u16,
    pub unicode: String,
    pub baseline: [f64; 2],
}

pub(super) struct Run {
    font: Vec<u8>,
    name: String,
    glyphs: Vec<PositionedGlyph>,
    size: f64,
    color: [u8; 3],
}
impl Editor {
    /// El cliente debe contar con permiso de incrustación y remapear los índices
    /// de glifo a los de la fuente suministrada. El nombre incluye el prefijo
    /// de subconjunto de seis mayúsculas y el signo +.
    pub fn draw_glyphs(
        &mut self,
        page: usize,
        font_name: &str,
        font: Vec<u8>,
        glyphs: Vec<PositionedGlyph>,
        size: f64,
        color: [u8; 3],
    ) -> Result<()> {
        if !(0.01..=4096.).contains(&size)
            || !(1..=16384).contains(&glyphs.len())
            || font.len() > limits::FONT
            || !(8..=127).contains(&font_name.len())
            || !font_name.is_ascii()
            || !font_name.as_bytes()[..6].iter().all(u8::is_ascii_uppercase)
            || font_name.as_bytes()[6] != b'+'
            || !font_name[7..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(Error::Pdf("subconjunto TrueType"));
        }
        let face = skrifa::FontRef::new(&font).map_err(|_| Error::Pdf("fuente TrueType"))?;
        face.glyf()
            .map_err(|_| Error::Unsupported("contornos de la fuente"))?;
        if let Ok(os) = face.os2()
            && !matches!(os.fs_type(), 0 | 8)
        {
            return Err(Error::Unsupported("incrustación de la fuente"));
        }
        let count = face
            .maxp()
            .map_err(|_| Error::Pdf("número de glifos"))?
            .num_glyphs();
        for g in &glyphs {
            if g.id == 0
                || g.id >= count
                || g.unicode.len() > 256
                || g.unicode.chars().any(char::is_control)
                || !g.baseline.iter().all(|v| v.is_finite() && v.abs() <= 1.1e9)
            {
                return Err(Error::Pdf("glifo de texto"));
            }
        }
        self.page_change(
            page,
            Mark::Draw(graphics::Drawing::Glyphs(Run {
                font,
                name: font_name.to_owned(),
                glyphs,
                size,
                color,
            })),
        )
    }
}

impl Run {
    pub(super) fn write(
        &self,
        rev: &mut Revision,
        page: &mut Page,
        ops: &mut Vec<u8>,
    ) -> Result<()> {
        let (label, codes) = register(
            rev,
            &mut page.resources,
            &self.font,
            &self.name,
            &self.glyphs,
            false,
        )?;
        let [r, g, b] = self.color.map(|v| f64::from(v) / 255.);
        writeln!(
            ops,
            "{r} {g} {b} rg BT /{label} {} Tf 0 Tr 0 Tc 0 Tw 0 Ts 100 Tz",
            self.size
        )?;
        for (g, code) in self.glyphs.iter().zip(codes) {
            let [x, y] = g.baseline;
            writeln!(ops, "1 0 0 -1 {x} {y} Tm")?;
            show(ops, g, code)?;
        }
        ops.extend_from_slice(b"ET\n");
        Ok(())
    }
}

/// Registra solo los glifos que se usan de una fuente incluida en el motor.
pub(super) fn register_subset(
    rev: &mut Revision,
    resources: &mut Dict,
    (font, title): (&[u8], &str),
    glyphs: &[PositionedGlyph],
    vertical: bool,
) -> Result<(String, Vec<usize>)> {
    let mut ids = subsetter::GlyphRemapper::new();
    let mapped: Vec<_> = glyphs
        .iter()
        .map(|g| PositionedGlyph {
            id: ids.remap(g.id),
            unicode: g.unicode.clone(),
            baseline: g.baseline,
        })
        .collect();
    let data = subsetter::subset(font, 0, &ids).map_err(|_| Error::Pdf("subconjunto TrueType"))?;
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    let prefix: String = h.finish().to_le_bytes()[..6]
        .iter()
        .map(|v| char::from(b'A' + v % 26))
        .collect();
    register(
        rev,
        resources,
        &data,
        &format!("{prefix}+{title}"),
        &mapped,
        vertical,
    )
}

pub(super) fn register(
    rev: &mut Revision,
    resources: &mut Dict,
    font_bytes: &[u8],
    font_name: &str,
    glyphs: &[PositionedGlyph],
    vertical: bool,
) -> Result<(String, Vec<usize>)> {
    let face = skrifa::FontRef::new(font_bytes).map_err(|_| Error::Pdf("fuente TrueType"))?;
    let location = LocationRef::default();
    let metrics = face.metrics(Size::new(1000.), location);
    let gm = face.glyph_metrics(Size::new(1000.), location);
    let bounds = metrics.bounds.ok_or(Error::Pdf("caja de la fuente"))?;
    let file = rev.add(
        dict([("Length1", number(font_bytes.len()))]),
        Some(font_bytes.to_vec()),
    )?;
    let base = name(font_name);
    let descriptor = rev.add(
        dict([
            ("Type", name("FontDescriptor")),
            ("FontName", base.clone()),
            ("Flags", number(if metrics.is_monospace { 5 } else { 4 })),
            (
                "FontBBox",
                numbers([bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max].map(f64::from)),
            ),
            ("Ascent", Value::Num(metrics.ascent.into())),
            ("Descent", Value::Num(metrics.descent.into())),
            (
                "CapHeight",
                Value::Num(metrics.cap_height.unwrap_or(metrics.ascent).into()),
            ),
            ("ItalicAngle", Value::Num(metrics.italic_angle.into())),
            ("StemV", number(80)),
            ("FontFile2", Value::Ref(file)),
        ]),
        None,
    )?;
    let mut ids = vec![0, 0];
    let mut widths = vec![];
    let mut cmap=b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Unicode def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n".to_vec();
    let mut codes = BTreeMap::new();
    let mut entries = vec![];
    for g in glyphs {
        let code = codes.len() + 1;
        if let std::collections::btree_map::Entry::Vacant(slot) = codes.entry((g.id, &g.unicode)) {
            slot.insert(code);
            ids.extend_from_slice(&g.id.to_be_bytes());
            let width = gm
                .advance_width(skrifa::GlyphId::new(g.id.into()))
                .ok_or(Error::Pdf("ancho de glifo"))?;
            widths.push(Value::Num(width.into()));
            if !g.unicode.is_empty() {
                entries.push((code, &g.unicode));
            }
        }
    }
    for chunk in entries.chunks(100) {
        writeln!(cmap, "{} beginbfchar", chunk.len())?;
        for (n, text) in chunk {
            write!(cmap, "<{n:04X}> <")?;
            for unit in text.encode_utf16() {
                write!(cmap, "{unit:04X}")?;
            }
            writeln!(cmap, ">")?;
        }
        cmap.extend_from_slice(b"endbfchar\n");
    }
    cmap.extend_from_slice(b"endcmap\nCMapName currentdict /CMap defineresource pop\nend end\n");
    let glyph_map = rev.add(Dict::new(), Some(ids))?;
    let unicode = rev.add(Dict::new(), Some(cmap))?;
    let sys = dict([
        ("Registry", string("Adobe")),
        ("Ordering", string("Identity")),
        ("Supplement", number(0)),
    ]);
    let mut description = dict([
        ("Type", name("Font")),
        ("Subtype", name("CIDFontType2")),
        ("BaseFont", base.clone()),
        ("CIDSystemInfo", Value::Dict(sys)),
        ("FontDescriptor", Value::Ref(descriptor)),
        ("CIDToGIDMap", Value::Ref(glyph_map)),
        ("W", Value::Array(vec![number(1), Value::Array(widths)])),
    ]);
    if vertical {
        // Origen centrado en el ancho del CID y avance vertical de un em.
        put(&mut description, "DW2", numbers([880., -1000.]));
    }
    let desc = rev.add(description, None)?;
    let font = rev.add(
        dict([
            ("Type", name("Font")),
            ("Subtype", name("Type0")),
            (
                "Encoding",
                name(if vertical { "Identity-V" } else { "Identity-H" }),
            ),
            ("BaseFont", base),
            ("DescendantFonts", Value::Array(vec![Value::Ref(desc)])),
            ("ToUnicode", Value::Ref(unicode)),
        ]),
        None,
    )?;
    let mut fonts = match resources.opt("Font") {
        Some(v) => rev.document.resolve(v)?.dict()?.clone(),
        None => Dict::new(),
    };
    let mut label = format!("CenG{}", font.0);
    while fonts.opt(&label).is_some() {
        label.push('x');
        if label.len() > 127 {
            return Err(Error::Limit("nombre de fuente"));
        }
    }
    put(&mut fonts, &label, Value::Ref(font));
    put(resources, "Font", Value::Dict(fonts));

    let encoded = glyphs.iter().map(|g| codes[&(g.id, &g.unicode)]).collect();
    Ok((label, encoded))
}

// El primer glifo del grupo lleva el texto completo. Los demás son marcas
// de colocación y no deben generar otra cadena ni un destino CMap vacío.
pub(super) fn show(out: &mut Vec<u8>, glyph: &PositionedGlyph, code: usize) -> Result<()> {
    if glyph.unicode.is_empty() {
        writeln!(out, "/Span << /ActualText () >> BDC <{code:04X}> Tj EMC")?;
    } else {
        writeln!(out, "<{code:04X}> Tj")?;
    }
    Ok(())
}
