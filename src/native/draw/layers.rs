use super::super::shade::Pixels;
use super::tiling::Tiling;
use super::*;
use centollo_raster::{Blend, Composite, Point, byte};
use std::sync::{Arc, OnceLock};
// Las separaciones de proceso y el negro puro se simulan sobre el fondo en modo 1.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Overprint {
    mode_one: bool,
    pub(super) fill_ink: Option<ProcessInk>,
    pub(super) stroke_ink: Option<ProcessInk>,
    stroke: bool,
    fill: bool,
    pub(super) fill_black: bool,
    pub(super) stroke_black: bool,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ProcessInk {
    Black(f32),
    Color(Color),
}
impl ProcessInk {
    pub(super) fn select(args: &[Value], space: &Option<color::Space>) -> Result<Option<Self>> {
        if let Some(space) = space {
            return Ok(space.process(Some(args)).map(Self::Color));
        }
        if let [c, m, y, k] = args
            && c.number()? == 0.
            && m.number()? == 0.
            && y.number()? == 0.
        {
            return Ok(Some(Self::Black(channel(k.number()?))));
        }
        Ok(None)
    }
    fn rgb(self) -> Color {
        match self {
            Self::Black(k) => [255. - k; 3],
            Self::Color(color) => color,
        }
    }
}

impl Draw<'_> {
    /// Seleccionar K no obliga a descomprimir el destino PDF/X. Solo lo
    /// necesitamos al pintar con sobreimpresión activa, incluso si se activó
    /// después de elegir el color. Cero tinta deja el fondo intacto.
    pub(super) fn print_ink(&mut self, stroke: bool) {
        let op = &mut self.state.overprint;
        if !op.mode_one || !matches!(self.state.composite.blend, Blend::Normal | Blend::Multiply) {
            return;
        }
        let ink = match stroke {
            true if op.stroke => &mut op.stroke_ink,
            false if op.fill => &mut op.fill_ink,
            _ => return,
        };
        if let Some(ProcessInk::Black(k)) = *ink
            && k > 0.
            && let Some(curve) = self
                .layers
                .black
                .get_or_init(|| color::icc::print_black(self.doc, self.stats))
        {
            *ink = Some(ProcessInk::Color(curve[k.round() as usize].map(f32::from)));
        }
    }
}
impl Overprint {
    pub(super) fn enabled(self) -> bool {
        self.stroke || self.fill
    }
    pub(super) fn mode_one(self) -> bool {
        self.mode_one
    }
    /// Si ahora mismo puede cambiar el modo de pintar.
    fn active(self) -> bool {
        self.mode_one && self.enabled()
    }
    // Sin una simulación posible se pinta sin sobreimpresión, como pide
    // ISO 32000-2, 8.6.7, a los dispositivos que no la admiten.
    fn simulation(self, blend: Blend, stroke: bool) -> Option<Color> {
        if !self.mode_one || !matches!(blend, Blend::Normal | Blend::Multiply) {
            return None;
        }
        if stroke && self.stroke {
            self.stroke_ink.map(ProcessInk::rgb)
        } else if !stroke && self.fill {
            self.fill_ink.map(ProcessInk::rgb)
        } else {
            None
        }
    }

    pub(super) fn composite(self, mut c: Composite, stroke: bool) -> Composite {
        if self
            .simulation(c.blend, stroke)
            .is_some_and(|v| v != [0.; 3])
        {
            c.blend = Blend::Multiply;
        }
        c
    }
    pub(super) fn ink(self, color: Color, blend: Blend, stroke: bool) -> Color {
        if let Some(ink) = self.simulation(blend, stroke) {
            return ink;
        }
        let overprint = if stroke {
            self.stroke && self.stroke_black
        } else {
            self.fill && self.fill_black
        };
        // En modo 0 también se pintan las componentes a cero. Respetar
        // el negro que produjo el perfil de color del dispositivo.
        if self.mode_one && overprint {
            [0.; 3]
        } else {
            color
        }
    }
}
/// Parámetros para tramas, separaciones o precisión de un dispositivo de
/// impresión. No cambian un dibujo en RGB de tono continuo.
pub(super) fn inert(key: &[u8]) -> bool {
    matches!(
        key,
        b"Type"
            | b"SA"
            | b"RI"
            | b"FL"
            | b"SM"
            | b"BG"
            | b"BG2"
            | b"UCR"
            | b"UCR2"
            | b"HT"
            | b"HTO"
            | b"HTP"
            | b"UseBlackPtComp"
    )
}
/// Media de varias muestras de una capa. Cada color pesa lo que su opacidad:
/// una muestra sin pintar deja ver el fondo, no oscurece a las demás.
#[derive(Default)]
pub(super) struct Mean {
    color: [u64; 3],
    alpha: u64,
}
impl Mean {
    #[inline]
    pub(super) fn add(&mut self, [r, g, b, a]: [u8; 4]) {
        let a = u64::from(a);
        for (total, c) in self.color.iter_mut().zip([r, g, b]) {
            *total += u64::from(c) * a;
        }
        self.alpha += a;
    }
    /// `count` son todas las muestras, también las que no se sumaron.
    #[inline]
    pub(super) fn finish(self, count: u64) -> [u8; 4] {
        let Self { color, alpha } = self;
        if alpha == 0 {
            return [0; 4];
        }
        let [r, g, b] = color.map(|c| ((c + alpha / 2) / alpha) as u8);
        [r, g, b, ((alpha + count / 2) / count) as u8]
    }
    /// La de unas muestras que casi siempre son todas opacas, o ninguna. Ahí
    /// todas pesan lo mismo y basta la media corriente, que es más barata.
    #[inline]
    fn of(samples: impl Iterator<Item = [u8; 4]> + Clone, count: u32) -> [u8; 4] {
        let mut total = [0u32; 4];
        for pixel in samples.clone() {
            for (total, c) in total.iter_mut().zip(pixel) {
                *total += u32::from(c);
            }
        }
        if total[3] == 0 || total[3] == 255 * count {
            return total.map(|c| ((c + count / 2) / count) as u8);
        }
        let mut mean = Self::default();
        samples.for_each(|pixel| mean.add(pixel));
        mean.finish(u64::from(count))
    }
}
/// Media de varias muestras repartidas a lo ancho del píxel.
fn average(taps: u32, center: f64, sample: impl Fn(f64) -> Option<[u8; 4]>) -> Option<[u8; 4]> {
    let mut mean = Mean::default();
    for i in 0..taps {
        let x = center - 0.5 + (f64::from(i) + 0.5) / f64::from(taps);
        mean.add(sample(x).unwrap_or_default());
    }
    Some(mean.finish(u64::from(taps)))
}
struct Group {
    layer: Arc<Layer>,
    inverse: Matrix,
    bounds: [usize; 4],
}
impl Group {
    /// La máscara se lee en los centros de píxel. Sin giro cada columna
    /// y cada fila de la capa se localizan una sola vez.
    fn write_mask(
        &self,
        buffer: &mut [u8],
        width: usize,
        threads: usize,
        convert: impl Fn([u8; 4]) -> u8 + Sync,
    ) {
        let [left, top, right, bottom] = self.bounds;
        if left >= right || top >= bottom {
            return;
        }
        let [w, h] = self.layer.size;
        let [a, b, c, d, e, f] = self.inverse.0;
        let columns = (b == 0. && c == 0.).then(|| {
            (left..right)
                .map(|x| {
                    let u = a * (x as f64 + 0.5) + e;
                    if (0.0..w as f64).contains(&u) {
                        u as usize
                    } else {
                        w
                    }
                })
                .collect::<Vec<_>>()
        });
        let area = &mut buffer[top * width..bottom * width];
        centollo_raster::bands(threads, width, area, |first, band| {
            for (i, row) in band.chunks_exact_mut(width).enumerate() {
                let y = (top + first + i) as f64 + 0.5;
                let dst = &mut row[left..right];
                if let Some(columns) = &columns {
                    let v = d * y + f;
                    if (0.0..h as f64).contains(&v) {
                        let source = &self.layer.data[v as usize * w..][..w];
                        for (out, &x) in dst.iter_mut().zip(columns) {
                            if let Some(&pixel) = source.get(x) {
                                *out = convert(pixel);
                            }
                        }
                    }
                } else {
                    for (x, out) in (left..right).zip(dst) {
                        if let Some(pixel) = self.layer.at(self.inverse.map([x as f64 + 0.5, y])) {
                            *out = convert(pixel);
                        }
                    }
                }
            }
        });
    }
}
#[test]
fn mask_rows_match_the_layer_for_reflections_clips_and_rotation() {
    let (w, h) = (400, 400);
    for inverse in [
        Matrix([0.75, 0., 0., -0.5, -12.75, 180.25]),
        Matrix([-0.5, 0., 0., 0.9, 180.25, -33.]),
        Matrix([0., -0.5, 0.6, 0., -3.25, 173.]),
    ] {
        let group = Group {
            layer: Arc::new(Layer {
                size: [171, 151],
                data: Arc::new((0..171 * 151).map(|i| [0, 0, 0, i as u8]).collect()),
            }),
            inverse,
            bounds: [20, 33, 387, 391],
        };
        let mut mask = vec![47; w * h];
        group.write_mask(&mut mask, w, 4, |p| p[3]);
        for (i, &v) in mask.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let pixel = ((20..387).contains(&x) && (33..391).contains(&y))
                .then(|| inverse.map([x as f64 + 0.5, y as f64 + 0.5]))
                .and_then(|p| group.layer.at(p));
            assert_eq!(v, pixel.map_or(47, |p| p[3]));
        }
    }
}

