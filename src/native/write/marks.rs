use super::super::{interactive::bounds, pages::Page};
use super::*;
use std::io::Write;

type Rect = [f64; 4];
type Point = [f64; 2];

/// Color sRGB, opacidad de 0 a 1 y autor de la anotación.
#[derive(Clone, Debug)]
pub struct Style {
    pub color: [u8; 3],
    pub opacity: f64,
    pub author: String,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            color: [255, 190, 0],
            opacity: 1.,
            author: String::new(),
        }
    }
}

/// Muestras de ocho bits por canal, por filas desde la esquina superior izquierda.
/// Clonar la imagen comparte el almacenamiento y reutiliza su XObject al guardar.
#[derive(Clone)]
pub struct Image {
    pixels: Arc<Vec<u8>>,
    width: usize,
    height: usize,
    channels: usize,
    crop: Rect,
}
impl Image {
    pub fn rgb(width: usize, height: usize, pixels: Vec<u8>) -> Result<Self> {
        Self::new(width, height, 3, pixels)
    }
    /// RGBA sin premultiplicar el color por el alfa.
    pub fn rgba(width: usize, height: usize, pixels: Vec<u8>) -> Result<Self> {
        Self::new(width, height, 4, pixels)
    }
    fn new(width: usize, height: usize, channels: usize, pixels: Vec<u8>) -> Result<Self> {
        if width == 0
            || height == 0
            || width
                .checked_mul(height)
                .and_then(|n| n.checked_mul(channels))
                != Some(pixels.len())
        {
            return Err(Error::Size);
        }
        Ok(Self {
            pixels: Arc::new(pixels),
            width,
            height,
            channels,
            crop: [0., 0., 1., 1.],
        })
    }
    /// Tamaño visible en píxeles y recorte, en fracciones de la fuente.
    #[cfg(feature = "signatures")]
    pub(super) fn visible(&self) -> ([f64; 2], Rect) {
        let [_, _, w, h] = self.crop;
        ([self.width as f64 * w, self.height as f64 * h], self.crop)
    }
    /// Recorte visual en píxeles de la fuente, sin eliminar los datos sobrantes.
    pub fn cropped(&self, [x, y, w, h]: [usize; 4]) -> Result<Self> {
        if w == 0 || h == 0 || x.saturating_add(w) > self.width || y.saturating_add(h) > self.height
        {
            return Err(Error::Size);
        }
        let mut copy = self.clone();
        let (a, b) = (self.width as f64, self.height as f64);
        copy.crop = [x as f64 / a, y as f64 / b, w as f64 / a, h as f64 / b];
        Ok(copy)
    }
}

impl Image {
    pub(super) fn check_replacement(&self, doc: &Document) -> Result<()> {
        if self.pixels.len() > doc.0.options.surface_bytes {
            return Err(Error::Limit("imagen de salida"));
        }
        if self.crop != [0., 0., 1., 1.] {
            return Err(Error::Unsupported("reemplazo con recorte adicional"));
        }
        Ok(())
    }
}

pub(super) enum Mark {
    Existing(usize, annotations::ChangeAnnotation),
    Object(Arc<objects::Site>, objects::Action),
    Annotation(Rect, Annotation, Style),
    Image(Rect, Image, f64),
    Ocr(Vec<OcrWord>),
    Draw(graphics::Drawing),
    Link(Rect, graphics::Link),
    Rotate(i32),
}
pub(super) enum Annotation {
    Note(String),
    Highlight,
    Ink(Vec<Point>, f64),
    #[cfg(feature = "fonts")]
    Text(String, f64),
}

pub(super) fn valid([x, y, w, h]: Rect) -> bool {
    w > 0.
        && h > 0.
        && [x, y, w, h]
            .iter()
            .all(|n| n.is_finite() && n.abs() <= 1.1e9)
}

