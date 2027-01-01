//! Documentos de solo imagen. Construcción desde cero, sin objetos heredados.
use super::*;

/// Una imagen por página. Se limita la salida completa y solo se conserva
/// una página sin comprimir. Tras un error se descarta el escritor consumido.
pub struct RasterPdf {
    out: Output<'static, Vec<u8>>,
    offsets: BTreeMap<u32, (usize, u16)>,
    kids: Vec<Value>,
}

impl RasterPdf {
    pub fn new(max_bytes: usize) -> Result<Self> {
        let mut out = Output {
            dest: Vec::new(),
            limit: max_bytes.min(crate::MAX_FILE as usize),
            offset: 0,
            cancel: &|| false,
        };
        out.write_all(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n")?;
        Ok(Self {
            out,
            offsets: Default::default(),
            kids: vec![],
        })
    }
    /// Muestras RGB consecutivas de arriba abajo. Sin pérdida de resolución.
    pub fn rgb(self, size: [f64; 2], pixels: [u32; 2], data: &[u8]) -> Result<Self> {
        self.rgb_with_cancel(size, pixels, data, &|| false)
    }
    fn rgb_with_cancel(
        self,
        size: [f64; 2],
        pixels: [u32; 2],
        data: &[u8],
        _stop: &dyn Fn() -> bool,
    ) -> Result<Self> {
        if data.len() != length(pixels)? {
            return Err(Error::Size);
        }
        self.samples(size, pixels, data, Plane::Rgb(None), _stop)
    }

    /// Muestras grises de 8 bits, una por píxel.
    pub fn gray(self, size: [f64; 2], pixels: [u32; 2], data: &[u8]) -> Result<Self> {
        if data.len() != length(pixels)? / 3 {
            return Err(Error::Size);
        }
        self.samples(size, pixels, data, Plane::Gray, &|| false)
    }

    /// RGBA sin premultiplicar. Solo genera máscara cuando hay transparencia.
    pub fn rgba(mut self, size: [f64; 2], pixels: [u32; 2], data: &[u8]) -> Result<Self> {
        let len = length(pixels)?;
        if data.len() != len / 3 * 4 {
            return Err(Error::Size);
        }
        let mut rgb = Vec::with_capacity(len);
        let mut alpha = Vec::with_capacity(len / 3);
        for p in data.as_chunks::<4>().0 {
            rgb.extend_from_slice(&p[..3]);
            alpha.push(p[3]);
        }
        let mask = if alpha.iter().all(|&a| a == 255) {
            None
        } else {
            let id = Id(self.offsets.len() as u32 + 3, 0);
            let mut d = sample_dict(pixels, "DeviceGray", alpha.len());
            #[cfg(feature = "flate")]
            if let Some(deflated) = optimize::deflate(
                &alpha,
                alpha.len().min(self.out.limit - self.out.offset),
                &|| false,
            )? {
                alpha = deflated;
                put(&mut d, "Filter", name("FlateDecode"));
            }
            put(&mut d, "Length", number(alpha.len()));
            self.out
                .object(&mut self.offsets, id, &Value::Dict(d), Some(&alpha))?;
            Some(id)
        };
        self.samples(size, pixels, &rgb, Plane::Rgb(mask), &|| false)
    }

    fn samples(
        self,
        size: [f64; 2],
        pixels: [u32; 2],
        data: &[u8],
        plane: Plane,
        _stop: &dyn Fn() -> bool,
    ) -> Result<Self> {
        #[cfg(feature = "flate")]
        if let Some(compressed) = optimize::deflate(
            data,
            data.len().min(self.out.limit - self.out.offset),
            _stop,
        )? {
            return self.add(size, pixels, &compressed, Some("FlateDecode"), plane);
        }
        self.add(size, pixels, data, None, plane)
    }

    /// Solo para JPEG de tres canales ya preparados para el documento.
    /// Se conservan todos los bytes, incluidos los metadatos de la fotografía.
    #[cfg(feature = "jpeg")]
    pub fn jpeg(self, size: [f64; 2], bytes: &[u8]) -> Result<Self> {
        use zune_jpeg::{JpegDecoder, zune_core::bytestream::ZCursor};
        if bytes.len() > self.out.limit - self.out.offset || !bytes.ends_with(&[255, 217]) {
            return Err(Error::Pdf("JPEG incompleto o demasiado grande"));
        }
        let mut decoder = JpegDecoder::new(ZCursor::new(bytes));
        decoder
            .decode_headers()
            .map_err(|_| Error::Pdf("cabecera JPEG"))?;
        let info = decoder.info().ok_or(Error::Pdf("dimensiones JPEG"))?;
        if info.components != 3 {
            return Err(Error::Unsupported("componentes JPEG"));
        }
        self.add(
            size,
            [info.width.into(), info.height.into()],
            bytes,
            Some("DCTDecode"),
            Plane::Rgb(None),
        )
    }
    fn add(
        mut self,
        [w, h]: [f64; 2],
        pixels: [u32; 2],
        data: &[u8],
        filter: Option<&str>,
        plane: Plane,
    ) -> Result<Self> {
        length(pixels)?;
        if self.kids.len() >= crate::MAX_PAGES || ![w, h].into_iter().all(|v| v > 0. && v <= 14400.)
        {
            return Err(Error::Size);
        }
        let id = self.offsets.len() as u32 + 3;
        let space = match plane {
            Plane::Gray => "DeviceGray",
            Plane::Rgb(_) => "DeviceRGB",
        };
        let mut img = sample_dict(pixels, space, data.len());
        if let Plane::Rgb(Some(mask)) = plane {
            put(&mut img, "SMask", Value::Ref(mask));
        }
        if let Some(key) = filter {
            put(&mut img, "Filter", name(key));
        }
        let flow = format!("q {w} 0 0 {h} 0 0 cm /Raster Do Q\n");
        let page = dict([
            ("Type", name("Page")),
            ("Parent", Value::Ref(Id(2, 0))),
            ("MediaBox", numbers([0., 0., w, h])),
            ("Contents", Value::Ref(Id(id + 1, 0))),
            (
                "Resources",
                Value::Dict(dict([(
                    "XObject",
                    Value::Dict(dict([("Raster", Value::Ref(Id(id, 0)))])),
                )])),
            ),
        ]);
        self.out
            .object(&mut self.offsets, Id(id, 0), &Value::Dict(img), Some(data))?;
        self.out.object(
            &mut self.offsets,
            Id(id + 1, 0),
            &Value::Dict(dict([("Length", number(flow.len()))])),
            Some(flow.as_bytes()),
        )?;
        self.out
            .object(&mut self.offsets, Id(id + 2, 0), &Value::Dict(page), None)?;
        self.kids.push(Value::Ref(Id(id + 2, 0)));
        Ok(self)
    }
    pub fn finish(mut self) -> Result<Vec<u8>> {
        if self.kids.is_empty() {
            return Err(Error::Size);
        }
        let pages = dict([
            ("Type", name("Pages")),
            ("Count", number(self.kids.len())),
            ("Kids", Value::Array(self.kids)),
        ]);
        let catalog = dict([("Type", name("Catalog")), ("Pages", Value::Ref(Id(2, 0)))]);
        self.out
            .object(&mut self.offsets, Id(2, 0), &Value::Dict(pages), None)?;
        self.out
            .object(&mut self.offsets, Id(1, 0), &Value::Dict(catalog), None)?;
        let size = self.offsets.len() + 1;
        self.out.finish(
            self.offsets,
            size,
            dict([("Root", Value::Ref(Id(1, 0))), ("Size", number(size))]),
            true,
        )?;
        Ok(self.out.dest)
    }
}

enum Plane {
    Gray,
    Rgb(Option<Id>),
}
fn sample_dict([w, h]: [u32; 2], space: &str, len: usize) -> Dict {
    dict([
        ("Type", name("XObject")),
        ("Subtype", name("Image")),
        ("ColorSpace", name(space)),
        ("BitsPerComponent", number(8)),
        ("Width", number(w as usize)),
        ("Height", number(h as usize)),
        ("Length", number(len)),
    ])
}

fn length([w, h]: [u32; 2]) -> Result<usize> {
    let n = u64::from(w) * u64::from(h);
    if w.max(h) > 16384 || !(1..=32_000_000).contains(&n) {
        return Err(Error::Size);
    }
    Ok(n as usize * 3)
}

/// Página desde 1 y [izquierda, arriba, ancho, alto] en puntos de la vista.
#[cfg(feature = "flate")]
#[derive(Debug, Clone, Copy)]
pub struct Redaction {
    pub page: usize,
    pub rect: [f64; 4],
}

#[cfg(feature = "flate")]
impl Document {
    /// Genera una copia rasterizada de TODAS las páginas. Desaparecen las capas
    /// de texto, campos, adjuntos, metadatos, anotaciones interactivas e historial.
    /// Las zonas indicadas se ennegrecen antes de codificar la única imagen.
    pub fn redacted_pdf(
        &self,
        dpi: u16,
        areas: &[Redaction],
        stop: impl Fn() -> bool,
    ) -> Result<Vec<u8>> {
        use crate::native::Region;
        revision::check_source(self)?;
        if !(72..=300).contains(&dpi)
            || !(1..=4096).contains(&areas.len())
            || self.page_count() > 500
        {
            return Err(Error::Limit("censura"));
        }
        let scale = f64::from(dpi) / 72.;
        let mut pages = Vec::new();
        let mut total = 0u64;
        for n in 1..=self.page_count() {
            if stop() {
                return Err(Error::Cancelled);
            }
            let size = self.geometry(n)?.size;
            let pixels = size.map(|v| (v * scale).floor() as u32);
            let len = length(pixels)?;
            total += (len / 3) as u64;
            if total > 1_050_000_000 || len > self.options().surface_bytes {
                return Err(Error::Limit("píxeles de censura"));
            }
            pages.push((size, pixels, Vec::new()));
        }
        for &Redaction {
            page,
            rect: [x, y, w, h],
        } in areas
        {
            let (size, pixels, boxes) = pages
                .get_mut(page.wrapping_sub(1))
                .ok_or(Error::Page(page))?;
            let span = |i: usize, a: f64, b: f64| -> Result<(usize, usize)> {
                if !(a >= 0. && b > 0. && a + b <= size[i] + 1e-6) {
                    return Err(Error::Size);
                }
                // Cubrir tanto la escala de muestreo como el ajuste del último píxel.
                let k = f64::from(pixels[i]) / size[i];
                let lo = (a * k.min(scale)).floor() as usize;
                let hi = (((a + b) * k.max(scale)).ceil() as usize).min(pixels[i] as usize);
                if lo >= hi {
                    return Err(Error::Size);
                }
                Ok((lo, hi))
            };
            boxes.push((span(0, x, w)?, span(1, y, h)?));
        }
        let mut out = RasterPdf::new((self.options().file_bytes as usize).min(limits::RASTER))?;
        let mut renderer = self.renderer();
        for (i, (size, [w, h], boxes)) in pages.into_iter().enumerate() {
            let stride = w as usize * 3;
            let mut rgb = vec![0; length([w, h])?];
            // Las bandas limitan la superficie temporal incluso en hojas grandes.
            for y in (0..h).step_by(512) {
                for x in (0..w).step_by(2048) {
                    if stop() {
                        return Err(Error::Cancelled);
                    }
                    let region = Region {
                        x: x.into(),
                        y: y.into(),
                        width: (w - x).min(2048),
                        height: (h - y).min(512),
                    };
                    let tile = renderer.region(i + 1, scale, region)?;
                    tile.write_to(
                        &mut rgb[y as usize * stride + x as usize * 3..],
                        stride,
                        crate::native::Format::Rgb,
                    )?;
                }
            }
            for ((l, r), (t, b)) in boxes {
                if stop() {
                    return Err(Error::Cancelled);
                }
                for y in t..b {
                    rgb[y * stride + l * 3..y * stride + r * 3].fill(0);
                }
            }
            out = out.rgb_with_cancel(size, [w, h], &rgb, &stop)?;
        }
        if stop() {
            return Err(Error::Cancelled);
        }
        out.finish()
    }
}