/// Cuadrícula de una capa y su paso desde las coordenadas del grupo.
struct Grid {
    matrix: Matrix,
    size: [usize; 2],
    samples: usize,
    /// Caja que no coincide con los bordes de la capa.
    bbox: Option<[f64; 4]>,
}
pub(super) struct Layer {
    pub(super) size: [usize; 2],
    pub(super) data: Pixels,
}
/// Lado de una textura, con cuatro pasos por octava. Las copias de un grupo a
/// escalas parecidas comparten así la suya.
pub(super) fn ladder(n: f64, limit: f64) -> usize {
    let n = (n - 1e-6).ceil().clamp(32., limit) as usize;
    n.next_multiple_of(n.next_power_of_two() / 8)
}
impl Layer {
    pub(super) fn at(&self, [x, y]: Point) -> Option<[u8; 4]> {
        let [w, h] = self.size;
        if !(0.0..w as f64).contains(&x) || !(0.0..h as f64).contains(&y) {
            return None;
        }
        Some(self.data[y as usize * w + x as usize])
    }
    /// Color medio de la capa.
    fn mean(&self) -> [u8; 4] {
        Mean::of(self.data.iter().copied(), self.data.len() as u32)
    }
}
/// Mayor lado de una capa con cuadrícula propia.
const MAX_LAYER: f64 = 2048.;
#[derive(Default)]
pub(super) struct Layers {
    black: OnceLock<Option<Box<[[u8; 3]; 256]>>>,
    cache: Vec<(Id, State, Arc<Layer>)>,
    /// Mallas recientes, de la más antigua a la última.
    shadings: Vec<Shading>,
    retained: Vec<super::super::budget::Reservation>,
    cost: usize,
    pub(super) live: usize,
    pub(super) placements: std::collections::HashMap<Id, super::assembly::Placements>,
    /// Dónde se dibujó cada grupo la primera vez que hizo falta.
    placed: std::collections::HashMap<Id, (Matrix, [usize; 4])>,
    /// Patrones que no son una rejilla de rectángulos. Solo depende de su contenido.
    pub(super) irregular: std::collections::HashMap<Id, Option<(Id, u64)>>,
    // Hijo y número mínimo de visitas cuando todas las celdas superiores
    // son repeticiones idénticas. Solo cuenta las llamadas que llegan a cells.
    copies: Option<(Id, u64)>,
    mixing: super::mixing::Mixing,
}
impl Layers {
    pub(super) fn find(&self, id: Id, state: &State, size: [usize; 2]) -> Option<Arc<Layer>> {
        let same = |(key, s, layer): &&(Id, State, Arc<Layer>)| {
            *key == id && layer.size == size && s == state
        };
        self.cache.iter().find(same).map(|entry| entry.2.clone())
    }
    /// Conserva una capa mientras quepa en la caché.
    pub(super) fn keep(
        &mut self,
        id: Id,
        state: State,
        layer: Arc<Layer>,
        charge: Option<super::super::budget::Reservation>,
        limit: usize,
    ) {
        let cost = layer.data.len() * 4;
        if self.cost + cost <= limit && self.cache.len() < 512 {
            self.cache.push((id, state, layer));
            self.cost += cost;
            if let Some(mut hold) = charge {
                hold.reduce(cost);
                self.retained.push(hold);
            }
        }
    }
}
/// Si dos matrices solo se diferencian en el redondeo del camino por el que se
/// compusieron.
fn close(Matrix(a): Matrix, Matrix(b): Matrix) -> bool {
    let near = |i: usize, j: usize| {
        let size = a[i].abs().max(a[j].abs());
        [i, j].iter().all(|&k| (a[k] - b[k]).abs() <= size * 1e-14)
    };
    // La traslación arrastra también el tamaño de la superficie.
    near(0, 2) && near(1, 3) && [4, 5].iter().all(|&k| (a[k] - b[k]).abs() <= 1e-9)
}
/// Mallas que se conservan. Una misma puede hacer de fondo y de máscara, con
/// otras en medio.
const SHADINGS: usize = 4;
// Superficie anterior al recorte y a la composición. Dos usos del mismo
// sombreado pueden tener máscaras y modos de mezcla diferentes.
struct Shading {
    id: Id,
    matrix: Matrix,
    size: (usize, usize),
    pixels: Pixels,
    _charge: Option<super::super::budget::Reservation>,
}
impl Draw<'_> {
    /// Espacio de color del sombreado. `None` si es de dispositivo.
    pub(super) fn shading_space(&mut self, dict: &Dict) -> Result<Option<color::Space>> {
        let space = dict.req("ColorSpace")?;
        Ok(color::load(self.doc, space, self.stats, &mut self.last_profile)?.0)
    }
    pub(super) fn shading(
        &mut self,
        value: &Value,
        space: Option<&color::Space>,
        matrix: Matrix,
        bounds: [usize; 4],
    ) -> Result<Pixels> {
        let size = self.canvas.dimensions();
        let id = value.id().ok();
        let same = |s: &&Shading| Some(s.id) == id && close(s.matrix, matrix) && s.size == size;
        if let Some(last) = self.layers.shadings.iter().find(same) {
            self.stats.layer_hits += 1;
            return Ok(last.pixels.clone());
        }
        let surface = super::super::shade::raster(
            self.doc,
            value,
            space,
            (matrix, bounds),
            self.stats,
            self.cancelled.as_ref(),
            self.memory,
        )?;
        let pixels = surface.pixels;
        // Sólo las mallas amortizan la retención del búfer. Los degradados
        // y funciones se consumen directamente al pintar.
        let cost = pixels.len() * 4;
        if surface.mesh && self.layers.shadings.len() == SHADINGS {
            let old = self.layers.shadings.remove(0);
            self.layers.cost -= old.pixels.len() * 4;
        }
        if surface.mesh
            && let Some(id) = id
            && cost
                <= self
                    .doc
                    .options()
                    .cache_bytes
                    .saturating_sub(self.layers.cost)
        {
            // La caché es prescindible si otras vistas necesitan el espacio.
            if let Ok(charge) = self.doc.reserve(cost) {
                self.layers.cost += cost;
                self.layers.shadings.push(Shading {
                    id,
                    matrix,
                    size,
                    pixels: pixels.clone(),
                    _charge: charge,
                });
            }
        }
        Ok(pixels)
    }
}
pub(super) fn blend(name: &[u8]) -> Result<Blend> {
    use Blend::*;
    Ok(match name {
        b"Normal" | b"Compatible" => Normal,
        b"Multiply" => Multiply,
        b"Screen" => Screen,
        b"Difference" => Difference,
        b"Luminosity" => Luminosity,
        b"Hue" => Hue,
        b"Saturation" => Saturation,
        b"Color" => Color,
        b"Exclusion" => Exclusion,
        b"Darken" => Darken,
        b"Lighten" => Lighten,
        b"Overlay" => Overlay,
        b"HardLight" => HardLight,
        b"SoftLight" => SoftLight,
        b"ColorDodge" => ColorDodge,
        b"ColorBurn" => ColorBurn,
        _ => return Err(Error::Unsupported("modo de fusión")),
    })
}
/// Modo de `BM`. De una lista vale el primero que se conoce.
pub(super) fn blending(v: &Value) -> Result<Blend> {
    let Value::Array(a) = v else {
        return blend(v.name()?);
    };
    let known = a.iter().find_map(|n| blend(n.name().ok()?).ok());
    Ok(known.unwrap_or(Blend::Normal))
}
/// El grupo de la página está aislado (ISO 32000-2, 11.4.7). Solo estos modos
/// dan lo mismo sobre papel blanco que sin fondo.
fn over_paper(blend: Blend) -> bool {
    matches!(blend, Blend::Normal | Blend::Multiply | Blend::Darken)
}
/// Si los recursos de la página anuncian otro modo. Así no se empieza a dibujar
/// sobre papel para repetirla después.
pub(in crate::native) fn announces_blending(doc: &Document, resources: &Dict) -> bool {
    let own = |v: &Value| -> Result<bool> {
        let state = doc.resolve(v)?;
        let Some(mode) = state.dict()?.opt("BM") else {
            return Ok(false);
        };
        Ok(!over_paper(blending(&doc.resolve(mode)?)?))
    };
    let states = resources.opt("ExtGState").and_then(|v| doc.resolve(v).ok());
    states.is_some_and(|v| match v.dict() {
        Ok(states) => states
            .iter()
            .take(256)
            .any(|(_, v)| own(v).unwrap_or(false)),
        Err(_) => false,
    })
}
impl Draw<'_> {
    /// Si el estado gráfico instala una máscara, que dibuja un grupo entero.
    /// Los demás solo cambian parámetros.
    pub(super) fn masks(&self, resources: &Dict, args: &[Value]) -> bool {
        let mask = || {
            let states = self.doc.resolve(resources.opt("ExtGState")?).ok()?;
            let state = states.dict().ok()?.get(args.first()?.name().ok()?)?;
            let state = self.doc.resolve(state).ok()?;
            let mask = self.doc.resolve(state.dict().ok()?.opt("SMask")?).ok()?;
            Some(mask.name().is_err())
        };
        mask().unwrap_or(false)
    }
    pub(super) fn external(&mut self, resources: &Dict, name: &[u8]) -> Result<()> {
        let dict = self.memory.resolve(self.doc, resources.req("ExtGState")?)?;
        let g = dict.dict()?.get(name).ok_or(Error::Pdf("ExtGState"))?;
        let g = self.memory.resolve(self.doc, g)?;
        self.parameters(g.dict()?, resources)
    }
    /// Aplica un diccionario de parámetros al estado gráfico.
    fn parameters(&mut self, g: &Dict, resources: &Dict) -> Result<()> {
        for (key, source) in g {
            let done = self.parameter(g, key, source, resources);
            if done.is_err() {
                self.forgive(done)?;
            }
        }
        Ok(())
    }
    fn parameter(&mut self, g: &Dict, k: &[u8], source: &Value, resources: &Dict) -> Result<()> {
        let v = self.doc.resolve(source)?;
        match k {
            b"RI" => self.state.set_intent(v.name()?)?,
            k if inert(k) => {}
            b"TR" | b"TR2" if self.state.colorless => {}
            #[cfg(feature = "fonts")]
            b"Font" => self.external_font(&v)?,
            // El valor inicial es true. Dentro de BT y ET no se modifica.
            #[cfg(feature = "fonts")]
            b"TK" if !self.state.text.open => self.state.text.separate = v == Value::Bool(false),
            // TR2 prevalece cuando aparecen las dos.
            b"TR" if g.opt("TR2").is_some() => {}
            b"TR" | b"TR2" => self.state.composite.transfer = self.transfer(source)?,
            b"AIS" => self.state.composite.alpha_is_shape = v == Value::Bool(true),
            b"CA" => self.state.stroke_opacity = v.number()?.clamp(0., 1.) as f32,
            b"ca" => self.state.composite.opacity = v.number()?.clamp(0., 1.) as f32,
            b"LW" => self.line_width(v.number()?),
            b"ML" => self.state.miter = v.number()?,
            b"LC" => self.state.cap = v.uint()?.try_into().map_err(|_| Error::Pdf("LC"))?,
            b"LJ" => self.state.join = v.uint()?.try_into().map_err(|_| Error::Pdf("LJ"))?,
            b"D" => self.operator(b"d", v.array()?, resources)?,
            b"BM" => {
                self.state.composite.blend = blending(&v)?;
                // Sobre una página ya cubierta de tinta da igual aislarla.
                if self.paper && !self.canvas.is_solid() && !over_paper(self.state.composite.blend)
                {
                    self.memory.ask_isolation();
                    return Err(Error::Cancelled);
                }
            }
            b"SMask" if v.name().ok() == Some(b"None") => self.state.composite.mask = None,
            b"SMask" => {
                let mask = v.dict()?;
                let lum = match mask.req("S")?.name()? {
                    b"Luminosity" => true,
                    b"Alpha" => false,
                    _ => return Err(Error::Unsupported("tipo de máscara")),
                };
                let id = mask.req("G")?.id()?;
                let obj = self.doc.object(id)?;
                let dict = obj.value.dict()?;
                let group = self.doc.resolve(dict.req("Group")?)?;
                let group = group.dict()?;
                if group.req("S")?.name()? != b"Transparency" {
                    return Err(Error::Unsupported("tipo de grupo de máscara"));
                }
                let luminance = |[r, g, b]: [f32; 3]| 0.3 * r + 0.59 * g + 0.11 * b;
                // El fondo va en el espacio del grupo (tabla 142). Si este
                // no lo indica, lo dice el número de componentes.
                let backdrop = if lum && let Some(bc) = mask.opt("BC") {
                    let bc = self.doc.resolve(bc)?;
                    let values = bc.array()?;
                    let space = match group.opt("CS") {
                        // Un gris único sobre RGB equivale a repetirlo
                        // en los tres componentes de la luminosidad.
                        Some(v)
                            if values.len() == 1
                                && self.doc.preview()
                                && self.doc.resolve(v)?.name().ok() == Some(b"DeviceRGB") =>
                        {
                            None
                        }
                        Some(v) if color::count(self.doc, v)? != values.len() => {
                            return Err(Error::Pdf("fondo de máscara"));
                        }
                        Some(v) => color::load(self.doc, v, self.stats, &mut self.last_profile)?.0,
                        None => None,
                    };
                    let limit = self.doc.options().calculations;
                    luminance(color::paint(&space, values, self.stats, limit)?)
                } else {
                    0.
                };
                let transfer = match mask.opt("TR") {
                    Some(tr) => self.curve(tr)?,
                    None => std::array::from_fn(|i| i as u8),
                };
                // La máscara contiene valores, no colores de salida.
                let output = self.state.composite.transfer.take();
                if self.memory.is_broken(id) && self.tolerant() {
                    self.state.composite.transfer = output;
                    return Err(Error::Pdf("máscara"));
                }
                let mut group = Ok(None);
                self.once(Some(id), |draw| {
                    group = Ok(draw.group(id, dict, resources, true)?);
                    Ok(())
                })
                .unwrap_or_else(|e| group = Err(e));
                self.state.composite.transfer = output;
                let group = group?;
                // Fuera del grupo la máscara vale lo que su fondo.
                let (w, h) = self.canvas.dimensions();
                let mut buffer = vec![transfer[usize::from(byte(backdrop))]; w * h];
                if let Some(group) = group {
                    group.write_mask(&mut buffer, w, self.canvas.workers(), |[r, g, b, a]| {
                        let level = if lum {
                            let color = luminance([r, g, b].map(f32::from));
                            byte(backdrop + (color - backdrop) * f32::from(a) / 255.)
                        } else {
                            a
                        };
                        transfer[usize::from(level)]
                    });
                }
                self.state.composite.mask = Some(Arc::new(buffer))
            }
            b"OP" | b"op" => {
                let Value::Bool(enabled) = v else {
                    return Err(Error::Pdf("sobreimpresión"));
                };
                if k == b"OP" {
                    self.state.overprint.stroke = enabled;
                }
                if k == b"op" || g.opt("op").is_none() {
                    self.state.overprint.fill = enabled;
                }
            }
            b"OPM" => self.state.overprint.mode_one = v.number()? == 1.,
            // Una clave de una versión posterior o privada no impide dibujar
            // el resto de la página (ISO 32000-2, anexo I).
            _ => {}
        }
        Ok(())
    }
    #[cfg(feature = "fonts")]
    fn external_font(&mut self, v: &Value) -> Result<()> {
        let [font, size] = v.array()? else {
            return Err(Error::Pdf("Font"));
        };
        let name = Value::Name(b"F".to_vec());
        let fonts = Dict::from([(b"F".to_vec(), font.clone())]);
        let res = Dict::from([(b"Font".to_vec(), Value::Dict(fonts))]);
        self.operator(b"Tf", &[name, self.doc.resolve(size)?], &res)
    }
    // El texto extraído necesita la fuente, pero no los efectos de la pintura.
    #[cfg(feature = "fonts")]
    pub(super) fn extracted_state(&mut self, resources: &Dict, name: &[u8]) -> Result<()> {
        let Some(states) = resources.opt("ExtGState") else {
            return Ok(());
        };
        let states = self.doc.resolve(states)?;
        let Some(state) = states.dict()?.get(name) else {
            return Ok(());
        };
        if let Some(font) = self.doc.resolve(state)?.dict()?.opt("Font") {
            self.external_font(&self.doc.resolve(font)?)?
        }
        Ok(())
    }
    fn curve(&mut self, source: &Value) -> Result<[u8; 256]> {
        let mut table = std::array::from_fn(|i| i as u8);
        if let Ok(b"Identity" | b"Default") = self.doc.resolve(source)?.name() {
            return Ok(table);
        }
        let f = super::super::color::function::Function::load(self.doc, source, 1, 1, self.stats)?;
        self.stats.calculations = self
            .stats
            .calculations
            .saturating_add(256u64.saturating_mul(f.cost() as u64));
        if self.stats.calculations > self.doc.options().calculations {
            return Err(Error::Limit("función de transferencia"));
        }
        for (i, dst) in table.iter_mut().enumerate() {
            *dst = f.sample([i as f64 / 255., 0.])?[0];
        }
        Ok(table)
    }
    // Con cuatro funciones, un dispositivo RGB usa las tres primeras.
    fn transfer(&mut self, source: &Value) -> Result<Option<Arc<[[u8; 256]; 3]>>> {
        let curves = match self.doc.resolve(source)? {
            Value::Array(a) => match a.as_slice() {
                [r, g, b, _] => [self.curve(r)?, self.curve(g)?, self.curve(b)?],
                _ => return Err(Error::Pdf("función de transferencia")),
            },
            _ => [self.curve(source)?; 3],
        };
        let identity = |c: &[u8; 256]| c.iter().enumerate().all(|(i, &v)| i == usize::from(v));
        Ok((!curves.iter().all(identity)).then(|| Arc::new(curves)))
    }
    pub(super) fn draw_group(&mut self, id: Id, d: &Dict, res: &Dict) -> Result<bool> {
        let group = self.doc.resolve(d.req("Group")?)?;
        let g = group.dict()?;
        if g.req("S")?.name()? != b"Transparency" {
            return Err(Error::Unsupported("tipo de grupo"));
        }
        let knockout = g.opt("K") == Some(&Value::Bool(true));
        let isolated = g.opt("I") == Some(&Value::Bool(true));
        // La opacidad exterior se aplica una sola vez al resultado del
        // grupo. Con calado, incluso una forma sin tinta puede borrar el fondo.
        if self.state.composite.opacity == 0.
            && !self.state.composite.knockout
            && !self.extracting()
            && self.recorded.is_none()
            && self.doc.preview()
        {
            return Ok(true);
        }
        // Con composición normal y opaca, un grupo no aislado sin calado
        // puede dibujarse directamente sobre el fondo del formulario padre.
        if !isolated
            && g.opt("CS").is_none()
            && !knockout
            && self.state.composite == Composite::default()
            && self.state.stroke_opacity == 1.
        {
            return Ok(false);
        }
        // Un grupo RGB en modo Normal se puede componer en el propio destino
        // si ninguno de sus recursos observa el fondo. No deducirlo de recursos
        // heredados, que pueden ser distintos en cada invocación.
        if !knockout
            && self.state.composite == Composite::default()
            && self.state.stroke_opacity == 1.
            && !self.state.overprint.active()
            && self.state.pattern.is_none()
            && self.state.stroke_pattern.is_none()
            && self.pattern_depth == 0
            && self.plate.is_none()
            && self.recorded.is_none()
            && self.active.len() < 32
            && g.opt("CS")
                .is_none_or(|space| space.name().ok() == Some(b"DeviceRGB"))
            && let Some(local) = d.opt("Resources")
            && let Ok(local) = self.memory.resolve(self.doc, local)
            && let Ok(resources) = local.dict()
            && !self
                .layers
                .mixing
                .inside(self.doc, id, resources, self.state.overprint)
        {
            return Ok(false);
        }
        if isolated && !knockout {
            let mut matrix = self.state.matrix;
            if let Some(m) = d.opt("Matrix") {
                matrix = matrix.concat(Matrix(m.numbers()?))
            }
            let bounds = self.reach(matrix, d.req("BBox")?.rectangle()?);
            if let Some(pixels) = self.assembled(id, d, matrix, bounds)? {
                let _stage = stage(Stage::Compose);
                self.canvas.place(bounds, &pixels);
                return Ok(true);
            }
        }
        let mut matrix = self.state.matrix;
        if let Some(m) = d.opt("Matrix") {
            matrix = matrix.concat(Matrix(m.numbers()?))
        }
        let bbox = d.req("BBox")?.rectangle()?;
        if let Some(window) = self.on_page(id, matrix, bbox) {
            for tile in self.strips(window) {
                let grid = self.exact(matrix, bbox, tile);
                let (layer, _) = self.layer_on(id, d, grid, Some(res), Some(matrix))?;
                self.group_paint()?;
                let _stage = stage(Stage::Compose);
                self.canvas.place(tile, &layer.data);
            }
            return Ok(true);
        }
        let Group {
            layer,
            inverse: inv,
            bounds,
        } = match self.group(id, d, res, false)? {
            Some(group) => group,
            None => return Ok(true),
        };
        self.group_paint()?;
        let _stage = stage(Stage::Compose);
        let [w, h] = layer.size;
        let index = |n: usize| move |v: f64| (0.0..n as f64).contains(&v).then_some(v as usize);
        if inv.0[1] != 0. && inv.0[0] != 0. || inv.0[2] != 0. && inv.0[3] != 0. {
            self.canvas.shade_region(
                bounds,
                |y| y,
                |&y, x| {
                    let p = inv.map([x, y]);
                    index(w)(p[0])?;
                    index(h)(p[1])?;
                    Some(images::bilinear(&layer.data, layer.size, p))
                },
            );
        } else {
            self.canvas
                .shade_nearest(bounds, inv, (&layer.data, w), index(w), index(h));
        }
        Ok(true)
    }
    /// Los objetos del grupo ya han aplicado la transferencia.
    fn group_paint(&mut self) -> Result<()> {
        if self.state.composite.transfer.is_some() {
            self.canvas.set_composite(Composite {
                transfer: None,
                ..self.state.composite.clone()
            })?
        }
        Ok(())
    }
    /// Píxeles de la superficie que ocupa un grupo si conviene dibujarlo en
    /// ellos, sin volver a muestrearlo. Uno pequeño o repetido en otros sitios
    /// se dibuja una sola vez en su propia cuadrícula.
    fn on_page(&mut self, id: Id, matrix: Matrix, bbox: [f64; 4]) -> Option<[usize; 4]> {
        const LARGE: usize = 1 << 12;
        let [u, v, i, j, ..] = matrix.0;
        let [x, y, a, b] = bbox;
        let long = (u.hypot(v) * (a - x)).max(i.hypot(j) * (b - y)) > MAX_LAYER;
        if self.pattern_depth > 0 || a <= x || b <= y || u * j == v * i {
            return None;
        }
        let [l, t, r, k] = self.reach(matrix, bbox);
        // Lo que tapa el recorte no hace falta.
        let [left, top, right, bottom] = self.canvas.clip_bounds().unwrap_or_default();
        let window = [l.max(left), t.max(top), r.min(right), k.min(bottom)];
        let [l, t, r, k] = window;
        if l >= r || t >= k {
            return Some([0; 4]);
        }
        if long {
            return Some(window);
        }
        if (r - l) * (k - t) < LARGE {
            return None;
        }
        let place = (matrix, window);
        (*self.layers.placed.entry(id).or_insert(place) == place).then_some(window)
    }
    /// Franjas en que se reparte un grupo que no cabe entero. Se deja la mitad
    /// de la memoria para los que contenga.
    fn strips(&self, [l, t, r, b]: [usize; 4]) -> Vec<[usize; 4]> {
        let samples = self.layer_samples([r - l, b - t]);
        let spare = self.doc.options().surface_bytes;
        let spare = spare.saturating_sub(self.layers.live) / 2;
        let rows = spare / ((r - l) * 4 * (samples + 2)).max(1);
        let rows = rows.max(32);
        let tops = (t..b).step_by(rows);
        tops.map(|top| [l, top, r, b.min(top + rows)]).collect()
    }
    /// Cuadrícula de una capa que coincide con los píxeles de `window`.
    fn exact(&self, matrix: Matrix, bbox: [f64; 4], [l, t, r, b]: [usize; 4]) -> Grid {
        let size = [r - l, b - t];
        Grid {
            matrix: Matrix([1., 0., 0., 1., -(l as f64), -(t as f64)]).concat(matrix),
            size,
            samples: self.layer_samples(size),
            bbox: Some(bbox),
        }
    }
    /// Subfilas de una capa. Los patrones anidados se promedian enteros a partir
    /// del tercer nivel, y una celda grande ya tiene resolución de sobra.
    fn layer_samples(&self, [w, h]: [usize; 2]) -> usize {
        const FINE: usize = 1 << 18;
        match self.pattern_depth {
            0 => self.doc.options().samples.clamp(1, 4),
            1 | 2 if w * h <= FINE => self.doc.options().samples.clamp(1, 4),
            _ => 1,
        }
    }
    /// Píxeles que puede tocar una caja. Uno adicional por lado cubre el
    /// redondeo del muestreo inverso en los bordes.
    fn reach(&self, matrix: Matrix, bbox: [f64; 4]) -> [usize; 4] {
        let (w, h) = self.canvas.dimensions();
        let [l, t, r, b] = crate::native::interactive::bounds(matrix, bbox);
        if ![l, t, r, b].iter().all(|v| v.is_finite()) {
            return [0, 0, w, h];
        }
        [
            ((l - 1.) as usize).min(w),
            ((t - 1.) as usize).min(h),
            ((r + 1.).ceil() as usize).min(w),
            ((b + 1.).ceil() as usize).min(h),
        ]
    }
    /// Capa de un grupo, o nada si queda fuera de la superficie.
    fn group(&mut self, id: Id, d: &Dict, res: &Dict, mask: bool) -> Result<Option<Group>> {
        let mut matrix = self.state.matrix;
        if let Some(m) = d.opt("Matrix") {
            matrix = matrix.concat(Matrix(m.numbers()?))
        }
        let [mut x, mut y, mut a, mut b] = d.req("BBox")?.rectangle()?;
        let [u, v, i, j, ..] = matrix.0;
        let Some(inv) = matrix.inverse() else {
            return Ok(None);
        };
        let side = |n: f64| -> usize {
            // No sumar otro píxel por el redondeo de una medida entera.
            ((n - 1e-6).ceil() as usize)
                .clamp(32, MAX_LAYER as usize)
                .next_multiple_of(16)
        };
        // Una caja que no cabe en la capa perdería resolución. Basta con la
        // parte que se ve, con un margen para el muestreo de los bordes. El
        // lado de la ventana es el de la capa, para que casen sus píxeles.
        if u.hypot(v) * (a - x) > MAX_LAYER || i.hypot(j) * (b - y) > MAX_LAYER {
            let (w, h) = self.canvas.dimensions();
            // Una máscara así se dibuja en los píxeles de la superficie si cabe.
            let [l, t, r, k] = self.reach(matrix, [x, y, a, b]);
            let limit = self.doc.options().surface_bytes;
            let spare = limit.saturating_sub(self.layers.live) / (4 * (r - l) * (k - t)).max(1);
            if l < r && t < k && spare >= 2 {
                let window = [l, t, r, k];
                let mut grid = self.exact(matrix, [x, y, a, b], window);
                grid.samples = match grid.samples.min(spare - 1) {
                    3 => 2,
                    n => n,
                };
                let (layer, _) = self.layer_on(id, d, grid, Some(res), None)?;
                return Ok(Some(Group {
                    layer,
                    inverse: Matrix([1., 0., 0., 1., -(l as f64), -(t as f64)]),
                    bounds: window,
                }));
            }
            let far = |n: usize| side(n as f64 + 4.) as f64 - 2.;
            let window = [-2., -2., far(w), far(h)];
            let [l, t, r, k] = crate::native::interactive::bounds(inv, window);
            [x, y, a, b] = [x.max(l), y.max(t), a.min(r), b.min(k)];
        }
        if a <= x || b <= y {
            return Ok(None);
        }
        // Una máscara alineada con los píxeles no necesita ampliar y
        // volver a muestrear su superficie. La cuadrícula exacta también
        // permite compartir el sombreado que originó la máscara.
        let aligned = mask
            && v == 0.
            && i == 0.
            && [matrix.map([x, y]), matrix.map([a, b])]
                .into_iter()
                .flatten()
                .all(|v| v.fract() == 0.);
        let dim = |n: f64| {
            if aligned && (32.0..=MAX_LAYER).contains(&n) && n.fract() == 0. {
                n as usize
            } else {
                side(n)
            }
        };
        let mut size = [dim(u.hypot(v) * (a - x)), dim(i.hypot(j) * (b - y))];
        // Un grupo oblicuo se vuelve a muestrear al componerlo. Ampliar en
        // pasos acotados solo si cabe incluso con el fondo del grupo padre.
        if !mask && ((u != 0. && v != 0.) || (i != 0. && j != 0.)) {
            let opts = self.doc.options();
            let [w, h] = size.map(|n| n.next_multiple_of(64));
            let samples = self.layer_samples([w, h]);
            if w * h * 4 * (samples + 2) <= opts.surface_bytes.saturating_sub(self.layers.live) {
                size = [w, h];
            }
        }
        let parent = (!mask).then_some(matrix);
        let (layer, local) = self.layer(id, d, ([x, y, a, b], size), Some(res), parent)?;
        // Usar la matriz original, incluso en teselas rotadas.
        let bounds = self.reach(matrix, [x, y, a, b]);
        Ok(Some(Group {
            layer,
            inverse: local.concat(inv),
            bounds,
        }))
    }
    pub(super) fn layer(
        &mut self,
        id: Id,
        d: &Dict,
        ([x, y, a, b], size): ([f64; 4], [usize; 2]),
        inherited: Option<&Dict>,
        parent: Option<Matrix>,
    ) -> Result<(Arc<Layer>, Matrix)> {
        let sx = size[0] as f64 / (a - x);
        let sy = size[1] as f64 / (b - y);
        let grid = Grid {
            matrix: Matrix([sx, 0., 0., -sy, -x * sx, b * sy]),
            size,
            samples: self.layer_samples(size),
            bbox: None,
        };
        self.layer_on(id, d, grid, inherited, parent)
    }
    fn layer_on(
        &mut self,
        id: Id,
        d: &Dict,
        grid: Grid,
        inherited: Option<&Dict>,
        mut parent: Option<Matrix>,
    ) -> Result<(Arc<Layer>, Matrix)> {
        let Grid {
            matrix,
            size,
            samples,
            bbox,
        } = grid;
        let [w, h] = size;
        let mut state = self.state.clone();
        state.composite = Composite {
            gray: self.state.composite.gray,
            alpha_is_shape: self.state.composite.alpha_is_shape,
            // Una celda de patrón la aplica al pintarse sobre la página.
            transfer: self
                .state
                .composite
                .transfer
                .clone()
                .filter(|_| d.opt("Group").is_some()),
            ..Default::default()
        };
        let place = parent.and_then(|m| m.inverse());
        if let Some(group) = d.opt("Group") {
            let g = self.doc.resolve(group)?;
            let g = g.dict()?;
            if let Some(space) = g.opt("CS") {
                let space = self.doc.resolve(space)?;
                state.composite.gray = match &space {
                    Value::Array(values) => {
                        values.first().and_then(|v| v.name().ok()) == Some(b"CalGray")
                    }
                    _ => space.name()? == b"DeviceGray",
                };
            }
            state.composite.knockout = g.opt("K") == Some(&Value::Bool(true));
            if g.opt("I") == Some(&Value::Bool(true)) {
                parent = None;
            }
        }
        state.stroke_opacity = 1.;
        state.matrix = matrix;
        if d.opt("PatternType").is_some() {
            state.enter_cell();
        } else {
            // Un grupo hereda el patrón del objeto que lo pinta. Una máscara no.
            for slot in [&mut state.pattern, &mut state.stroke_pattern] {
                *slot = slot.take().zip(place).map(|(mut pattern, inverse)| {
                    pattern.base = matrix.concat(inverse).concat(pattern.base);
                    pattern
                });
            }
        }
        let local = d
            .opt("Resources")
            .map(|v| self.memory.resolve(self.doc, v))
            .transpose()?;
        let resources = match &local {
            Some(val) => val.dict()?,
            None => inherited.ok_or(Error::Pdf("recursos de capa"))?,
        };
        // Sin mezclas dentro, lo que haya debajo no cambia la capa y sirve
        // para otros usos. La que ocupa los píxeles de la página solo tiene uno.
        let backed = parent.is_some()
            && (self.plate.is_some()
                || local.is_none()
                || self
                    .layers
                    .mixing
                    .inside(self.doc, id, resources, state.overprint));
        if !backed && bbox.is_none() {
            parent = None;
        }
        if self.plate.is_none()
            && parent.is_none()
            && let Some(layer) = self.layers.find(id, &state, size)
        {
            self.stats.layer_hits += 1;
            return Ok((layer, matrix));
        }
        let opts = self.doc.options();
        let cost = w * h * 4;
        let need = cost * (samples + 1 + usize::from(backed));
        if self.layers.live + need > opts.surface_bytes {
            return Err(Error::Limit("capas"));
        }
        if self.active.len() >= 64 || !self.active.insert(id) {
            return Err(Error::Limit("recursión de capas"));
        }
        let charge = self.doc.reserve(need)?;
        self.layers.live += need;
        if let Some(to_parent) = parent.filter(|_| backed) {
            let _stage = stage(Stage::Compose);
            let inv = matrix.inverse().ok_or(Error::Pdf("matriz de capa"))?;
            state.composite.backdrop =
                Some(self.canvas.group_backdrop(w, h, to_parent.concat(inv))?);
        }
        // Lo que ocupan los grupos que la contienen no está disponible.
        let spare = opts.surface_bytes + need - self.layers.live;
        let mut canvas = Canvas::isolated(w, h, samples, spare)?;
        canvas.set_threads(self.stats.max_workers);
        if let Some([x, y, a, b]) = bbox {
            let mut border = centollo_raster::Path::default();
            border.rect(matrix, [x, y, a - x, b - y])?;
            canvas.clip(&border, false)?;
        }
        canvas.set_layer_frame();
        let covered = self.canvas.is_solid();
        let mut child = setup(
            self.doc,
            matrix,
            &mut canvas,
            self.cancelled,
            self.stats,
            self.memory,
        );
        child.state = state.clone();
        child.paper = self.paper && !covered && parent.is_some();
        child.plate = self.plate.as_ref().map(|p| p.child());
        child.pattern_depth = self.pattern_depth;
        child.page_objects = self.page_objects;
        std::mem::swap(&mut self.active, &mut child.active);
        std::mem::swap(&mut self.layers, &mut child.layers);
        #[cfg(feature = "fonts")]
        std::mem::swap(&mut self.fonts, &mut child.fonts);
        let drawn = child.execute(&[id], resources);
        if let (Some(parent), Some(layer)) = (&mut self.plate, &child.plate) {
            parent.include(layer);
        }
        #[cfg(feature = "fonts")]
        std::mem::swap(&mut self.fonts, &mut child.fonts);
        std::mem::swap(&mut self.active, &mut child.active);
        std::mem::swap(&mut self.layers, &mut child.layers);
        drop(child);
        self.active.remove(&id);
        self.layers.live -= need;
        drawn?;
        let compose = stage(Stage::Compose);
        let layer = Arc::new(Layer {
            size,
            data: Arc::new(canvas.rgba()),
        });
        compose.end();
        // Una misma forma puede heredar recursos distintos en cada invocación.
        if self.plate.is_none() && parent.is_none() && local.is_some() {
            self.layers
                .keep(id, state, layer.clone(), charge, opts.cache_bytes);
        }
        Ok((layer, matrix))
    }
}
impl State {
    fn enter_cell(&mut self) {
        self.colorless = self.pattern.as_ref().is_some_and(|p| p.stencil);
        if self.colorless {
            // Una celda sin color hereda la misma tinta para trazo y relleno.
            self.stroke = self.fill;
            self.stroke_space = None;
            self.fill_space = None;
        }
        self.pattern = None;
        self.stroke_pattern = None;
        self.width = 1.;
        self.dash.clear();
        self.phase = 0.;
        self.cap = 0;
        self.join = 0;
        self.miter = 10.;
        self.stroke_opacity = 1.;
    }
}
/// Producto de dos máscaras del mismo tamaño.
pub(super) fn product(a: &Mask, b: &Mask) -> Mask {
    let (Some(a), Some(b)) = (a, b) else {
        return a.clone().or_else(|| b.clone());
    };
    let both = a.iter().zip(b.iter());
    let both = both.map(|(&a, &b)| ((u16::from(a) * u16::from(b) + 127) / 255) as u8);
    Some(Arc::new(both.collect()))
}
type Mask = Option<Arc<Vec<u8>>>;

