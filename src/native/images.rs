#[cfg(feature = "icc")]
use super::color::icc;
use super::color::{self, INKS, Space, palette};
use super::{Document, Error, Result, Stats, filters};
use crate::trace::{Stage, stage};
use centollo_raster::{Canvas, Matrix, byte64};
use centollo_syntax::{Dict, Error as Syntax, Keys, Value};

mod cells;
#[cfg(feature = "flate")]
mod fold;
mod frame;
#[cfg(feature = "flate")]
mod reduce;
mod smooth;
mod viewport;
#[cfg(feature = "flate")]
mod window;
use frame::Frame;
pub(super) enum Input<'a> {
    Object(centollo_syntax::Id, std::ops::Range<usize>),
    Inline(&'a [u8]),
}
impl Input<'_> {
    fn data<'a>(&'a self, doc: &'a Document) -> &'a [u8] {
        match self {
            Self::Object(_, range) => &doc.bytes()[range.clone()],
            Self::Inline(bytes) => bytes,
        }
    }
}
#[derive(PartialEq)]
enum Usage {
    Image([u8; 3]),
    Mask { inverted: bool },
}
#[derive(PartialEq)]
struct Key {
    intent: color::Intent,
    offset: usize,
    size: [usize; 2],
    usage: Usage,
}
/// Bytes de muestras que se guardan como mucho.
const SAMPLES: usize = 16 << 20;
#[derive(Default)]
pub(super) struct Cache {
    #[cfg(feature = "flate")]
    scan: Option<window::Scan>,
    images: std::collections::VecDeque<(Key, Image)>,
    /// Muestras de las que se repiten en otra posición, por su lugar en el
    /// archivo. Reducirlas otra vez cuesta mucho menos que leerlas.
    samples: std::collections::VecDeque<(usize, std::sync::Arc<Vec<u8>>)>,
    pub(super) bytes: usize,
    // Parte de la cuota que ya está ocupada por otras escalas de la página.
    pub(super) lent: usize,
}
impl Cache {
    #[cfg(feature = "jpeg")]
    pub(super) fn contains_offset(&self, offset: usize) -> bool {
        self.images.iter().any(|(k, _)| k.offset == offset)
    }
    fn take(&mut self, key: &Key, frame: Option<&Frame>) -> Option<Image> {
        // Una reducción alineada solo sirve en la misma posición.
        let fits = |img: &Image| {
            let frames = [Some(img), img.mask.as_deref()];
            let mut frames = frames
                .into_iter()
                .flatten()
                .filter_map(|i| i.frame.as_ref());
            frames.all(|own| Some(own) == frame)
        };
        let mut images = self.images.iter();
        let pos = images.position(|(k, img)| k == key && fits(img))?;
        let (_, img) = self.images.remove(pos)?;
        self.bytes -= img.bytes();
        Some(img)
    }
    pub(super) fn trim(&mut self, limit: usize) {
        #[cfg(feature = "flate")]
        self.trim_scan(limit);
        while self.bytes > limit
            && let Some((_, last)) = self.samples.pop_back()
        {
            self.bytes -= last.len();
        }
        while self.bytes > limit {
            if let Some((_, last)) = self.images.pop_back() {
                self.bytes -= last.bytes()
            } else {
                break;
            }
        }
    }
    fn put(&mut self, key: Key, mut img: Image, limit: usize) {
        let limit = limit.saturating_sub(self.lent);
        let cost = img.bytes();
        if cost > limit {
            return;
        }
        self.trim(limit - cost);
        while self.images.len() >= 256 {
            if let Some((_, last)) = self.images.pop_back() {
                self.bytes -= last.bytes()
            } else {
                break;
            }
        }
        img.data.shrink_to_fit();
        self.bytes += cost;
        self.images.push_front((key, img))
    }
    /// Si conviene guardar las muestras de una imagen que se va a leer: ocupa
    /// poco, o ya se ha dibujado a este tamaño en otra posición.
    fn repeats(&self, offset: usize, size: [usize; 2], bytes: usize) -> bool {
        const SMALL: usize = 256 << 10;
        let seen =
            |(k, img): &(Key, Image)| k.offset == offset && k.size == size && img.frame.is_some();
        bytes <= SMALL || (bytes <= SAMPLES && self.images.iter().any(seen))
    }
    fn keep(&mut self, offset: usize, data: Vec<u8>, limit: usize) {
        let limit = limit.saturating_sub(self.lent);
        let cost = data.len();
        if cost > limit / 2 || self.samples.iter().any(|(at, _)| *at == offset) {
            return;
        }
        let mut held: usize = self.samples.iter().map(|(_, data)| data.len()).sum();
        while held + cost > SAMPLES
            && let Some((_, last)) = self.samples.pop_back()
        {
            held -= last.len();
            self.bytes -= last.len();
        }
        self.trim(limit - cost);
        self.bytes += cost;
        self.samples.push_front((offset, std::sync::Arc::new(data)));
    }
    fn kept(&mut self, offset: usize, bytes: usize) -> Option<std::sync::Arc<Vec<u8>>> {
        let same =
            |(at, data): &(usize, std::sync::Arc<Vec<u8>>)| *at == offset && data.len() == bytes;
        let pos = self.samples.iter().position(same)?;
        let entry = self.samples.remove(pos)?;
        self.samples.push_front(entry);
        Some(self.samples[0].1.clone())
    }
}
/// Columna de la imagen que cubre una coordenada de 0 a 1.
fn column(u: f64, w: usize) -> Option<usize> {
    (0.0..1.0)
        .contains(&u)
        .then(|| ((u * w as f64) as usize).min(w - 1))
}
/// Lo mismo para las filas, que se guardan de arriba abajo.
fn row(v: f64, h: usize) -> Option<usize> {
    (0.0..1.0)
        .contains(&v)
        .then(|| (((1. - v) * h as f64) as usize).min(h - 1))
}
/// Filas de pantalla alcanzadas por una imagen sin giro. La ordenada de
/// cada muestra es monótona incluso si la imagen está reflejada. Buscar
/// los dos cortes con la misma operación que usa el muestreo evita perder
/// bordes a media subfila por redondear una segunda matriz inversa.
fn image_rows(target: &Canvas, inverse: Matrix) -> (usize, usize) {
    let [_, b, c, d, _, f] = inverse.0;
    let h = target.dimensions().1;
    if b != 0. || c != 0. || !d.is_finite() || !f.is_finite() {
        return (0, h);
    }
    let samples = target.samples();
    let edge = |limit: f64| {
        let (mut lo, mut hi) = (0, h * samples);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let v = d * ((mid as f64 + 0.5) / samples as f64) + f;
            if (v < limit) == (d >= 0.) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let (a, b) = (edge(0.), edge(1.));
    if a == b {
        return (0, 0);
    }
    (a.min(b) / samples, a.max(b).div_ceil(samples))
}
#[test]
fn image_rows_include_exactly_the_sampled_lines_for_either_direction() {
    for samples in [1, 3, 4, 8] {
        let canvas = Canvas::new(8, 41, samples, 1 << 20).unwrap();
        for d in [-2., -0.125, 0., 0.125, 0.49, 2.] {
            for f in [-3., -0.25, 0., 0.25, 1., 3., 12.] {
                let inv = Matrix([1., 0., 0., d, 0., f]);
                let (top, bottom) = image_rows(&canvas, inv);
                for y in 0..41 {
                    let visible = (0..samples).any(|k| {
                        let at = ((y * samples + k) as f64 + 0.5) / samples as f64;
                        (0.0..1.0).contains(&(d * at + f))
                    });
                    assert_eq!((top..bottom).contains(&y), visible, "{samples} {d} {f} {y}");
                }
            }
        }
    }
}
/// Conversión de las muestras que no son de dispositivo, ICC ni paleta.
struct Tones {
    space: Space,
    // Los píxeles vecinos suelen repetir el color.
    last: Option<([u8; INKS], [u8; 3])>,
}
impl Tones {
    fn new(space: &Space) -> Self {
        Self {
            space: space.clone(),
            last: None,
        }
    }
    fn color(&mut self, sample: &[u8]) -> centollo_syntax::Result<[u8; 3]> {
        let mut key = [0; INKS];
        key[..sample.len()].copy_from_slice(sample);
        if let Some((last, color)) = self.last
            && last == key
        {
            return Ok(color);
        }
        let color = self
            .space
            .scaled(&key.map(|v| f64::from(v) / 255.)[..sample.len()])
            .map_err(|_| Syntax::Unsupported("color de imagen"))?;
        self.last = Some((key, color));
        Ok(color)
    }
}
struct Image {
    w: usize,
    h: usize,
    data: Vec<[u8; 4]>,
    /// Opacidad con otra resolución, en el canal rojo. Cada una ocupa el
    /// cuadrado unidad con sus propias muestras (ISO 32000-2, 8.9.6.3).
    mask: Option<Box<Image>>,
    smooth: bool,
    /// Píxeles de destino a los que corresponde cada celda.
    frame: Option<Frame>,
}
impl Image {
    /// Si sus muestras no bastan para `size` píxeles. Una alineada ya tiene una
    /// por píxel, aunque sean menos de las pedidas al redondear el tamaño.
    fn enlarged(&self, size: [usize; 2]) -> bool {
        self.frame.is_none() && (size[0] > self.w || size[1] > self.h)
    }
    fn new(w: usize, h: usize, data: Vec<[u8; 4]>) -> Self {
        Self {
            w,
            h,
            data,
            mask: None,
            smooth: false,
            frame: None,
        }
    }
    fn bytes(&self) -> usize {
        self.data.len() * 4 + self.mask.as_ref().map_or(0, |m| m.bytes())
    }
    fn sample(&self, [u, v]: [f64; 2], smooth: bool) -> [u8; 4] {
        if smooth {
            self.bilinear(u, v)
        } else {
            self.pixel(u, v)
        }
    }
    fn bilinear(&self, u: f64, v: f64) -> [u8; 4] {
        bilinear(
            &self.data,
            [self.w, self.h],
            [u * self.w as f64, (1. - v) * self.h as f64],
        )
    }
    fn pixel(&self, u: f64, v: f64) -> [u8; 4] {
        let x = ((u * self.w as f64) as usize).min(self.w - 1);
        let y = (((1. - v) * self.h as f64) as usize).min(self.h - 1);
        self.data[y * self.w + x]
    }
}
// Al reducir una máscara de un bit, cada celda de salida ya contiene la
// cobertura media. Incluir también los píxeles de los dos bordes para
// no descartar una celda completa por la posición de su centro.
pub(super) fn stencil_grid(m: Matrix, width: usize, height: usize) -> Matrix {
    let [a, b, c, d, x, y] = m.0;
    if b != 0. || c != 0. {
        return m;
    }
    let axis = |start: f64, step: f64, n: usize| {
        if step.abs() < 1. || step.abs() >= n as f64 {
            return (start, step);
        }
        let end = start + step;
        if step > 0. {
            (start.floor(), end.ceil() - start.floor())
        } else {
            (start.ceil(), end.floor() - start.ceil())
        }
    };
    let (x, a) = axis(x, a, width);
    let (y, d) = axis(y, d, height);
    Matrix([a, b, c, d, x, y])
}
/// Píxeles de ancho y alto de la imagen en la página.
fn extent(matrix: Matrix) -> [usize; 2] {
    let [a, b, c, d, ..] = matrix.0;
    [a.hypot(b), c.hypot(d)].map(frame::whole_pixels)
}

pub(super) fn draw(
    doc: &Document,
    target: &mut Canvas,
    d: &Dict,
    raw: Input,
    (matrix, fill, inherited): (Matrix, centollo_raster::Ink, color::Intent),
    cancelled: &super::Cancel,
    (stats, cache, last): (&mut Stats, &mut Cache, &mut color::LastProfile),
) -> Result<()> {
    let _stage = stage(Stage::Image);
    if target.outside(matrix, [0., 0., 1., 1.]) {
        stats.culled += 1;
        return Ok(());
    }
    if let Some(space) = d.opt("ColorSpace")
        && color::blank(doc, space)?
    {
        return Ok(());
    }
    let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
    let Some(inverse) = matrix.inverse() else {
        return Ok(());
    };
    let size = extent(matrix);
    let intent = match d.opt("Intent") {
        Some(v) => color::Intent::parse(doc.resolve(v)?.name()?),
        None => inherited,
    };
    let masked = d.opt("Mask").is_some() || d.opt("SMask").is_some();
    let key = if let Input::Object(_, range) = &raw {
        let w = doc.resolve(d.req("Width")?)?.uint()?;
        let h = doc.resolve(d.req("Height")?)?.uint()?;
        let tint = if stencil {
            fill.map(|v| v.round() as u8)
        } else {
            [0; 3]
        };
        Some(Key {
            intent,
            offset: range.start,
            // Una máscara puede tener más resolución que la imagen.
            size: if masked {
                size
            } else {
                [size[0].min(w), size[1].min(h)]
            },
            usage: Usage::Image(tint),
        })
    } else {
        None
    };
    let aligned = Frame::new(matrix);
    let frame = aligned.as_ref().map(|(frame, _)| frame);
    let image = if let Some(hit) = key.as_ref().and_then(|k| cache.take(k, frame)) {
        stats.image_hits += 1;
        hit
    } else {
        #[cfg(feature = "flate")]
        if let (Some(scan), Some(key)) = (&cache.scan, &key)
            && (size == key.size || d.opt("Interpolate") != Some(&Value::Bool(true)))
            && !masked
            && scan.draw(doc, &raw, key, target, inverse, (stats, cancelled.as_ref()))?
        {
            return Ok(());
        }
        if let Some(key) = &key
            && key.size[0].saturating_mul(key.size[1]) > doc.options().surface_bytes / 4
            && (size == key.size || d.opt("Interpolate") != Some(&Value::Bool(true)))
            && match viewport::draw(
                doc,
                target,
                d,
                &raw,
                (inverse, key.size, aligned.as_ref()),
                cancelled,
                stats,
            ) {
                // La lectura completa sí admite datos de más o de menos.
                Err(Error::Pdf(_) | Error::Limit("bytes decodificados")) if doc.preview() => false,
                drawn => drawn?,
            }
        {
            return Ok(());
        }
        let mut image = read(
            doc,
            d,
            raw,
            (size, frame, intent),
            cancelled,
            stats,
            (cache, last),
        )?;
        if stencil {
            let [r, g, b] = fill.map(|v| v.round() as u8);
            for p in &mut image.data {
                *p = [r, g, b, 255 - p[0]]
            }
        }
        let soft = d.opt("SMask").filter(|v| v.name().ok() != Some(b"None"));
        'mask: {
            let Some(mask) = soft.or_else(|| d.opt("Mask").filter(|m| matches!(m, Value::Ref(_))))
            else {
                break 'mask;
            };
            let mask_id = mask.id()?;
            let mask = doc.object(mask_id)?;
            let dict = mask.value.dict()?;
            let matte = if let Some(v) = dict.opt("Matte") {
                // Está en el espacio de color de la imagen (11.6.5.2).
                let (space, ..) = color::load(doc, d.req("ColorSpace")?, stats, &mut None)?;
                let limit = doc.options().calculations;
                Some(color::paint(&space, v.array()?, stats, limit)?.map(f64::from))
            } else {
                None
            };
            // Algunos generadores guardan un canal gris en Mask en lugar
            // de SMask. Solo una máscara de esténcil invierte la cobertura.
            let gray = doc.preview()
                && dict.opt("ImageMask").is_none()
                && dict.opt("ColorSpace").and_then(|v| v.name().ok()) == Some(b"DeviceGray")
                && dict.opt("BitsPerComponent") == Some(&Value::Num(1.));
            let inverted = soft.is_none() && !gray;
            let range = mask.stream.ok_or(Error::Pdf("SMask"))?;
            let mask_key = Key {
                offset: range.start,
                size: [
                    size[0].min(doc.resolve(dict.req("Width")?)?.uint()?),
                    size[1].min(doc.resolve(dict.req("Height")?)?.uint()?),
                ],
                intent,
                usage: Usage::Mask { inverted },
            };
            // Con Matte comparten las muestras, así que también las celdas.
            let frame = frame.filter(|_| matte.is_none() || image.frame.is_some());
            let mut alpha = if let Some(hit) = cache.take(&mask_key, frame) {
                stats.image_hits += 1;
                hit
            } else {
                let mut alpha = read(
                    doc,
                    dict,
                    Input::Object(mask_id, range),
                    (size, frame, intent),
                    cancelled,
                    stats,
                    (cache, last),
                )?;
                if inverted {
                    for p in &mut alpha.data {
                        p[0] = 255 - p[0]
                    }
                }
                alpha
            };
            alpha.smooth =
                dict.opt("Interpolate") == Some(&Value::Bool(true)) && alpha.enlarged(size);
            // Con Matte ambas tienen las mismas muestras (11.6.5.2).
            let aligned = image.w.is_multiple_of(alpha.w)
                && image.h.is_multiple_of(alpha.h)
                && image.frame == alpha.frame;
            let Some(matte) = matte else {
                if !aligned || alpha.smooth {
                    image.mask = Some(Box::new(alpha));
                    break 'mask;
                } else if (image.w, image.h) == (alpha.w, alpha.h) {
                    for (p, mask) in image.data.iter_mut().zip(&alpha.data) {
                        p[3] = mask[0];
                    }
                } else {
                    let (dx, dy) = (image.w / alpha.w, image.h / alpha.h);
                    for (y, row) in image.data.chunks_exact_mut(image.w).enumerate() {
                        let mask = &alpha.data[y / dy * alpha.w..];
                        for (block, a) in row.chunks_exact_mut(dx).zip(mask) {
                            for p in block {
                                p[3] = a[0];
                            }
                        }
                    }
                }
                cache.put(mask_key, alpha, doc.options().cache_bytes / 3);
                break 'mask;
            };
            for (i, p) in image.data.iter_mut().enumerate() {
                let x = (i % image.w) as f64 + 0.5;
                let y = (i / image.w) as f64 + 0.5;
                p[3] = alpha.pixel(x / image.w as f64, 1. - y / image.h as f64)[0];
                if p[3] != 0 {
                    let f = p[3] as f64 / 255.;
                    for i in 0..3 {
                        p[i] = byte64((p[i] as f64 - (1. - f) * matte[i]) / f)
                    }
                }
            }
            cache.put(mask_key, alpha, doc.options().cache_bytes / 3);
        }
        image
    };
    let cells = aligned.and_then(|(_, cells)| cells.inverse());
    paint(target, &image, [inverse, cells.unwrap_or(inverse)], d, size);
    if let Some(k) = key {
        cache.put(k, image, doc.options().cache_bytes / 3)
    }
    Ok(())
}
/// La segunda matriz es la de las celdas de una imagen alineada.
fn paint(target: &mut Canvas, image: &Image, inverses: [Matrix; 2], d: &Dict, size: [usize; 2]) {
    let place = |aligned: bool| inverses[usize::from(aligned)];
    let framed = image.frame.is_some();
    let inverse = place(framed);
    let filter = d.opt("Interpolate") == Some(&Value::Bool(true)) && image.enlarged(size);
    if filter || image.mask.is_some() {
        // Con una de las dos alineada, el contorno es el de sus píxeles.
        let mask = image.mask.as_deref();
        let veiled = mask.is_some_and(|mask| mask.frame.is_some());
        let (outline, veil) = (place(framed || veiled), place(veiled));
        if !smooth::draw(target, image, [outline, inverse, veil], filter) {
            target.shade(|p| {
                let inside = outline.map(p).iter().all(|v| (0.0..1.0).contains(v));
                let at = |inverse: Matrix| inverse.map(p).map(|v| v.clamp(0., 1.));
                inside.then(|| {
                    let mut color = image.sample(at(inverse), filter);
                    if let Some(mask) = mask {
                        color[3] = mask.sample(at(veil), mask.smooth)[0];
                    }
                    color
                })
            });
        }
    } else if !target.blit_nearest(&image.data, image.w, inverse) {
        let w = target.dimensions().0;
        let (top, bottom) = image_rows(target, inverse);
        target.shade_nearest(
            [0, top, w, bottom],
            inverse,
            (&image.data, image.w),
            |u| column(u, image.w),
            |v| row(v, image.h),
        );
    }
}

