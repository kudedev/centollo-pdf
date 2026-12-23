//! Fuentes simples y CID horizontales o verticales. El lector secuencial comparte las fuentes simples de la misma revisión.
#[cfg(feature = "arabic")]
mod arabic;
#[cfg(feature = "cjk")]
pub(super) mod cjk;
mod cmap;
mod encoding;
mod reading;
mod search;
pub use search::{SearchIndex, SearchOptions};
mod substitute;
mod symbols;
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
    #[cfg(feature = "arabic")]
    arabic: Option<arabic::Fallback>,
    ids: HashMap<u16, GlyphId>,
    widths: Vec<f64>,
    first: usize,
    glyphs: HashMap<(u16, Option<char>), Glyph>,
    custom: Option<cmap::Encoding>,
    #[cfg(feature = "cjk")]
    cjk: Option<cjk::Map>,
    #[cfg(feature = "cjk")]
    substitute: std::sync::OnceLock<ScalerFont>,
    simple: Vec<Option<Glyph>>,
    cid: Option<cmap::Cid>,
    mapping: HashMap<u16, String>,
}
fn unicode_mapping(doc: &Document, d: &Dict) -> Result<HashMap<u16, String>> {
    Ok(if let Some(v) = d.opt("ToUnicode") {
        let o = doc.object(v.id()?)?;
        let data = filters::decode(
            o.value.dict()?,
            &doc.stream(v.id()?, &o, "ToUnicode")?,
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
        let mut custom = None;
        let child;
        #[cfg(feature = "cjk")]
        let mut cjk = None;
        let (d, cid) = match d.req("Subtype")?.name()? {
            b"Type0" => {
                let encoding = doc.resolve(d.req("Encoding")?)?;
                let vertical = if matches!(encoding, Value::Dict(_)) {
                    let map = cmap::Encoding::load(doc, d.req("Encoding")?.id()?)?;
                    let vertical = map.vertical;
                    custom = Some(map);
                    vertical
                } else {
                    match encoding.name()? {
                        b"Identity-H" => false,
                        b"Identity-V" => true,
                        #[cfg(feature = "cjk")]
                        name => {
                            cjk = Some(cjk::Map::load(name)?);
                            name.ends_with(b"-V")
                        }
                        #[cfg(not(feature = "cjk"))]
                        _ => return Err(Error::Unsupported("codificación CID")),
                    }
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
                let src = &doc.stream(file.id()?, &obj, "archivo de fuente")?;
                let buf = filters::decode(obj.value.dict()?, src, 32 << 20)?;

                data = Some(buf)
            }
        }
        let mut first = d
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
        #[cfg(feature = "arabic")]
        let arabic = if !embedded
            && cid.as_ref().is_none_or(|c| c.vertical.is_none())
            && mapping.values().any(|s| arabic::mapped(s))
        {
            Some(arabic::Fallback::new()?)
        } else {
            None
        };
        let face = match data {
            Some(bytes) => skrifa::Font::new(bytes, 0),
            None => {
                let name = d.req("BaseFont")?.name()?;
                let bytes = substitute::lookup(name);
                #[cfg(feature = "arabic")]
                let bytes = if arabic.is_some() && bytes.is_err() {
                    substitute::lookup(b"Helvetica")
                } else {
                    bytes
                };
                #[cfg(feature = "cjk")]
                let bytes = if cjk.is_some() && bytes.is_err() {
                    substitute::lookup(b"Times-Roman")
                } else {
                    bytes
                };
                skrifa::Font::new(bytes?, 0)
            }
        }
        .ok_or(Error::Unsupported("formato de fuente"))?;
        let ids = if cid.is_none() {
            let mut ids = encoding::simple(doc, d, &face, &mut mapping)?;
            if !embedded
                && d.opt("Encoding").is_none_or(
                    |v| matches!(v,Value::Dict(data) if data.opt("BaseEncoding").is_none()),
                )
            {
                if widths.is_empty() {
                    first = 0;
                }
                symbols::apply(d, &face, &mut widths, &mut mapping, &mut ids)?;
            }
            ids
        } else {
            HashMap::new()
        };
        Ok(Self {
            scaler: ScalerFont::force_unhinted(face, Some(1.)),
            embedded,
            #[cfg(feature = "arabic")]
            arabic,
            ids,
            first,
            widths,
            glyphs: HashMap::new(),
            custom,
            #[cfg(feature = "cjk")]
            cjk,
            #[cfg(feature = "cjk")]
            substitute: Default::default(),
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
    fn plain_text_path(&self) -> bool {
        #[cfg(feature = "arabic")]
        if self.arabic.is_some() {
            return false;
        }
        self.cid.is_none()
    }
    fn decode_source(
        &self,
        source: u16,
        width: usize,
        _remaining: &mut &[u8],
    ) -> Result<(u16, Option<char>)> {
        if let Some(map) = &self.custom {
            let ch = self
                .mapping
                .get(&source)
                .and_then(|s| s.chars().next())
                .unwrap_or(char::REPLACEMENT_CHARACTER);
            return Ok((map.cid(source, width)?, Some(ch)));
        }
        #[cfg(feature = "cjk")]
        if let Some(map) = &self.cjk {
            let (cid, ch) = map.decode(source, _remaining)?;
            return Ok((cid, Some(ch)));
        }
        Ok((source, None))
    }

    fn glyph(&mut self, code: u16, scalar: Option<char>) -> Result<&Glyph> {
        if self.cid.is_none() && code < 256 {
            if self.simple.is_empty() {
                self.simple.resize_with(256, || None);
            }
            let i = code as usize;
            if self.simple[i].is_none() {
                self.simple[i] = Some(self.load_glyph(code, scalar)?);
            }
            return self.simple[i].as_ref().ok_or(Error::Render);
        }
        // Dos caracteres Unicode pueden compartir CID, especialmente el CID 0.
        let key = (code, scalar);
        if !self.glyphs.contains_key(&key) {
            let g = self.load_glyph(code, scalar)?;
            self.glyphs.insert(key, g);
        }
        self.glyphs.get(&key).ok_or(Error::Render)
    }
    fn load_glyph(&self, code: u16, scalar: Option<char>) -> Result<Glyph> {
        let width = self.width(code);
        let ch = if let Some(ch) = scalar {
            ch
        } else if self.cid.is_some() {
            self.mapping
                .get(&code)
                .and_then(|s| s.chars().next())
                .unwrap_or(char::REPLACEMENT_CHARACTER)
        } else {
            unicode(code as u8, self.embedded)
        };
        let scaler = &self.scaler;
        #[cfg(feature = "cjk")]
        let scaler = if !self.embedded
            && self.cid.is_some()
            && ch != char::REPLACEMENT_CHARACTER
            && scaler.font().charmap().map_unicode(ch).is_none()
        {
            if self.substitute.get().is_none() {
                let _ = self.substitute.set(cjk::fallback()?);
            }
            self.substitute.get().ok_or(Error::Render)?
        } else {
            scaler
        };
        let font = scaler.font();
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
        } else if !self.embedded && ch == char::REPLACEMENT_CHARACTER {
            // Liberation carece de U+FFFD. El glifo .notdef mantiene el
            // avance y la extracción conserva el carácter de sustitución.
            font.charmap().map_unicode(ch).unwrap_or(GlyphId::NOTDEF)
        } else {
            font.charmap()
                .map_unicode(ch)
                .ok_or(Error::Unsupported("glifo sin correspondencia"))?
        };
        let advance = width.unwrap_or_else(|| {
            let raw = f64::from(scaler.linear_glyph_metrics().h_advance(id));
            // Las métricas de los tipos latinos de base se expresan en milésimas
            // de em. Evitar la deriva acumulada al usar la cuadrícula del TTF.
            if !self.embedded && self.cid.is_none() {
                (raw * 1000.).round() / 1000.
            } else {
                raw
            }
        });
        let mut outline = Outline::default();
        if let Some(shape) = scaler.outline(id) {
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
pub(super) fn unicode(c: u8, embedded: bool) -> char {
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
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum FontKey {
    Indirect(Id),
    Direct(usize),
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
    pub font: Option<FontKey>,
}
impl Text {
    fn glyph_transform(&self, base: Matrix) -> Matrix {
        base.concat(Matrix([
            self.horizontal * self.size,
            0.,
            0.,
            self.size,
            0.,
            self.rise,
        ]))
    }
    fn advance(&self, g: &Glyph, code: u8) -> f64 {
        (g.advance * self.size + self.spacing + if code == 32 { self.word } else { 0. })
            * self.horizontal
    }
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
/// Caché privada de una sola revisión. Los nombres locales y las fuentes
/// directas no son identificadores válidos entre páginas.
#[derive(Default)]
pub(super) struct Reuse(HashMap<Id, Font>);

/// Extracción secuencial con un máximo de cuatro fuentes simples reutilizadas.
pub struct TextReader {
    doc: Document,
    cache: Reuse,
}
impl Document {
    pub fn text_reader(&self) -> TextReader {
        TextReader {
            doc: self.clone(),
            cache: Reuse::default(),
        }
    }
}
impl TextReader {
    /// Número de página desde uno, tamaño en puntos y glifos en orden de contenido.
    pub fn page(&mut self, n: usize) -> Result<([f32; 2], TextPage)> {
        let page = self.doc.page(n)?;
        let text = super::draw::extract_cached(&self.doc, &page, false, Some(&mut self.cache))?.0;
        Ok((page.size.map(|x| x as f32), text))
    }
}
#[derive(Default)]
pub(super) struct Fonts {
    pub reuse: Reuse,
    /// Nombres ya resueltos dentro de los recursos del flujo en curso.
    pub local: Option<HashMap<Vec<u8>, FontKey>>,
    fonts: HashMap<FontKey, Font>,
    direct: Vec<Dict>,
    pub programs: HashMap<FontKey, std::sync::Arc<type3::Programs>>,
    path: Path,
    clip: Option<Path>,
    pub extracted: Option<TextPage>,
    pub image_area: f64,
    pub vertical_positions: Vec<usize>,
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
    pub fn retain_simple(&mut self, out: &mut Reuse) {
        for (key, font) in self.fonts.drain() {
            if out.0.len() == 4 {
                break;
            }
            if let FontKey::Indirect(id) = key
                && !font.embedded
                && font.cid.is_none()
                && font.widths.len() <= 256
                && font.ids.len() <= 256
                && font.mapping.len() <= 256
                && font.mapping.values().all(|v| v.len() <= 32)
            {
                out.0.insert(id, font);
            }
        }
    }

    pub fn end(&mut self, canvas: &mut Canvas) -> Result<()> {
        if let Some(path) = self.clip.take() {
            canvas.clip(&path, false)?
        }
        Ok(())
    }
    pub fn take_path(&mut self) -> Path {
        std::mem::take(&mut self.path)
    }

    #[cfg(feature = "write")]
    pub fn custom_format(&self, key: FontKey) -> Option<(bool, bool)> {
        let map = self.fonts.get(&key)?.custom.as_ref()?;
        Some((map.stride? == 2, map.vertical))
    }

    #[cfg(feature = "write")]
    pub fn editing_glyph(
        &mut self,
        key: FontKey,
        source: u16,
        remaining: &mut &[u8],
    ) -> Result<(u16, Option<char>, f64)> {
        let font = self
            .fonts
            .get_mut(&key)
            .ok_or(Error::Pdf("fuente de edición"))?;
        let (code, scalar) = font.decode_source(
            source,
            font.custom.as_ref().and_then(|m| m.stride).unwrap_or(1),
            remaining,
        )?;
        let ch = font.mapping.get(&source).map_or(scalar, |s| {
            let mut chars = s.chars();
            let ch = chars.next()?;
            chars.next().is_none().then_some(ch)
        });
        let advance = match font.width(code) {
            Some(w) => w,
            None => font.glyph(code, scalar)?.advance,
        };
        Ok((code, ch, advance))
    }

    #[cfg(feature = "write")]
    pub fn editing_vertical_metrics(&self, key: FontKey, code: u16) -> Result<[f64; 3]> {
        self.fonts
            .get(&key)
            .and_then(|f| f.cid.as_ref())
            .and_then(|cid| cid.vertical_metrics(code))
            .ok_or(Error::Pdf("métricas verticales de edición"))
    }
    pub fn select(&mut self, doc: &Document, res: &Dict, name: &[u8]) -> Result<FontKey> {
        if let Some(key) = self.local.as_ref().and_then(|names| names.get(name)) {
            return Ok(*key);
        }
        let key = self.resolve_font(doc, res, name)?;
        // Limitar también los alias que apuntan a una misma fuente.
        if let Some(names) = &mut self.local
            && names.len() < 128
            && name.len() <= 127
        {
            names.insert(name.to_vec(), key);
        }
        Ok(key)
    }

    fn resolve_font(&mut self, doc: &Document, res: &Dict, name: &[u8]) -> Result<FontKey> {
        let fonts = res.req("Font")?;
        let resolved;
        let dict = match fonts {
            Value::Dict(d) => d,
            _ => {
                resolved = doc.resolve(fonts)?;
                resolved.dict()?
            }
        };
        let source = dict.get(name).ok_or(Error::Pdf("fuente ausente"))?;
        let id = match source {
            Value::Ref(id) => FontKey::Indirect(*id),
            Value::Dict(desc) => {
                // El nombre local puede reutilizarse en distintos formularios.
                let index = self
                    .direct
                    .iter()
                    .position(|v| v == desc)
                    .unwrap_or(self.direct.len());
                FontKey::Direct(index)
            }
            _ => return Err(Error::Pdf("diccionario de fuente")),
        };
        if self.programs.contains_key(&id) || self.fonts.contains_key(&id) {
            return Ok(id);
        }
        if self.fonts.len() + self.programs.len() >= 128 {
            return Err(Error::Limit("fuentes"));
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.fonts.entry(id) {
            if let FontKey::Indirect(key) = id
                && let Some(font) = self.reuse.0.remove(&key)
            {
                slot.insert(font);
                return Ok(id);
            }
            let resolved;
            let desc = match source {
                Value::Dict(desc) => desc,
                _ => {
                    resolved = doc.resolve(source)?;
                    resolved.dict()?
                }
            };
            if desc.req("Subtype")?.name()? == b"Type3" {
                self.programs
                    .insert(id, std::sync::Arc::new(type3::Programs::load(doc, desc)?));
            } else {
                slot.insert(Font::load(doc, desc)?);
            }
            if matches!(id, FontKey::Direct(_)) {
                self.direct.push(desc.clone());
            }
        }
        Ok(id)
    }
    // Para series de etiquetas con el mismo estilo. Solo se puede omitir
    // un glifo ya resuelto si ni el canal de mayor contraste cambiaría.
    pub fn blank_advances(&self, t: &Text, m: Matrix, canvas: &Canvas) -> Option<[f64; 256]> {
        let font = self.fonts.get(&t.font?)?;
        let threshold = canvas.speck_threshold();
        if threshold == 0.
            || !font.plain_text_path()
            || font.simple.is_empty()
            || t.mode != 0
            || self.extracted.is_some()
        {
            return None;
        }
        let [a, b, c, d, ..] = t.glyph_transform(m.concat(t.cursor)).0;
        if a.hypot(b).max(c.hypot(d)) >= 0.7 {
            return None;
        }
        let coverage = (a * d - b * c).abs();
        // Un código todavía desconocido o visible invalida la suma y
        // obliga a mostrar la cadena completa por el recorrido normal.
        let mut steps = [f64::NAN; 256];
        for (code, glyph) in font.simple.iter().enumerate() {
            if let Some(g) = glyph
                && (g.outline.0.is_empty() || g.area * coverage < threshold)
            {
                steps[code] = t.advance(g, code as u8);
            }
        }
        Some(steps)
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
        let (mut x, mut y) = (0., 0.);
        let items = match v {
            Value::Array(a) => a.as_slice(),
            _ => std::slice::from_ref(v),
        };
        let base = m.concat(t.cursor);
        let mat = t.glyph_transform(base);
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
            && glyphs.plain_text_path()
            && let Value::Bytes(bytes) = v
        {
            for &code in bytes {
                let g = glyphs.glyph(code.into(), None)?;
                let area = g.area * coverage;
                if !g.outline.0.is_empty() && (threshold == 0. || area >= threshold) {
                    let [u, v] = base.map([x, t.rise]);
                    canvas.speck(Matrix([a, b, c, d, u, v]).map(g.center), area, color);
                }
                x += t.advance(g, code);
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
            let stride = glyphs
                .custom
                .as_ref()
                .map_or(if glyphs.cid.is_some() { 2 } else { 1 }, |m| {
                    m.stride.unwrap_or(1)
                });
            if !bytes.len().is_multiple_of(stride) {
                return Err(Error::Pdf("cadena CID"));
            }
            let mut label = if self.extracted.is_some()
                && t.mode == 3
                && !glyphs.embedded
                && stride == 1
                && glyphs.cid.is_none()
                && glyphs.mapping.is_empty()
            {
                Replacement::label(bytes)
            } else {
                None
            };
            let mut remaining = bytes.as_slice();
            while !remaining.is_empty() {
                #[cfg(feature = "arabic")]
                if glyphs.arabic.is_some() && self.extracted.is_none() {
                    let [u, v] = base.map([x, y + t.rise]);
                    let transform = Matrix([a, b, c, d, u, v]);
                    let target = arabic::Target {
                        fill: (visible && t.mode % 4 != 3).then_some(&mut self.path),
                        clip: (t.mode >= 4).then(|| self.clip.get_or_insert_with(Path::default)),
                    };
                    if let Some(dx) =
                        glyphs.arabic_run(&mut remaining, stride, t, transform, target)?
                    {
                        x += dx;
                        continue;
                    }
                }
                let stride = glyphs
                    .custom
                    .as_ref()
                    .map_or(stride, |m| m.width(remaining[0]));
                let item = remaining
                    .split_off(..stride)
                    .ok_or(Error::Pdf("cadena CID"))?;
                let source = if stride == 2 {
                    u16::from_be_bytes([item[0], item[1]])
                } else {
                    u16::from(item[0])
                };
                let (code, scalar) = glyphs.decode_source(source, stride, &mut remaining)?;
                let metrics = glyphs.cid.as_ref().and_then(|c| c.vertical_metrics(code));
                let [_, vx, vy] = metrics.unwrap_or_default();
                let [u, v] = base.map([x - vx * t.size * t.horizontal, y + t.rise - vy * t.size]);
                let transform = Matrix([a, b, c, d, u, v]);
                let advance = if let Some(text) = &mut self.extracted {
                    // Con Widths o W la extracción no necesita rasterizar el glifo.
                    let advance = match glyphs.width(code) {
                        Some(w) => w,
                        None => {
                            #[cfg(feature = "arabic")]
                            let arabic = glyphs.arabic_width(source);
                            #[cfg(not(feature = "arabic"))]
                            let arabic: Option<f64> = None;
                            match arabic {
                                Some(w) => w,
                                None => glyphs.glyph(code, scalar)?.advance,
                            }
                        }
                    };
                    if visible {
                        let replacement =
                            self.marked.iter_mut().flatten().next().or(label.as_mut());
                        let mut buf = [0; 4];
                        let fallback = if t.mode == 3
                            && !glyphs.embedded
                            && stride == 1
                            && glyphs.cid.is_none()
                            && matches!(code, 9 | 10 | 13)
                        {
                            char::from(code as u8)
                        } else if glyphs.cid.is_none() {
                            unicode(code as u8, glyphs.embedded)
                        } else {
                            scalar.unwrap_or(char::REPLACEMENT_CHARACTER)
                        };
                        let value = glyphs
                            .mapping
                            .get(&source)
                            .map_or_else(|| &*fallback.encode_utf8(&mut buf), String::as_str);
                        if vertical {
                            self.vertical_positions.push(text.glyphs.len());
                        }
                        text.record(value, replacement, advance, transform)?;
                    }
                    advance
                } else {
                    let g = glyphs.glyph(code, scalar)?;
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
                        + if source == 32 && stride == 1 {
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

/// Métricas de una fuente de página sin depender del rasterizador ni
/// sustituir los códigos CID por sus índices de glifo.
#[cfg(feature = "write")]
pub struct PageFont {
    fonts: Fonts,
    key: FontKey,
}
#[cfg(feature = "write")]
impl Document {
    pub fn page_font(&self, n: usize, name: &[u8]) -> Result<PageFont> {
        if self.access().is_some_and(|p| !p.copy) {
            return Err(Error::CopyRestricted);
        }
        let page = self.page(n)?;
        let mut fonts = Fonts::default();
        let key = fonts.select(self, &page.resources, name)?;
        let font = fonts
            .fonts
            .get(&key)
            .ok_or(Error::Unsupported("tipo de fuente"))?;
        if font.cid.as_ref().is_some_and(|c| c.vertical.is_some()) {
            return Err(Error::Unsupported("edición vertical"));
        }
        #[cfg(feature = "cjk")]
        if font.cjk.is_some() {
            return Err(Error::Unsupported("edición CMap variable"));
        }
        if font.custom.as_ref().is_some_and(|m| m.stride.is_none()) {
            return Err(Error::Unsupported("edición CMap variable"));
        }
        Ok(PageFont { fonts, key })
    }
}
#[cfg(feature = "write")]
impl PageFont {
    /// Devuelve la cadena Unicode completa y el avance normalizado en em.
    pub fn metrics(&mut self, code: u16) -> Result<(String, f64)> {
        let font = self
            .fonts
            .fonts
            .get_mut(&self.key)
            .ok_or(Error::Pdf("fuente"))?;
        if font.cid.is_none() && code > 255 {
            return Err(Error::Pdf("código simple"));
        }
        let value = match font.mapping.get(&code) {
            Some(s) => s.clone(),
            None if font.cid.is_none() => unicode(code as u8, font.embedded).to_string(),
            _ => return Err(Error::Unsupported("código sin Unicode")),
        };
        let (cid, scalar) = font.decode_source(
            code,
            font.custom.as_ref().and_then(|m| m.stride).unwrap_or(1),
            &mut &[][..],
        )?;
        let width = match font.width(cid) {
            Some(w) => w,
            None => font.glyph(cid, scalar)?.advance,
        };
        Ok((value, width))
    }
}
