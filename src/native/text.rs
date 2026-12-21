//! Fuentes simples y CID horizontales o verticales. El contorno de cada glifo se carga una sola vez por página.
mod cmap;
mod encoding;
mod reading;
pub(super) mod type3;
use super::{Document, Error, Result, filters};
use centollo_raster::{Canvas, Ink, Matrix, Path, Point};
use centollo_syntax::{Dict, Id, Keys, Value};
use skrifa::{DrawMemory, GlyphId, PathSink, ScalerFont};
use std::collections::HashMap;

#[derive(Clone, Copy)]
enum Op {
    Move(Point),
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
    Close,
}
#[derive(Default)]
struct Outline(Vec<Op>);
fn p(x: f32, y: f32) -> Point {
    [x.into(), y.into()]
}
impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(Op::Move(p(x, y)))
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(Op::Line(p(x, y)))
    }
    fn quad_to(&mut self, u: f32, v: f32, x: f32, y: f32) {
        self.0.push(Op::Quad(p(u, v), p(x, y)))
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.push(Op::Cubic(p(a, b), p(c, d), p(x, y)))
    }
    fn close(&mut self) {
        self.0.push(Op::Close)
    }
}
impl Outline {
    fn append(&self, path: &mut Path, m: Matrix) -> Result<()> {
        for op in &self.0 {
            match *op {
                Op::Move(a) => path.begin(m.map(a))?,
                Op::Line(a) => path.line(m.map(a))?,
                Op::Quad(a, b) => path.quad(m.map(a), m.map(b))?,
                Op::Cubic(a, b, c) => path.cubic(m.map(a), m.map(b), m.map(c))?,
                Op::Close => path.close()?,
            }
        }
        Ok(())
    }
}
struct Glyph {
    outline: Outline,
    advance: f64,
    area: f64,
    center: Point,
}
struct Font {
    scaler: ScalerFont,
    embedded: bool,
    ids: HashMap<u16, GlyphId>,
    widths: Vec<f64>,
    first: usize,
    glyphs: HashMap<u16, Glyph>,
    simple: Vec<Option<Glyph>>,
    cid: Option<cmap::Cid>,
    mapping: HashMap<u16, String>,
}
fn unicode_mapping(doc: &Document, d: &Dict) -> Result<HashMap<u16, String>> {
    Ok(if let Some(v) = d.opt("ToUnicode") {
        let o = doc.object(v.id()?)?;
        let data = filters::decode(
            o.value.dict()?,
            &doc.0.bytes[o.stream.ok_or(Error::Pdf("ToUnicode"))?],
            8 << 20,
        )?;
        cmap::parse(&data)?
    } else {
        HashMap::new()
    })
}
impl Font {
    fn load(doc: &Document, d: &Dict) -> Result<Self> {
        let mut mapping = unicode_mapping(doc, d)?;
        let child;
        let (d, cid) = match d.req("Subtype")?.name()? {
            b"Type0" => {
                let vertical = match d.req("Encoding")?.name()? {
                    b"Identity-H" => false,
                    b"Identity-V" => true,
                    _ => return Err(Error::Unsupported("codificación CID")),
                };
                let descendants = doc.resolve(d.req("DescendantFonts")?)?;
                let [v] = descendants.array()? else {
                    return Err(Error::Pdf("descendiente CID"));
                };
                child = doc.resolve(v)?;
                let child = child.dict()?;
                (child, Some(cmap::Cid::load(doc, child, vertical)?))
            }
            b"Type1" | b"TrueType" | b"MMType1" => (d, None),
            _ => return Err(Error::Unsupported("tipo de fuente")),
        };
        let mut data = None;
        if let Some(desc) = d.opt("FontDescriptor") {
            let descriptor = doc.resolve(desc)?;
            let fd = descriptor.dict()?;
            if let Some(file) = fd
                .opt("FontFile2")
                .or_else(|| fd.opt("FontFile3"))
                .or_else(|| fd.opt("FontFile"))
            {
                let obj = doc.object(file.id()?)?;
                let src = &doc.0.bytes[obj.stream.ok_or(Error::Pdf("archivo de fuente"))?];
                let buf = filters::decode(obj.value.dict()?, src, 32 << 20)?;

                data = Some(buf)
            }
        }
        if data.is_none() {
            let name = d.req("BaseFont")?.name()?;
            if ![b"Helvetica".as_slice(), b"Times", b"Courier", b"Arial"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                return Err(Error::Unsupported("fuente sin sustituto"));
            }
        }
        let first = d
            .opt("FirstChar")
            .map(Value::uint)
            .transpose()?
            .unwrap_or(0);
        let mut widths = Vec::new();
        if let Some(v) = d.opt("Widths") {
            for n in doc.resolve(v)?.array()? {
                widths.push(n.number()? / 1000.)
            }
        }
        let embedded = data.is_some();
        let face = match data {
            Some(bytes) => skrifa::Font::new(bytes, 0),
            None => skrifa::Font::new(
                include_bytes!("../../vendor/tests/fonts/NotoSans-Regular.ttf").as_slice(),
                0,
            ),
        }
        .ok_or(Error::Unsupported("formato de fuente"))?;
        let ids = if cid.is_none() {
            encoding::simple(doc, d, &face, &mut mapping)?
        } else {
            HashMap::new()
        };
        Ok(Self {
            scaler: ScalerFont::force_unhinted(face, Some(1.)),
            embedded,
            ids,
            first,
            widths,
            glyphs: HashMap::new(),
            simple: Vec::new(),
            cid,
            mapping,
        })
    }
    fn width(&self, code: u16) -> Option<f64> {
        if let Some(cid) = &self.cid {
            Some(cid.widths.get(&code).copied().unwrap_or(cid.fallback))
        } else {
            self.widths
                .get((code as usize).checked_sub(self.first)?)
                .copied()
        }
    }
    fn glyph(&mut self, code: u16) -> Result<&Glyph> {
        if self.cid.is_none() && code < 256 {
            if self.simple.is_empty() {
                self.simple.resize_with(256, || None);
            }
            let i = code as usize;
            if self.simple[i].is_none() {
                self.simple[i] = Some(self.load_glyph(code)?);
            }
            return self.simple[i].as_ref().ok_or(Error::Render);
        }
        if !self.glyphs.contains_key(&code) {
            let g = self.load_glyph(code)?;
            self.glyphs.insert(code, g);
        }
        self.glyphs.get(&code).ok_or(Error::Render)
    }
    fn load_glyph(&self, code: u16) -> Result<Glyph> {
        let width = self.width(code);
        let font = self.scaler.font();
        let ch = if self.cid.is_some() {
            self.mapping
                .get(&code)
                .and_then(|s| s.chars().next())
                .unwrap_or(char::REPLACEMENT_CHARACTER)
        } else {
            unicode(code as u8, self.embedded)
        };
        let id = if let Some(cid) = &self.cid
            && self.embedded
        {
            if font.is_cid_keyed() {
                font.glyph_by_cid(u32::from(code))
                    .ok_or(Error::Unsupported("glifo CID"))?
            } else {
                cid.glyph(code)?
            }
        } else if let Some(&id) = self.ids.get(&code) {
            if id == GlyphId::NOTDEF {
                return Err(Error::Unsupported("nombre de glifo"));
            }
            id
        } else {
            font.charmap()
                .map_unicode(ch)
                .ok_or(Error::Unsupported("glifo sin correspondencia"))?
        };
        let advance =
            width.unwrap_or_else(|| f64::from(self.scaler.linear_glyph_metrics().h_advance(id)));
        let mut outline = Outline::default();
        if let Some(shape) = self.scaler.outline(id) {
            shape
                .draw(DrawMemory::Scratch, &mut outline)
                .map_err(|_| Error::Pdf("contorno"))?;
        } else if !ch.is_whitespace() {
            return Err(Error::Unsupported("contorno de fuente"));
        }
        let mut shape = Path::default();
        outline.append(&mut shape, Matrix([16., 0., 0., 16., 0., 0.]))?;
        let mut area = 0.;
        let mut center = [0.; 2];
        for contour in shape.contours() {
            for edge in contour.windows(2) {
                let [x, y] = edge[0];
                let [u, v] = edge[1];
                let delta = x * v - y * u;
                area += delta;
                center[0] += (x + u) * delta;
                center[1] += (y + v) * delta;
            }
        }
        if area != 0. {
            center = center.map(|c| c / (3. * area * 16.))
        }
        Ok(Glyph {
            outline,
            advance,
            area: area.abs() / 512.,
            center,
        })
    }
}
fn unicode(c: u8, embedded: bool) -> char {
    const C1: [char; 32] = [
        '€', '�', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '�', 'Ž', '�', '�', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '�', 'ž', 'Ÿ',
    ];
    // Una fuente incrustada puede asignar contornos a códigos bajos.
    // El sustituto de una fuente ausente no conoce esa asignación.
    if !embedded && (c < 32 || c == 127) {
        char::REPLACEMENT_CHARACTER
    } else if (128..160).contains(&c) {
        C1[c as usize - 128]
    } else {
        char::from(c)
    }
}
#[derive(Clone, PartialEq)]
pub(super) struct Text {
    pub line: Matrix,
    pub cursor: Matrix,
    pub lead: f64,
    pub word: f64,
    pub spacing: f64,
    pub horizontal: f64,
    pub rise: f64,
    pub size: f64,
    pub mode: usize,
    pub font: Option<Id>,
}
impl Default for Text {
    fn default() -> Self {
        Self {
            line: Matrix::default(),
            cursor: Matrix::default(),
            lead: 0.,
            word: 0.,
            spacing: 0.,
            horizontal: 1.,
            rise: 0.,
            size: 0.,
            mode: 0,
            font: None,
        }
    }
}
impl Text {
    pub fn next(&mut self, x: f64, y: f64) {
        self.line = self.line.concat(Matrix([1., 0., 0., 1., x, y]));
        self.cursor = self.line;
    }
}
#[derive(Default)]
pub(super) struct Fonts {
    fonts: HashMap<Id, Font>,
    pub programs: HashMap<Id, std::sync::Arc<type3::Programs>>,
    path: Path,
    clip: Option<Path>,
    pub extracted: Option<TextPage>,
    pub vertical_text: bool,
    pub marked: Vec<Option<Replacement>>,
}
/// ActualText describe el conjunto completo de glifos de una marca.
/// Todos sus cuadriláteros remiten al mismo intervalo UTF-8.
pub(super) struct Replacement {
    text: String,
    written: Option<std::ops::Range<usize>>,
}
impl Replacement {
    pub(super) fn new(text: String) -> Self {
        Self {
            text,
            written: None,
        }
    }