#[cfg(feature = "jpeg")]
pub(super) struct Prepared {
    image: Image,
    key: Key,
    size: [usize; 2],
    inverses: [Matrix; 2],
    bytes: u64,
}

#[cfg(feature = "jpeg")]
pub(super) fn prepare(
    doc: &Document,
    id: centollo_syntax::Id,
    object: &centollo_syntax::Object,
    matrix: Matrix,
    intent: color::Intent,
    cancelled: &super::Cancel,
) -> Option<Prepared> {
    let d = object.value.dict().ok()?;
    let range = object.stream.clone()?;
    let size = extent(matrix);
    let key = Key {
        intent,
        offset: range.start,
        size: [
            size[0].min(d.opt("Width")?.uint().ok()?),
            size[1].min(d.opt("Height")?.uint().ok()?),
        ],
        usage: Usage::Image([0; 3]),
    };
    let mut stats = Stats {
        max_workers: 1,
        ..Default::default()
    };
    let aligned = Frame::new(matrix);
    let image = read(
        doc,
        d,
        Input::Object(id, range),
        (size, aligned.as_ref().map(|(frame, _)| frame), intent),
        cancelled,
        &mut stats,
        (&mut Cache::default(), &mut None),
    )
    .ok()?;
    let inverse = matrix.inverse()?;
    let cells = aligned.and_then(|(_, cells)| cells.inverse());
    Some(Prepared {
        image,
        key,
        size,
        inverses: [inverse, cells.unwrap_or(inverse)],
        bytes: stats.bytes_decoded,
    })
}

