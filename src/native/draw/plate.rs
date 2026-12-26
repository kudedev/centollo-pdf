//! Separación de una tinta plana sin inferir su cobertura desde el RGB.
use super::super::{MAX_SIDE, Rgb, RgbImage};
use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
struct Channel {
    index: Option<usize>,
    count: usize,
    invisible: bool,
    overprint: bool,
}
pub(super) struct Plate {
    name: Vec<u8>,
    inks: [Channel; 2],
    stack: Vec<[Channel; 2]>,
    found: bool,
}

impl Document {
    /// Separa una tinta directa en vectores, texto, imágenes y formas compatibles.
    /// El nombre se indica en bytes PDF sin la barra. Negro representa
    /// cobertura total. Se rechazan contenidos que requieren otra separación.
    pub fn spot_plate(&self, page: usize, side: u32, ink: &[u8]) -> Result<RgbImage> {
        if ink.is_empty()
            || ink.len() > 127
            || matches!(
                ink,
                b"All" | b"None" | b"Cyan" | b"Magenta" | b"Yellow" | b"Black"
            )
        {
            return Err(Error::Unsupported("nombre de tinta directa"));
        }
        if !(1..=MAX_SIDE).contains(&side) {
            return Err(Error::Size);
        }
        let page = self.page(page)?;
        let [w, h] = page.size;
        let scale = side as f64 / w.max(h);
        let dim = |v: f64| ((v * scale).round() as u32).clamp(1, side);
        let (width, height) = (dim(w), dim(h));
        let options = &self.0.options;
        let _budget = self.reserve(options.surface_bytes)?;
        let _worker =
            crate::workers::Workers::reserve_until(1, &|| false).ok_or(Error::Cancelled)?;
        let mut canvas = Canvas::new(
            width as usize,
            height as usize,
            options.samples,
            options.surface_bytes,
        )?;
        let matrix = Matrix([scale, 0., 0., scale, 0., 0.]).concat(page.matrix);
        let mut stats = Stats {
            max_workers: 1,
            ..Default::default()
        };
        let cancel: super::super::Cancel = Arc::new(|| false);
        let memory = super::Memory::default();
        let mut draw = setup(self, matrix, &mut canvas, &cancel, &mut stats, &memory);
        draw.plate = Some(Box::new(Plate {
            name: ink.to_vec(),
            inks: Default::default(),
            stack: vec![],
            found: false,
        }));
        draw.state.fill = [255.; 3];
        draw.state.stroke = [255.; 3];
        draw.execute(&page.contents, &page.resources)?;
        if !draw.plate.as_ref().is_some_and(|p| p.found) {
            return Err(Error::Unsupported("tinta directa ausente"));
        }
        drop(draw);
        let data = canvas
            .finish()
            .into_iter()
            .map(Rgb)
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Ok(RgbImage {
            width,
            height,
            data: Arc::new(data),
        })
    }
}
impl Plate {
    // Cada formulario y celda tiene su propia pila q/Q. Solo el indicador
    // de presencia de la tinta puede volver al contexto padre.
    pub(super) fn child(&self) -> Box<Self> {
        Box::new(Self {
            name: self.name.clone(),
            inks: self.inks,
            stack: Vec::new(),
            found: false,
        })
    }
    pub(super) fn include(&mut self, child: &Self) {
        self.found |= child.found;
    }

    pub fn omit(&self, stroke: bool) -> bool {
        let ink = self.inks[usize::from(stroke)];
        ink.invisible || (ink.index.is_none() && ink.overprint)
    }

