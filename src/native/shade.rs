use super::calc::lanes::{Batch, LANES};
#[cfg(feature = "flate")]
use super::filters;
use super::{Document, Error, Result, Stats, calc::Program, draw::colors::Space};
use crate::trace::{Stage, stage};
use centollo_raster::{Matrix, Point, byte64};
use centollo_syntax::{Dict, Keys, Value};
use std::sync::Arc;
pub(super) type Pixels = Arc<Vec<[u8; 4]>>;

mod functions;
mod mesh;
#[cfg(feature = "simd")]
mod orbits;
mod programs;
mod ramp;
mod sweep;
pub(super) use programs::Memory;
use programs::Ready;
#[cfg(feature = "offload")]
mod split;
/// Componentes de color que admite un sombreado.
const CHANNELS: usize = super::images::INKS;
enum Curve {
    Table(functions::Table),
    Segments(functions::Segments),
    Power {
        first: Vec<f64>,
        last: Vec<f64>,
        exponent: f64,
    },
    Code(Program, Option<Box<super::calc::repeat::Repeated>>),
    /// Una función por componente.
    Joined(Vec<Function>),
}
pub(super) struct Function {
    domain: Vec<[f64; 2]>,
    range: Vec<[f64; 2]>,
    curve: Curve,
}
/// Funciones que puede reunir otra. Un degradado exportado con una tabla de
/// colores lleva una por tramo.
const MAX_FUNCTIONS: usize = 1 << 16;
/// Lo que comparte la carga de una función con las que contiene.
struct Loading<'a> {
    /// Funciones que aún se admiten.
    remaining: usize,
    /// Recibe el texto de cada programa antes de analizarlo.
    program: &'a dyn Fn(&[u8]),
}
fn intervals(v: &Value, count: usize) -> Result<Vec<[f64; 2]>> {
    let (pairs, remainder) = v.array()?.as_chunks::<2>();
    if !remainder.is_empty() || pairs.len() != count {
        return Err(Error::Pdf("dimensiones de función"));
    }
    pairs
        .iter()
        .map(|[lo, hi]| {
            let [l, r] = [lo.number()?, hi.number()?];
            if l > r {
                return Err(Error::Pdf("intervalo de función"));
            }
            Ok([l, r])
        })
        .collect()
}
impl Function {
    pub(super) fn load(
        doc: &Document,
        v: &Value,
        inputs: usize,
        outputs: usize,
        stats: &mut Stats,
    ) -> Result<Self> {
        Self::load_with(doc, v, inputs, outputs, stats, &|_| {})
    }
    fn load_with(
        doc: &Document,
        v: &Value,
        inputs: usize,
        outputs: usize,
        stats: &mut Stats,
        program: &dyn Fn(&[u8]),
    ) -> Result<Self> {
        let mut loading = Loading {
            remaining: MAX_FUNCTIONS,
            program,
        };
        Self::load_at(doc, v, inputs, outputs, stats, 0, &mut loading)
    }
    fn load_at(
        doc: &Document,
        v: &Value,
        inputs: usize,
        outputs: usize,
        stats: &mut Stats,
        depth: usize,
        loading: &mut Loading,
    ) -> Result<Self> {
        if depth > 16 || loading.remaining == 0 {
            return Err(Error::Limit("funciones anidadas"));
        }
        loading.remaining -= 1;
        let value = doc.resolve(v)?;
        if let Value::Array(parts) = &value {
            if parts.len() != outputs || depth > 0 {
                return Err(Error::Pdf("dimensiones de función"));
            }
            let parts = parts
                .iter()
                .map(|v| Self::load_at(doc, v, inputs, 1, stats, depth + 1, loading))
                .collect::<Result<Vec<_>>>()?;
            return Ok(Self {
                domain: vec![[f64::NEG_INFINITY, f64::INFINITY]; inputs],
                range: vec![[f64::NEG_INFINITY, f64::INFINITY]; outputs],
                curve: Curve::Joined(parts),
            });
        }
        let d = value.dict()?;
        let domain = intervals(d.req("Domain")?, inputs)?;
        // Sin Range no se recorta: un color Lab, por ejemplo, llega a 100.
        let range = if let Some(r) = d.opt("Range") {
            intervals(r, outputs)?
        } else {
            vec![[f64::NEG_INFINITY, f64::INFINITY]; outputs]
        };
        let curve = match d.req("FunctionType")?.uint()? {
            0 if d.opt("Range").is_some() => {
                Curve::Table(functions::Table::load(doc, v, d, inputs, &range, stats)?)
            }
            3 if inputs == 1 => Curve::Segments(functions::Segments::load(
                doc, d, domain[0], outputs, stats, depth, loading,
            )?),
            2 if inputs == 1 => {
                let colors = |key: &str, val: f64| -> Result<Vec<f64>> {
                    if outputs > CHANNELS {
                        return Err(Error::Unsupported("salidas de función"));
                    }
                    let mut c = vec![val; outputs];
                    if let Some(v) = d.opt(key) {
                        let a = v.array()?;
                        if a.len() != outputs {
                            return Err(Error::Pdf("color de función"));
                        }
                        for (p, n) in c.iter_mut().zip(a) {
                            *p = n.number()?
                        }
                    }
                    Ok(c)
                };
                Curve::Power {
                    first: colors("C0", 0.)?,
                    last: colors("C1", 1.)?,
                    exponent: d.req("N")?.number()?,
                }
            }
            4 => {
                let data = stream(doc, v, d, stats, &|| false)?;
                (loading.program)(&data);
                let mut p = Program::read(&data, stats.max_workers)?;
                if doc.0.preview {
                    p.tolerate();
                }
                let repeated = if inputs <= 2 {
                    super::calc::repeat::Repeated::compile(&p, inputs)
                } else {
                    None
                };
                Curve::Code(p, repeated.map(Box::new))
            }
            _ => return Err(Error::Unsupported("tipo de función")),
        };
        Ok(Self {
            domain,
            range,
            curve,
        })
    }
    pub(super) fn cost(&self) -> usize {
        match &self.curve {
            Curve::Code(p, _) => p.len(),
            Curve::Table(t) => self.range.len().saturating_mul(t.nodes),
            Curve::Segments(s) => s.cost(),
            Curve::Joined(parts) => parts.iter().map(Self::cost).sum(),
            _ => 1,
        }
    }
    pub(super) fn sample(&self, args: Point) -> Result<[u8; 4]> {
        self.tint(&mut { args })
    }
    pub(super) fn tint_components(&self, args: &mut [f64]) -> Result<[f64; 4]> {
        let mut c = [0.; 4];
        let out = c.get_mut(..self.range.len());
        self.evaluate(args, out.ok_or(Error::Pdf("salidas de función"))?)?;
        Ok(c)
    }
    pub(super) fn tint(&self, args: &mut [f64]) -> Result<[u8; 4]> {
        rgb(&self.tint_components(args)?[..self.range.len()])
    }
    fn evaluate(&self, args: &mut [f64], c: &mut [f64]) -> Result<()> {
        if self.domain.len() > args.len() || args.len() < 2 || c.len() != self.range.len() {
            return Err(Error::Pdf("entradas de función"));
        }
        for (x, &[a, b]) in args.iter_mut().zip(&self.domain) {
            *x = x.clamp(a, b)
        }
        match &self.curve {
            Curve::Joined(parts) => {
                for (c, part) in c.iter_mut().zip(parts) {
                    let mut own = [0.; CHANNELS];
                    let own = own.get_mut(..args.len()).ok_or(Error::Pdf("entradas"))?;
                    own.copy_from_slice(args);
                    part.evaluate(own, std::slice::from_mut(c))?;
                }
            }
            Curve::Segments(s) => s.eval(args[0], c)?,
            Curve::Table(t) => t.eval(args, &self.domain, c),
            Curve::Power {
                first,
                last,
                exponent,
            } => {
                let t = args[0].powf(*exponent);
                for (i, c) in c.iter_mut().enumerate() {
                    *c = first[i] + t * (last[i] - first[i])
                }
            }
            Curve::Code(program, Some(b)) => b.run(program, &args[..self.domain.len()], c)?,
            Curve::Code(program, None) => program.run(&args[..self.domain.len()], c)?,
        }
        for (v, &[l, r]) in c.iter_mut().zip(&self.range) {
            *v = v.clamp(l, r)
        }
        Ok(())
    }
}
fn rgb(values: &[f64]) -> Result<[u8; 4]> {
    let [r, g, b] = match *values {
        [v] => [v; 3],
        [r, g, b] => [r, g, b],
        #[cfg(feature = "icc")]
        [r, g, b, k] => {
            let [r, g, b] = super::images::icc::Profile::cmyk([r, g, b, k])?;
            return Ok([r, g, b, 255]);
        }
        #[cfg(not(feature = "icc"))]
        [r, g, b, k] => [r, g, b].map(|v| 1. - (v + k)),
        _ => return Err(Error::Pdf("componentes de color")),
    }
    .map(byte);
    Ok([r, g, b, 255])
}
fn byte(v: f64) -> u8 {
    byte64(v * 255.)
}
/// Rejilla RGB de vértices que se pinta mientras se descomprime. Nada si el
/// flujo o el formato piden el camino general.
#[cfg(feature = "flate")]
fn streamed(
    doc: &Document,
    v: &Value,
    (d, scaled): (&Dict, &Dict),
    (w, h, m): (usize, usize, Matrix),
    stats: &mut Stats,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Option<Vec<[u8; 4]>>> {
    let opts = &doc.0.options;
    if doc.access().is_some() || !filters::flate_only(d) || d.opt("F").is_some() {
        return Ok(None);
    }
    let range = doc
        .object(v.id()?)?
        .stream
        .ok_or(Error::Pdf("flujo de sombreado"))?;
    let source =
        doc.0
            .index
            .stream_data(&doc.0.bytes, v.id()?, d, range.clone(), opts.surface_bytes)?;
    // Lo mismo que admitiría `stream`, que guarda los bytes.
    let budget = opts
        .decoded_bytes
        .saturating_sub(stats.bytes_decoded)
        .min(opts.surface_bytes as u64 / 2) as usize;
    let workers = stats.max_workers.min(opts.surface_bytes / (6 << 20));
    let mut output = vec![[0; 4]; w * h];
    let read = |pos: usize, buf: &mut [u8]| {
        if stop() {
            return None;
        }
        let at = (range.start + pos) as u64;
        doc.0.bytes.read_exact_at(buf, at).ok()
    };
    let done = mesh::streamed(
        (&mut output, w),
        scaled,
        m,
        (source.as_ref(), budget),
        (workers, opts.surface_bytes),
        &read,
        stop,
    )?;
    Ok(done.map(|bytes| {
        stats.bytes_decoded += bytes as u64;
        output
    }))
}
fn stream(
    doc: &Document,
    v: &Value,
    d: &Dict,
    stats: &mut Stats,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<u8>> {
    let opts = &doc.0.options;
    let left = opts
        .decoded_bytes
        .saturating_sub(stats.bytes_decoded)
        .min(opts.surface_bytes as u64);
    let range = doc
        .object(v.id()?)?
        .stream
        .ok_or(Error::Pdf("flujo de sombreado"))?;
    let source =
        doc.0
            .index
            .stream_data(&doc.0.bytes, v.id()?, d, range.clone(), opts.surface_bytes)?;
    let encoded = source.as_ref();
    #[cfg(not(feature = "flate"))]
    let decoded: Option<Vec<u8>> = None;
    #[cfg(feature = "flate")]
    let decoded = if doc.access().is_none() && filters::flate_only(d) && d.opt("F").is_none() {
        // Hasta 2 MiB de salida y 1 MiB de entrada por trabajador.
        let workers = stats.max_workers.min(opts.surface_bytes / (6 << 20));
        let budget = (left as usize).min(opts.surface_bytes / 2);
        scan_inflate::dense_at(
            encoded,
            budget,
            workers,
            &|pos, buf| {
                if stop() {
                    return None;
                }
                doc.0
                    .bytes
                    .read_exact_at(buf, (range.start + pos) as u64)
                    .ok()
            },
            filters::run,
        )
    } else {
        None
    };
    if stop() {
        return Err(Error::Cancelled);
    }
    let data = match decoded {
        Some(bytes) => bytes,
        #[cfg(feature = "flate")]
        None if doc.access().is_none()
            && encoded.len() >= 4 << 20
            && filters::flate_only(d)
            && d.opt("F").is_none() =>
        {
            let mut out = Vec::new();
            filters::window(doc, range, left as usize, |part| {
                if stop() {
                    return Err(centollo_syntax::Error::Limit("cancelación"));
                }
                out.try_reserve(part.len())
                    .map_err(|_| centollo_syntax::Error::Limit("sombreado"))?;
                out.extend_from_slice(part);
                Ok(())
            })
            .map_err(|e| if stop() { Error::Cancelled } else { e.into() })?;
            out
        }
        None => doc.decode(d, encoded, left as usize)?,
    };
    stats.bytes_decoded += data.len() as u64;
    Ok(data)
}
enum Shape {
    Plane([f64; 4]),
    Gradient {
        coords: [f64; 6],
        extend: [bool; 2],
        domain: [f64; 2],
        radial: bool,
    },
}
impl Shape {
    fn at(&self, [x, y]: Point) -> Option<Point> {
        match *self {
            Self::Plane([l, r, b, t]) => (l <= x && x <= r && b <= y && y <= t).then_some([x, y]),
            Self::Gradient {
                coords: [a, b, r, c, d, s],
                extend,
                domain,
                radial,
            } => {
                let (x, y, dx, dy, dr) = (x - a, y - b, c - a, d - b, s - r);
                let valid = |t: f64| {
                    t.is_finite()
                        && (t >= 0. || extend[0])
                        && (t <= 1. || extend[1])
                        && r + t * dr >= 0.
                };
                let aa = dx * dx + dy * dy - dr * dr;
                let dot = x * dx + y * dy + r * dr;
                let t = if radial {
                    let cc = x * x + y * y - r * r;
                    if aa.abs() < 1e-14 {
                        cc / (2. * dot)
                    } else {
                        let det = dot * dot - aa * cc;
                        if det < 0. {
                            return None;
                        }
                        let k = det.sqrt().copysign(aa);
                        let v = (dot + k) / aa;
                        if valid(v) { v } else { (dot - k) / aa }
                    }
                } else {
                    dot / aa
                };
                if !valid(t) {
                    return None;
                }
                Some([domain[0] + t.clamp(0., 1.) * (domain[1] - domain[0]), 0.])
            }
        }
    }
}
pub(super) struct Surface {
    pub pixels: Pixels,
    pub mesh: bool,
}
// Componentes de la función -> color de pantalla.
#[derive(Clone, Copy)]
struct Tone<'a> {
    channels: usize,
    space: Option<&'a Space>,
}
impl<'a> Tone<'a> {
    fn new(doc: &Document, d: &Dict, space: Option<&'a Space>) -> Result<Self> {
        let channels = match space {
            Some(space) => space.channels(),
            None => super::draw::colors::count(doc, d.req("ColorSpace")?)?,
        };
        if channels > CHANNELS {
            return Err(Error::Unsupported("tintas de sombreado"));
        }
        Ok(Self { channels, space })
    }
    #[inline]
    fn color(self, value: &[f64]) -> Result<[u8; 4]> {
        let value = &value[..self.channels];
        let Some(space) = self.space else {
            return rgb(value);
        };
        let [r, g, b] = space.convert(value)?;
        Ok([r.round() as u8, g.round() as u8, b.round() as u8, 255])
    }
    /// Bytes de los que depende el color, cada uno de un solo componente y en
    /// su mismo orden. Dos valores con los mismos bytes tienen el mismo color, y
    /// también los que haya entre ellos. Nada si no se puede asegurar.
    fn samples(self, value: &[f64]) -> Option<[u8; 4]> {
        let value = &value[..self.channels];
        match (self.space, value) {
            (Some(space), _) => space.samples(value),
            (None, [v]) => Some([byte(*v); 4]),
            (None, &[r, g, b]) => Some([byte(r), byte(g), byte(b), 0]),
            #[cfg(feature = "icc")]
            (None, &[c, m, y, k]) => Some(super::images::icc::Profile::samples([c, m, y, k])),
            _ => None,
        }
    }
}

// Una malla interpola los componentes en su propio espacio y los deja, de 0 a
// 255 dentro de su intervalo, en los tres canales de la superficie.
fn recolor(
    pixels: &mut [[u8; 4]],
    space: &Space,
    workers: usize,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<()> {
    split(pixels, workers, |_, part| {
        // Los píxeles vecinos suelen repetir el color.
        let mut last = ([0; 4], [0; 4]);
        for (i, pixel) in part.iter_mut().enumerate() {
            if i % 4096 == 0 && stop() {
                return Err(Error::Cancelled);
            }
            if pixel[3] == 0 {
                continue;
            }
            if last.0 != *pixel {
                let [a, b, c, _] = pixel.map(|v| f64::from(v) / 255.);
                let [r, g, b] = space.scaled(&[a, b, c])?;
                last = (*pixel, [r, g, b, 255]);
            }
            *pixel = last.1;
        }
        Ok(())
    })
}

/// Malla cuyos componentes, o el parámetro de su función, se convierten en
/// color después de interpolarlos.
struct Mesh<'a> {
    dict: &'a Dict,
    bytes: &'a [u8],
    matrix: Matrix,
    tone: Tone<'a>,
    func: Option<&'a Function>,
}
impl Mesh<'_> {
    fn paint<const N: usize>(
        &self,
        output: &mut [[u8; 4]],
        w: usize,
        opts: &super::Options,
        stats: &mut Stats,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let cost =
            self.func.map_or(0, |f| f.cost() as u64) + self.tone.space.map_or(0, Space::cost);
        let cost = cost.saturating_mul(output.len() as u64);
        super::draw::colors::charge(cost, stats, opts.calculations)?;
        let channels = if self.func.is_some() {
            1
        } else {
            self.tone.channels
        };
        // Los valores ocupan más que los píxeles. Una superficie grande se
        // resuelve por bandas.
        let rows = opts.surface_bytes / 4 / (w * size_of::<[f32; N]>()).max(1);
        let rows = rows.clamp(1, (output.len() / w.max(1)).max(1));
        for (i, band) in output.chunks_mut(rows * w).enumerate() {
            let shift = Matrix([1., 0., 0., 1., 0., -((i * rows) as f64)]);
            let mut values = vec![[f32::NAN; N]; band.len()];
            mesh::values(
                &mut values,
                w,
                self.dict,
                (shift.concat(self.matrix), channels, 1.),
                self.bytes,
                (stats.max_workers, opts.surface_bytes),
                stop,
            )?;
            split(band, stats.max_workers, |start, part| {
                for (i, (pixel, value)) in part.iter_mut().zip(&values[start..]).enumerate() {
                    if i % 4096 == 0 && stop() {
                        return Err(Error::Cancelled);
                    }
                    if value[0].is_nan() {
                        continue;
                    }
                    let mut color = [0.; CHANNELS];
                    if let Some(f) = self.func {
                        let mut args = [f64::from(value[0]), 0.];
                        f.evaluate(&mut args, &mut color[..self.tone.channels])?;
                    } else {
                        for (c, v) in color.iter_mut().zip(value) {
                            *c = f64::from(*v)
                        }
                    }
                    *pixel = self.tone.color(&color)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// Reparte los píxeles entre los hilos disponibles. `run` recibe la posición
/// de su primer píxel.
fn split(
    pixels: &mut [[u8; 4]],
    workers: usize,
    run: impl Fn(usize, &mut [[u8; 4]]) -> Result<()> + Sync,
) -> Result<()> {
    let size = pixels.len().div_ceil(workers.clamp(1, 32)).max(1 << 14);
    let run = &run;
    std::thread::scope(|scope| {
        let mut jobs = vec![];
        let mut parts = pixels.chunks_mut(size).enumerate();
        let first = parts.next();
        for (i, part) in parts {
            let job = std::thread::Builder::new();
            jobs.push(job.spawn_scoped(scope, move || run(i * size, part))?);
        }
        first.map_or(Ok(()), |(_, part)| run(0, part))?;
        for job in jobs {
            job.join().map_err(|_| Error::Render)??
        }
        Ok(())
    })
}

pub(super) fn background(
    doc: &Document,
    v: &Value,
    space: Option<&Space>,
) -> Result<Option<[u8; 4]>> {
    let value = doc.resolve(v)?;
    let d = value.dict()?;
    let Some(bg) = d.opt("Background") else {
        return Ok(None);
    };
    let value = doc.resolve(bg)?;
    let values = value.array()?;
    let tone = Tone::new(doc, d, space)?;
    if values.len() != tone.channels {
        return Err(Error::Pdf("fondo de sombreado"));
    }
    let color = values.iter().map(Value::number);
    let color = color.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Some(tone.color(&color)?))
}

pub(super) fn raster(
    doc: &Document,
    v: &Value,
    space: Option<&Space>,
    (m, [left, top, right, bottom]): (Matrix, [usize; 4]),
    stats: &mut Stats,
    stop: &(dyn Fn() -> bool + Sync),
    memory: &Memory,
) -> Result<Surface> {
    let _stage = stage(Stage::Shade);
    let (w, h) = (right - left, bottom - top);
    let value = doc.resolve(v)?;
    let d = value.dict()?;
    let ty = d.req("ShadingType")?.uint()?;
    let tone = Tone::new(doc, d, space)?;
    let channels = tone.channels;
    let opts = &doc.0.options;
    if w * h > opts.surface_bytes / 4 {
        return Err(Error::Limit("sombreado"));
    }
    if matches!(ty, 4..=7) {
        let func = d.opt("Function");
        let func = func.map(|f| Function::load(doc, f, 1, channels, stats));
        let func = func.transpose()?;
        if channels != 3 || func.is_some() {
            let bytes = stream(doc, v, d, stats, stop)?;
            let _stage = stage(Stage::Mesh);
            let mut output = vec![[0; 4]; w * h];
            let mesh = Mesh {
                dict: d,
                bytes: &bytes,
                matrix: m,
                tone,
                func: func.as_ref(),
            };
            match channels {
                _ if func.is_some() => mesh.paint::<1>(&mut output, w, opts, stats, stop)?,
                1 => mesh.paint::<1>(&mut output, w, opts, stats, stop)?,
                2..=4 => mesh.paint::<4>(&mut output, w, opts, stats, stop)?,
                5..=8 => mesh.paint::<8>(&mut output, w, opts, stats, stop)?,
                _ => mesh.paint::<CHANNELS>(&mut output, w, opts, stats, stop)?,
            }
            return Ok(Surface {
                pixels: Arc::new(output),
                mesh: true,
            });
        }
        // La malla trabaja de 0 a 1. Llevar Decode al intervalo de cada canal.
        let scaled = space.map(|space| -> Result<Dict> {
            let mut decode: [f64; 10] = d.req("Decode")?.numbers()?;
            for (i, v) in decode[4..].iter_mut().enumerate() {
                let [lo, hi] = space.range(i / 2);
                *v = if hi > lo { (*v - lo) / (hi - lo) } else { 0. };
            }
            let mut d = d.clone();
            let decode = decode.into_iter().map(Value::Num).collect();
            d.insert(b"Decode".to_vec(), Value::Array(decode));
            Ok(d)
        });
        let scaled = scaled.transpose()?;
        let scaled = scaled.as_ref().unwrap_or(d);
        #[cfg(feature = "flate")]
        let ready = match ty {
            5 => streamed(doc, v, (d, scaled), (w, h, m), stats, stop)?,
            _ => None,
        };
        #[cfg(not(feature = "flate"))]
        let ready = None;
        let mut output = match ready {
            Some(output) => output,
            None => {
                let bytes = stream(doc, v, d, stats, stop)?;
                let _stage = stage(Stage::Mesh);
                let mut output = vec![[0; 4]; w * h];
                let limits = (stats.max_workers, opts.surface_bytes);
                mesh::draw(&mut output, w, scaled, m, &bytes, limits, stop)?;
                output
            }
        };
        if let Some(space) = space {
            let cost = space.cost().saturating_mul((w * h) as u64);
            super::draw::colors::charge(cost, stats, opts.calculations)?;
            recolor(&mut output, space, stats.max_workers, stop)?;
        }
        return Ok(Surface {
            pixels: Arc::new(output),
            mesh: true,
        });
    }
    let mut matrix = m;
    let shape = match ty {
        1 => {
            if let Some(mat) = d.opt("Matrix") {
                matrix = m.concat(Matrix(mat.numbers()?))
            }
            Shape::Plane(
                d.opt("Domain")
                    .map(Value::numbers)
                    .transpose()?
                    .unwrap_or([0., 1., 0., 1.]),
            )
        }
        2 | 3 => {
            let coords = if ty == 2 {
                let [a, b, c, e] = d.req("Coords")?.numbers()?;
                [a, b, 0., c, e, 0.]
            } else {
                d.req("Coords")?.numbers()?
            };
            let extend = if let Some(v) = d.opt("Extend") {
                let [Value::Bool(a), Value::Bool(b)] = v.array()? else {
                    return Err(Error::Pdf("Extend"));
                };
                [*a, *b]
            } else {
                [false; 2]
            };
            Shape::Gradient {
                coords,
                extend,
                radial: ty == 3,
                domain: d
                    .opt("Domain")
                    .map(Value::numbers)
                    .transpose()?
                    .unwrap_or([0., 1.]),
            }
        }
        _ => return Err(Error::Unsupported("tipo de sombreado")),
    };
    let inv = matrix.inverse().ok_or(Error::Pdf("matriz de sombreado"))?;
    // Las funciones con ramas pueden costar mucho más en el centro.
    // Repartir bandas pequeñas en orden de demanda sin compartir píxeles.
    // Un detalle de pocos píxeles cuesta menos que crear un hilo por fila.
    let jobs_count = stats
        .max_workers
        .clamp(1, 32)
        .min(h)
        .min((w * h).div_ceil(64));
    let source = d.req("Function")?;
    let inputs = if ty == 1 { 2 } else { 1 };
    let area = Area {
        tone,
        #[cfg(feature = "offload")]
        engine: (doc, &memory.link),
        grid: Grid {
            shape: &shape,
            inverse: inv,
            origin: [left, top],
            width: w,
        },
        height: h,
        jobs: jobs_count,
        stop,
    };
    let charge = |function: &Function, stats: &mut Stats| {
        stats.calculations = stats.calculations.saturating_add(
            (function.cost() as u64)
                .saturating_add(space.map_or(0, Space::cost))
                .saturating_mul((w * h) as u64),
        );
        if stats.calculations > opts.calculations {
            return Err(Error::Limit("cálculos de sombreado"));
        }
        Ok(())
    };
    let surface = |pixels| Surface {
        pixels: Arc::new(pixels),
        mesh: false,
    };
    let key = source.id().ok().map(|id| (id, inputs, channels));
    let known = key.and_then(|key| memory.find(key));
    if let Some(ready) = &known {
        charge(&ready.function, stats)?;
        match area.paint(ready) {
            // Alguna muestra necesita el programa entero, o falla de verdad.
            Err(error) if !matches!(error, Error::Cancelled) => {}
            result => {
                memory.hit();
                return result.map(surface);
            }
        }
    }
    let function = Function::load_with(
        doc,
        source,
        inputs,
        channels,
        stats,
        // El dispositivo puede arrancar mientras se analiza el programa.
        &|text| memory.link.foresee(text, w * h, jobs_count),
    )?;
    if known.is_none() {
        charge(&function, stats)?
    }
    let ready = Ready::new(function);
    let result = area.paint(&ready);
    if let Some(key) = key
        && known.is_none()
        && matches!(result, Ok(_) | Err(Error::Cancelled))
    {
        memory.keep(key, ready, opts.program_capacity())
    }
    result.map(surface)
}
/// Zona que se dibuja con una función.
struct Area<'a> {
    tone: Tone<'a>,
    #[cfg(feature = "offload")]
    engine: (&'a Document, &'a crate::native::offload::Link),
    grid: Grid<'a>,
    height: usize,
    jobs: usize,
    stop: &'a (dyn Fn() -> bool + Sync),
}
impl Area<'_> {
    fn paint(&self, ready: &Ready) -> Result<Vec<[u8; 4]>> {
        let grid = self.grid;
        let (w, h, stop) = (grid.width, self.height, self.stop);
        let mut output = vec![[0; 4]; w * h];
        let func = &ready.function;
        let cost = func.cost();
        let field = match (&ready.batch, &func.curve) {
            (Some(batch), Curve::Code(program, _)) => Some(Field {
                tone: self.tone,
                grid,
                function: func,
                program,
                batch,
            }),
            _ => None,
        };
        let simple = cost < 256 && matches!(grid.shape, Shape::Gradient { .. });
        // Un degradado sencillo cuesta unos nanosegundos por píxel.
        let jobs = if simple {
            self.jobs.min((w * h).div_ceil(1 << 14))
        } else {
            self.jobs
        };
        let factor = match jobs {
            1 => 1,
            _ if cost >= 256 => 12,
            // Los núcleos lentos toman menos bandas.
            _ if simple => 4,
            _ => 1,
        };
        let rows = h.div_ceil(jobs * factor);
        let band = w * rows;
        let unit = if field.is_some() {
            // Con decenas de miles de operaciones, una banda dura tanto que los
            // hilos no terminan a la vez. Unos milisegundos bastan para repartir.
            let blocks = (1.5e8 / (cost as f64 * LANES as f64)) as usize;
            LANES * blocks.clamp(1, band.div_ceil(LANES))
        } else {
            band
        };
        #[cfg(feature = "offload")]
        if let Some(field) = &field
            && split::raster(field, unit, self.jobs, &mut output, self.engine, stop)?
        {
            return Ok(output);
        }
        #[cfg(feature = "simd")]
        if field.is_none() && self.orbits(func, jobs, &mut output)? {
            return Ok(output);
        }
        let ramp = match grid.shape {
            Shape::Gradient { domain, .. } => ramp::Ramp::new(func, self.tone, *domain, w * h),
            Shape::Plane(_) => None,
        };
        let sweep = sweep::Sweep::new(&grid);
        let bands = std::sync::Mutex::new(output.chunks_mut(unit).enumerate());
        everywhere(jobs, &|| {
            let _stage = stage(Stage::Shade);
            // Fuera de sus extremos, un degradado repite el mismo parámetro.
            let mut last = (f64::NAN, [0; 4]);
            let mut exact = |at: f64| {
                if last.0 != at {
                    let mut value = [0.; CHANNELS];
                    let value = &mut value[..self.tone.channels];
                    func.evaluate(&mut [at, 0.], value)?;
                    last = (at, self.tone.color(value)?);
                }
                Ok::<_, Error>(last.1)
            };
            loop {
                let item = bands.lock().map_err(|_| Error::Render)?.next();
                let Some((i, pixels)) = item else {
                    return Ok(());
                };
                if let Some(field) = &field {
                    field.compute(i * unit, pixels, stop)?;
                    continue;
                }
                if let Some(sweep) = &sweep {
                    let [left, top] = grid.origin;
                    for (y, row) in pixels.chunks_mut(w).enumerate() {
                        if stop() {
                            return Err(Error::Cancelled);
                        }
                        let y = top + i * rows + y;
                        for (k, run) in row.chunks_mut(sweep::RUN).enumerate() {
                            let values = sweep.run([left + k * sweep::RUN, y]);
                            for (pixel, at) in run.iter_mut().zip(values) {
                                if at.is_nan() {
                                    continue;
                                }
                                *pixel = match ramp.as_ref().and_then(|r| r.color(at)) {
                                    Some(color) => color,
                                    None => exact(at)?,
                                };
                            }
                        }
                    }
                    continue;
                }
                let inputs = grid.walk(i * unit);
                for (j, (pixel, input)) in pixels.iter_mut().zip(inputs).enumerate() {
                    if j % 256 == 0 && stop() {
                        return Err(Error::Cancelled);
                    }
                    if let Some(args) = input {
                        if let Some(color) = ramp.as_ref().and_then(|r| r.color(args[0])) {
                            *pixel = color;
                            continue;
                        }
                        let mut value = [0.; CHANNELS];
                        func.evaluate(&mut { args }, &mut value[..self.tone.channels])?;
                        *pixel = self.tone.color(&value)?
                    }
                }
            }
        })?;
        Ok(output)
    }
}
impl Function {
    /// Entradas a partir de un píxel, dentro del dominio de la función.
    fn points(&self, grid: &Grid, from: usize) -> impl Iterator<Item = Option<Point>> {
        grid.walk(from).map(|input| {
            let mut point = input?;
            for (v, &[l, r]) in point.iter_mut().zip(&self.domain) {
                *v = v.clamp(l, r)
            }
            Some(point)
        })
    }
    fn color(&self, tone: Tone, mut value: [f64; 4]) -> Result<[u8; 4]> {
        for (v, &[l, r]) in value.iter_mut().zip(&self.range) {
            *v = v.clamp(l, r)
        }
        tone.color(&value)
    }
}
/// Ejecuta el mismo trabajo en varios hilos, incluido el actual.
fn everywhere(jobs: usize, run: &(dyn Fn() -> Result<()> + Sync)) -> Result<()> {
    std::thread::scope(|scope| {
        let mut list = vec![];
        for _ in 1..jobs {
            list.push(std::thread::Builder::new().spawn_scoped(scope, run)?);
        }
        run()?;
        for job in list {
            job.join().map_err(|_| Error::Render)??
        }
        Ok(())
    })
}

/// Relación entre los píxeles de la imagen, por filas, y el sombreado.
#[derive(Clone, Copy)]
struct Grid<'a> {
    shape: &'a Shape,
    inverse: Matrix,
    origin: [usize; 2],
    width: usize,
}
impl Grid<'_> {
    /// Entradas de la función en el centro de cada píxel a partir de uno. No la
    /// hay donde el sombreado no cubre.
    fn walk(&self, first: usize) -> impl Iterator<Item = Option<Point>> {
        // El índice de la banda es local, pero el centro de cada píxel se
        // transforma en las mismas coordenadas que en la superficie entera.
        let [left, top] = self.origin;
        let mut x = left + first % self.width;
        let mut y = top + first / self.width;
        std::iter::repeat_with(move || {
            let center = [x as f64 + 0.5, y as f64 + 0.5];
            x += 1;
            if x == left + self.width {
                (x, y) = (left, y + 1)
            }
            self.shape.at(self.inverse.map(center))
        })
    }
}
/// Función con un prefijo entero que se evalúa por bloques de muestras.
#[derive(Clone, Copy)]
struct Field<'a> {
    tone: Tone<'a>,
    grid: Grid<'a>,
    function: &'a Function,
    program: &'a Program,
    batch: &'a Batch,
}
impl Field<'_> {
    fn compute(
        &self,
        from: usize,
        pixels: &mut [[u8; 4]],
        stop: &dyn Fn() -> bool,
    ) -> Result<usize> {
        self.paint(from, pixels, |points, values, channels| {
            self.batch.run(self.program, points, values, channels, stop)
        })
    }
    /// Reúne las muestras válidas en bloques, las evalúa y escribe su color.
    /// Devuelve cuántas eran válidas.
    fn paint(
        &self,
        from: usize,
        pixels: &mut [[u8; 4]],
        mut eval: impl FnMut(&[Point], &mut [[f64; 4]], usize) -> Result<()>,
    ) -> Result<usize> {
        let channels = self.function.range.len();
        let points = self.function.points(&self.grid, from).take(pixels.len());
        let mut inputs = points.enumerate().filter_map(|(k, p)| Some((k, p?)));
        let mut places = [0; LANES];
        let mut points = [[0.; 2]; LANES];
        let mut values = [[0.; 4]; LANES];
        let mut total = 0;
        loop {
            let mut n = 0;
            for ((place, point), input) in places.iter_mut().zip(&mut points).zip(&mut inputs) {
                (*place, *point) = input;
                n += 1;
            }
            if n == 0 {
                return Ok(total);
            }
            total += n;
            eval(&points[..n], &mut values[..n], channels)?;
            for (&place, &value) in places[..n].iter().zip(&values) {
                pixels[place] = self.function.color(self.tone, value)?
            }
        }
    }
    /// Escribe el color de unos píxeles cuyo prefijo ya está calculado.
    #[cfg(feature = "offload")]
    fn complete(&self, from: usize, pixels: &mut [[u8; 4]], mut states: &[u32]) -> Result<()> {
        let whole = states.len() == pixels.len();
        let mut eval = |values: &mut [[f64; 4]], channels| {
            let split = states.split_at_checked(values.len());
            let (head, rest) = split.ok_or(Error::Render)?;
            states = rest;
            self.batch.finish(self.program, head, values, channels)
        };
        if !whole {
            self.paint(from, pixels, |_, values, channels| eval(values, channels))?;
            return Ok(());
        }
        // El sombreado los cubre todos, así que no hay que volver a situarlos.
        let mut values = [[0.; 4]; LANES];
        for block in pixels.chunks_mut(LANES) {
            let values = &mut values[..block.len()];
            eval(values, self.function.range.len())?;
            for (pixel, &value) in block.iter_mut().zip(&*values) {
                *pixel = self.function.color(self.tone, value)?
            }
        }
        Ok(())
    }
}
