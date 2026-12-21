use super::super::shade::Pixels;
use super::*;
use centollo_raster::{Blend, Composite, Point};
use std::sync::Arc;
// La salida RGB usa K = 1 como negro absoluto, independientemente de
// las otras planchas. No simular sobreimpresión de tintas parciales en RGB.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Overprint {
    stroke: bool,
    fill: bool,
    pub(super) fill_black: bool,
    pub(super) stroke_black: bool,
}
impl Overprint {
    pub(super) fn check_fill(self, pattern: bool) -> Result<()> {
        if self.fill && (pattern || !self.fill_black) {
            return Err(Error::Unsupported("sobreimpresión de relleno"));
        }
        Ok(())
    }
    pub(super) fn check_stroke(self) -> Result<()> {
        if self.stroke && !self.stroke_black {
            return Err(Error::Unsupported("sobreimpresión de trazo"));
        }
        Ok(())
    }
    pub(super) fn check_source(self) -> Result<()> {
        self.check_fill(true)
    }
}
pub(super) struct Layer {
    pub(super) size: [usize; 2],
    data: Pixels,
}
impl Layer {
    pub(super) fn at(&self, [x, y]: Point) -> Option<[u8; 4]> {
        let [w, h] = self.size;
        if !(0.0..w as f64).contains(&x) || !(0.0..h as f64).contains(&y) {
            return None;
        }
        Some(self.data[y as usize * w + x as usize])
    }
}
#[derive(Default)]
pub(super) struct Layers {
    cache: Vec<(Id, State, Arc<Layer>)>,
    shading: Option<Shading>,
    retained: Vec<super::super::budget::Reservation>,
    cost: usize,
    live: usize,
}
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
    pub(super) fn shading(&mut self, value: &Value, matrix: Matrix) -> Result<Pixels> {
        let size = self.canvas.dimensions();
        let id = value.id().ok();
        if let Some(last) = &self.layers.shading
            && Some(last.id) == id
            && last.matrix == matrix
            && last.size == size
        {
            self.stats.layer_hits += 1;
            return Ok(last.pixels.clone());
        }
        if let Some(last) = self.layers.shading.take() {
            self.layers.cost -= last.pixels.len() * 4;
        }
        let surface = super::super::shade::raster(
            self.doc,
            value,
            matrix,
            size,
            self.stats,
            self.cancelled.as_ref(),
        )?;
        let pixels = surface.pixels;
        // Sólo las mallas amortizan la retención del búfer. Los degradados
        // y funciones se consumen directamente al pintar.
        let cost = pixels.len() * 4;
        if surface.mesh
            && let Some(id) = id
            && cost
                <= self
                    .doc
                    .0
                    .options
                    .cache_bytes
                    .saturating_sub(self.layers.cost)
        {
            // La caché es prescindible si otras vistas necesitan el espacio.
            if let Ok(charge) = self.doc.reserve(cost) {
                self.layers.cost += cost;
                self.layers.shading = Some(Shading {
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
fn blend(name: &[u8]) -> Result<Blend> {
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
        _ => return Err(Error::Unsupported("modo de fusión")),
    })
}
impl Draw<'_> {
    pub(super) fn external(&mut self, resources: &Dict, name: &[u8]) -> Result<()> {
        let dict = self.doc.resolve(resources.req("ExtGState")?)?;
        let g = self
            .doc
            .resolve(dict.dict()?.get(name).ok_or(Error::Pdf("ExtGState"))?)?;
        for (k, v) in g.dict()? {
            let v = self.doc.resolve(v)?;
            match k.as_slice() {
                b"Type" | b"SA" | b"RI" | b"FL" | b"SM" => {}
                b"CA" => self.state.stroke_opacity = v.number()?.clamp(0., 1.) as f32,
                b"ca" => self.state.composite.opacity = v.number()?.clamp(0., 1.) as f32,
                b"LW" => self.state.width = v.number()?,
                b"ML" => self.state.miter = v.number()?,
                b"LC" => self.state.cap = v.uint()?.try_into().map_err(|_| Error::Pdf("LC"))?,
                b"LJ" => self.state.join = v.uint()?.try_into().map_err(|_| Error::Pdf("LJ"))?,
                b"D" => self.operator(b"d", v.array()?, resources)?,
                b"BM" => {
                    self.state.composite.blend = if let Value::Array(a) = v {
                        a.iter()
                            .find_map(|n| blend(n.name().ok()?).ok())
                            .ok_or(Error::Unsupported("fusión"))?
                    } else {
                        blend(v.name()?)?
                    }
                }
                b"SMask" if v.name().ok() == Some(b"None") => self.state.composite.mask = None,
                b"SMask" => {
                    let mask = v.dict()?;
                    if mask.opt("TR").is_some() || mask.opt("BC").is_some() {
                        return Err(Error::Unsupported("transferencia de máscara"));
                    }
                    let lum = match mask.req("S")?.name()? {
                        b"Luminosity" => true,
                        b"Alpha" => false,
                        _ => return Err(Error::Unsupported("tipo de máscara")),
                    };
                    let id = mask.req("G")?.id()?;
                    let obj = self.doc.object(id)?;
                    let dict = obj.value.dict()?;
                    let group = self.doc.resolve(dict.req("Group")?)?;
                    if group.dict()?.req("S")?.name()? != b"Transparency"
                        || group.dict()?.opt("K") == Some(&Value::Bool(true))
                    {
                        return Err(Error::Unsupported(
                            "grupo de máscara con calado o tipo desconocido",
                        ));
                    }
                    let (layer, inv) = self.group(id, dict, resources, true)?;
                    let (w, h) = self.canvas.dimensions();
                    let mut buffer = vec![0; w * h];
                    for (i, p) in buffer.iter_mut().enumerate() {
                        if let Some([r, g, b, a]) =
                            layer.at(inv.map([(i % w) as f64 + 0.5, (i / w) as f64 + 0.5]))
                        {
                            *p = if lum {
                                ((0.3 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32) * a as f32
                                    / 255.)
                                    .round() as u8
                            } else {
                                a
                            }
                        }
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
                    if k == b"op" || g.dict()?.opt("op").is_none() {
                        self.state.overprint.fill = enabled;
                    }
                }
                b"AIS" if v == Value::Bool(false) => {}
                b"OPM" if matches!(v.number()?, 0. | 1.) => {}
                _ => return Err(Error::Unsupported("parámetro de estado gráfico")),
            }
        }
        Ok(())
    }
    pub(super) fn draw_group(&mut self, id: Id, d: &Dict, res: &Dict) -> Result<bool> {
        let group = self.doc.resolve(d.req("Group")?)?;
        let g = group.dict()?;
        if g.req("S")?.name()? != b"Transparency" {
            return Err(Error::Unsupported("tipo de grupo"));
        }
        let knockout = g.opt("K") == Some(&Value::Bool(true));
        let isolated = g.opt("I") == Some(&Value::Bool(true));
        // Con composición normal y opaca, un grupo no aislado sin calado
        // puede dibujarse directamente sobre el fondo del formulario padre.
        if !isolated
            && !knockout
            && self.state.composite == Composite::default()
            && self.state.stroke_opacity == 1.
        {
            return Ok(false);
        }
        if knockout || !isolated {
            // Un grupo sin instrucciones no pinta ni cala. Comprobar el flujo
            // decodificado, incluso si carece de Resources o usa Flate.
            let obj = self.doc.object(id)?;
            let bytes = &self.doc.0.bytes[obj.stream.ok_or(Error::Pdf("grupo"))?];
            let left = self
                .doc
                .0
                .options
                .decoded_bytes
                .saturating_sub(self.stats.bytes_decoded);
            let limit = left.min(64 << 10) as usize;
            let data = match filters::decode(d, bytes, limit) {
                Err(centollo_syntax::Error::Limit(_)) if left > limit as u64 => {
                    return Err(Error::Unsupported("grupo no aislado o con calado"));
                }
                data => data?,
            };
            self.stats.bytes_decoded += data.len() as u64;
            let mut cursor = Cursor::new(&data);
            cursor.skip();
            if cursor.rest().is_empty() {
                return Ok(true);
            }
            return Err(Error::Unsupported("grupo no aislado o con calado"));
        }
        let (layer, inv) = self.group(id, d, res, false)?;
        self.canvas.shade(|p| layer.at(inv.map(p)));
        Ok(true)
    }
    fn group(&mut self, id: Id, d: &Dict, res: &Dict, mask: bool) -> Result<(Arc<Layer>, Matrix)> {
        let mut matrix = self.state.matrix;
        if let Some(m) = d.opt("Matrix") {
            matrix = matrix.concat(Matrix(m.numbers()?))
        }
        let [x, y, a, b] = d.req("BBox")?.numbers()?;
        let [u, v, i, j, ..] = matrix.0;
        let side = |n: f64| -> usize { (n.ceil() as usize).clamp(32, 2048).next_multiple_of(16) };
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
            if aligned && (32.0..=2048.).contains(&n) && n.fract() == 0. {
                n as usize
            } else {
                side(n)
            }
        };
        let size = [dim(u.hypot(v) * (a - x)), dim(i.hypot(j) * (b - y))];
        let (layer, local) = self.layer(id, d, size, Some(res))?;
        let inv = matrix
            .inverse()
            .ok_or(Error::Pdf("transformación de grupo"))?;
        Ok((layer, local.concat(inv)))
    }
    pub(super) fn layer(
        &mut self,
        id: Id,
        d: &Dict,
        size: [usize; 2],
        inherited: Option<&Dict>,
    ) -> Result<(Arc<Layer>, Matrix)> {
        let [w, h] = size;
        let [x, y, a, b] = d.req("BBox")?.numbers()?;
        if a <= x || b <= y {
            return Err(Error::Pdf("caja de capa"));
        }
        let sx = w as f64 / (a - x);
        let sy = h as f64 / (b - y);
        let matrix = Matrix([sx, 0., 0., -sy, -x * sx, b * sy]);
        let mut state = self.state.clone();
        state.composite = Composite::default();
        state.stroke_opacity = 1.;
        state.matrix = matrix;
        state.pattern = None;
        if let Some((_, _, layer)) = self
            .layers
            .cache
            .iter()
            .find(|(key, s, layer)| *key == id && *s == state && layer.size == size)
        {
            self.stats.layer_hits += 1;
            return Ok((layer.clone(), matrix));
        }
        let opts = &self.doc.0.options;
        let cost = w * h * 4;
        let samples = if self.pattern_depth > 0 {
            1
        } else {
            opts.samples.clamp(1, 4)
        };
        let need = cost * (samples + 1);
        if self.layers.live + need > opts.surface_bytes {
            return Err(Error::Limit("capas"));
        }
        if self.active.len() >= 64 || !self.active.insert(id) {
            return Err(Error::Limit("recursión de capas"));
        }
        let mut charge = self.doc.reserve(need)?;
        self.layers.live += need;
        let mut canvas = Canvas::isolated(w, h, samples, opts.surface_bytes)?;
        canvas.set_threads(self.stats.max_workers);
        let local = d
            .opt("Resources")
            .map(|v| self.doc.resolve(v))
            .transpose()?;
        let resources = match &local {
            Some(val) => val.dict()?,
            None => inherited.ok_or(Error::Pdf("recursos de capa"))?,
        };
        let mut child = setup(self.doc, matrix, &mut canvas, self.cancelled, self.stats);
        child.state = state.clone();
        child.pattern_depth = self.pattern_depth;
        std::mem::swap(&mut self.active, &mut child.active);
        std::mem::swap(&mut self.layers, &mut child.layers);
        #[cfg(feature = "fonts")]
        std::mem::swap(&mut self.fonts, &mut child.fonts);
        child.execute(&[id], resources)?;
        #[cfg(feature = "fonts")]
        std::mem::swap(&mut self.fonts, &mut child.fonts);
        std::mem::swap(&mut self.active, &mut child.active);
        std::mem::swap(&mut self.layers, &mut child.layers);
        drop(child);
        self.active.remove(&id);
        self.layers.live -= need;
        let layer = Arc::new(Layer {
            size,
            data: Arc::new(canvas.rgba()),
        });
        // Una misma forma puede heredar recursos distintos en cada invocación.
        if local.is_some()
            && self.layers.cost + cost <= opts.cache_bytes
            && self.layers.cache.len() < 512
        {
            self.layers.cache.push((id, state, layer.clone()));
            self.layers.cost += cost;
            if let Some(mut hold) = charge.take() {
                hold.reduce(cost);
                self.layers.retained.push(hold);
            }
        }
        Ok((layer, matrix))
    }
}
impl Draw<'_> {
    pub(super) fn pattern(&mut self, id: Id, odd: bool) -> Result<()> {
        let prior = self.canvas.save_clip();
        self.canvas.clip(&self.path, odd)?;
        if !self.canvas.clip_is_empty() && !self.rectangular(id)? {
            let obj = self.doc.object(id)?;
            let d = obj.value.dict()?;
            if d.req("PatternType")?.uint()? == 2 {
                if d.opt("ExtGState").is_some() {
                    return Err(Error::Unsupported("estado de patrón de sombreado"));
                }
                let mat = d
                    .opt("Matrix")
                    .map(Value::numbers)
                    .transpose()?
                    .map_or(self.base, |a| self.base.concat(Matrix(a)));
                self.paint_shading(d.req("Shading")?, mat)?;
                self.canvas.restore_clip(prior)?;
                return Ok(());
            }
            if d.req("PatternType")?.uint()? != 1 || d.req("PaintType")?.uint()? != 1 {
                return Err(Error::Unsupported("tipo de patrón"));
            }
            let [x, y, a, b] = d.req("BBox")?.numbers()?;
            let (dx, dy) = (
                d.req("XStep")?.number()?.abs(),
                d.req("YStep")?.number()?.abs(),
            );
            if dx == 0. || dy == 0. || a <= x || b <= y || a - x > dx || b - y > dy {
                return Err(Error::Unsupported("mosaico solapado"));
            }
            let mat = if let Some(v) = d.opt("Matrix") {
                self.base.concat(Matrix(v.numbers()?))
            } else {
                self.base
            };
            let inv = mat.inverse().ok_or(Error::Pdf("matriz de patrón"))?;
            let [u, v, r, s, ..] = mat.0;
            let [pw, ph] = [u.hypot(v) * dx, r.hypot(s) * dy];
            let (w, h) = self.canvas.dimensions();
            let (w, h) = (w as f64, h as f64);
            // Con mucho zoom, la ventana puede ocupar solo una fracción de la celda.
            // En ese caso interpretar únicamente las instancias que la tocan.
            let corners = [[0., 0.], [w, 0.], [0., h], [w, h]].map(|p| inv.map(p));
            let bounds = |i: usize, base: f64, step: f64| {
                let low = corners.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
                let high = corners
                    .iter()
                    .map(|p| p[i])
                    .fold(f64::NEG_INFINITY, f64::max);
                (
                    ((low - base) / step).floor() as i64,
                    ((high - base) / step).floor() as i64,
                )
            };
            let (x0, x1) = bounds(0, x, dx);
            let (y0, y1) = bounds(1, y, dy);
            if pw.max(ph) > 640.
                && x1.abs_diff(x0) <= 3
                && y1.abs_diff(y0) <= 3
                && self.state.composite == Composite::default()
            {
                if self.active.len() >= 64 || !self.active.insert(id) {
                    return Err(Error::Limit("patrones"));
                }
                let res = self.doc.resolve(d.req("Resources")?)?;
                let saved = self.state.clone();
                let base = self.base;
                let stack = std::mem::take(&mut self.stack);
                let path = std::mem::take(&mut self.path);
                let clip = self.clip.take();
                for ix in x0..=x1 {
                    for iy in y0..=y1 {
                        let prev = self.canvas.save_clip();
                        self.state = saved.clone();
                        self.base =
                            mat.concat(Matrix([1., 0., 0., 1., ix as f64 * dx, iy as f64 * dy]));
                        self.state.matrix = self.base;
                        self.state.pattern = None;
                        self.path.rect(self.base, [x, y, a - x, b - y])?;
                        self.canvas.clip(&self.path, false)?;
                        self.path.clear();
                        if !self.canvas.clip_is_empty() {
                            self.execute(&[id], res.dict()?)?
                        }
                        self.stack.clear();
                        self.path.clear();
                        self.canvas.restore_clip(prev)?
                    }
                }
                self.state = saved;
                self.base = base;
                self.stack = stack;
                self.path = path;
                self.clip = clip;
                self.active.remove(&id);
            } else {
                let nested = self.pattern_depth > 0;
                let scale = if nested { 1. } else { 4. };
                let side = |n: f64| -> usize { ((n * scale).round() as usize).clamp(64, 1600) };
                let size = [side(pw * (a - x) / dx), side(ph * (b - y) / dy)];
                self.pattern_depth += 1;
                let (layer, local) = self.layer(id, d, size, None)?;
                self.pattern_depth -= 1;
                if pw.max(ph) < if nested { 6. } else { 1. } {
                    let mut total = [0u64; 4];
                    for pixel in layer.data.iter() {
                        for (ch, v) in total.iter_mut().zip(pixel) {
                            *ch += *v as u64
                        }
                    }
                    let n = layer.data.len() as f64;
                    let mut avg = total.map(|t| (t as f64 / n).round() as u8);
                    avg[3] = (avg[3] as f64 * (a - x) * (b - y) / (dx * dy)).round() as u8;
                    self.canvas.shade(|_| Some(avg))
                } else {
                    let taps = scale as u32;
                    self.canvas.shade(|[px, py]| {
                        let mut total = [0u32; 4];
                        for i in 0..taps {
                            let [u, v] = inv.map([px - 0.5 + (i as f64 + 0.5) / scale, py]);
                            let p =
                                local.map([x + (u - x).rem_euclid(dx), y + (v - y).rem_euclid(dy)]);
                            if let Some(color) = layer.at(p) {
                                for (t, c) in total.iter_mut().zip(color) {
                                    *t += c as u32
                                }
                            }
                        }
                        Some(total.map(|c| ((c + taps / 2) / taps) as u8))
                    })
                }
            }
        }
        self.canvas.restore_clip(prior)?;
        Ok(())
    }
}