impl Editor {
    fn annotation(&mut self, n: usize, rect: Rect, kind: Annotation, style: Style) -> Result<()> {
        if !valid(rect) || !(0.0..=1.0).contains(&style.opacity) {
            return Err(Error::Size);
        }
        if style.author.len() > 4096 {
            return Err(Error::Limit("autor"));
        }
        self.page_change(n, Mark::Annotation(rect, kind, style))
    }
    /// Todas las cajas son [izquierda, arriba, ancho, alto] antes de la rotación añadida.
    pub fn highlight(&mut self, n: usize, rect: Rect, style: Style) -> Result<()> {
        self.annotation(n, rect, Annotation::Highlight, style)
    }
    pub fn note(&mut self, n: usize, rect: Rect, text: &str, style: Style) -> Result<()> {
        if text.len() > 65536 {
            return Err(Error::Limit("nota"));
        }
        self.annotation(n, rect, Annotation::Note(text.to_owned()), style)
    }
    #[cfg(feature = "fonts")]
    pub fn text(
        &mut self,
        n: usize,
        rect: Rect,
        text: &str,
        size: f64,
        style: Style,
    ) -> Result<()> {
        if !(0.01..=4096.).contains(&size)
            || text.is_empty()
            || text.len() > 4096
            || !text
                .chars()
                .all(super::super::interactive::fields::printable)
        {
            return Err(Error::Unsupported("texto de anotación"));
        }
        self.annotation(n, rect, Annotation::Text(text.to_owned(), size), style)
    }
    pub fn ink(&mut self, n: usize, points: &[Point], width: f64, style: Style) -> Result<()> {
        if !(2..=65536).contains(&points.len())
            || !(0.01..=4096.).contains(&width)
            || points.iter().flatten().any(|v| !v.is_finite())
        {
            return Err(Error::Size);
        }
        let mut min = points[0];
        let mut max = min;
        for pt in points {
            for i in 0..2 {
                min[i] = min[i].min(pt[i]);
                max[i] = max[i].max(pt[i]);
            }
        }
        let rect = [
            min[0] - width / 2.,
            min[1] - width / 2.,
            max[0] - min[0] + width,
            max[1] - min[1] + width,
        ];
        self.annotation(n, rect, Annotation::Ink(points.to_vec(), width), style)
    }
    /// Gira en grados en sentido horario alrededor del centro de la caja.
    pub fn image(&mut self, n: usize, rect: Rect, image: Image, degrees: f64) -> Result<()> {
        if !valid(rect) || !degrees.is_finite() {
            return Err(Error::Size);
        }
        if image.pixels.len() > self.view.0.options.surface_bytes {
            return Err(Error::Limit("imagen de salida"));
        }
        self.page_change(n, Mark::Image(rect, image, degrees.rem_euclid(360.)))
    }
    /// Giro adicional de la hoja y sus marcas en múltiplos de 90 grados.
    pub fn rotate_page(&mut self, n: usize, degrees: i32) -> Result<()> {
        if degrees % 90 != 0 {
            return Err(Error::Size);
        }
        self.page_change(n, Mark::Rotate(degrees.rem_euclid(360)))
    }
}

fn pairs(inv: Matrix, pts: &[Point]) -> Value {
    Value::Array(
        pts.iter()
            .flat_map(|&pt| inv.map(pt).map(Value::Num))
            .collect(),
    )
}

#[derive(Default)]
pub(super) struct Pictures {
    objects: Dict,
    names: BTreeMap<Id, String>,
}
impl Pictures {
    pub(super) fn name(&mut self, id: Id) -> &str {
        self.names.entry(id).or_insert_with(|| {
            let mut label = format!("Centollo{}", id.0);
            while self.objects.contains_key(label.as_bytes()) {
                label.push('_');
            }
            put(&mut self.objects, &label, Value::Ref(id));
            label
        })
    }
}