#[cfg(feature = "jpeg")]
impl Prepared {
    pub(super) fn paint(
        self,
        doc: &Document,
        target: &mut Canvas,
        d: &Dict,
        stats: &mut Stats,
        cache: &mut Cache,
    ) -> Result<()> {
        stats.bytes_decoded = stats
            .bytes_decoded
            .checked_add(self.bytes)
            .filter(|n| *n <= doc.options().decoded_bytes)
            .ok_or(Error::Limit("imagen decodificada"))?;
        paint(target, &self.image, self.inverses, d, self.size);
        cache.put(self.key, self.image, doc.options().cache_bytes / 3);
        Ok(())
    }
}

/// De una imagen enorme sin predictor se guardan puntos de acceso para las demás
/// escalas, que se dibujan con celdas iguales. Su primer dibujo también.
fn resumable(d: &Dict, predictor: Option<filters::Predictor>, [w, h]: [usize; 2]) -> bool {
    predictor.is_none()
        && filters::flate_only(d)
        && w.saturating_mul(h).saturating_mul(3) >= 64 << 20
}

/// Lo que dice de una imagen su diccionario y, con JPEG 2000, sus datos,
/// antes de leer las muestras.
struct Described<'a> {
    /// Ancho y alto de la imagen y de la rejilla en la que se deja.
    size: [usize; 4],
    channels: usize,
    bits: usize,
    /// Bits de las muestras de JPEG 2000, que llegan ya en bytes.
    depth: Option<usize>,
    pred: Option<filters::Predictor>,
    /// Nada si la imagen se lee por puntos de acceso.
    frame: Option<&'a Frame>,
    grid: Option<[Vec<usize>; 2]>,
    palette: Option<Vec<[u8; 3]>>,
    #[cfg(feature = "icc")]
    conversion: Option<icc::Conversion>,
    tones: Option<Space>,
    /// Rango de color transparente, en las unidades de las muestras leídas.
    transparent: Option<[[usize; 2]; INKS]>,
    ranges: [[f64; 2]; INKS],
    #[cfg(feature = "jpeg2000")]
    jpx: Option<super::codecs::Jpx>,
}