    // Algunos productores ponen etiquetas UTF-16 en una capa invisible
    // con fuente simple. Nunca interpretar así códigos CID o mapeados.
    fn label(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(&[0xfe, 0xff])?;
        let (words, tail) = bytes.as_chunks::<2>();
        if words.is_empty() || !tail.is_empty() {
            return None;
        }
        let text = char::decode_utf16(words.iter().copied().map(u16::from_be_bytes))
            .collect::<std::result::Result<String, _>>()
            .ok()?;
        (!text.chars().any(char::is_control)).then(|| Self::new(text))
    }
}
impl Fonts {
    pub fn end(&mut self, canvas: &mut Canvas) -> Result<()> {
        if let Some(path) = self.clip.take() {
            canvas.clip(&path, false)?
        }
        Ok(())
    }
    pub fn take_path(&mut self) -> Path {
        std::mem::take(&mut self.path)
    }

    pub fn select(&mut self, doc: &Document, res: &Dict, name: &[u8]) -> Result<Id> {
        let fonts = res.req("Font")?;
        let resolved;
        let dict = match fonts {
            Value::Dict(d) => d,
            _ => {
                resolved = doc.resolve(fonts)?;
                resolved.dict()?
            }
        };
        let id = dict.get(name).ok_or(Error::Pdf("fuente ausente"))?.id()?;
        if self.programs.contains_key(&id) {
            return Ok(id);
        }
        if self.fonts.len() + self.programs.len() > 128 {
            return Err(Error::Limit("fuentes"));
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.fonts.entry(id) {
            let obj = doc.object(id)?;
            let desc = obj.value.dict()?;
            if desc.req("Subtype")?.name()? == b"Type3" {
                self.programs
                    .insert(id, std::sync::Arc::new(type3::Programs::load(doc, desc)?));
            } else {
                slot.insert(Font::load(doc, desc)?);
            }
        }
        Ok(id)
    }
    pub fn show(
        &mut self,
        t: &mut Text,
        v: &Value,
        m: Matrix,
        color: Ink,
        canvas: &mut Canvas,
        visible: bool,
    ) -> Result<()> {
        let glyphs = self
            .fonts
            .get_mut(&t.font.ok_or(Error::Pdf("Tf ausente"))?)
            .ok_or(Error::Pdf("fuente"))?;
        if t.mode > 7 {
            return Err(Error::Unsupported("modo de texto"));
        }
        let vertical = glyphs.cid.as_ref().is_some_and(|c| c.vertical.is_some());
        self.vertical_text |= vertical && visible;
        let (mut x, mut y) = (0., 0.);
        let items = match v {
            Value::Array(a) => a.as_slice(),
            _ => std::slice::from_ref(v),
        };
        let base = m.concat(t.cursor);
        let mat = base.concat(Matrix([t.horizontal * t.size, 0., 0., t.size, 0., t.rise]));
        let [a, b, c, d, ..] = mat.0;
        let tiny = a.hypot(b).max(c.hypot(d)) < 0.7;
        self.path.clear();
        let coverage = (a * d - b * c).abs();
        let threshold = canvas.speck_threshold();
        // En etiquetas horizontales diminutas se puede comprobar la cobertura
        // antes de situar el glifo. El avance se aplica incluso si no deja tinta.
        if tiny
            && t.mode == 0
            && visible
            && self.extracted.is_none()
            && glyphs.cid.is_none()
            && let Value::Bytes(bytes) = v
        {
            for &code in bytes {
                let g = glyphs.glyph(code.into())?;
                let area = g.area * coverage;
                if !g.outline.0.is_empty() && (threshold == 0. || area >= threshold) {
                    let [u, v] = base.map([x, t.rise]);
                    canvas.speck(Matrix([a, b, c, d, u, v]).map(g.center), area, color);
                }
                x += (g.advance * t.size + t.spacing + if code == 32 { t.word } else { 0. })
                    * t.horizontal;
            }
            t.cursor = t.cursor.concat(Matrix([1., 0., 0., 1., x, 0.]));
            return Ok(());
        }
        for item in items {
            if let Value::Num(value) = item {
                if vertical {
                    y -= value * t.size / 1000.;
                } else {
                    x -= value * t.size * t.horizontal / 1000.;
                }
                continue;
            }
            let Value::Bytes(bytes) = item else {
                return Err(Error::Pdf("cadena de texto"));
            };
            let stride = if glyphs.cid.is_some() { 2 } else { 1 };
            if !bytes.len().is_multiple_of(stride) {
                return Err(Error::Pdf("cadena CID"));
            }
            let mut label = if self.extracted.is_some()
                && t.mode == 3
                && !glyphs.embedded
                && stride == 1
                && glyphs.mapping.is_empty()
            {
                Replacement::label(bytes)
            } else {
                None
            };
            for item in bytes.chunks_exact(stride) {
                let code = if stride == 2 {
                    u16::from_be_bytes([item[0], item[1]])
                } else {
                    u16::from(item[0])
                };
                let metrics = glyphs.cid.as_ref().and_then(|c| c.vertical_metrics(code));
                let [_, vx, vy] = metrics.unwrap_or_default();
                let [u, v] = base.map([x - vx * t.size * t.horizontal, y + t.rise - vy * t.size]);
                let transform = Matrix([a, b, c, d, u, v]);
                let advance = if let Some(text) = &mut self.extracted {
                    // Con Widths o W la extracción no necesita rasterizar el glifo.
                    let advance = match glyphs.width(code) {
                        Some(w) => w,
                        None => glyphs.glyph(code)?.advance,
                    };
                    if visible {
                        let replacement =
                            self.marked.iter_mut().flatten().next().or(label.as_mut());
                        let mut buf = [0; 4];
                        let fallback = if t.mode == 3
                            && !glyphs.embedded
                            && stride == 1
                            && matches!(code, 9 | 10 | 13)
                        {
                            char::from(code as u8)
                        } else if stride == 1 {
                            unicode(code as u8, glyphs.embedded)
                        } else {
                            char::REPLACEMENT_CHARACTER
                        };
                        let value = glyphs
                            .mapping
                            .get(&code)
                            .map_or_else(|| &*fallback.encode_utf8(&mut buf), String::as_str);
                        text.record(value, replacement, advance, transform)?;
                    }
                    advance
                } else {
                    let g = glyphs.glyph(code)?;
                    if t.mode >= 4 {
                        g.outline
                            .append(self.clip.get_or_insert_with(Path::default), transform)?;
                    }
                    if visible && t.mode % 4 != 3 && !g.outline.0.is_empty() {
                        if tiny && t.mode == 0 {
                            let area = g.area * coverage;
                            if threshold == 0. || area >= threshold {
                                canvas.speck(transform.map(g.center), area, color);
                            }
                        } else {
                            g.outline.append(&mut self.path, transform)?
                        }
                    }
                    g.advance
                };
                if let Some([dy, ..]) = metrics {
                    y += dy * t.size + t.spacing;
                } else {
                    x += (advance * t.size
                        + t.spacing
                        + if code == 32 && stride == 1 {
                            t.word
                        } else {
                            0.
                        })
                        * t.horizontal;
                }
            }
        }
        if t.mode.is_multiple_of(2) && self.path.current().is_ok() {
            canvas.fill_ink(&self.path, color, false)?
        }
        t.cursor = t.cursor.concat(Matrix([1., 0., 0., 1., x, y]));
        Ok(())
    }
}

/// Texto en el orden solicitado, con cuadriláteros de avance aproximados en puntos.
/// Varias posiciones pueden compartir un intervalo de sustitución ActualText.
/// Los espacios y saltos inferidos no tienen un glifo asociado.
#[derive(Debug, Default)]
pub struct TextPage {
    pub content: String,
    pub glyphs: Vec<TextSpan>,
}
#[derive(Debug)]
pub struct TextSpan {
    pub range: std::ops::Range<usize>,
    pub quad: [Point; 4],
}
impl TextPage {
    pub(super) fn record(
        &mut self,
        text: &str,
        replacement: Option<&mut Replacement>,
        width: f64,
        transform: Matrix,
    ) -> Result<()> {
        if self.glyphs.len() >= 500_000 {
            return Err(Error::Limit("texto extraído"));
        }
        let range = match replacement {
            Some(Replacement {
                written: Some(range),
                ..
            }) => range.clone(),
            other => {
                let value = other.as_ref().map_or(text, |r| r.text.as_str());
                let start = self.content.len();
                if start + value.len() > 32 << 20 {
                    return Err(Error::Limit("texto extraído"));
                }
                self.content.push_str(value);
                let range = start..self.content.len();
                if let Some(r) = other {
                    r.written = Some(range.clone());
                }
                range
            }
        };
        self.glyphs.push(TextSpan {
            range,
            quad: [[0., -0.2], [width, -0.2], [width, 0.8], [0., 0.8]].map(|pt| transform.map(pt)),
        });
        Ok(())
    }

    /// Busca coincidencias literales y devuelve los intervalos UTF-8.
    pub fn find(&self, query: &str) -> Vec<std::ops::Range<usize>> {
        if query.is_empty() {
            return vec![];
        }
        self.content
            .match_indices(query)
            .map(|(i, s)| i..i + s.len())
            .collect()
    }
    pub fn selection(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = &TextSpan> {
        self.glyphs.iter().filter(move |g| {
            range.start < range.end && range.start < g.range.end && g.range.start < range.end
        })
    }
}

#[test]
fn embedded_control_codes_are_preserved() {
    for c in [0, 3, 9, 13, 31, 127] {
        assert_eq!(unicode(c, true), char::from(c));
        assert_eq!(unicode(c, false), char::REPLACEMENT_CHARACTER);
    }
}