impl Draw<'_> {
    pub(super) fn pattern(&mut self, pattern: &patterns::Pattern, odd: bool) -> Result<()> {
        let base = std::mem::replace(&mut self.base, pattern.base);
        let clip = self.canvas.snapshot_clip();
        let depth = self.pattern_depth;
        let result = self.once(pattern.id(), |draw| draw.tiles(pattern, odd));
        if result.is_err() {
            self.canvas.restore_clip(clip)?;
            self.pattern_depth = depth;
        }
        self.base = base;
        result
    }
    fn tiles(&mut self, pattern: &patterns::Pattern, odd: bool) -> Result<()> {
        let _stage = stage(Stage::Pattern);
        let prior = self.canvas.save_clip();
        self.canvas.clip(&self.path, odd)?;
        let stencil = pattern.stencil;
        if !self.canvas.clip_is_empty()
            && (self.plate.is_some()
                || stencil
                || match pattern.id() {
                    Some(id) => !self.rectangular(id)?,
                    None => true,
                })
        {
            let value = pattern.value(self.doc)?;
            let d = value.dict()?;
            if self.doc.preview() && patterns::incomplete_tile(d) {
                // Sin tipo de pintura o paso no hay una malla que recorrer.
                self.canvas.restore_clip(prior)?;
                return Ok(());
            }
            if d.req("PatternType")?.uint()? == 2 {
                self.shading_pattern(d)?;
                self.canvas.restore_clip(prior)?;
                return Ok(());
            }
            let id = pattern.id().ok_or(Error::Pdf("patrón directo"))?;
            if d.req("PatternType")?.uint()? != 1
                || d.req("PaintType")?.uint()? != if stencil { 2 } else { 1 }
            {
                return Err(Error::Unsupported("tipo de patrón"));
            }
            let Some(lattice) = Lattice::read(d, self.base)? else {
                self.canvas.restore_clip(prior)?;
                return Ok(());
            };
            // Con mucho zoom, la ventana puede ocupar solo una fracción de la celda.
            // En ese caso interpretar únicamente las instancias que la tocan.
            let window = self.canvas.clip_bounds().unwrap_or_default();
            let mut span = lattice.reach(window);
            let alone = self.lone(&lattice, span)?;
            if let Some([ix, iy]) = alone {
                span = [ix, iy, ix, iy];
            }
            if self.plate.is_none()
                && (alone.is_some() || lattice.few(span))
                && self.state.composite == Composite::default()
            {
                self.cells(id, d, &lattice, span)?;
            } else {
                self.carpet(id, d, &lattice)?;
            }
        }
        self.canvas.restore_clip(prior)?;
        Ok(())
    }
    /// Pinta el trazado con un patrón de sombreado, que no tiene celdas.
    fn shading_pattern(&mut self, d: &Dict) -> Result<()> {
        if self.plate.is_some() {
            return Err(Error::Unsupported("patrón sombreado en plancha"));
        }
        let mat = d
            .opt("Matrix")
            .map(Value::numbers)
            .transpose()?
            .map_or(self.base, |a| self.base.concat(Matrix(a)));
        if let Some(own) = d.opt("ExtGState") {
            // El sombreado forma un grupo aislado. Su opacidad y su
            // máscara se suman a las del objeto pintado (11.6.7).
            let own = self.doc.resolve(own)?;
            let saved = self.state.clone();
            self.state.composite = Composite::default();
            self.state.matrix = mat;
            let result = self.parameters(own.dict()?, &Dict::new());
            let own = std::mem::replace(&mut self.state, saved).composite;
            result?;
            let mut composite = self.state.composite.clone();
            composite.opacity *= own.opacity;
            composite.mask = product(&composite.mask, &own.mask);
            composite.transfer = own.transfer.or(composite.transfer);
            self.canvas.set_composite(composite)?;
        }
        self.paint_shading(d.req("Shading")?, mat, true)?;
        self.canvas.set_composite(self.state.composite.clone())?;
        Ok(())
    }
    /// La copia de la celda que se ve, cuando en el recorte solo asoma una.
    /// Una celda que se ve una sola vez tampoco necesita una capa, que
    /// tendría varias muestras por píxel aunque asome solo una parte.
    fn lone(&mut self, lattice: &Lattice, [x0, y0, x1, y1]: [i64; 4]) -> Result<Option<[i64; 2]>> {
        const SMALL: f64 = 128. * 128.;
        let [pw, ph] = lattice.period;
        let mut seen = Vec::new();
        // Los índices de una celda subpíxel pueden saturar ambos extremos
        // de i64. Una resta con signo podría convertir la distancia en -1.
        if lattice.copies == [1; 2]
            && x1.abs_diff(x0) <= 2
            && y1.abs_diff(y0) <= 2
            && pw * ph >= SMALL
        {
            for (ix, iy) in (x0..=x1).flat_map(|ix| (y0..=y1).map(move |iy| (ix, iy))) {
                let prior = self.canvas.save_clip();
                let mut edge = Path::default();
                edge.rect(lattice.cell(ix, iy), lattice.frame())?;
                self.canvas.clip(&edge, false)?;
                if !self.canvas.clip_is_empty() {
                    seen.push([ix, iy]);
                }
                self.canvas.restore_clip(prior)?;
            }
        }
        Ok(match seen[..] {
            [only] => Some(only),
            _ => None,
        })
    }
    /// Interpreta sobre la página cada copia de la celda, de la primera a la
    /// última, recortada a su caja y desde el estado del objeto pintado.
    fn cells(
        &mut self,
        id: Id,
        d: &Dict,
        lattice: &Lattice,
        [x0, y0, x1, y1]: [i64; 4],
    ) -> Result<()> {
        let res = self.doc.resolve(d.req("Resources")?)?;
        let res = res.dict()?;
        if self.active.len() >= 64 || !self.active.insert(id) {
            return Err(Error::Limit("patrones"));
        }
        let parent = self.layers.copies;
        let count = parent
            .filter(|&(child, _)| child == id)
            .map_or(1, |(_, n)| n);
        self.layers.copies = self
            .layers
            .irregular
            .get(&id)
            .copied()
            .flatten()
            .map(|(child, n)| (child, count.saturating_mul(n)));
        let saved = self.state.clone();
        let base = self.base;
        let stack = std::mem::take(&mut self.stack);
        let path = std::mem::take(&mut self.path);
        let clip = self.clip.take();
        let bbox = lattice.frame();
        let paint = |draw: &mut Self| -> Result<()> {
            for ix in x0..=x1 {
                for iy in y0..=y1 {
                    let prev = draw.canvas.save_clip();
                    draw.state = saved.clone();
                    draw.base = lattice.cell(ix, iy);
                    draw.state.matrix = draw.base;
                    draw.state.enter_cell();
                    draw.path.rect(draw.base, bbox)?;
                    draw.canvas.clip(&draw.path, false)?;
                    draw.path.clear();
                    if !draw.canvas.clip_is_empty() {
                        // Una capa en caché o un recorte vacío no alcanzan
                        // este punto. Cada visita real al hijo requiere como
                        // mínimo un operador en el padre.
                        if count > draw.doc.options().operations {
                            return Err(Error::Limit("operaciones"));
                        }
                        draw.execute(&[id], res)?
                    }
                    draw.stack.clear();
                    draw.path.clear();
                    draw.canvas.restore_clip(prev)?
                }
            }
            Ok(())
        };
        let painted = paint(self);
        self.layers.copies = parent;
        self.state = saved;
        self.base = base;
        self.stack = stack;
        self.path = path;
        self.clip = clip;
        self.active.remove(&id);
        painted
    }
    /// Dibuja la celda en una capa. La cuadrícula de una celda oblicua no
    /// coincide con la de la página: se afina solo la exterior, dejando
    /// espacio a las hijas.
    fn cell_layer(
        &mut self,
        id: Id,
        d: &Dict,
        lattice: &Lattice,
        nested: bool,
    ) -> Result<(Arc<Layer>, Matrix)> {
        let [u, v, r, s, ..] = lattice.matrix.0;
        let mut size = lattice.grid(f64::from(TAPS));
        if !nested && (u * v != 0. || r * s != 0.) {
            let [w, h] = lattice.grid(6.);
            let available = self
                .doc
                .options()
                .surface_bytes
                .saturating_sub(self.layers.live);
            if w * h * 4 * (self.layer_samples([w, h]) + 2) <= available / 2 {
                size = [w, h];
            }
        }
        self.pattern_depth += 1;
        let (layer, local) = self.layer(id, d, (lattice.bbox, size), None, None)?;
        self.pattern_depth -= 1;
        Ok((layer, local))
    }
    /// Dibuja la celda en una capa y la reparte por el recorte.
    fn carpet(&mut self, id: Id, d: &Dict, lattice: &Lattice) -> Result<()> {
        let [x, y, a, b] = lattice.bbox;
        let [dx, dy] = lattice.step;
        let [pw, ph] = lattice.period;
        let (inv, copies) = (lattice.inverse, lattice.copies);
        let nested = self.pattern_depth > 0;
        let (layer, local) = self.cell_layer(id, d, lattice, nested)?;
        // En celdas anidadas de un solo muestreo, promediar evita
        // que el giro amplifique el aliasing de períodos muy cortos.
        if pw.max(ph) < if nested { 8. } else { 1. } {
            let mut avg = layer.mean();
            let cover = (a - x) * (b - y) / (dx * dy);
            avg[3] = (avg[3] as f64 * cover).round().min(255.) as u8;
            self.canvas.shade(|_| Some(avg))
        } else {
            if copies != [1, 1] {
                self.canvas.shade(|[px, py]| {
                    average(TAPS, px, |x0| {
                        let [u, v] = inv.map([x0, py]);
                        let p = [x + (u - x).rem_euclid(dx), y + (v - y).rem_euclid(dy)];
                        stacked(&layer, local, p, [dx, dy], copies)
                    })
                })
            } else {
                let cell = |[u, v]: Point| {
                    local.map([x + (u - x).rem_euclid(dx), y + (v - y).rem_euclid(dy)])
                };
                if inv.0[1] == 0. && inv.0[2] == 0. {
                    self.repeat(&layer, TAPS, |[px, py]| cell(inv.map([px, py])));
                } else if let Some(tiling) = {
                    // El giro cruza las muestras con los píxeles de la capa.
                    let taps = if nested { 2 * TAPS } else { 4 * TAPS };
                    let reach = 0.25 / self.canvas.samples() as f64;
                    let period = [dx * local.0[0], dy * local.0[3].abs()];
                    Tiling::new(&layer, local.concat(inv), period, (taps, reach))
                } {
                    let (w, h) = self.canvas.dimensions();
                    self.canvas.shade_spans(
                        [0, 0, w, h],
                        |y| Some(tiling.row(y)),
                        |row, x, dst| tiling.span(row, x, dst),
                    );
                } else {
                    self.canvas
                        .shade(|[px, py]| average(TAPS, px, |px| layer.at(cell(inv.map([px, py])))))
                }
            }
        }
        Ok(())
    }
}
/// Muestras por píxel con que se reparte la capa de una celda.
const TAPS: u32 = 4;
/// Malla de un patrón de celdas: la caja de la celda, el paso con que se
/// repite y su matriz, que parte del espacio del contenido que lo define.
struct Lattice {
    /// Caja de la celda, por sus dos esquinas.
    bbox: [f64; 4],
    step: [f64; 2],
    /// Copias que coinciden en un punto, por eje. Una celda mayor que el paso
    /// se solapa con las siguientes.
    copies: [i64; 2],
    matrix: Matrix,
    inverse: Matrix,
    /// Lo que mide un paso en píxeles, por eje.
    period: [f64; 2],
}
impl Lattice {
    /// Lee la malla del diccionario de la celda. Una caja vacía no tiene nada
    /// que repetir.
    fn read(d: &Dict, base: Matrix) -> Result<Option<Self>> {
        let [x, y, a, b] = d.req("BBox")?.rectangle()?;
        let (dx, dy) = (
            d.req("XStep")?.number()?.abs(),
            d.req("YStep")?.number()?.abs(),
        );
        if dx == 0. || dy == 0. {
            return Err(Error::Pdf("celda de patrón"));
        }
        if a <= x || b <= y {
            return Ok(None);
        }
        let copies = [(a - x) / dx, (b - y) / dy].map(|n| (n - 1e-9).ceil().max(1.));
        if copies[0] * copies[1] > 1024. {
            return Err(Error::Limit("celdas solapadas"));
        }
        let matrix = if let Some(v) = d.opt("Matrix") {
            base.concat(Matrix(v.numbers()?))
        } else {
            base
        };
        let inverse = matrix.inverse().ok_or(Error::Pdf("matriz de patrón"))?;
        let [u, v, r, s, ..] = matrix.0;
        Ok(Some(Self {
            bbox: [x, y, a, b],
            step: [dx, dy],
            copies: copies.map(|n| n as i64),
            matrix,
            inverse,
            period: [u.hypot(v) * dx, r.hypot(s) * dy],
        }))
    }
    /// Copias que tocan una ventana de píxeles: la primera y la última de cada
    /// eje, como [x0, y0, x1, y1]. Cuentan las anteriores que se solapan con
    /// la primera.
    fn reach(&self, window: [usize; 4]) -> [i64; 4] {
        let window = window.map(|v| v as f64);
        let corners = [[0, 1], [2, 1], [0, 3], [2, 3]];
        let corners = corners.map(|p| self.inverse.map(p.map(|k| window[k])));
        let bounds = |i: usize| {
            let low = corners.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
            let high = corners
                .iter()
                .map(|p| p[i])
                .fold(f64::NEG_INFINITY, f64::max);
            (
                (((low - self.bbox[i]) / self.step[i]).floor() as i64)
                    .saturating_sub(self.copies[i] - 1),
                ((high - self.bbox[i]) / self.step[i]).floor() as i64,
            )
        };
        let ((x0, x1), (y0, y1)) = (bounds(0), bounds(1));
        [x0, y0, x1, y1]
    }
    /// Si la celda es grande y de ella se ven pocas copias: entonces cada una
    /// se interpreta sobre la página.
    fn few(&self, [x0, y0, x1, y1]: [i64; 4]) -> bool {
        let [pw, ph] = self.period;
        pw.max(ph) > 640.
            && x1.abs_diff(x0) <= 3 * self.copies[0] as u64
            && y1.abs_diff(y0) <= 3 * self.copies[1] as u64
    }
    /// Matriz de la copia que ocupa ese lugar de la malla.
    fn cell(&self, ix: i64, iy: i64) -> Matrix {
        let [dx, dy] = self.step;
        self.matrix
            .concat(Matrix([1., 0., 0., 1., ix as f64 * dx, iy as f64 * dy]))
    }
    /// La caja de la celda, por su esquina, su ancho y su alto.
    fn frame(&self) -> [f64; 4] {
        let [x, y, a, b] = self.bbox;
        [x, y, a - x, b - y]
    }
    /// Tamaño de la capa de la celda con tantas muestras por píxel.
    fn grid(&self, scale: f64) -> [usize; 2] {
        let ([x, y, a, b], [dx, dy], [pw, ph]) = (self.bbox, self.step, self.period);
        [pw * (a - x) / dx, ph * (b - y) / dy]
            .map(|n| ((n * scale).round() as usize).clamp(64, 1600))
    }
}
impl Draw<'_> {
    /// Repite una celda sin girar. `cell` lleva cada punto de la superficie a la
    /// capa. La fila elegida no depende de X, ni la columna de Y: cada fila de la
    /// celda se promedia una vez, y sirve para todas sus copias.
    fn repeat(&mut self, layer: &Layer, taps: u32, cell: impl Fn(Point) -> Point + Sync) {
        let Some([left, top, right, bottom]) = self.canvas.clip_bounds() else {
            return;
        };
        let [w, h] = layer.size;
        let index = |v: f64, n: usize| (0.0..n as f64).contains(&v).then_some(v as usize);
        let columns: Vec<_> = (left..right)
            .flat_map(|x| (0..taps).map(move |i| x as f64 + (f64::from(i) + 0.5) / f64::from(taps)))
            .map(|x| index(cell([x, 0.])[0], w))
            .collect();
        let strip = |row: usize, line: &mut [[u8; 4]]| {
            let source = &layer.data[row * w..][..w];
            for (color, places) in line.iter_mut().zip(columns.chunks_exact(taps as usize)) {
                *color = Mean::of(places.iter().flatten().map(|&x| source[x]), taps);
            }
        };
        self.canvas.repeat_rows(
            [left, top, right, bottom],
            h,
            |y| index(cell([0., y])[1], h),
            strip,
        );
    }
}
/// Color de un punto donde coinciden varias copias de la celda.
fn stacked(
    layer: &Layer,
    local: Matrix,
    [x, y]: Point,
    [dx, dy]: Point,
    [columns, rows]: [i64; 2],
) -> Option<[u8; 4]> {
    let mut found: Option<[u8; 4]> = None;
    // Desplazar el punto de muestreo equivale a desplazar la celda
    // en sentido inverso. Conservar el orden de pintado directo.
    for i in (0..columns).rev() {
        for j in (0..rows).rev() {
            let p = local.map([x + i as f64 * dx, y + j as f64 * dy]);
            let Some(color) = layer.at(p).filter(|c| c[3] != 0) else {
                continue;
            };
            found = Some(match found {
                Some(base) if color[3] != 255 => {
                    let alpha = f32::from(color[3]) / 255.;
                    let keep = f32::from(base[3]) / 255. * (1. - alpha);
                    let total = alpha + keep;
                    std::array::from_fn(|k| match k {
                        3 => (total * 255.).round() as u8,
                        _ => ((f32::from(color[k]) * alpha + f32::from(base[k]) * keep) / total)
                            .round() as u8,
                    })
                }
                _ => color,
            });
        }
    }
    found
}