/// Decodifica los datos de JPEG 2000, que pueden traer su propio color,
/// profundidad y opacidad. Nada si la imagen tiene otro filtro.
#[cfg(feature = "jpeg2000")]
fn own(
    doc: &Document,
    d: &Dict,
    raw: &Input,
    (space, stencil): (Option<&Value>, bool),
    sizes: [usize; 4],
    stats: &mut Stats,
    cancelled: &super::Cancel,
) -> Result<Option<super::codecs::Jpx>> {
    if super::codecs::last(d) != Some(b"JPXDecode") {
        return Ok(None);
    }
    let indexed = matches!(space, Some(Value::Array(a)) if a.first().is_some_and(|v| v.name().ok() == Some(b"Indexed")));
    let wanted = match space {
        Some(space) => Some(color::count(doc, space)?),
        None => stencil.then_some(1),
    };
    let source = raw.data(doc);
    let details = (wanted, indexed);
    super::codecs::jpx(doc, d, source, sizes, details, stats, cancelled).map(Some)
}

/// El rango de color transparente de `Mask`, en las unidades de las muestras
/// leídas. Con una máscara suave no cuenta.
fn color_key(d: &Dict, channels: usize, bits: usize) -> Result<Option<[[usize; 2]; INKS]>> {
    if !matches!(d.opt("SMask"), Some(Value::Ref(_)))
        && let Some(Value::Array(a)) = d.opt("Mask")
    {
        if a.len() != 2 * channels {
            return Err(Error::Pdf("rango de máscara"));
        }
        let unit = if bits < 8 { 255 / ((1 << bits) - 1) } else { 1 };
        let mut bounds = [[0; 2]; INKS];
        for (p, [lo, hi]) in bounds.iter_mut().zip(a.as_chunks::<2>().0) {
            *p = [lo.uint()? * unit, hi.uint()? * unit]
        }
        Ok(Some(bounds))
    } else {
        Ok(None)
    }
}

/// Los intervalos de `Decode`, con cada componente de 0 a 1. Solo cuentan en
/// una máscara o si el diccionario dice el espacio de color.
fn intervals(
    d: &Dict,
    stencil: bool,
    channels: usize,
    tones: Option<&Space>,
) -> Result<[[f64; 2]; INKS]> {
    let mut ranges = [[0., 1.]; INKS];
    if let Some(v) = d.opt("Decode")
        && (stencil || d.opt("ColorSpace").is_some())
    {
        let a = v.array()?;
        if a.len() != channels * 2 {
            return Err(Error::Pdf("Decode"));
        }
        for (dest, [lo, hi]) in ranges.iter_mut().zip(a.as_chunks::<2>().0) {
            *dest = [lo.number()?, hi.number()?]
        }
        // Decode usa las unidades del espacio. Aquí las muestras van de 0 a 1.
        if let Some(space) = tones {
            for (i, range) in ranges[..channels].iter_mut().enumerate() {
                let [lo, hi] = space.range(i);
                *range = range.map(|v| if hi > lo { (v - lo) / (hi - lo) } else { 0. });
            }
        }
    }
    Ok(ranges)
}