    fn select(&mut self, doc: &Document, res: &Dict, key: &[u8]) -> Result<Channel> {
        if matches!(key, b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK") {
            return Ok(Channel::default());
        }
        let cs = doc.resolve(res.req("ColorSpace")?)?;
        let val = doc.resolve(cs.dict()?.get(key).ok_or(Error::Pdf("espacio de tinta"))?)?;
        self.channel(doc, &val)
    }
    fn channel(&mut self, doc: &Document, val: &Value) -> Result<Channel> {
        if matches!(
            val.name().ok(),
            Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK")
        ) {
            return Ok(Channel::default());
        }
        let items = val.array()?;
        let [kind, names, _, _, ..] = items else {
            return Err(Error::Unsupported("espacio de plancha"));
        };
        let names = doc.resolve(names)?;
        let labels = match kind.name()? {
            b"Separation" => std::slice::from_ref(&names),
            b"DeviceN" => names.array()?,
            _ => return Err(Error::Unsupported("espacio de plancha")),
        };
        if !(1..=32).contains(&labels.len()) {
            return Err(Error::Limit("tintas de plancha"));
        }
        let mut ch = Channel {
            count: labels.len(),
            invisible: true,
            ..Default::default()
        };
        for (i, n) in labels.iter().enumerate() {
            let name = n.name()?;
            ch.invisible &= name == b"None";
            self.found |= name == self.name;
            if (name == self.name || name == b"All") && ch.index.replace(i).is_some() {
                return Err(Error::Pdf("canal de tinta repetido"));
            }
        }
        Ok(ch)
    }
    pub fn process(
        &mut self,
        doc: &Document,
        state: &mut State,
        op: &[u8],
        a: &[Value],
        res: &Dict,
    ) -> Result<bool> {
        let i = usize::from(op[0].is_ascii_uppercase());
        let color = if i == 0 {
            &mut state.fill
        } else {
            &mut state.stroke
        };
        match op {
            b"q" => {
                self.stack.push(self.inks);
                return Ok(false);
            }
            b"Q" => {
                self.inks = self.stack.pop().ok_or(Error::Pdf("pila de plancha"))?;
                return Ok(false);
            }
            b"cs" | b"CS" | b"g" | b"G" | b"rg" | b"RG" | b"k" | b"K" => {
                if i == 0 {
                    state.pattern = None;
                }
                if op == b"cs" && only(a)?.name()? == b"Pattern" {
                    self.inks[0] = Channel {
                        overprint: self.inks[0].overprint,
                        ..Default::default()
                    };
                    state.fill_space = None;
                    return Ok(true);
                }
                let mut ch = if matches!(op, b"cs" | b"CS") {
                    self.select(doc, res, only(a)?.name()?)?
                } else {
                    Channel::default()
                };
                ch.overprint = self.inks[i].overprint;
                *color = if ch.index.is_some() {
                    [0.; 3]
                } else {
                    [255.; 3]
                };
                self.inks[i] = ch;
            }
            b"sc" | b"SC" | b"scn" | b"SCN" => {
                if op == b"scn" && matches!(a, [Value::Name(_)]) {
                    return Ok(false);
                }
                if matches!(a.last(), Some(Value::Name(_))) {
                    return Err(Error::Unsupported("patrón de trazo en plancha"));
                }
                if i == 0 {
                    state.pattern = None;
                }
                let ch = self.inks[i];
                if ch.count != 0 && a.len() != ch.count {
                    return Err(Error::Pdf("componentes de tinta"));
                }
                for v in a {
                    v.number()?;
                }
                *color = if let Some(index) = ch.index {
                    [255. - channel(a[index].number()?); 3]
                } else {
                    [255.; 3]
                };
            }
            b"gs" => {
                let states = doc.resolve(res.req("ExtGState")?)?;
                let gs = doc.resolve(
                    states
                        .dict()?
                        .get(only(a)?.name()?)
                        .ok_or(Error::Pdf("estado de plancha"))?,
                )?;
                for (key, v) in gs.dict()? {
                    let v = doc.resolve(v)?;
                    match (key.as_slice(), &v) {
                        (b"op", Value::Bool(on)) => self.inks[0].overprint = *on,
                        (b"OP", Value::Bool(on)) => {
                            self.inks[1].overprint = *on;
                            if gs.dict()?.opt("op").is_none() {
                                self.inks[0].overprint = *on;
                            }
                        }
                        (b"ca", _) => state.composite.opacity = v.number()?.clamp(0., 1.) as f32,
                        (b"CA", _) => state.stroke_opacity = v.number()?.clamp(0., 1.) as f32,
                        (b"OPM" | b"TK" | b"AIS", _) => {}
                        (key, _) if layers::inert(key) => {}
                        (b"BM", _) if v.name()? == b"Normal" => {}
                        _ => return Err(Error::Unsupported("estado de plancha")),
                    }
                }
            }
            b"sh" => return Err(Error::Unsupported("sombreado en plancha")),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Draw<'_> {
    /// Proyecta el canal requerido antes de la conversión a RGB, que
    /// perdería la separación. Conserva la máscara y el remuestreo habituales.
    pub(super) fn plate_image(
        &mut self,
        d: &Dict,
        raw: images::Input<'_>,
        res: &Dict,
    ) -> Result<()> {
        let plate = self.plate.as_mut().expect("plancha activa");
        let matrix = self.state.matrix;
        if d.opt("ImageMask") == Some(&Value::Bool(true)) {
            if plate.omit(false) {
                return Ok(());
            }
            return images::draw(
                self.doc,
                self.canvas,
                d,
                raw,
                (self.stencil_matrix(d)?, self.state.fill, self.state.intent),
                self.cancelled,
                (self.stats, &mut self.images, &mut self.last_profile),
            );
        }
        let space = self.doc.resolve(d.req("ColorSpace")?)?;
        let ch = if let Ok(name) = space.name() {
            plate.select(self.doc, res, name)?
        } else {
            plate.channel(self.doc, &space)?
        };
        if ch.invisible || (ch.index.is_none() && plate.inks[0].overprint) {
            return Ok(());
        }
        if d.opt("Mask").is_some_and(|v| !matches!(v, Value::Ref(_))) {
            return Err(Error::Unsupported("máscara cromática en plancha"));
        }
        let w = self.doc.resolve(d.req("Width")?)?.uint()?;
        let h = self.doc.resolve(d.req("Height")?)?.uint()?;
        let limit = self.doc.0.options.surface_bytes;
        let pixels = w
            .checked_mul(h)
            .filter(|n| *n > 0 && *n <= limit / 5 && w.max(h) <= 262144)
            .ok_or(Error::Limit("imagen de plancha"))?;
        let mut gray = vec![255u8; pixels];
        if let Some(index) = ch.index {
            let bits = self.doc.resolve(d.req("BitsPerComponent")?)?.uint()?;
            if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
                return Err(Error::Unsupported("profundidad de plancha"));
            }
            let [lo, hi] = if let Some(v) = d.opt("Decode") {
                let values = self.doc.resolve(v)?;
                let a = values.array()?;
                if a.len() != 2 * ch.count {
                    return Err(Error::Pdf("Decode de plancha"));
                }
                [a[index * 2].number()?, a[index * 2 + 1].number()?]
            } else {
                [0., 1.]
            };
            let stride = (w * bits * ch.count).div_ceil(8);
            let len = stride
                .checked_mul(h)
                .filter(|n| *n <= limit - pixels)
                .ok_or(Error::Limit("imagen de plancha"))?;
            let data = match raw {
                images::Input::Object(id, range) => {
                    self.doc
                        .0
                        .index
                        .stream_data(&self.doc.0.bytes, id, d, range, limit)?
                }
                images::Input::Inline(bytes) => std::borrow::Cow::Borrowed(bytes),
            };
            let bytes = filters::decode(d, &data, len.saturating_add(h).min(limit - pixels))?;
            if bytes.len() != len {
                return Err(Error::Pdf("longitud de plancha"));
            }
            let max = (1u32 << bits) - 1;
            for (row, target) in bytes.chunks_exact(stride).zip(gray.chunks_exact_mut(w)) {
                for (x, p) in target.iter_mut().enumerate() {
                    let bit = (x * ch.count + index) * bits;
                    let v = if bits == 16 {
                        u16::from_be_bytes([row[bit / 8], row[bit / 8 + 1]]) as u32
                    } else {
                        (row[bit / 8] >> (8 - bits - bit % 8)) as u32 & max
                    };
                    *p = 255 - channel(lo + (hi - lo) * v as f64 / max as f64).round() as u8;
                }
            }
        }
        let mut desc = d.clone();
        for key in ["Filter", "DecodeParms", "Decode", "Length"] {
            desc.remove(key.as_bytes());
        }
        desc.insert(b"BitsPerComponent".to_vec(), Value::Num(8.));
        desc.insert(b"ColorSpace".to_vec(), Value::Name(b"DeviceGray".to_vec()));
        images::draw(
            self.doc,
            self.canvas,
            &desc,
            images::Input::Inline(&gray),
            (matrix, self.state.fill, self.state.intent),
            self.cancelled,
            (self.stats, &mut self.images, &mut self.last_profile),
        )
    }
}
