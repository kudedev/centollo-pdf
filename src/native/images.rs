use super::draw::colors::{self, Space};
use super::{Document, Error, Result, Stats, filters};
use crate::trace::{Stage, stage};
use centollo_raster::{Canvas, Matrix, byte64};
use centollo_syntax::{Dict, Error as Syntax, Keys, Value};

#[cfg(any(feature = "jpeg", feature = "jpeg2000"))]
mod decoded;
#[cfg(feature = "flate")]
mod fold;
mod frame;
#[cfg(feature = "icc")]
pub(super) mod icc;
pub(super) mod palette;
#[cfg(feature = "flate")]
mod reduce;
mod viewport;
#[cfg(feature = "flate")]
mod window;
use frame::Frame;
/// Componentes de color por muestra, como máximo.
/// Componentes de un color. La norma no pone límite a DeviceN. El modelo de
/// Adobe, y con él los documentos reales, no pasa de 32.
pub(super) const INKS: usize = 32;
pub(super) enum Input<'a> {
    Object(centollo_syntax::Id, std::ops::Range<usize>),
    Inline(&'a [u8]),
}
impl Input<'_> {
    fn data<'a>(&'a self, doc: &'a Document) -> &'a [u8] {
        match self {
            Self::Object(_, range) => &doc.0.bytes[range.clone()],
            Self::Inline(bytes) => bytes,
        }
    }
}
#[derive(PartialEq)]
struct Key {
    intent: colors::Intent,
    offset: usize,
    size: [usize; 2],
    tint: [u8; 3],
}
#[derive(Default)]
pub(super) struct Cache {
    #[cfg(feature = "flate")]
    scan: Option<window::Scan>,
    images: std::collections::VecDeque<(Key, Image)>,
    pub(super) bytes: usize,
    // Parte de la cuota que ya está ocupada por otras escalas de la página.
    pub(super) lent: usize,
}
impl Cache {
    fn take(&mut self, key: &Key, frame: Option<&Frame>) -> Option<Image> {
        // Una reducción alineada solo sirve en la misma posición.
        let fits = |img: &Image| img.frame.is_none() || img.frame.as_ref() == frame;
        let mut images = self.images.iter();
        let pos = images.position(|(k, img)| k == key && fits(img))?;
        let (_, img) = self.images.remove(pos)?;
        self.bytes -= img.bytes();
        Some(img)
    }
    pub(super) fn trim(&mut self, limit: usize) {
        #[cfg(feature = "flate")]
        self.trim_scan(limit);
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
/// Conversión de las muestras que no son de dispositivo, ICC ni paleta.
struct Tones {
    space: Space,
    // Los píxeles vecinos suelen repetir el color.
    last: Option<([u8; INKS], [u8; 3])>,
}
impl Tones {
    fn color(&mut self, sample: impl Fn(usize) -> u8) -> centollo_syntax::Result<[u8; 3]> {
        let n = self.space.channels();
        let key = std::array::from_fn(|i| if i < n { sample(i) } else { 0 });
        if let Some((last, color)) = self.last
            && last == key
        {
            return Ok(color);
        }
        let color = self
            .space
            .scaled(&key.map(|v| f64::from(v) / 255.)[..n])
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
    fn sample(&self, u: f64, v: f64, smooth: bool) -> [u8; 4] {
        let mut p = if smooth {
            self.bilinear(u, v)
        } else {
            self.pixel(u, v)
        };
        if let Some(mask) = &self.mask {
            p[3] = mask.sample(u, v, mask.smooth)[0];
        }
        p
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

pub(super) fn draw(
    doc: &Document,
    target: &mut Canvas,
    d: &Dict,
    raw: Input,
    (matrix, fill, inherited): (Matrix, centollo_raster::Ink, colors::Intent),
    cancelled: &super::Cancel,
    (stats, cache): (&mut Stats, &mut Cache),
) -> Result<()> {
    let _stage = stage(Stage::Image);
    if target.outside(matrix, [0., 0., 1., 1.]) {
        stats.culled += 1;
        return Ok(());
    }
    if let Some(space) = d.opt("ColorSpace")
        && colors::blank(doc, space)?
    {
        return Ok(());
    }
    let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
    let Some(inverse) = matrix.inverse() else {
        return Ok(());
    };
    let [a, b, c, e, ..] = matrix.0;
    let size = [a.hypot(b).ceil() as usize, c.hypot(e).ceil() as usize];
    let intent = match d.opt("Intent") {
        Some(v) => colors::Intent::parse(doc.resolve(v)?.name()?),
        None => inherited,
    };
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
            size: [size[0].min(w), size[1].min(h)],
            tint,
        })
    } else {
        None
    };
    let masked = d.opt("Mask").is_some() || d.opt("SMask").is_some();
    let aligned = Frame::new(matrix).filter(|_| !masked);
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
            && key.size[0].saturating_mul(key.size[1]) > doc.0.options.surface_bytes / 4
            && (size == key.size || d.opt("Interpolate") != Some(&Value::Bool(true)))
            && match viewport::draw(doc, target, d, &raw, (inverse, key.size), cancelled, stats) {
                // La lectura completa sí admite datos de más o de menos.
                Err(Error::Pdf(_) | Error::Limit("bytes decodificados")) if doc.0.preview => false,
                drawn => drawn?,
            }
        {
            return Ok(());
        }
        let mut image = read(doc, d, raw, (size, frame, intent), cancelled, stats, cache)?;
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
                let (space, ..) = colors::load(doc, d.req("ColorSpace")?, stats, &mut None)?;
                let limit = doc.0.options.calculations;
                Some(colors::paint(&space, v.array()?, stats, limit)?.map(f64::from))
            } else {
                None
            };
            let mut alpha = read(
                doc,
                dict,
                Input::Object(mask_id, mask.stream.ok_or(Error::Pdf("SMask"))?),
                (size, None, intent),
                cancelled,
                stats,
                cache,
            )?;
            // Algunos generadores guardan un canal gris en Mask en lugar
            // de SMask. Solo una máscara de esténcil invierte la cobertura.
            let gray = doc.0.preview
                && dict.opt("ImageMask").is_none()
                && dict.opt("ColorSpace").and_then(|v| v.name().ok()) == Some(b"DeviceGray")
                && dict.opt("BitsPerComponent") == Some(&Value::Num(1.));
            if soft.is_none() && !gray {
                for p in &mut alpha.data {
                    p[0] = 255 - p[0]
                }
            }
            alpha.smooth = dict.opt("Interpolate") == Some(&Value::Bool(true))
                && (size[0] > alpha.w || size[1] > alpha.h);
            // Con Matte ambas tienen las mismas muestras (11.6.5.2).
            let aligned = image.w.is_multiple_of(alpha.w) && image.h.is_multiple_of(alpha.h);
            if matte.is_none() && (!aligned || alpha.smooth) {
                image.mask = Some(Box::new(alpha));
                break 'mask;
            }
            for (i, p) in image.data.iter_mut().enumerate() {
                let x = (i % image.w) as f64 + 0.5;
                let y = (i / image.w) as f64 + 0.5;
                p[3] = alpha.pixel(x / image.w as f64, 1. - y / image.h as f64)[0];
                if let Some(matte) = matte
                    && p[3] != 0
                {
                    let f = p[3] as f64 / 255.;
                    for i in 0..3 {
                        p[i] = byte64((p[i] as f64 - (1. - f) * matte[i]) / f)
                    }
                }
            }
        }
        image
    };
    let inverse = match aligned {
        Some((_, cells)) if image.frame.is_some() => cells.inverse().unwrap_or(inverse),
        _ => inverse,
    };
    let filter = d.opt("Interpolate") == Some(&Value::Bool(true)) && image.enlarged(size);
    if filter || image.mask.is_some() {
        target.shade(|p| {
            let [u, v] = inverse.map(p);
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                return None;
            }
            Some(image.sample(u, v, filter))
        });
    } else if !target.blit_nearest(&image.data, image.w, inverse) {
        let (w, h) = target.dimensions();
        target.shade_nearest(
            [0, 0, w, h],
            inverse,
            (&image.data, image.w),
            |u| column(u, image.w),
            |v| row(v, image.h),
        );
    }
    if let Some(k) = key {
        cache.put(k, image, doc.0.options.cache_bytes / 3)
    }
    Ok(())
}
fn read(
    doc: &Document,
    d: &Dict,
    raw: Input,
    (size, _frame, _intent): ([usize; 2], Option<&Frame>, colors::Intent),
    cancelled: &super::Cancel,
    stats: &mut Stats,
    _cache: &mut Cache,
) -> Result<Image> {
    // Tras autenticar el flujo, las rutas de lectura posicional sobre el
    // archivo todavía cifrado no son aplicables.
    let clear;
    let raw = if let Input::Object(id, range) = &raw
        && doc.access().is_some()
    {
        clear = doc.0.index.stream_data(
            &doc.0.bytes,
            *id,
            d,
            range.clone(),
            doc.0.options.surface_bytes,
        )?;
        Input::Inline(&clear)
    } else {
        raw
    };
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
    // JPEG 2000 puede traer su propio color, profundidad y opacidad.
    #[cfg(feature = "jpeg2000")]
    let jpx = if super::codecs::last(d) == Some(b"JPXDecode") {
        let indexed = matches!(&space, Some(Value::Array(a)) if a.first().is_some_and(|v| v.name().ok() == Some(b"Indexed")));
        let wanted = match &space {
            Some(space) => Some(colors::count(doc, space)?),
            None => stencil.then_some(1),
        };
        let source = raw.data(doc);
        let details = (wanted, indexed);
        Some(super::codecs::jpx(
            doc,
            d,
            source,
            [w, h, size[0], size[1]],
            details,
            stats,
            cancelled,
        )?)
    } else {
        None
    };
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
    let tw = w.min(size[0].max(1));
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
                palette = Some(palette::indexed(doc, d, values, bits, stats)?);
                1
            } else {
                let (channels, space) = colors::sampled(doc, &space, stats)?;
                tones = space.map(|space| Tones { space, last: None });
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
    // Rango de color transparente, en las unidades de las muestras leídas.
    let transparent = if !matches!(d.opt("SMask"), Some(Value::Ref(_)))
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
        Some(bounds)
    } else {
        None
    };
    let keyed = |i: usize, v: usize| match &transparent {
        Some(bounds) => (bounds[i][0]..=bounds[i][1]).contains(&v),
        None => false,
    };
    let mut ranges = [[0., 1.]; INKS];
    if palette.is_none()
        && let Some(v) = d.opt("Decode")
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
        if let Some(Tones { space, .. }) = &tones {
            for (i, range) in ranges[..channels].iter_mut().enumerate() {
                let [lo, hi] = space.range(i);
                *range = range.map(|v| if hi > lo { (v - lo) / (hi - lo) } else { 0. });
            }
        }
    }
    let stride = w * channels;
    let len = stride.checked_mul(h).ok_or(Error::TooLarge)?;
    let opts = &doc.0.options;
    let row_bytes = (stride * bits).div_ceil(8);
    let packed = row_bytes.checked_mul(h).ok_or(Error::TooLarge)?;
    let pred = filters::Predictor::image(d)?;
    let input = pred.map_or(Ok(packed), |p| p.input_len(packed))?;
    // Incluir los selectores de PNG y las dos mitades de las muestras de 16 bits.
    stats.bytes_decoded = stats
        .bytes_decoded
        .checked_add(len.max(input) as u64)
        .filter(|n| *n <= opts.decoded_bytes)
        .ok_or(Error::Limit("imagen decodificada"))?;
    if d.opt("Filter").is_none() && raw.data(doc).len() != packed {
        if doc.0.preview {
            let view = (size, _frame, _intent);
            return trimmed(doc, d, &raw, packed, view, cancelled, stats, _cache);
        }
        return Err(Error::Pdf("longitud de imagen"));
    }

    let th = h.min(size[1].max(1));
    let count = tw
        .checked_mul(th)
        .filter(|&v| {
            v <= opts
                .surface_bytes
                .saturating_sub(pred.map_or(0, |p| p.scratch()))
                / 4
        })
        .ok_or(Error::Limit("superficie de imagen"))?;
    if let Some(Tones { space, .. }) = &tones {
        let single = channels == 1;
        let colors = if single { 256 } else { count };
        let cost = space.cost().saturating_mul(colors as u64);
        colors::charge(cost, stats, doc.0.options.calculations)?;
        if single {
            // Un solo componente admite una tabla con todos sus colores.
            let [lo, hi] = std::mem::replace(&mut ranges[0], [0., 1.]);
            let table = (0..256).map(|v| {
                let v = lo + (hi - lo) * f64::from(v) / 255.;
                space.scaled(&[v.clamp(0., 1.)])
            });
            palette = Some(table.collect::<Result<_>>()?);
            tones = None;
        }
    }
    #[cfg(feature = "flate")]
    if channels == 3
        && matches!(d.opt("ColorSpace"), Some(Value::Name(n)) if n == b"DeviceRGB")
        && bits == 8
        && transparent.is_none()
        && ranges == [[0., 1.]; INKS]
        && (filters::flate_only(d) || pred.is_some_and(|p| p.png_rgb8(w)))
        && d.opt("F").is_none()
        && let Some(image) = reduce::preview(
            doc,
            &raw,
            pred,
            ([w, h, tw, th], _frame),
            cancelled.as_ref(),
            stats.max_workers,
            _cache,
        )
    {
        return Ok(image);
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut data = Vec::new();
    data.try_reserve_exact(count)
        .map_err(|_| Error::Limit("imagen"))?;
    #[cfg(any(
        feature = "jpeg",
        feature = "jpeg2000",
        feature = "ccitt",
        feature = "jbig2"
    ))]
    let decoded = {
        #[cfg(feature = "jpeg2000")]
        let samples = jpx
            .as_ref()
            .map(|j| std::borrow::Cow::Borrowed(&j.samples[..]));
        #[cfg(not(feature = "jpeg2000"))]
        let samples: Option<std::borrow::Cow<[u8]>> = None;
        match samples {
            Some(samples) => Some(samples),
            #[cfg(not(any(feature = "jpeg", feature = "ccitt", feature = "jbig2")))]
            None => None,
            #[cfg(any(feature = "jpeg", feature = "ccitt", feature = "jbig2"))]
            None => super::codecs::expand(
                doc,
                d,
                raw.data(doc),
                [w, h, channels, bits],
                len,
                stats,
                cancelled,
            )
            .map_err(|e| if cancelled() { Error::Cancelled } else { e })?
            .map(std::borrow::Cow::Owned),
        }
    };
    #[cfg(not(any(
        feature = "jpeg",
        feature = "jpeg2000",
        feature = "ccitt",
        feature = "jbig2"
    )))]
    let decoded: Option<Vec<u8>> = None;
    // Los códecs ya entregan un búfer contiguo. Las imágenes RGB o grises
    // con decodificación identidad no necesitan copiar ni transformar filas.
    #[cfg(any(feature = "jpeg", feature = "jpeg2000"))]
    if let Some(bytes) = decoded.as_deref()
        && bits == 8
        && !d.contains_key(&b"SMaskInData"[..])
        && matches!(d.opt("ColorSpace"), Some(Value::Name(n)) if matches!(n.as_slice(), b"DeviceRGB" | b"DeviceGray"))
        && transparent.is_none()
        && ranges == [[0., 1.]; INKS]
    {
        data.resize(count, [0; 4]);
        let dims = [w, h, tw, th];
        if channels == 3 {
            decoded::convert::<3>(bytes, &mut data, dims, stats.max_workers, cancelled)?;
        } else {
            decoded::convert::<1>(bytes, &mut data, dims, stats.max_workers, cancelled)?;
        }
        return Ok(Image::new(tw, th, data));
    }
    let mut row = Vec::with_capacity(stride);
    // Una paleta suma los tres componentes de su color.
    let slots = channels.max(4);
    let mut totals = vec![0u64; slots * tw];
    // Con un rango transparente solo cuentan las muestras visibles.
    let mut kept = vec![0u64; if transparent.is_some() { tw } else { 0 }];
    // Con 16 bits, la fila solo guarda el byte alto de cada muestra.
    let hidden = std::cell::RefCell::new(Vec::new());
    let (mut rows, mut base, mut y) = (0, 0, 0);
    let mut consume = |mut part: &[u8]| {
        if cancelled() {
            return Err(Syntax::Limit("cancelación"));
        }
        while !part.is_empty() {
            if rows & 31 == 0 && cancelled() {
                return Err(Syntax::Limit("cancelación"));
            }
            let n = (stride - row.len()).min(part.len());
            row.extend_from_slice(&part[..n]);
            part = &part[n..];
            if row.len() != stride {
                continue;
            }
            if rows >= h {
                return Err(Syntax::Invalid("exceso de filas"));
            }
            let mut start = 0;
            for (x, sum) in totals.chunks_exact_mut(slots).enumerate() {
                let end = ((x + 1) as u64 * w as u64 / tw as u64) as usize;
                let slice = &row[start * channels..end * channels];
                if transparent.is_some() {
                    let hidden = hidden.borrow();
                    for (i, p) in slice.chunks_exact(channels).enumerate() {
                        let skip = if bits == 16 {
                            hidden[start + i]
                        } else {
                            p.iter().enumerate().all(|(k, &v)| keyed(k, v as usize))
                        };
                        if skip {
                            continue;
                        }
                        kept[x] += 1;
                        let color = palette.as_ref().map(|map| &map[p[0] as usize][..]);
                        for (s, &v) in sum.iter_mut().zip(color.unwrap_or(p)) {
                            *s += u64::from(v)
                        }
                    }
                    start = end;
                    continue;
                }
                match channels {
                    1 if palette.is_some() => {
                        let map = palette.as_ref().ok_or(Syntax::Invalid("paleta"))?;
                        for &v in slice {
                            for (s, c) in sum.iter_mut().zip(map[v as usize]) {
                                *s += c as u64
                            }
                        }
                    }
                    1 => sum[0] += slice.iter().map(|&v| v as u64).sum::<u64>(),
                    3 => {
                        let mut rgb = [0u32; 3];
                        for p in slice.as_chunks::<3>().0 {
                            for i in 0..3 {
                                rgb[i] += p[i] as u32
                            }
                        }
                        for i in 0..3 {
                            sum[i] += rgb[i] as u64
                        }
                    }
                    4 => {
                        for p in slice.as_chunks::<4>().0 {
                            for i in 0..4 {
                                sum[i] += p[i] as u64
                            }
                        }
                    }
                    _ => {
                        for p in slice.chunks_exact(channels) {
                            for (s, &v) in sum.iter_mut().zip(p) {
                                *s += u64::from(v)
                            }
                        }
                    }
                }
                start = end;
            }
            row.clear();
            rows += 1;
            if rows as u64 == (y + 1) as u64 * h as u64 / th as u64 {
                for (x, sums) in totals.chunks_exact_mut(slots).enumerate() {
                    let dx =
                        (x + 1) as u64 * w as u64 / tw as u64 - x as u64 * w as u64 / tw as u64;
                    let all = (rows - base) as u64 * dx;
                    let seen = kept.get_mut(x).map_or(all, std::mem::take);
                    let div = seen.max(1) as f64;
                    let sample = |i: usize| {
                        let [a, b] = ranges[i];
                        byte64(a * 255. + (b - a) * sums[i] as f64 / div)
                    };
                    let unprofiled = || match channels {
                        1 if palette.is_some() => [sample(0), sample(1), sample(2)],
                        1 => [sample(0); 3],
                        3 => [sample(0), sample(1), sample(2)],
                        _ => [sample(0), sample(1), sample(2)]
                            .map(|c| 255 - c.saturating_add(sample(3))),
                    };
                    let mut converted = None;
                    #[cfg(feature = "icc")]
                    if let Some(t) = &mut conversion {
                        t.add(sample);
                        converted = Some([0; 3]) // finish convierte la fila completa y conserva el alfa.
                    }
                    if let Some(t) = &mut tones {
                        converted = Some(t.color(sample)?)
                    }
                    let [r, g, b] = converted.unwrap_or_else(unprofiled);
                    let alpha = ((255 * seen + all / 2) / all) as u8;
                    data.push([r, g, b, alpha]);
                    sums.fill(0);
                }
                #[cfg(feature = "icc")]
                if let Some(t) = &mut conversion {
                    t.finish(&mut data[y * tw..])?;
                }
                base = rows;
                y += 1;
            }
        }
        Ok(())
    };

    let result = if let Some(buf) = decoded {
        consume(&buf).map_err(Error::from)
    } else if bits == 8 {
        visit_image(doc, d, &raw, input, pred, &mut consume)
    } else {
        let mut tmp = Vec::with_capacity(row_bytes);
        let mut expanded = vec![0; stride];
        visit_image(doc, d, &raw, input, pred, &mut |mut src| {
            while !src.is_empty() {
                let take = src.len().min(row_bytes - tmp.len());
                tmp.extend_from_slice(&src[..take]);
                src = &src[take..];
                if tmp.len() == row_bytes {
                    if bits == 16 && transparent.is_some() {
                        let mut hidden = hidden.borrow_mut();
                        hidden.clear();
                        hidden.extend(tmp.chunks_exact(2 * channels).map(|p| {
                            let mut samples = p.as_chunks::<2>().0.iter().enumerate();
                            samples.all(|(k, v)| keyed(k, u16::from_be_bytes(*v) as usize))
                        }));
                    }
                    for (i, dst) in expanded.iter_mut().enumerate() {
                        *dst = if bits == 16 {
                            tmp[2 * i]
                        } else {
                            let mask = (1u8 << bits) - 1;
                            let sample = (tmp[i * bits / 8] >> (8 - bits - i * bits % 8)) & mask;
                            sample * (255 / mask)
                        }
                    }
                    consume(&expanded)?;
                    tmp.clear()
                }
            }
            Ok(())
        })
    };
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let result = result.and(match data.len() == count && row.is_empty() && rows == h {
        true => Ok(()),
        false => Err(Error::Pdf("datos de imagen incompletos")),
    });
    if result.is_err() && doc.0.preview && filters::is_plain(d) {
        drop(data);
        let view = (size, _frame, _intent);
        return trimmed(doc, d, &raw, packed, view, cancelled, stats, _cache);
    }
    result?;
    #[cfg(feature = "jpeg2000")]
    if let Some(alpha) = jpx.as_ref().and_then(|j| j.alpha.as_deref())
        && let Some(mode @ 1..) = d.opt("SMaskInData").map(Value::uint).transpose()?
    {
        opacity(&mut data, alpha, [w, h, tw, th], mode == 2);
    }
    Ok(Image::new(tw, th, data))
}

/// Dibuja una imagen a la que le sobran o le faltan datos, solo para mostrarla.
/// Las filas que faltan quedan con todos sus bits a uno.
#[allow(clippy::too_many_arguments)]
fn trimmed(
    doc: &Document,
    d: &Dict,
    raw: &Input,
    packed: usize,
    view: ([usize; 2], Option<&Frame>, colors::Intent),
    cancelled: &super::Cancel,
    stats: &mut Stats,
    cache: &mut Cache,
) -> Result<Image> {
    if packed > doc.0.options.surface_bytes {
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
fn opacity(data: &mut [[u8; 4]], alpha: &[u8], [w, h, tw, th]: [usize; 4], multiplied: bool) {
    for (y, row) in data.chunks_exact_mut(tw).enumerate() {
        let rows = y * h / th..(y + 1) * h / th;
        for (x, p) in row.iter_mut().enumerate() {
            let columns = x * w / tw..(x + 1) * w / tw;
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
            if let crate::source::Bytes::Mapped(..) = &*doc.0.bytes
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
        len.saturating_mul(2).min(doc.0.options.surface_bytes)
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
            let n = colors::count(doc, d.req("ColorSpace")?)?;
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
        && doc.0.preview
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