/// Lee la descripción de una imagen. Mira, en este orden, el tamaño, los datos
/// de JPEG 2000, la profundidad, el predictor, el espacio de color, el color
/// transparente y `Decode`.
fn describe<'a>(
    doc: &Document,
    d: &Dict,
    _raw: &Input,
    (size, frame, _intent): ([usize; 2], Option<&'a Frame>, color::Intent),
    _cancelled: &super::Cancel,
    stats: &mut Stats,
    last: &mut color::LastProfile,
) -> Result<Described<'a>> {
    let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
    let w = doc.resolve(d.req("Width")?)?.uint()?;
    let h = doc.resolve(d.req("Height")?)?.uint()?;
    if w == 0 || h == 0 || w.max(h) > 262144 {
        return Err(Error::Limit("dimensiones de imagen"));
    }
    let space = match d.opt("ColorSpace") {
        Some(space) if !stencil => Some(doc.resolve(space)?),
        _ => None,
    };
    #[cfg(feature = "jpeg2000")]
    let jpx = own(
        doc,
        d,
        _raw,
        (space.as_ref(), stencil),
        [w, h, size[0], size[1]],
        stats,
        _cancelled,
    )?;
    #[cfg(feature = "jpeg2000")]
    let [w, h] = jpx.as_ref().map_or([w, h], |j| j.size);
    #[cfg(feature = "jpeg2000")]
    let depth = jpx.as_ref().map(|j| j.depth.min(8));
    #[cfg(not(feature = "jpeg2000"))]
    let depth: Option<usize> = None;
    let bits = match depth {
        _ if stencil => 1,
        // Las muestras ya están en bytes. Una paleta conserva su profundidad.
        Some(depth) => depth,
        None => doc.resolve(d.req("BitsPerComponent")?)?.uint()?,
    };
    if depth.is_none() && !matches!(bits, 1 | 2 | 4 | 8 | 16) {
        return Err(Error::Unsupported("profundidad de imagen"));
    }
    let mut palette = None;
    #[cfg(feature = "icc")]
    let mut conversion = None;
    let mut tones = None;
    let pred = filters::Predictor::image(d)?;
    let frame = frame.filter(|_| !resumable(d, pred, [w, h]));
    let grid = frame.and_then(|frame| frame.whole(w, h));
    let [tw, th] = match &grid {
        Some(cuts) => [0, 1].map(|k| cuts[k].len() - 1),
        None => [w.min(size[0].max(1)), h.min(size[1].max(1))],
    };
    let channels = if stencil {
        1
    } else {
        #[cfg(feature = "jpeg2000")]
        let own = jpx.as_ref().map(|j| match j.channels {
            1 => Ok("DeviceGray"),
            3 => Ok("DeviceRGB"),
            4 => Ok("DeviceCMYK"),
            _ => Err(Error::Unsupported("color de JPEG 2000")),
        });
        #[cfg(not(feature = "jpeg2000"))]
        let own: Option<Result<&str>> = None;
        let space = match (space, own) {
            (Some(space), _) => space,
            (None, Some(name)) => Value::Name(name?.as_bytes().to_vec()),
            (None, None) => return Err(Error::Pdf("ColorSpace")),
        };
        if let Value::Array(values) = &space {
            let kind = values.first().ok_or(Error::Pdf("espacio de color vacío"))?;
            if let [_, profile] = values.as_slice()
                && kind.name()? == b"ICCBased"
            {
                #[cfg(feature = "icc")]
                {
                    let profile = icc::Profile::load(doc, profile, stats)?;
                    conversion = Some(profile.row(doc, tw, _intent)?);
                    profile.channels()
                }
                #[cfg(not(feature = "icc"))]
                {
                    let _ = profile;
                    return Err(Error::Unsupported("ICC"));
                }
            } else if kind.name()? == b"Indexed" {
                palette = Some(palette::indexed(doc, d, values, bits, stats, last)?);
                1
            } else {
                let (channels, space) = color::sampled(doc, &space, stats, last)?;
                tones = space;
                channels
            }
        } else {
            match space.name()? {
                b"DeviceGray" => 1,
                b"DeviceRGB" => 3,
                b"DeviceCMYK" => {
                    #[cfg(feature = "icc")]
                    {
                        conversion = Some(icc::Profile::print()?.row(doc, tw, _intent)?);
                    }
                    4
                }
                _ => return Err(Error::Unsupported("color de imagen")),
            }
        }
    };
    #[cfg(all(feature = "jpeg2000", feature = "icc"))]
    if let Some(profile) = jpx.as_ref().and_then(|j| j.profile.as_ref())
        && !stencil
        && d.opt("ColorSpace").is_none()
        && let Ok(profile) = icc::Profile::parse(profile, channels)
    {
        // Un perfil no compatible deja el espacio de dispositivo (7.4.9).
        conversion = Some(profile.row(doc, tw, _intent)?);
    }
    let transparent = color_key(d, channels, bits)?;
    // Con una paleta, `Decode` ya se ha aplicado a sus índices.
    let ranges = if palette.is_none() {
        intervals(d, stencil, channels, tones.as_ref())?
    } else {
        [[0., 1.]; INKS]
    };
    Ok(Described {
        size: [w, h, tw, th],
        channels,
        bits,
        depth,
        pred,
        frame,
        grid,
        palette,
        #[cfg(feature = "icc")]
        conversion,
        tones,
        transparent,
        ranges,
        #[cfg(feature = "jpeg2000")]
        jpx,
    })
}

/// Lo que ocupan las muestras de una imagen y sus datos.
struct Extent {
    /// Con un byte por muestra.
    len: usize,
    /// Como vienen en las filas, con sus bits.
    packed: usize,
    /// Lo que sale del filtro: con un predictor de PNG, un byte más por fila.
    input: usize,
    /// Dónde empiezan los datos en el archivo, si sus muestras se pueden guardar.
    offset: Option<usize>,
    /// Las muestras guardadas en una lectura anterior.
    kept: Option<std::sync::Arc<Vec<u8>>>,
}

impl Described<'_> {
    /// Mide la imagen y la carga al presupuesto de bytes decodificados, salvo
    /// que sus muestras ya estén guardadas.
    fn admit(
        &self,
        doc: &Document,
        raw: &Input,
        stats: &mut Stats,
        cache: &mut Cache,
    ) -> Result<Extent> {
        let [w, h, ..] = self.size;
        let stride = w * self.channels;
        let len = stride.checked_mul(h).ok_or(Error::TooLarge)?;
        let row_bytes = (stride * self.bits).div_ceil(8);
        let packed = row_bytes.checked_mul(h).ok_or(Error::TooLarge)?;
        let input = self.pred.map_or(Ok(packed), |p| p.input_len(packed))?;
        let offset = match raw {
            Input::Object(_, range) if self.grid.is_some() && self.depth.is_none() => {
                Some(range.start)
            }
            _ => None,
        };
        let kept = offset.and_then(|at| cache.kept(at, packed));
        // Incluir los selectores de PNG y las dos mitades de las muestras de 16 bits.
        if kept.is_none() {
            stats.bytes_decoded = stats
                .bytes_decoded
                .checked_add(len.max(input) as u64)
                .filter(|n| *n <= doc.options().decoded_bytes)
                .ok_or(Error::Limit("imagen decodificada"))?;
        }
        Ok(Extent {
            len,
            packed,
            input,
            offset,
            kept,
        })
    }

    /// Comprueba que la rejilla cabe en la superficie y carga los cálculos de
    /// un espacio con función de tinta. De un solo componente deja la tabla
    /// con todos sus colores en lugar del espacio.
    fn tabulate(&mut self, doc: &Document, stats: &mut Stats) -> Result<()> {
        let [_, _, tw, th] = self.size;
        let opts = doc.options();
        let count = tw
            .checked_mul(th)
            .filter(|&v| {
                v <= opts
                    .surface_bytes
                    .saturating_sub(self.pred.map_or(0, |p| p.scratch()))
                    / 4
            })
            .ok_or(Error::Limit("superficie de imagen"))?;
        if let Some(space) = &self.tones {
            let single = self.channels == 1;
            let colors = if single { 256 } else { count };
            let cost = space.cost().saturating_mul(colors as u64);
            color::charge(cost, stats, opts.calculations)?;
            if single {
                // Un solo componente admite una tabla con todos sus colores.
                let [lo, hi] = std::mem::replace(&mut self.ranges[0], [0., 1.]);
                let table = (0..256).map(|v| {
                    let v = lo + (hi - lo) * f64::from(v) / 255.;
                    space.scaled(&[v.clamp(0., 1.)])
                });
                self.palette = Some(table.collect::<Result<_>>()?);
                self.tones = None;
            }
        }
        Ok(())
    }
}