impl Revision<'_> {
    pub fn page_edits(
        &mut self,
        n: usize,
        marks: &[&Mark],
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        let doc = self.document;
        let mut page = doc.page(n)?;
        let inv = page.matrix.inverse().ok_or(Error::Size)?;
        let mut annotations = self.edit_annotations(&page, inv, marks, cancel)?;
        let mut ops = Vec::new();
        let mut pictures = Pictures::default();
        if marks.iter().any(|m| {
            matches!(
                m,
                Mark::Image(..) | Mark::Object(_, objects::Action::Replace(_))
            )
        }) && let Some(v) = page.resources.opt("XObject")
        {
            pictures.objects = doc.resolve(v)?.dict()?.clone();
        }
        if let Some(content) = self.edit_content(&mut page, marks, &mut pictures, cancel)? {
            page.contents = vec![content];
            put(self.update(page.id)?, "Contents", Value::Ref(content));
        }
        let mut rotation = page.rotation;
        let mut has_ocr = false;
        let mut fonts_changed = false;
        #[cfg(all(feature = "arabic", feature = "cjk"))]
        if marks
            .iter()
            .any(|m| matches!(m, Mark::Object(_, objects::Action::Reflow(_))))
        {
            fonts_changed = true;
        }
        for mark in marks {
            if cancel() {
                return Err(Error::Cancelled);
            }
            match mark {
                Mark::Draw(drawing) => {
                    fonts_changed |= self.draw_commands(&mut page, drawing, &mut ops)?;
                }
                Mark::Link(rect, link) => {
                    annotations.push(Value::Ref(self.link(page.id, inv, *rect, link)?))
                }
                Mark::Ocr(words) => {
                    ocr::write(self, &mut page, words, &mut ops, cancel)?;
                    has_ocr = true;
                }
                Mark::Annotation(rect, kind, style) => {
                    let id = self.annotation(page.id, inv, *rect, kind, style)?;
                    annotations.push(Value::Ref(id));
                }
                Mark::Image(rect, source, angle) => {
                    let id = self.picture(source, cancel)?;
                    let label = pictures.name(id);
                    place(&mut ops, label, inv, *rect, *angle, source.crop)?;
                }
                Mark::Object(..) | Mark::Existing(..) => {}
                Mark::Rotate(deg) => rotation = (rotation + deg) % 360,
            }
        }
        if annotations != page.annotations {
            if annotations.len() > 65536 {
                return Err(Error::Limit("anotaciones"));
            }
            put(self.update(page.id)?, "Annots", Value::Array(annotations));
        }
        if rotation != page.rotation {
            put(self.update(page.id)?, "Rotate", number(rotation as usize));
        }
        if !pictures.names.is_empty() || has_ocr || fonts_changed {
            let mut resources = std::mem::take(&mut page.resources);
            if !pictures.names.is_empty() {
                put(&mut resources, "XObject", Value::Dict(pictures.objects));
            }
            put(self.update(page.id)?, "Resources", Value::Dict(resources));
        }
        if !ops.is_empty() {
            self.append_content(&page, ops, has_ocr)?;
        }
        self.pages.insert(n);
        Ok(())
    }

    fn append_content(&mut self, page: &Page, ops: Vec<u8>, has_ocr: bool) -> Result<()> {
        let mut ids = Vec::new();
        // El contenido original puede terminar con un recorte o una CTM
        // distintos. Aislarlo sin modificar los flujos que comparte con otras páginas.
        if !page.contents.is_empty() {
            ids.push(Value::Ref(self.add(Dict::new(), Some(b"q\n".to_vec()))?));
            ids.extend(page.contents.iter().copied().map(Value::Ref));
            ids.push(Value::Ref(self.add(Dict::new(), Some(b"\nQ\n".to_vec()))?));
        }
        let attrs = if has_ocr {
            dict([("CentolloOCR", Value::Bool(true))])
        } else {
            Dict::new()
        };
        ids.push(Value::Ref(self.add(attrs, Some(ops))?));
        let d = self.update(page.id)?;
        put(d, "Contents", Value::Array(ids));
        Ok(())
    }

    pub(super) fn picture(&mut self, source: &Image, cancel: &dyn Fn() -> bool) -> Result<Id> {
        let key = Arc::as_ptr(&source.pixels) as usize;
        if let Some(id) = self.images.get(&key) {
            return Ok(*id);
        }
        let (desc, rgb) = self.picture_data(source, cancel)?;
        let id = self.add(desc, Some(rgb))?;
        self.images.insert(key, id);
        Ok(id)
    }
    pub(super) fn replace_picture(
        &mut self,
        id: Id,
        source: &Image,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        let (mut desc, rgb) = self.picture_data(source, cancel)?;
        self.stream_budget = self
            .stream_budget
            .checked_sub(rgb.len())
            .ok_or(Error::Limit("imagen compartida"))?;
        let original = self.document.object(id)?;
        for k in ["Intent", "Interpolate"] {
            if let Some(v) = original.value.dict()?.opt(k) {
                put(&mut desc, k, v.clone());
            }
        }
        put(&mut desc, "Length", number(rgb.len()));
        self.objects.insert(
            id,
            revision::Pending {
                value: Value::Dict(desc),
                data: Some(rgb),
            },
        );
        Ok(())
    }
    fn picture_data(
        &mut self,
        source: &Image,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(Dict, Vec<u8>)> {
        if source.pixels.len() > self.stream_budget {
            return Err(Error::Limit("imágenes de salida"));
        }
        let mut desc = dict([
            ("Type", name("XObject")),
            ("Subtype", name("Image")),
            ("ColorSpace", name("DeviceRGB")),
            ("BitsPerComponent", number(8)),
            ("Width", number(source.width)),
            ("Height", number(source.height)),
        ]);
        let mut rgb = Vec::with_capacity(source.width * source.height * 3);
        let mut alpha = Vec::with_capacity(if source.channels == 4 {
            source.width * source.height
        } else {
            0
        });
        for row in source.pixels.chunks(65536 * source.channels) {
            if cancel() {
                return Err(Error::Cancelled);
            }
            if source.channels == 3 {
                rgb.extend_from_slice(row);
            } else {
                for pixel in row.as_chunks::<4>().0 {
                    rgb.extend_from_slice(&pixel[..3]);
                    alpha.push(pixel[3]);
                }
            }
        }
        if alpha.iter().any(|&a| a != 255) {
            let mut mask = desc.clone();
            put(&mut mask, "ColorSpace", name("DeviceGray"));
            let id = self.add(mask, Some(alpha))?;
            put(&mut desc, "SMask", Value::Ref(id));
        }
        Ok((desc, rgb))
    }

    fn annotation(
        &mut self,
        page: Id,
        inv: Matrix,
        [x, y, w, h]: Rect,
        kind: &Annotation,
        style: &Style,
    ) -> Result<Id> {
        let color = style.color.map(|n| f64::from(n) / 255.);
        let [r, g, b] = color;
        let mut a = dict([
            ("Type", name("Annot")),
            ("P", Value::Ref(page)),
            ("F", number(4)),
            ("Rect", numbers(bounds(inv, [x, y, x + w, y + h]))),
            ("T", string(&style.author)),
            ("C", numbers(color)),
            ("CA", Value::Num(style.opacity)),
        ]);
        let mut gs = dict([
            ("ca", Value::Num(style.opacity)),
            ("CA", Value::Num(style.opacity)),
        ]);
        let mut data = format!("q /Ink gs {r} {g} {b} rg {r} {g} {b} RG\n").into_bytes();
        let mut res = Dict::new();
        let subtype = match kind {
            Annotation::Note(s) => {
                put(&mut a, "Contents", string(s));
                put(&mut a, "Name", name("Note"));
                writeln!(data, "0 0 {w} {h} re f 0 G {} w", w.min(h) * 0.05)?;
                for height in [0.35, 0.55, 0.75] {
                    writeln!(
                        data,
                        "{} {} m {} {} l S",
                        0.18 * w,
                        height * h,
                        0.82 * w,
                        height * h
                    )?;
                }
                "Text"
            }
            Annotation::Highlight => {
                put(
                    &mut a,
                    "QuadPoints",
                    pairs(inv, &[[x, y], [x + w, y], [x, y + h], [x + w, y + h]]),
                );
                put(&mut gs, "BM", name("Multiply"));
                writeln!(data, "0 0 {w} {h} re f")?;
                "Highlight"
            }
            Annotation::Ink(pts, width) => {
                put(&mut a, "InkList", Value::Array(vec![pairs(inv, pts)]));
                let [a0, b0, ..] = inv.0;
                put(
                    &mut a,
                    "BS",
                    Value::Dict(dict([
                        ("W", Value::Num(width * a0.hypot(b0))),
                        ("S", name("S")),
                    ])),
                );
                writeln!(data, "{width} w 1 J 1 j")?;
                for (i, [u, v]) in pts.iter().enumerate() {
                    writeln!(
                        data,
                        "{} {} {}",
                        u - x,
                        y + h - v,
                        if i == 0 { "m" } else { "l" }
                    )?;
                }
                data.extend_from_slice(b"S\n");
                "Ink"
            }
            #[cfg(feature = "fonts")]
            Annotation::Text(s, size) => {
                put(&mut a, "Contents", string(s));
                put(
                    &mut a,
                    "DA",
                    Value::Bytes(format!("/F0 {size} Tf {r} {g} {b} rg").into_bytes()),
                );
                put(&mut res, "Font", self.font_resources()?);
                data.extend(fields::text_commands(s, *size, 0., h - size * 0.8)?);
                "FreeText"
            }
        };
        data.extend_from_slice(b"Q\n");
        put(
            &mut res,
            "ExtGState",
            Value::Dict(dict([("Ink", Value::Dict(gs))])),
        );
        let mut form = fields::form(w, h, res);
        let [u, v, s, t, ..] = inv.0;
        put(&mut form, "Matrix", numbers([u, v, -s, -t, 0., 0.]));
        let ap = self.add(form, Some(data))?;
        put(&mut a, "Subtype", name(subtype));
        put(&mut a, "AP", Value::Dict(dict([("N", Value::Ref(ap))])));
        self.add(a, None)
    }
}

// La imagen se pinta en el cuadrado unidad con origen inferior izquierdo.
// La caja pública se mide en la vista, con el eje vertical hacia abajo.
fn place(
    ops: &mut Vec<u8>,
    label: &str,
    inv: Matrix,
    [x, y, w, h]: Rect,
    degrees: f64,
    [u, v, cw, ch]: Rect,
) -> Result<()> {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let local = Matrix([cos, sin, -sin, cos, x + w / 2., y + h / 2.]);
    let [a, b, c, d, e, f] = inv.concat(local).0;
    writeln!(ops, "q {a} {b} {c} {d} {e} {f} cm")?;
    writeln!(ops, "{} {} {w} {h} re W n", -w / 2., -h / 2.)?;
    let (sx, sy) = (w / cw, h / ch);
    writeln!(
        ops,
        "{sx} 0 0 {} {} {} cm /{label} Do Q",
        -sy,
        -w / 2. - u * sx,
        -h / 2. + (1. - v) * sy
    )?;
    Ok(())
}
