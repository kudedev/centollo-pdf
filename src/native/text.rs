//! Fuentes simples y CID horizontales o verticales. El lector secuencial comparte las fuentes simples de la misma revisión.
#[cfg(feature = "arabic")]
mod arabic;
#[cfg(feature = "cjk")]
pub(super) mod cjk;
mod cmap;
mod encoding;
mod locations;
mod reading;
mod search;
pub use search::{SearchIndex, SearchOptions};
mod substitute;
mod symbols;
mod type1;
pub(super) mod type3;
use super::{Document, Error, Result, filters};
use crate::limits;
use centollo_raster::{Canvas, Dab, Ink, Matrix, Outline as Contour, Path, Point};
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
#[derive(Clone)]
struct Outline {
    ops: Vec<Op>,
    unit: f64,
}
impl Default for Outline {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            unit: 1.,
        }
    }
}
fn p(x: f32, y: f32) -> Point {
    [x.into(), y.into()]
}
/// Contornos sin ajustar a ninguna cuadrícula. Unas pocas fuentes chinas
/// colocan sus trazos con instrucciones y sin ellas quedan sueltos. Se ejecutan
/// a un tamaño en que el redondeo no se nota.
fn outlines(face: skrifa::Font) -> ScalerFont {
    const FINE: f32 = 1024.;
    match face.is_hint_reliant() {
        true => ScalerFont::unhinted(face, Some(FINE)),
        false => ScalerFont::force_unhinted(face, None),
    }
}
impl Outline {
    /// Estrecha los contornos sin tocar su altura.
    fn condense(&mut self, ratio: f64) {
        for op in &mut self.ops {
            match op {
                Op::Move(a) | Op::Line(a) => a[0] *= ratio,
                Op::Quad(a, b) => {
                    a[0] *= ratio;
                    b[0] *= ratio;
                }
                Op::Cubic(a, b, c) => {
                    a[0] *= ratio;
                    b[0] *= ratio;
                    c[0] *= ratio;
                }
                Op::Close => {}
            }
        }
    }
}
impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.ops.push(Op::Move(p(x, y)))
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.ops.push(Op::Line(p(x, y)))
    }
    fn quad_to(&mut self, u: f32, v: f32, x: f32, y: f32) {
        self.ops.push(Op::Quad(p(u, v), p(x, y)))
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.ops.push(Op::Cubic(p(a, b), p(c, d), p(x, y)))
    }
    fn close(&mut self) {
        self.ops.push(Op::Close)
    }
}
impl Outline {
    fn append(&self, path: &mut Path, m: Matrix) -> Result<()> {
        self.draw::<false>(path, m)
    }
    fn draw<const FILL: bool>(&self, path: &mut Path, m: Matrix) -> Result<()> {
        let m = if self.unit == 1. {
            m
        } else {
            m.concat(Matrix([self.unit, 0., 0., self.unit, 0., 0.]))
        };
        for op in &self.ops {
            match *op {
                Op::Move(a) => path.begin(m.map(a))?,
                Op::Line(a) => path.line(m.map(a))?,
                Op::Quad(a, b) if FILL => {
                    let [u, v] = m.map(a);
                    let end = m.map(b);
                    let control = |[x, y]: Point| [(x + 2. * u) / 3., (y + 2. * v) / 3.];
                    path.glyph_curve(control(path.current()?), control(end), end)?;
                }
                Op::Cubic(a, b, c) if FILL => path.glyph_curve(m.map(a), m.map(b), m.map(c))?,
                Op::Quad(a, b) => path.quad(m.map(a), m.map(b))?,
                Op::Cubic(a, b, c) => path.cubic(m.map(a), m.map(b), m.map(c))?,
                Op::Close => path.close()?,
            }
        }
        Ok(())
    }
}
#[derive(Clone)]
struct Glyph {
    outline: Outline,
    advance: f64,
    ink: std::sync::OnceLock<(f64, Point)>,
}
struct Font {
    scaler: ScalerFont,
    /// Reserva del programa incrustado. Las sustitutas usan datos estáticos.
    program_bytes: usize,
    /// Fichero TrueType ya verificado, independiente de la codificación PDF.
    program_id: Option<Id>,
    /// Sustituto de los glifos que faltan en un archivo de fuente dañado.
    spare: Option<ScalerFont>,
    embedded: bool,
    /// Una de las catorce fuentes estándar, o uno de sus alias.
    standard: bool,
    /// Fuente compuesta sin incrustar cuyos CID son glifos de Windows.
    windows: bool,
    /// Fuente simple con un archivo TrueType.
    sfnt: bool,
    symbolic_subset: bool,
    /// Anchura de los códigos que no están en Widths.
    missing: Option<f64>,
    #[cfg(feature = "arabic")]
    arabic: Option<arabic::Fallback>,
    encoding: encoding::Simple,
    widths: Vec<f64>,
    first: usize,
    glyphs: HashMap<(u16, Option<char>), Glyph>,
    custom: Option<cmap::Encoding>,
    /// Texto de los CID cuando ToUnicode no lo da.
    #[cfg(feature = "cjk")]
    collection: Option<cjk::Collection>,
    #[cfg(feature = "cjk")]
    substitute: std::sync::OnceLock<ScalerFont>,
    simple: Vec<Option<Glyph>>,
    cid: Option<cmap::Cid>,
    implicit_encoding: bool,
    mapping: cmap::Unicode,
}
fn unicode_mapping(doc: &Document, d: &Dict, mixed: bool) -> Result<cmap::Unicode> {
    // Cada mapa puede partir de otro. El más general se lee primero.
    let mut chain = Vec::new();
    let mut next = d.opt("ToUnicode").cloned();
    while let Some(Value::Ref(id)) = next {
        let o = doc.object(id)?;
        let Value::Dict(d) = &o.value else { break };
        if chain.len() == 8 {
            return Err(Error::Limit("CMap heredados"));
        }
        chain.push(doc.decode(d, &doc.stream(id, &o, "ToUnicode")?, limits::CMAP)?);
        next = d.opt("UseCMap").cloned();
    }
    chain
        .iter()
        .rev()
        .try_fold(cmap::Unicode::new(mixed), |map, data| {
            cmap::parse(data, map)
        })
}
/// Lo que una fuente compuesta dice antes de leer su descendiente.
struct Composite {
    /// El CMap de su codificación, si no es una de las dos identidades.
    custom: Option<cmap::Encoding>,
    vertical: bool,
    /// El descendiente, ya resuelto.
    child: Value,
    /// El descendiente se perdió y, para mostrar la página, la fuente sigue
    /// sin él.
    lost: bool,
}
impl Composite {
    fn read(doc: &Document, d: &Dict) -> Result<Self> {
        let encoding = doc.resolve(d.req("Encoding")?)?;
        let mut custom = None;
        let vertical = if matches!(encoding, Value::Dict(_)) {
            let map = cmap::Encoding::load(doc, d.req("Encoding")?.id()?)?;
            custom.insert(map).vertical
        } else {
            match encoding.name()? {
                b"Identity-H" => false,
                b"Identity-V" => true,
                name => custom.insert(cmap::Encoding::named(name)?).vertical,
            }
        };
        let descendants = doc.resolve(d.req("DescendantFonts")?)?;
        let [v] = descendants.array()? else {
            return Err(Error::Pdf("descendiente CID"));
        };
        let child = doc.resolve(v)?;
        let lost = doc.preview()
            && matches!(child, Value::Null)
            && encoding.name().ok() == Some(b"Identity-H");
        Ok(Self {
            custom,
            vertical,
            child,
            lost,
        })
    }
}
/// El programa de una fuente, el que nombra su descriptor.
#[derive(Default)]
struct Program<'a> {
    /// Sus bytes, si no los cargó ya otra fuente.
    data: Option<Vec<u8>>,
    /// El objeto de un programa TrueType, que varias fuentes pueden compartir.
    id: Option<Id>,
    /// La fuente que ya lo cargó.
    shared: Option<&'a Font>,
    /// Solo se pudo leer en parte.
    damaged: bool,
}
impl<'a> Program<'a> {
    /// `d` es el diccionario que lleva el descriptor `fd`: la fuente simple o
    /// el descendiente de una compuesta.
    fn read(doc: &Document, d: &Dict, fd: &Dict, fonts: &'a Fonts) -> Result<Self> {
        let mut program = Self::default();
        let Some(file) = fd
            .opt("FontFile2")
            .or_else(|| fd.opt("FontFile3"))
            .or_else(|| fd.opt("FontFile"))
        else {
            return Ok(program);
        };
        let id = file.id()?;
        if fd.opt("FontFile2").is_some()
            && matches!(
                d.opt("Subtype").and_then(|v| v.name().ok()),
                Some(b"CIDFontType2" | b"TrueType")
            )
        {
            program.id = Some(id);
            program.shared = fonts.program(id);
        }
        if program.shared.is_none() {
            let obj = doc.object(id)?;
            let src = &doc.stream(id, &obj, "archivo de fuente")?;
            let dict = obj.value.dict()?;
            program.data = Some(match filters::decode(dict, src, limits::FONT) {
                // Aprovechar los contornos que se puedan leer.
                Err(centollo_syntax::Error::Invalid(_) | centollo_syntax::Error::Incomplete)
                    if doc.preview() =>
                {
                    program.damaged = true;
                    let mut bytes = doc.decode(dict, src, limits::FONT)?;
                    let whole = dict.opt("Length1").and_then(|v| v.uint().ok());
                    let whole = whole.unwrap_or(0).min(limits::FONT);
                    bytes.resize(whole.max(bytes.len()), 0);
                    bytes
                }
                result => result?,
            });
        }
        if let Some(bytes) = program.data.as_mut() {
            if doc.preview() && matches!(d.req("Subtype")?.name()?, b"CIDFontType2" | b"TrueType") {
                locations::restore(doc, bytes);
            }
            // Soltar el sobrante de la reserva inicial de Flate antes de
            // compartir el programa. Realojar búferes mayores puede encarecer
            // la primera página. Su capacidad completa cuenta para la caché.
            if bytes.capacity() <= limits::GUESS {
                bytes.shrink_to_fit();
            }
        }
        Ok(program)
    }
    /// La cara del programa, legible o no, y los bytes que ocupa. Dos
    /// diccionarios pueden usar el mismo FontFile2 con distintos mapas,
    /// anchuras o índices CID. Solo se comparten los bytes.
    fn face(self, cid0: Option<&mut cmap::Cid>) -> (usize, Option<Option<skrifa::Font>>) {
        match self.shared {
            Some(font) => (
                font.program_bytes,
                Some(skrifa::Font::new(font.scaler.font().source().clone(), 0)),
            ),
            None => (
                self.data.as_ref().map_or(0, Vec::capacity),
                self.data.map(|bytes| {
                    let Some(cid) = cid0 else {
                        return skrifa::Font::new(bytes, 0);
                    };
                    let data = skrifa::font::Blob::from(bytes);
                    let face = skrifa::Font::new(data.clone(), 0);
                    // En un CFF suelto el escalador ya resuelve los CID.
                    // Dentro de OpenType necesitamos nuestro propio mapa.
                    if !face.as_ref().is_some_and(skrifa::Font::is_cid_keyed)
                        && let Some(ids) = charset(&data)
                    {
                        cid.ids = Some(ids);
                    }
                    face
                }),
            ),
        }
    }
}
/// El glifo de cada CID, en pares de bytes, según el charset de un programa
/// CFF con ROS: ahí el charset asocia cada GID a un CID. El programa puede ir
/// suelto o dentro de un archivo OpenType.
fn charset(bytes: &[u8]) -> Option<Vec<u8>> {
    use skrifa::raw::{FontRef, ps::cff::CffFontRef, types::Tag};
    let cff = FontRef::new(bytes)
        .ok()
        .and_then(|face| face.table_data(Tag::new(b"CFF ")))
        .map(|table| table.as_bytes())
        .unwrap_or(bytes);
    let font = CffFontRef::new_cff(cff, 0, None).ok()?;
    if !font.is_cid() {
        return None;
    }
    let charset = font.charset()?;
    let mut ids = Vec::new();
    for (glyph, sid) in charset.iter().take(65536) {
        let i = usize::from(sid.to_u16()) * 2;
        if ids.len() < i + 2 {
            ids.resize(i + 2, 0);
        }
        ids[i..i + 2].copy_from_slice(&(glyph.to_u32() as u16).to_be_bytes());
    }
    Some(ids)
}
/// El primer código y las anchuras de una fuente simple, en ems.
fn declared_widths(doc: &Document, d: &Dict) -> Result<(usize, Vec<f64>)> {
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
    Ok((first, widths))
}
impl Font {
    fn load(doc: &Document, d: &Dict, fonts: &Fonts) -> Result<Self> {
        let composite = match d.req("Subtype")?.name()? {
            b"Type0" => Some(Composite::read(doc, d)?),
            b"Type1" | b"TrueType" | b"MMType1" => None,
            _ => return Err(Error::Unsupported("tipo de fuente")),
        };
        let mixed = composite
            .as_ref()
            .and_then(|c| c.custom.as_ref())
            .is_some_and(|m| m.stride.is_none());
        // ToUnicode es independiente de los códigos que seleccionan los
        // contornos. Si está dañado, la vista aún puede usar la codificación
        // propia de la fuente. Los límites de lectura se propagan siempre.
        let mut mapping = match unicode_mapping(doc, d, mixed) {
            Err(Error::Pdf(_)) if doc.preview() => cmap::Unicode::default(),
            result => result?,
        };
        let implicit_encoding = mapping.is_empty() && d.opt("Encoding").is_none();
        let mut custom = None;
        let child;
        #[cfg(feature = "cjk")]
        let mut collection = None;
        let (d, mut cid) = match composite {
            Some(composite) => {
                custom = composite.custom;
                child = composite.child;
                if composite.lost && !mapping.is_empty() {
                    // Se perdió el descendiente. ToUnicode conserva los códigos
                    // de dos bytes para la sustituta, sin métricas específicas.
                    (
                        d,
                        Some(cmap::Cid {
                            fallback: 1.,
                            ..Default::default()
                        }),
                    )
                } else {
                    let child = child.dict()?;
                    #[cfg(feature = "cjk")]
                    {
                        collection = cjk::Collection::find(doc, child);
                    }
                    (
                        child,
                        Some(cmap::Cid::load(doc, child, composite.vertical)?),
                    )
                }
            }
            None => (d, None),
        };
        let mut sfnt = false;
        let mut missing = d.opt("Widths").map(|_| 0.);
        let descriptor = d
            .opt("FontDescriptor")
            .map(|v| doc.resolve(v))
            .transpose()?;
        let descriptor = descriptor.as_ref().map(Value::dict).transpose()?;
        let mut program = Program::default();
        if let Some(fd) = descriptor {
            sfnt = cid.is_none() && fd.opt("FontFile2").is_some();
            if let Some(width) = fd.opt("MissingWidth") {
                missing = missing.and(Some(width.number()? / 1000.));
            }
            program = Program::read(doc, d, fd, fonts)?;
        }
        let (mut first, mut widths) = declared_widths(doc, d)?;
        let (program_id, damaged) = (program.id, program.damaged);
        let cid0 = if cid.is_some() && d.req("Subtype")?.name()? == b"CIDFontType0" {
            cid.as_mut()
        } else {
            None
        };
        let (program_bytes, mut face) = program.face(cid0);
        // Sin un programa legible quedan la codificación y las anchuras.
        if doc.preview() && matches!(face, Some(None)) {
            face = None;
            sfnt = false;
        }
        let embedded = face.is_some();
        if !embedded || cid.is_none() {
            mapping.expand();
        }
        #[cfg(feature = "arabic")]
        let arabic = arabic::Fallback::wanted(embedded, cid.as_ref(), &mapping)?;
        let serif = custom.as_ref().is_some_and(|m| m.predefined);
        #[cfg(feature = "cjk")]
        let serif = serif || collection.is_some();
        let substitute = || substitute::face(d, descriptor, cid.is_none(), serif, doc.preview());
        let spare = match damaged && embedded && cid.is_none() {
            true => substitute()?.map(|face| ScalerFont::force_unhinted(face, None)),
            false => None,
        };
        let face = match face {
            Some(face) => face,
            None => substitute()?,
        }
        .ok_or(Error::Unsupported("formato de fuente"))?;
        let encoding = if cid.is_none() {
            let mut simple = encoding::simple(doc, d, &face, embedded, &mut mapping.explicit)?;
            if !embedded
                && d.opt("Encoding").is_none_or(
                    |v| matches!(v,Value::Dict(data) if data.opt("BaseEncoding").is_none()),
                )
            {
                if widths.is_empty() {
                    first = 0;
                }
                symbols::apply(d, &face, &mut widths, &mut mapping.explicit, &mut simple)?;
            }
            simple
        } else {
            encoding::Simple::default()
        };
        let name = d.opt("BaseFont").and_then(|v| v.name().ok());
        Ok(Self {
            // Conservar los contornos en unidades de fuente hasta aplicar
            // la matriz de texto. A un píxel por em, el redondeo de 26.6
            // llega a desplazar varios píxeles un trazo al ampliar la página.
            scaler: outlines(face),
            program_bytes,
            program_id: program_id.filter(|_| embedded && !damaged),
            spare,
            embedded,
            standard: name.is_some_and(substitute::is_standard),
            windows: !embedded
                && custom.is_none()
                && cid.is_some()
                && name.is_some_and(substitute::is_windows),
            sfnt,
            symbolic_subset: doc.preview()
                && sfnt
                && d.opt("Encoding").is_none()
                && descriptor
                    .and_then(|fd| fd.opt("Flags")?.uint().ok())
                    .is_some_and(|flags| flags & 4 != 0),
            missing,
            #[cfg(feature = "arabic")]
            arabic,
            encoding,
            first,
            widths,
            glyphs: HashMap::new(),
            custom,
            #[cfg(feature = "cjk")]
            collection,
            #[cfg(feature = "cjk")]
            substitute: Default::default(),
            simple: Vec::new(),
            cid,
            implicit_encoding,
            mapping,
        })
    }
    fn width(&self, code: u16) -> Option<f64> {
        if let Some(cid) = &self.cid {
            Some(cid.widths.get(&code).copied().unwrap_or(cid.fallback))
        } else {
            let index = (code as usize).checked_sub(self.first);
            let width = index.and_then(|i| self.widths.get(i)).copied();
            width.or(self.missing)
        }
    }
    fn plain_text_path(&self) -> bool {
        #[cfg(feature = "arabic")]
        if self.arabic.is_some() {
            return false;
        }
        self.cid.is_none()
    }
    /// Bytes de cada código, si todos tienen la misma longitud.
    fn stride(&self) -> Option<usize> {
        match &self.custom {
            Some(map) => map.stride,
            None => Some(if self.cid.is_some() { 2 } else { 1 }),
        }
    }
    /// Extrae el siguiente código de una cadena.
    fn next(&self, bytes: &mut &[u8]) -> Result<cmap::Code> {
        if let Some(map) = &self.custom {
            let mut code = map.next(bytes)?;
            // Si la fuente no tiene el glifo se usa el que indique el mapa.
            if self.embedded
                && let Some(cid) = map.blank(code.source, code.width)
                && !self.contains(code.cid)
            {
                code.cid = cid;
            }
            return Ok(code);
        }
        let width = if self.cid.is_some() { 2 } else { 1 };
        let raw = bytes.split_off(..width).ok_or(Error::Pdf("cadena CID"))?;
        let code = raw.iter().fold(0, |n, &b| n << 8 | u16::from(b));
        Ok(cmap::Code {
            source: code.into(),
            width,
            cid: code,
        })
    }
    /// Si una fuente incrustada tiene glifo para el CID.
    fn contains(&self, cid: u16) -> bool {
        let font = self.scaler.font();
        match &self.cid {
            Some(_) if font.is_cid_keyed() => font.glyph_by_cid(cid.into()).is_some(),
            Some(map) => {
                let id = map.glyph(cid);
                id != GlyphId::NOTDEF && self.scaler.outline(id).is_some()
            }
            None => true,
        }
    }
    /// Avance de un código al extraer el texto. Con Widths o W no hace falta
    /// rasterizar el glifo.
    fn measure(&mut self, item: &cmap::Code) -> Result<f64> {
        if let Some(width) = self.width(item.cid) {
            return Ok(width);
        }
        #[cfg(feature = "arabic")]
        if let Some(width) = self.arabic_width(item) {
            return Ok(width);
        }
        Ok(self.glyph(item.cid, None)?.advance)
    }
    /// Texto de un código: el de ToUnicode y, si no lo da, el de la colección
    /// o el mapa Unicode de una fuente compuesta, o el carácter del código de
    /// una simple. En el texto invisible de una fuente sin incrustar se
    /// conservan el tabulador y los saltos de línea.
    fn text<'a>(
        &'a self,
        item: &cmap::Code,
        invisible: bool,
        [buf, mapped]: &'a mut [[u8; 4]; 2],
    ) -> &'a str {
        match self.mapping.get(item, mapped) {
            Some(text) => text,
            None if self.cid.is_some() => self.unmapped(item, buf).unwrap_or("\u{fffd}"),
            None => {
                let code = item.cid;
                let hidden = invisible && !self.embedded;
                let ch = if hidden && matches!(code, 9 | 10 | 13) {
                    char::from(code as u8)
                } else {
                    unicode(code as u8, self.embedded)
                };
                ch.encode_utf8(buf)
            }
        }
    }
    /// Una fuente simple sin incrustar que no dice qué texto llevan sus códigos.
    fn lacks_text(&self) -> bool {
        !self.embedded && self.cid.is_none() && (self.mapping.is_empty() || self.implicit_encoding)
    }
    /// Texto de un código compuesto sin entrada en ToUnicode (9.10.2).
    /// La colección normaliza los códigos de uso privado y los radicales.
    fn unmapped<'a>(&'a self, code: &cmap::Code, buf: &'a mut [u8; 4]) -> Option<&'a str> {
        #[cfg(feature = "cjk")]
        if let Some(text) = self.collection.and_then(|c| c.text(code.cid)) {
            return Some(text);
        }
        Some(self.character(code)?.encode_utf8(buf))
    }
    /// Carácter que el propio código representa en un mapa Unicode.
    fn character(&self, code: &cmap::Code) -> Option<char> {
        self.custom.as_ref().filter(|m| m.unicode)?;
        let units = [(code.source >> 16) as u16, code.source as u16];
        let units = &units[if code.width == 4 { 0 } else { 1 }..];
        let ch = char::decode_utf16(units.iter().copied()).next()?.ok()?;
        (!ch.is_control()).then_some(ch)
    }
    /// Carácter de un glifo que el PDF solo da por su número. La anchura
    /// declarada debe ser la suya.
    fn windows_character(&self, cid: u16) -> Option<char> {
        let glyph = self.cid.as_ref().filter(|_| self.windows)?.glyph(cid);
        let ch = substitute::windows_glyph(glyph.to_u32())?;
        let font = self.scaler.font();
        let id = font.charmap().map_unicode(ch)?;
        let width = self.scaler.linear_glyph_metrics().h_advance(id);
        let em = self.scaler.ppem();
        let em = em.map_or_else(|| f64::from(font.units_per_em().max(1)), f64::from);
        let width = f64::from(width) / em;
        ((self.width(cid)? - width).abs() < 0.01).then_some(ch)
    }
    /// Carácter con el que se busca el glifo en una fuente de sustitución.
    fn scalar(&self, code: &cmap::Code) -> Option<char> {
        if self.embedded || self.cid.is_none() {
            return None;
        }
        // ToUnicode describe texto lógico y puede diferir del glifo visible.
        if let Some(ch) = self.character(code) {
            return Some(ch);
        }
        let mut buf = [0; 4];
        let mut mapped = [0; 4];
        let Some(text) = self
            .mapping
            .get(code, &mut mapped)
            .or_else(|| self.unmapped(code, &mut buf))
        else {
            return self.windows_character(code.cid);
        };
        let mut chars = text.chars();
        let first = chars.next()?;
        // Un glifo con varios caracteres, como 1/9, puede tener uno propio.
        match chars.next() {
            Some(_) => self.character(code).or(Some(first)),
            None => Some(first),
        }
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
    fn load_glyph(&mut self, code: u16, scalar: Option<char>) -> Result<Glyph> {
        let width = self.width(code);
        let ch = if let Some(ch) = scalar {
            ch
        } else if self.cid.is_some() {
            char::REPLACEMENT_CHARACTER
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
                    .or_else(|| font.glyph_by_cid(0))
                    .unwrap_or(GlyphId::NOTDEF)
            } else {
                // Un índice que no está en la fuente usa el del CID 0.
                let id = cid.glyph(code);
                scaler.outline(id).map_or_else(|| cid.glyph(0), |_| id)
            }
        } else if let Some(id) = self.encoding.glyph(font, code) {
            id
        } else if !self.embedded && ch == char::REPLACEMENT_CHARACTER {
            // Liberation carece de U+FFFD. El glifo .notdef mantiene el
            // avance y la extracción conserva el carácter de sustitución.
            font.charmap().map_unicode(ch).unwrap_or(GlyphId::NOTDEF)
        } else {
            let map = font.charmap();
            // WinAnsi repite el espacio y el guion en dos códigos y asigna la
            // viñeta a los libres (ISO 32000-2, D.2).
            let twin = match ch {
                '\u{a0}' => ' ',
                '\u{ad}' => '-',
                char::REPLACEMENT_CHARACTER => '•',
                _ => ch,
            };
            map.map_unicode(ch)
                .or_else(|| map.map_unicode(twin))
                .unwrap_or(GlyphId::NOTDEF)
        };
        let unit = 1.
            / scaler
                .ppem()
                .map_or_else(|| f64::from(font.units_per_em().max(1)), f64::from);
        let metric = || f64::from(scaler.linear_glyph_metrics().h_advance(id)) * unit;
        let advance = width.unwrap_or_else(|| {
            let raw = metric();
            // Las métricas de los tipos latinos de base se expresan en milésimas
            // de em. Evitar la deriva acumulada al usar la cuadrícula del TTF.
            if !self.embedded && self.cid.is_none() {
                (raw * 1000.).round() / 1000.
            } else {
                raw
            }
        });
        let mut outline = Outline {
            ops: Vec::new(),
            unit,
        };
        // Un carácter sin glifo se dibuja con .notdef. En TrueType la norma lo
        // deja libre y, como un espacio ausente, solo ocupa su anchura.
        let hidden = id == GlyphId::NOTDEF
            && self.cid.is_none()
            && (self.sfnt || !self.embedded || ch.is_whitespace() || ch == '\u{ad}')
            // Algunas fuentes simbólicas empiezan el subconjunto en GID 0.
            // Exigir carácter explícito y coincidencia de la anchura.
            && !(self.symbolic_subset && !self.widths.is_empty() && usize::from(code) == self.first
                && self.mapping.explicit.get(&u64::from(code)).is_some_and(|s| !s.trim().is_empty())
                && (advance - metric()).abs() <= 0.0005);
        if hidden {
        } else if let Some(shape) = scaler.outline(id) {
            let drawn = match font.kind() {
                skrifa::font::Kind::Type1(face)
                    if !face.is_cid_keyed() && face.multiple_master().is_none() =>
                {
                    type1::draw(face, id, scaler.ppem(), &mut outline).is_ok()
                }
                _ => shape.draw(DrawMemory::Scratch, &mut outline).is_ok(),
            };
            if !drawn && self.spare.is_none() {
                return Err(Error::Pdf("contorno"));
            }
        }
        let mut mapped = [0; 4];
        let text = self.mapping.lookup(u64::from(code), &mut mapped);
        let ch = text.and_then(|s| s.chars().next()).unwrap_or(ch);
        if let Some(spare) = &self.spare
            && outline.ops.is_empty()
            && !ch.is_whitespace()
            && let Some(id) = spare.font().charmap().map_unicode(ch)
            && let Some(shape) = spare.outline(id)
        {
            outline.unit = 1. / f64::from(spare.font().units_per_em().max(1));
            shape
                .draw(DrawMemory::Scratch, &mut outline)
                .map_err(|_| Error::Pdf("contorno"))?;
        }
        // Un sustituto más ancho que la fuente original montaría sus letras. Las
        // caras estándar ya tienen su propio ancho.
        if !self.embedded && !self.standard && self.cid.is_none() && width.is_some_and(|w| w > 0.) {
            let ratio = advance / metric();
            if ratio < 0.995 {
                outline.condense(ratio);
            }
        }
        Ok(Glyph {
            outline,
            advance,
            ink: Default::default(),
        })
    }
}
impl Glyph {
    /// Solo el texto que se reduce a un punto necesita el centro y el área.
    /// Se miden en el espacio del glifo, así que sirven para cualquier vista.
    fn ink(&self) -> Result<(f64, Point)> {
        if let Some(&v) = self.ink.get() {
            return Ok(v);
        }
        let mut shape = Path::default();
        self.outline
            .append(&mut shape, Matrix([16., 0., 0., 16., 0., 0.]))?;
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
        let ink = (area.abs() / 512., center);
        let _ = self.ink.set(ink);
        Ok(ink)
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
    /// Entre BT y ET.
    pub open: bool,
    /// TK false: cada glifo se compone sobre los anteriores.
    pub separate: bool,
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
    fn blank_advances(
        &self,
        glyphs: &[Option<Glyph>],
        m: Matrix,
        threshold: f64,
    ) -> Option<[f64; 256]> {
        let [a, b, c, d, ..] = self.glyph_transform(m.concat(self.cursor)).0;
        if a.hypot(b).max(c.hypot(d)) >= 0.7 {
            return None;
        }
        let coverage = (a * d - b * c).abs();
        // Un código todavía desconocido o visible invalida la suma y
        // obliga a mostrar la cadena completa por el recorrido normal.
        let mut steps = [f64::NAN; 256];
        for (code, glyph) in glyphs.iter().enumerate() {
            if let Some(g) = glyph
                && (g.outline.ops.is_empty() || g.ink().ok()?.0 * coverage < threshold)
            {
                steps[code] = self.advance(g, code as u8);
            }
        }
        Some(steps)
    }
    pub fn advance_blank(&mut self, steps: &[f64; 256], bytes: &[u8]) -> bool {
        let mut dx = 0.;
        for &code in bytes {
            dx += steps[code as usize];
        }
        if !dx.is_finite() {
            return false;
        }
        self.cursor = self.line.concat(Matrix([1., 0., 0., 1., dx, 0.]));
        true
    }
}
/// Glifos ya resueltos de una fuente simple. Permite componer etiquetas en
/// otros hilos, que no pueden cargar los que falten.
pub(super) struct Kit(Vec<Option<Glyph>>);
impl Kit {
    pub fn blank_advances(&self, t: &Text, m: Matrix) -> Option<[f64; 256]> {
        t.blank_advances(&self.0, m, Dab::MIN_AREA)
    }
    /// Si el texto es tan pequeño que cada glifo se reduce a su área.
    pub fn tiny(t: &Text, m: Matrix) -> bool {
        let [a, b, c, d, ..] = t.glyph_transform(m.concat(t.cursor)).0;
        a.hypot(b).max(c.hypot(d)) < 0.7
    }
    /// Recorre los glifos de una cadena como `Fonts::show`, con su posición, y
    /// avanza el cursor. `None` si falta alguno.
    fn walk(
        &self,
        t: &mut Text,
        bytes: &[u8],
        m: Matrix,
        mut run: impl FnMut(&Glyph, Matrix) -> Option<()>,
    ) -> Option<()> {
        let base = m.concat(t.cursor);
        let [a, b, c, d, ..] = t.glyph_transform(base).0;
        let mut x = 0.;
        for &code in bytes {
            let g = self.0.get(usize::from(code))?.as_ref()?;
            if !g.outline.ops.is_empty() {
                let [u, v] = base.map([x, t.rise]);
                run(g, Matrix([a, b, c, d, u, v]))?;
            }
            x += t.advance(g, code);
        }
        t.cursor = t.cursor.concat(Matrix([1., 0., 0., 1., x, 0.]));
        Some(())
    }
    /// Añade las marcas de una etiqueta diminuta.
    pub fn dabs(
        &self,
        t: &mut Text,
        bytes: &[u8],
        m: Matrix,
        size: [usize; 2],
        out: &mut Vec<Dab>,
    ) -> Option<()> {
        let [a, b, c, d, ..] = t.glyph_transform(m.concat(t.cursor)).0;
        let coverage = (a * d - b * c).abs();
        self.walk(t, bytes, m, |g, m| {
            let (area, center) = g.ink().ok()?;
            out.extend(Dab::new(m.map(center), area * coverage, size));
            Some(())
        })
    }
    /// Añade los contornos de una etiqueta.
    pub fn shapes(&self, t: &mut Text, bytes: &[u8], m: Matrix, path: &mut Path) -> Option<()> {
        self.walk(t, bytes, m, |g, m| g.outline.append(path, m).ok())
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
            open: false,
            separate: false,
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

/// Las fuentes indirectas son estables dentro de la revisión. Un nombre
/// de recurso o el índice de una fuente directa solo vale en su ámbito.
enum SavedFont {
    Font(Box<Font>),
    Outlines(Vec<Option<Glyph>>),
}
#[derive(Default)]
pub(super) struct FontCache {
    fonts: Vec<(Id, SavedFont, usize)>,
    pub bytes: usize,
}

impl Font {
    fn outline_bytes(&self) -> usize {
        self.simple.capacity() * size_of::<Option<Glyph>>()
            + self
                .simple
                .iter()
                .flatten()
                .map(|g| g.outline.ops.capacity() * size_of::<Op>())
                .sum::<usize>()
    }

    fn retained_bytes(&self, outlines: usize) -> Option<usize> {
        // Las tablas personalizadas, las sustituciones complejas y las
        // métricas verticales pueden poseer recursos adicionales.
        if self.custom.is_some()
            || self.spare.is_some()
            || matches!(self.scaler.font().kind(), skrifa::font::Kind::Type1(_))
        {
            return None;
        }
        #[cfg(feature = "arabic")]
        if self.arabic.is_some() {
            return None;
        }
        #[cfg(feature = "cjk")]
        if self.substitute.get().is_some() {
            return None;
        }
        // Incluir las celdas vacías y los metadatos de las tablas.
        fn cost<K, V>(m: &HashMap<K, V>) -> usize {
            m.capacity() * 2 * (size_of::<(K, V)>() + 1)
        }
        // Reservar margen para las tablas internas del escalador. Solo las
        // búsquedas por nombre durante la carga crean el índice de glifos.
        const SCALER: usize = 16 << 10;
        let names = if self.encoding.name_index {
            let per_name = if self.embedded { 255 } else { 63 };
            self.scaler.font().num_glyphs() as usize * (per_name + size_of::<[u32; 3]>())
        } else {
            0
        };
        let mut bytes = size_of::<Self>()
            + SCALER
            + names
            + self.program_bytes
            + outlines
            + self.widths.capacity() * size_of::<f64>()
            + self.encoding.bytes()
            + cost(&self.mapping.explicit)
            + self
                .mapping
                .explicit
                .values()
                .map(String::capacity)
                .sum::<usize>()
            + cost(&self.glyphs)
            + self
                .glyphs
                .values()
                .map(|g| g.outline.ops.capacity() * size_of::<Op>())
                .sum::<usize>();
        if let Some(cid) = &self.cid {
            if cid.vertical.is_some() {
                return None;
            }
            bytes += cost(&cid.widths) + cid.ids.as_ref().map_or(0, Vec::capacity);
            // La tabla interna del CFF llega hasta el último CID, incluso
            // si hay huecos. Consultarla antes del primer glifo la crearía.
            if !self.glyphs.is_empty()
                && let Some(last) = self.scaler.font().max_cid()
            {
                bytes += (last as usize + 1) * size_of::<u16>();
            }
        }
        Some(bytes)
    }
}

/// Contornos de uso frecuente, a la escala de la página y sin la traslación.
/// Una fuente suele repetirse en varios tamaños, con un contorno para cada uno.
/// La clave incluye la fuente resuelta y el carácter de sustitución de un CID.
/// La memoria se libera al terminar este dibujo, también si se cancela.
#[derive(Default)]
struct Shapes {
    items: HashMap<GlyphKey, Vec<([f64; 4], Contour)>>,
    count: usize,
    bytes: usize,
}

type GlyphKey = (FontKey, u16, Option<char>);
impl Shapes {
    fn append(&mut self, path: &mut Path, glyph: &Glyph, key: GlyphKey, m: Matrix) -> Result<()> {
        let [a, b, c, d, x, y] = m.0;
        let linear = [a, b, c, d];
        const SIZES: usize = 8;
        const COUNT: usize = 2048;
        const BYTES: usize = 4 << 20;
        let sizes = self.items.get(&key).map_or(&[][..], Vec::as_slice);
        if let Some((_, shape)) = sizes.iter().find(|(scale, _)| linear == *scale) {
            if shape.append(path, [x, y]) {
                return Ok(());
            }
        } else if sizes.len() < SIZES
            && self.count < COUNT
            && self.bytes < BYTES
            && glyph.outline.ops.len() <= 256
            && linear.iter().all(|v| v.abs() <= 256.)
        {
            let mut shape = Path::default();
            glyph
                .outline
                .draw::<true>(&mut shape, Matrix([a, b, c, d, 0., 0.]))?;
            if let Some(shape) = Contour::new(shape) {
                let cost = shape.bytes() + 4 * size_of::<(Contour, [f64; 4], GlyphKey)>();
                if self.bytes + cost <= BYTES && shape.append(path, [x, y]) {
                    self.bytes += cost;
                    self.count += 1;
                    self.items.entry(key).or_default().push((linear, shape));
                    return Ok(());
                }
            }
        }
        glyph.outline.draw::<true>(path, m)
    }
}

#[derive(Default)]
pub(super) struct Fonts {
    pub reuse: Reuse,
    pub previous: FontCache,
    shapes: Shapes,
    pub hits: u64,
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
    pub reverse_depth: Option<usize>,
    /// Fuentes ilegibles cambiadas por otra.
    pub replaced: u64,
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
/// Descripción de una fuente simple con lo imprescindible de otra ilegible.
fn plain(desc: &Dict) -> Dict {
    let mut dict = Dict::new();
    dict.insert(b"Subtype".to_vec(), Value::Name(b"Type1".to_vec()));
    let name = desc.opt("BaseFont").and_then(|v| v.name().ok());
    let name = name.unwrap_or(b"Helvetica").to_vec();
    dict.insert(b"BaseFont".to_vec(), Value::Name(name));
    dict
}
impl Fonts {
    pub fn keep_fonts(&mut self, available: usize) -> FontCache {
        let mut cache = FontCache::default();
        const FONTS: usize = 24;
        let overhead = FONTS * size_of::<(Id, SavedFont, usize)>();
        if available < overhead {
            return cache;
        }
        // Elegir siempre las mismas fuentes cuando la cuota se agota.
        let mut ids: Vec<_> = self
            .fonts
            .keys()
            .filter_map(|key| match key {
                FontKey::Indirect(id) => Some(*id),
                FontKey::Direct(_) => None,
            })
            .collect();
        ids.sort_unstable();
        for id in ids {
            let Some(font) = self.fonts.remove(&FontKey::Indirect(id)) else {
                continue;
            };
            let outlines = font.outline_bytes();
            let left = available - cache.bytes.max(overhead);
            let (entry, bytes) = if let Some(cost) = font.retained_bytes(outlines)
                && cost <= left
            {
                (SavedFont::Font(Box::new(font)), cost)
            } else if font.cid.is_none() && !font.simple.is_empty() && outlines <= left {
                (SavedFont::Outlines(font.simple), outlines)
            } else {
                continue;
            };
            if cache.fonts.is_empty() {
                cache.fonts.reserve_exact(FONTS);
                cache.bytes = overhead;
            }
            cache.fonts.push((id, entry, bytes));
            cache.bytes += bytes;
            if cache.fonts.len() == FONTS {
                break;
            }
        }
        // Una portada o una lámina sin texto no debería expulsar las
        // fuentes de las páginas contiguas. Primero las de la página actual.
        for (id, entry, bytes) in self.previous.fonts.drain(..) {
            if cache.fonts.len() == FONTS {
                break;
            }
            if bytes <= available - cache.bytes.max(overhead) {
                if cache.fonts.is_empty() {
                    cache.fonts.reserve_exact(FONTS);
                    cache.bytes = overhead;
                }
                cache.fonts.push((id, entry, bytes));
                cache.bytes += bytes;
            }
        }
        cache
    }

    pub fn retain_simple(&mut self, out: &mut Reuse) {
        for (key, font) in self.fonts.drain() {
            if out.0.len() == 4 {
                break;
            }
            if let FontKey::Indirect(id) = key
                && !font.embedded
                && font.cid.is_none()
                && font.widths.len() <= 256
                && font.mapping.explicit.len() <= 256
                && font.mapping.explicit.values().all(|v| v.len() <= 32)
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

    /// Si los códigos de un CMap incrustado son de dos bytes y si es vertical.
    #[cfg(feature = "write")]
    pub fn custom_format(&self, key: FontKey) -> Option<(bool, bool)> {
        let map = self.fonts.get(&key)?.custom.as_ref()?;
        let wide = match map.stride? {
            _ if map.predefined => return None,
            1 => false,
            2 => true,
            _ => return None,
        };
        Some((wide, map.vertical))
    }

    #[cfg(feature = "write")]
    pub fn editing_glyph(
        &mut self,
        key: FontKey,
        bytes: &mut &[u8],
    ) -> Result<(u16, Option<char>, f64)> {
        let font = self
            .fonts
            .get_mut(&key)
            .ok_or(Error::Pdf("fuente de edición"))?;
        let code = font.next(bytes)?;
        let ch = match font.mapping.get(&code, &mut [0; 4]) {
            Some(s) => {
                let mut chars = s.chars();
                chars.next().filter(|_| chars.next().is_none())
            }
            None if font.custom.is_some() => {
                let ch = font.character(&code);
                Some(ch.unwrap_or(char::REPLACEMENT_CHARACTER))
            }
            None => None,
        };
        let advance = match font.width(code.cid) {
            Some(w) => w,
            None => font.glyph(code.cid, None)?.advance,
        };
        Ok((code.cid, ch, advance))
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
        // Mantener el límite. Resolver una fuente directa requiere comparar
        // su diccionario, mientras una indirecta dispone de su propio Id.
        if let Some(names) = &mut self.local
            && name.len() <= 127
        {
            if names.len() == 128
                && matches!(key, FontKey::Direct(_))
                && let Some(alias) = names
                    .iter()
                    .find_map(|(name, k)| matches!(k, FontKey::Indirect(_)).then(|| name.clone()))
            {
                names.remove(&alias);
            }
            if names.len() < 128 {
                names.insert(name.to_vec(), key);
            }
        }
        Ok(key)
    }

    fn program(&self, id: Id) -> Option<&Font> {
        let previous = self
            .previous
            .fonts
            .iter()
            .filter_map(|(_, saved, _)| match saved {
                SavedFont::Font(font) => Some(font.as_ref()),
                SavedFont::Outlines(_) => None,
            });
        self.fonts
            .values()
            .chain(previous)
            .find(|font| font.program_id == Some(id))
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
        self.select_source(doc, source)
    }

    /// Una entrada Font de ExtGState designa la fuente directamente, sin
    /// pasar por la tabla de nombres de los recursos del flujo.
    pub fn select_source(&mut self, doc: &Document, source: &Value) -> Result<FontKey> {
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
        if let FontKey::Indirect(key) = id
            && let Some(font) = self.reuse.0.remove(&key)
        {
            self.fonts.insert(id, font);
            return Ok(id);
        }
        let mut outlines = None;
        if let FontKey::Indirect(key) = id
            && let Some(i) = self.previous.fonts.iter().position(|(id, _, _)| *id == key)
        {
            match self.previous.fonts.swap_remove(i).1 {
                SavedFont::Font(font) => {
                    self.hits += 1;
                    self.fonts.insert(id, *font);
                    return Ok(id);
                }
                SavedFont::Outlines(glyphs) => outlines = Some(glyphs),
            }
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
            let mut font = match Font::load(doc, desc, self) {
                // Una fuente ilegible se cambia por otra con su nombre.
                Err(Error::Pdf(_)) if self.extracted.is_none() && doc.preview() => {
                    self.replaced += 1;
                    Font::load(doc, &plain(desc), self)?
                }
                font => font?,
            };
            if let Some(glyphs) = outlines
                && font.cid.is_none()
            {
                font.simple = glyphs;
            }
            self.fonts.insert(id, font);
        }
        if matches!(id, FontKey::Direct(_)) {
            self.direct.push(desc.clone());
        }
        Ok(id)
    }
    /// Glifos cargados de la fuente actual, si sus cadenas son simples.
    pub fn kit(&self, t: &Text) -> Option<Kit> {
        let font = self.fonts.get(&t.font?)?;
        let simple = font.plain_text_path()
            && !font.simple.is_empty()
            && t.mode == 0
            && self.extracted.is_none();
        simple.then(|| Kit(font.simple.clone()))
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
        t.blank_advances(&font.simple, m, threshold)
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
        let font = t.font.ok_or(Error::Pdf("Tf ausente"))?;
        let glyphs = self.fonts.get_mut(&font).ok_or(Error::Pdf("fuente"))?;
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
                let (area, center) = g.ink()?;
                let area = area * coverage;
                if !g.outline.ops.is_empty() && (threshold == 0. || area >= threshold) {
                    let [u, v] = base.map([x, t.rise]);
                    canvas.speck(Matrix([a, b, c, d, u, v]).map(center), area, color);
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
            let reverse = if self.reverse_depth.is_some() && self.marked.iter().all(Option::is_none)
            {
                self.extracted
                    .as_ref()
                    .map(|t| (t.content.len(), t.glyphs.len()))
            } else {
                None
            };
            let stride = glyphs.stride().unwrap_or(1);
            if !bytes.len().is_multiple_of(stride) {
                return Err(Error::Pdf("cadena CID"));
            }
            let mut label = if self.extracted.is_some() && t.mode == 3 && glyphs.lacks_text() {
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
                    if let Some(dx) = glyphs.arabic_run(&mut remaining, t, transform, target)? {
                        x += dx;
                        continue;
                    }
                }
                let item = glyphs.next(&mut remaining)?;
                let code = item.cid;
                let metrics = glyphs.cid.as_ref().and_then(|c| c.vertical_metrics(code));
                let [_, vx, vy] = metrics.unwrap_or_default();
                let [u, v] = base.map([x - vx * t.size * t.horizontal, y + t.rise - vy * t.size]);
                let transform = Matrix([a, b, c, d, u, v]);
                let advance = if let Some(text) = &mut self.extracted {
                    let advance = glyphs.measure(&item)?;
                    if visible {
                        let replacement =
                            self.marked.iter_mut().flatten().next().or(label.as_mut());
                        let mut buffers = [[0; 4]; 2];
                        let value = glyphs.text(&item, t.mode == 3, &mut buffers);
                        if vertical {
                            self.vertical_positions.push(text.glyphs.len());
                        }
                        text.record(value, replacement, advance, transform)?;
                    }
                    advance
                } else {
                    let scalar = glyphs.scalar(&item);
                    let g = glyphs.glyph(code, scalar)?;
                    if t.mode >= 4 {
                        g.outline
                            .append(self.clip.get_or_insert_with(Path::default), transform)?;
                    }
                    if visible && t.mode % 4 != 3 && !g.outline.ops.is_empty() {
                        if tiny && t.mode == 0 {
                            let (area, center) = g.ink()?;
                            let area = area * coverage;
                            if threshold == 0. || area >= threshold {
                                canvas.speck(transform.map(center), area, color);
                            }
                        } else {
                            if t.mode == 0 && !tiny && canvas.samples() <= 4 {
                                self.shapes.append(
                                    &mut self.path,
                                    g,
                                    (font, code, scalar),
                                    transform,
                                )?;
                            } else {
                                g.outline.append(&mut self.path, transform)?;
                            }
                            if t.separate && t.mode.is_multiple_of(4) && canvas.blends() {
                                canvas.fill_text(&mut self.path, color)?;
                            }
                        }
                    }
                    g.advance
                };
                // Solo el código 32 de un byte separa palabras (9.3.3).
                let word = if item.source == 32 && item.width == 1 {
                    t.word
                } else {
                    0.
                };
                if let Some([dy, ..]) = metrics {
                    y += dy * t.size + t.spacing + word;
                } else {
                    x += (advance * t.size + t.spacing + word) * t.horizontal;
                }
            }
            if let Some((offset, first)) = reverse
                && label.is_none()
                && let Some(out) = &mut self.extracted
            {
                out.reverse(offset, first);
            }
        }
        if t.mode.is_multiple_of(2) && self.path.current().is_ok() {
            if t.mode == 0 {
                canvas.fill_text(&mut self.path, color)?
            } else {
                canvas.fill_ink(&self.path, color, false)?
            }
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
                if start + value.len() > limits::TEXT {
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

    /// Deja en orden lógico los glifos anotados desde `first`, cuyo texto
    /// empieza en `offset`. Invertir glifos completos conserva ligaduras,
    /// UTF-8 y sus cuadriláteros.
    fn reverse(&mut self, offset: usize, first: usize) {
        let mut logical = String::with_capacity(self.content.len() - offset);
        self.glyphs[first..].reverse();
        for glyph in &mut self.glyphs[first..] {
            let start = offset + logical.len();
            logical.push_str(&self.content[glyph.range.clone()]);
            glyph.range = start..offset + logical.len();
        }
        self.content.truncate(offset);
        self.content.push_str(&logical);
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
fn direct_font_can_replace_an_alias_without_growing_the_cache() {
    #[allow(dead_code)]
    mod support {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
    }
    let doc = Document::from_bytes(support::scene(&[b""], false)).unwrap();
    let mut fonts = Fonts {
        local: Some(
            (0..128)
                .map(|i| (format!("A{i}").into_bytes(), FontKey::Indirect(Id(5, 0))))
                .collect(),
        ),
        ..Default::default()
    };
    let res = centollo_syntax::Cursor::new(
        b"<< /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
    )
    .value()
    .unwrap();
    let key = fonts.select(&doc, res.dict().unwrap(), b"F").unwrap();
    let names = fonts.local.as_ref().unwrap();
    assert_eq!(names.len(), 128);
    assert!(matches!(key, FontKey::Direct(_)));
    assert!(names.get(b"F".as_slice()) == Some(&key));
}

#[test]
fn embedded_control_codes_are_preserved() {
    for c in [0, 3, 9, 13, 31, 127] {
        assert_eq!(unicode(c, true), char::from(c));
        assert_eq!(unicode(c, false), char::REPLACEMENT_CHARACTER);
    }
}

/// El lector secuencial entrega a cada página las fuentes simples que dejó
/// cargadas la anterior, y da lo mismo que leer la página suelta.
#[test]
fn sequential_reader_hands_simple_fonts_to_the_next_page() {
    #[allow(dead_code)]
    mod support {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
    }
    let font = |name: &str| {
        format!(
            "<</Type/Font/Subtype/Type1/BaseFont/{name}/FirstChar 97/LastChar 98/Widths[500 600]>>"
        )
        .into_bytes()
    };
    let page = |fonts: &str, contents: u32| {
        format!("<</Type/Page/Parent 2 0 R/Resources<</Font<<{fonts}>>>>/Contents {contents} 0 R>>")
            .into_bytes()
    };
    let doc = Document::from_bytes(support::pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 160 80]/Count 3/Kids[3 0 R 4 0 R 5 0 R]>>".to_vec(),
        page("/A 9 0 R", 6),
        page("/A 9 0 R/D<</Type/Font/Subtype/Type1/BaseFont/Courier>>", 7),
        page("/A 9 0 R/B 10 0 R/C 11 0 R/E 12 0 R/F 13 0 R/G 14 0 R", 8),
        support::stream("", b"BT /A 10 Tf 2 12 Td (ab) Tj ET"),
        support::stream("", b"BT /A 10 Tf 2 12 Td (ab) Tj /D 10 Tf (ba) Tj ET"),
        support::stream(
            "",
            b"BT 2 12 Td /A 8 Tf (a) Tj /B 8 Tf (b) Tj /C 8 Tf (a) Tj /E 8 Tf (b) Tj /F 8 Tf (a) Tj /G 8 Tf (b) Tj ET",
        ),
        font("Helvetica"),
        font("Courier"),
        font("Times-Roman"),
        font("Helvetica-Bold"),
        font("Courier-Bold"),
        font("Times-Bold"),
    ]))
    .unwrap();
    let mut reader = doc.text_reader();
    assert!(reader.cache.0.is_empty());
    // Cada página, y cuántas fuentes quedan guardadas al terminarla.
    for (n, saved) in [(1, 1), (2, 1), (3, 4), (1, 1)] {
        let (size, text) = reader.page(n).unwrap();
        let alone = doc.text_page(n).unwrap();
        assert_eq!(size, [160., 80.]);
        assert!(!text.glyphs.is_empty());
        assert_eq!(text.content, alone.content);
        let places = |page: &TextPage| -> Vec<_> {
            page.glyphs
                .iter()
                .map(|g| (g.range.clone(), g.quad))
                .collect()
        };
        assert_eq!(places(&text), places(&alone));
        // Solo se guardan fuentes indirectas, las de la página, y cuatro como mucho.
        assert_eq!(reader.cache.0.len(), saved);
        assert!(reader.cache.0.keys().all(|id| (9..=14).contains(&id.0)));
    }
    // La página siguiente recibe la fuente guardada, no otra carga: una marca
    // puesta en ella se nota en el texto y sigue ahí al terminar la página.
    let mut reader = doc.text_reader();
    reader.page(1).unwrap();
    let width = &mut reader.cache.0.get_mut(&Id(9, 0)).unwrap().widths[0];
    *width += 0.125;
    let marked = *width;
    let (_, text) = reader.page(2).unwrap();
    let alone = doc.text_page(2).unwrap();
    assert_eq!(text.content, alone.content);
    assert_ne!(text.glyphs[1].quad, alone.glyphs[1].quad);
    assert_eq!(reader.cache.0[&Id(9, 0)].widths[0], marked);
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
        let fixed = |m: &cmap::Encoding| !m.predefined && matches!(m.stride, Some(1 | 2));
        if font.custom.as_ref().is_some_and(|m| !fixed(m)) {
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
        let value = match font.mapping.lookup(code.into(), &mut [0; 4]) {
            Some(s) => s.to_owned(),
            None if font.cid.is_none() => unicode(code as u8, font.embedded).to_string(),
            _ => return Err(Error::Unsupported("código sin Unicode")),
        };
        let raw = code.to_be_bytes();
        let cid = match font.stride() {
            Some(1) => font.next(&mut &raw[1..])?.cid,
            _ => font.next(&mut &raw[..])?.cid,
        };
        let width = match font.width(cid) {
            Some(w) => w,
            None => font.glyph(cid, None)?.advance,
        };
        Ok((value, width))
    }
}