impl Described<'_> {
    /// La rejilla que recibe las muestras y las deja en celdas del color final.
    fn cells<'a>(
        &'a self,
        limits: (usize, usize),
        cancelled: &'a super::Cancel,
    ) -> Result<cells::Cells<'a>> {
        let reading = cells::Reading {
            size: self.size,
            channels: self.channels,
            // Solo JPX normaliza a ocho bits muestras de otra profundidad.
            bits: if self.depth.is_some() { 8 } else { self.bits },
            palette: self.palette.as_deref(),
            space: self.tones.as_ref(),
            #[cfg(feature = "icc")]
            profile: self.conversion.as_ref(),
            ranges: &self.ranges,
            transparent: self.transparent.as_ref(),
        };
        let cells = cells::Cells::new(reading, limits, cancelled)?;
        Ok(match &self.grid {
            Some(cuts) => cells.along(cuts.clone()),
            None => cells,
        })
    }

    /// La imagen con sus celdas. Lleva su posición si se leyó alineada.
    fn finished(&self, data: Vec<[u8; 4]>) -> Image {
        let [_, _, tw, th] = self.size;
        Image {
            frame: self.grid.as_ref().and(self.frame).copied(),
            ..Image::new(tw, th, data)
        }
    }

    /// La reducción directa de una imagen RGB de ocho bits comprimida solo con
    /// Flate, sin pasar por las celdas. Nada si la imagen no es así o si la
    /// reducción no se puede hacer.
    #[cfg(feature = "flate")]
    fn reduced(
        &self,
        doc: &Document,
        d: &Dict,
        raw: &Input,
        cancelled: &super::Cancel,
        workers: usize,
        cache: &mut Cache,
    ) -> Option<Image> {
        let [w, ..] = self.size;
        if self.channels == 3
            && matches!(d.opt("ColorSpace"), Some(Value::Name(n)) if n == b"DeviceRGB")
            && self.bits == 8
            && self.transparent.is_none()
            && self.ranges == [[0., 1.]; INKS]
            && (filters::flate_only(d) || self.pred.is_some_and(|p| p.png_rgb8(w)))
            && d.opt("F").is_none()
        {
            reduce::preview(
                doc,
                raw,
                self.pred,
                (self.size, self.frame),
                cancelled.as_ref(),
                workers,
                cache,
            )
        } else {
            None
        }
    }

    /// Un JPEG grande cuyas muestras no se van a guardar se decodifica por
    /// filas, sin tenerlas nunca todas. Nada si la imagen no es así o si el
    /// decodificador la deja para la lectura general.
    #[cfg(feature = "jpeg")]
    fn by_rows(
        &self,
        doc: &Document,
        d: &Dict,
        raw: &Input,
        (len, kept): (usize, bool),
        limits: (usize, usize),
        cancelled: &super::Cancel,
    ) -> Result<Option<Image>> {
        let [w, h, ..] = self.size;
        if len >= 4 << 20
            && !kept
            && len <= limits.1
            && matches!(self.channels, 1 | 3)
            && self.bits == 8
            && matches!(
                d.opt("Filter").and_then(|v| v.name().ok()),
                Some(b"DCTDecode" | b"DCT")
            )
            && ["F", "DecodeParms", "DP"]
                .iter()
                .all(|key| d.opt(key).is_none())
            && raw.data(doc).ends_with(b"\xff\xd9")
        {
            let mut cells = self.cells(limits, cancelled)?;
            let result = super::codecs::jpeg_rows(
                raw.data(doc),
                [w, h, self.channels],
                limits.0,
                cancelled,
                |rows| cells.run(rows).map_err(Error::from),
            );
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if result? {
                return Ok(Some(self.finished(cells.finish()?)));
            }
        }
        Ok(None)
    }

    /// Las muestras que un códec da de una vez: las de JPEG 2000, que ya se
    /// decodificaron con la descripción, o las de JPEG, CCITT y JBIG2. Nada si
    /// la imagen se lee por trozos.
    #[cfg_attr(
        not(any(feature = "jpeg", feature = "ccitt", feature = "jbig2")),
        allow(unused_variables)
    )]
    fn expanded(
        &self,
        doc: &Document,
        d: &Dict,
        raw: &Input,
        len: usize,
        stats: &mut Stats,
        cancelled: &super::Cancel,
    ) -> Result<Option<std::borrow::Cow<'_, [u8]>>> {
        #[cfg(feature = "jpeg2000")]
        let samples = self
            .jpx
            .as_ref()
            .map(|j| std::borrow::Cow::Borrowed(&j.samples[..]));
        #[cfg(not(feature = "jpeg2000"))]
        let samples: Option<std::borrow::Cow<[u8]>> = None;
        Ok(match samples {
            Some(samples) => Some(samples),
            #[cfg(not(any(feature = "jpeg", feature = "ccitt", feature = "jbig2")))]
            None => None,
            #[cfg(any(feature = "jpeg", feature = "ccitt", feature = "jbig2"))]
            None => {
                let [w, h, ..] = self.size;
                super::codecs::expand(
                    doc,
                    d,
                    raw.data(doc),
                    [w, h, self.channels, self.bits],
                    len,
                    stats,
                    cancelled,
                )
                .map_err(|e| if cancelled() { Error::Cancelled } else { e })?
                .map(std::borrow::Cow::Owned)
            }
        })
    }
}

