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
    /// Separa una tinta directa de los trazos y rellenos de la página.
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
        let mut draw = setup(self, matrix, &mut canvas, &cancel, &mut stats);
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
                        (b"Type" | b"OPM", _) => {}
                        (b"BM", _) if v.name()? == b"Normal" => {}
                        _ => return Err(Error::Unsupported("estado de plancha")),
                    }
                }
            }
            b"Do" | b"sh" | b"BT" => return Err(Error::Unsupported("plancha solo de trazados")),
            _ => return Ok(false),
        }
        Ok(true)
    }
}