fn read(
    doc: &Document,
    d: &Dict,
    raw: Input,
    (size, frame, _intent): ([usize; 2], Option<&Frame>, color::Intent),
    cancelled: &super::Cancel,
    stats: &mut Stats,
    (cache, last): (&mut Cache, &mut color::LastProfile),
) -> Result<Image> {
    // Tras autenticar el flujo, las rutas de lectura posicional sobre el
    // archivo todavía cifrado no son aplicables.
    let clear;
    let raw = if let Input::Object(id, range) = &raw
        && doc.access().is_some()
    {
        clear = doc.index().stream_data(
            doc.bytes(),
            *id,
            d,
            range.clone(),
            doc.options().surface_bytes,
        )?;
        Input::Inline(&clear)
    } else {
        raw
    };
    let mut seen = describe(doc, d, &raw, (size, frame, _intent), cancelled, stats, last)?;
    let room = seen.admit(doc, &raw, stats, cache)?;
    let Extent {
        packed,
        input,
        offset,
        ..
    } = room;
    if d.opt("Filter").is_none() && raw.data(doc).len() != packed {
        if doc.preview() {
            let view = (size, seen.frame, _intent);
            return trimmed(doc, d, &raw, packed, view, cancelled, stats, (cache, last));
        }
        return Err(Error::Pdf("longitud de imagen"));
    }
    seen.tabulate(doc, stats)?;
    let opts = doc.options();
    let limits = (stats.max_workers, opts.surface_bytes);
    #[cfg(feature = "flate")]
    if let Some(image) = seen.reduced(doc, d, &raw, cancelled, limits.0, cache) {
        return Ok(image);
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if let Some(samples) = room.kept {
        let mut cells = seen.cells(limits, cancelled)?;
        cells.push(&samples)?;
        return Ok(seen.finished(cells.finish()?));
    }
    // Las que han llegado hasta aquí dentro de su tamaño y pueden repetirse.
    let [w, h, ..] = seen.size;
    let wanted = [w.min(size[0]), h.min(size[1])];
    let offset = offset.filter(|&at| cache.repeats(at, wanted, packed));
    #[cfg(feature = "jpeg")]
    if let Some(image) = seen.by_rows(
        doc,
        d,
        &raw,
        (room.len, offset.is_some()),
        limits,
        cancelled,
    )? {
        return Ok(image);
    }
    let decoded = seen.expanded(doc, d, &raw, room.len, stats, cancelled)?;
    let mut cells = seen.cells(limits, cancelled)?;
    let mut copy = Vec::new();
    let result = if let Some(buf) = &decoded {
        cells.push(buf).map_err(Error::from)
    } else {
        visit_image(doc, d, &raw, input, seen.pred, &mut |part| {
            if offset.is_some() && copy.len() + part.len() <= packed {
                copy.extend_from_slice(part);
            }
            cells.push(part)
        })
    };
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let result = result.and_then(|()| cells.finish());
    // Si ya eran las muestras justas, volver a leerlas daría el mismo error.
    let exact = d.opt("Filter").is_none() && raw.data(doc).len() == packed;
    if result.is_err() && doc.preview() && !exact && filters::is_plain(d) {
        let view = (size, seen.frame, _intent);
        return trimmed(doc, d, &raw, packed, view, cancelled, stats, (cache, last));
    }
    #[cfg_attr(not(feature = "jpeg2000"), allow(unused_mut))]
    let mut data = result?;
    if let Some(at) = offset {
        let samples = decoded.map_or(copy, Vec::from);
        if samples.len() == packed {
            cache.keep(at, samples, opts.cache_bytes / 3);
        }
    }
    #[cfg(feature = "jpeg2000")]
    if let Some(alpha) = seen.jpx.as_ref().and_then(|j| j.alpha.as_ref()) {
        opacity(
            &mut data,
            &alpha.samples,
            seen.size,
            seen.grid.as_ref(),
            alpha.premultiplied,
        );
    }
    Ok(seen.finished(data))
}

/// Dibuja una imagen a la que le sobran o le faltan datos, solo para mostrarla.
/// Las filas que faltan quedan con todos sus bits a uno.
#[allow(clippy::too_many_arguments)]
fn trimmed(
    doc: &Document,
    d: &Dict,
    raw: &Input,
    packed: usize,
    view: ([usize; 2], Option<&Frame>, color::Intent),
    cancelled: &super::Cancel,
    stats: &mut Stats,
    cache: (&mut Cache, &mut color::LastProfile),
) -> Result<Image> {
    if packed > doc.options().surface_bytes {
        return Err(Error::Limit("imagen decodificada"));
    }
    let mut data = filters::decode_prefix(d, raw.data(doc), packed)?;
    if data.is_empty() {
        return Err(Error::Pdf("datos de imagen"));
    }
    data.resize(packed, 255);
    let mut plain = d.clone();
    for key in ["Filter", "DecodeParms", "DP"] {
        plain.remove(key.as_bytes());
    }
    stats.recovered += 1;
    read(
        doc,
        &plain,
        Input::Inline(&data),
        view,
        cancelled,
        stats,
        cache,
    )
}

/// Aplica la opacidad que viene con las muestras. Con `multiplied`, el color
/// ya está multiplicado por ella (tabla 87, SMaskInData).
#[cfg(feature = "jpeg2000")]
fn opacity(
    data: &mut [[u8; 4]],
    alpha: &[u8],
    [w, h, tw, th]: [usize; 4],
    grid: Option<&[Vec<usize>; 2]>,
    multiplied: bool,
) {
    let column = |x: usize| grid.map_or(x * w / tw, |cuts| cuts[0][x]);
    let line = |y: usize| grid.map_or(y * h / th, |cuts| cuts[1][y]);
    for (y, row) in data.chunks_exact_mut(tw).enumerate() {
        let rows = line(y)..line(y + 1);
        for (x, p) in row.iter_mut().enumerate() {
            let columns = column(x)..column(x + 1);
            let total: u64 = rows
                .clone()
                .flat_map(|y| &alpha[y * w..][columns.clone()])
                .map(|&v| u64::from(v))
                .sum();
            let count = (rows.len() * columns.len()) as u64;
            p[3] = ((total + count / 2) / count) as u8;
            let visible = u32::from(p[3]);
            if multiplied && visible != 0 {
                for c in &mut p[..3] {
                    *c = (u32::from(*c) * 255 / visible).min(255) as u8;
                }
            }
        }
    }
}

fn visit_image(
    doc: &Document,
    d: &Dict,
    source: &Input,
    len: usize,
    pred: Option<filters::Predictor>,
    emit: &mut impl FnMut(&[u8]) -> centollo_syntax::Result<()>,
) -> Result<()> {
    // El descompresor limita la entrada del predictor. Tanto la vista como
    // el lector normal verifican el número final de filas y de muestras.
    if pred.is_some() || (filters::flate_only(d) && d.opt("F").is_none()) {
        let read = |push: &mut dyn FnMut(&[u8]) -> centollo_syntax::Result<()>| {
            #[cfg(all(
                feature = "flate",
                feature = "mapped",
                any(target_os = "linux", target_os = "macos")
            ))]
            if let crate::source::Bytes::Mapped(..) = &**doc.bytes()
                && let Input::Object(_, range) = source
                && range.len() >= 8 << 20
            {
                return filters::window(doc, range.clone(), len, |part| push(part));
            }
            let _stage = stage(Stage::Inflate);
            filters::inflate(source.data(doc), len, push)
        };
        match pred {
            Some(p) => p.stream(read, emit)?,
            None => read(emit)?,
        }
        return Ok(());
    }
    let limit = if d.opt("DecodeParms").is_some() {
        len.saturating_mul(2).min(doc.options().surface_bytes)
    } else {
        len
    };
    Ok(filters::visit(d, source.data(doc), limit, emit)?)
}

/// En imágenes sin filtro, la longitud exacta evita interpretar píxeles
/// que contengan los bytes de «EI» como fin del operador.
///
/// El espacio de color puede ser el nombre de un recurso (8.9.7).
pub(super) fn inline<'a>(
    cur: &mut centollo_syntax::Cursor<'a>,
    doc: &Document,
    resources: &Dict,
    end: bool,
) -> Result<(Dict, &'a [u8])> {
    use centollo_syntax::space;
    let mut d = Dict::new();
    let mut short = std::collections::BTreeSet::new();
    loop {
        cur.skip();
        if !cur.rest().starts_with(b"/") {
            cur.expect(b"ID")?;
            break;
        }
        if d.len() >= 64 {
            return Err(Error::Limit("imagen en línea"));
        }
        let name = cur.name()?;
        let key: &[u8] = match name.as_slice() {
            b"W" => b"Width",
            b"H" => b"Height",
            b"BPC" => b"BitsPerComponent",
            b"CS" => b"ColorSpace",
            b"F" => b"Filter",
            b"DP" => b"DecodeParms",
            b"D" => b"Decode",
            b"IM" => b"ImageMask",
            b"I" => b"Interpolate",
            b"L" => b"Length",
            other => other,
        };
        let mut value = cur.operand()?;
        if key == b"ColorSpace" {
            value = inline_space(doc, resources, value)?;
        }
        // Si están las dos formas de una clave, cuenta la abreviada (8.9.7).
        if key != name.as_slice() {
            short.insert(key.to_vec());
        } else if short.contains(key) {
            continue;
        }
        d.insert(key.to_vec(), value);
    }
    if !cur.rest().first().is_some_and(|&v| space(v)) {
        return Err(Error::Pdf("ID"));
    }
    cur.pos += if cur.rest().starts_with(b"\r\n") {
        2
    } else {
        1
    };
    let bytes = cur.rest();
    let closed = |n: usize| {
        let end = bytes.get(n..)?.trim_ascii_start().strip_prefix(b"EI")?;
        Some(end.first().is_none_or(|&b| space(b)))
    };
    let declared = d.opt("Length").and_then(|v| v.uint().ok());
    let declared = declared.filter(|&n| closed(n) == Some(true));
    let n = if let Some(n) = declared {
        n
    } else if d.opt("Filter").is_none() {
        let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
        let (channels, bits) = if stencil {
            (1, 1)
        } else {
            let n = color::count(doc, d.req("ColorSpace")?)?;
            (n, d.req("BitsPerComponent")?.uint()?)
        };
        let w = d.req("Width")?.uint()?;
        let h = d.req("Height")?.uint()?;
        w.checked_mul(channels)
            .and_then(|v| v.checked_mul(bits))
            .and_then(|v| v.div_ceil(8).checked_mul(h))
            .ok_or(Error::TooLarge)?
    // Solo al final del contenido. Una frontera del descompresor podría
    // coincidir con una secuencia EI dentro del propio mapa de bits.
    } else if end
        && doc.preview()
        && matches!(
            d.opt("Filter").and_then(|v| v.name().ok()),
            Some(b"CCF" | b"CCITTFaxDecode")
        )
        && d.opt("ImageMask") == Some(&Value::Bool(true))
        && let Some(data) = bytes.trim_ascii_end().strip_suffix(b"EI")
        && data.last().is_some_and(|&b| !space(b))
        && !data.windows(2).any(|p| p == b"EI")
    {
        data.len()
    } else {
        let i = bytes
            .windows(3)
            .enumerate()
            .find(|(i, w)| {
                // Los datos comprimidos pueden contener «EI». Lo que sigue al
                // operador es texto.
                let text = |b: &u8| matches!(b, 9 | 10 | 12 | 13 | 32..=126);
                space(w[0])
                    && &w[1..] == b"EI"
                    && bytes.get(i + 3).is_none_or(|&b| space(b))
                    && bytes[i + 3..].iter().take(12).all(text)
            })
            .ok_or(Error::Pdf("fin de imagen en línea"))?
            .0;
        if i > 0 && bytes[i] == 10 && bytes[i - 1] == 13 {
            i - 1
        } else {
            i
        }
    };
    let raw = bytes.get(..n).ok_or(Error::Pdf("longitud en línea"))?;
    cur.pos += n;
    cur.expect(b"EI")?;
    Ok((d, raw))
}

fn inline_space(doc: &Document, resources: &Dict, value: Value) -> Result<Value> {
    let full = |name: &[u8]| match name {
        b"G" | b"DeviceGray" => Some("DeviceGray"),
        b"RGB" | b"DeviceRGB" => Some("DeviceRGB"),
        b"CMYK" | b"DeviceCMYK" => Some("DeviceCMYK"),
        _ => None,
    };
    let device = |name: &[u8]| full(name).map(|n| Value::Name(n.as_bytes().to_vec()));
    match value {
        // Los nombres de dispositivo nunca se buscan en los recursos.
        Value::Name(name) => match device(&name) {
            Some(space) => Ok(space),
            None => {
                let spaces = doc.resolve(resources.req("ColorSpace")?)?;
                let space = spaces.dict()?.get(&name);
                Ok(space.ok_or(Error::Pdf("espacio de color"))?.clone())
            }
        },
        Value::Array(mut items) => {
            if let [kind, base, ..] = items.as_mut_slice()
                && matches!(kind.name(), Ok(b"I" | b"Indexed"))
            {
                *kind = Value::Name(b"Indexed".to_vec());
                if let Some(space) = base.name().ok().and_then(device) {
                    *base = space;
                }
            }
            Ok(Value::Array(items))
        }
        _ => Err(Error::Pdf("espacio de color")),
    }
}

/// Coordenadas de superficie, con centros en (i + 0,5, j + 0,5).
pub(super) fn bilinear(data: &[[u8; 4]], [w, h]: [usize; 2], [x, y]: [f64; 2]) -> [u8; 4] {
    let x = (x - 0.5).clamp(0., (w - 1) as f64);
    let y = (y - 0.5).clamp(0., (h - 1) as f64);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (u, v) = (x - x0 as f64, y - y0 as f64);
    let mut result = [0.; 4];
    for (x, y, weight) in [
        (x0, y0, (1. - u) * (1. - v)),
        (x1, y0, u * (1. - v)),
        (x0, y1, (1. - u) * v),
        (x1, y1, u * v),
    ] {
        let pixel = data[y * w + x];
        let alpha = pixel[3] as f64 * weight;
        for k in 0..3 {
            result[k] += pixel[k] as f64 * alpha;
        }
        result[3] += alpha;
    }
    let alpha = result[3];
    if alpha > 0. {
        for c in &mut result[..3] {
            *c /= alpha
        }
    }
    result.map(byte64)
}

#[test]
fn stencil_grid_includes_outer_pixels_only_on_reduced_axes() {
    let m = Matrix([3.5, 0., 0., -2.25, 4.75, 4.125]);
    assert_eq!(stencil_grid(m, 8, 8).0, [5., 0., 0., -4., 4., 5.]);
    assert_eq!(stencil_grid(m, 1, 1).0, m.0);
    let rotated = Matrix([3.5, 1., 0., -2.25, 4.75, 4.125]);
    assert_eq!(stencil_grid(rotated, 8, 8).0, rotated.0);
    let tiny = Matrix([0.75, 0., 0., -0.25, 2.1, 3.8]);
    assert_eq!(stencil_grid(tiny, 8, 8).0, tiny.0);
}

#[test]
fn bilinear_does_not_bleed_the_color_of_a_transparent_neighbor() {
    let pixels = [[255, 0, 0, 255], [0, 255, 0, 0]];
    assert_eq!(bilinear(&pixels, [2, 1], [1., 0.5]), [255, 0, 0, 128]);
    assert_eq!(bilinear(&pixels, [2, 1], [0., 0.5]), pixels[0]);
}
