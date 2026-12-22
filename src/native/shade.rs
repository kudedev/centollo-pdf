use super::{Document, Error, Result, Stats, calc::Program, filters};
use centollo_raster::{Matrix, Point};
use centollo_syntax::{Dict, Keys, Value};
use std::sync::Arc;
pub(super) type Pixels = Arc<Vec<[u8; 4]>>;

mod functions;
mod mesh;
enum Curve {
    Table(functions::Table),
    Segments(functions::Segments),
    Power {
        first: [f64; 4],
        last: [f64; 4],
        exponent: f64,
    },
    Code(Program, Option<super::calc::repeat::Repeated>),
}
pub(super) struct Function {
    domain: Vec<[f64; 2]>,
    range: Vec<[f64; 2]>,
    curve: Curve,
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
        Self::load_at(doc, v, inputs, outputs, stats, 0, &mut 256)
    }
    fn load_at(
        doc: &Document,
        v: &Value,
        inputs: usize,
        outputs: usize,
        stats: &mut Stats,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<Self> {
        if depth > 16 || *remaining == 0 {
            return Err(Error::Limit("funciones anidadas"));
        }
        *remaining -= 1;
        let value = doc.resolve(v)?;
        let d = value.dict()?;
        let domain = intervals(d.req("Domain")?, inputs)?;
        let range = if let Some(r) = d.opt("Range") {
            intervals(r, outputs)?
        } else {
            vec![[0., 1.]; outputs]
        };
        let curve = match d.req("FunctionType")?.uint()? {
            0 if d.opt("Range").is_some() => {
                Curve::Table(functions::Table::load(doc, v, d, inputs, &range, stats)?)
            }
            3 if inputs == 1 => Curve::Segments(functions::Segments::load(
                doc, d, domain[0], outputs, stats, depth, remaining,
            )?),
            2 if inputs == 1 => {
                let colors = |key: &str, val: f64| -> Result<[f64; 4]> {
                    let mut c = [val; 4];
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
                let p = Program::parse(&data)?;
                let repeated = if inputs <= 2 {
                    super::calc::repeat::Repeated::compile(&p, inputs)
                } else {
                    None
                };
                Curve::Code(p, repeated)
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
            Curve::Table(_) => self.range.len() << self.domain.len().max(2),
            Curve::Segments(s) => s.cost(),
            _ => 1,
        }
    }
    pub(super) fn sample(&self, args: Point) -> Result<[u8; 4]> {
        rgb(self.eval(args)?, self.range.len())
    }
    pub(super) fn tint_components(&self, mut args: [f64; 8]) -> Result<[f64; 4]> {
        self.evaluate(&mut args)
    }
    pub(super) fn tint(&self, args: [f64; 8]) -> Result<[u8; 4]> {
        rgb(self.tint_components(args)?, self.range.len())
    }
    fn eval(&self, mut args: Point) -> Result<[f64; 4]> {
        self.evaluate(&mut args)
    }
    fn evaluate(&self, args: &mut [f64]) -> Result<[f64; 4]> {
        if self.domain.len() > args.len() || args.len() < 2 {
            return Err(Error::Pdf("entradas de función"));
        }
        for (x, &[a, b]) in args.iter_mut().zip(&self.domain) {
            *x = x.clamp(a, b)
        }
        let mut c = [0.; 4];
        match &self.curve {
            Curve::Segments(s) => c = s.eval(args[0])?,
            Curve::Table(t) => t.eval(args, &self.domain, &mut c),
            Curve::Power {
                first,
                last,
                exponent,
            } => {
                let t = args[0].powf(*exponent);
                for i in 0..4 {
                    c[i] = first[i] + t * (last[i] - first[i])
                }
            }
            Curve::Code(program, Some(b)) => b.run(
                program,
                &args[..self.domain.len()],
                &mut c[..self.range.len()],
            )?,
            Curve::Code(program, None) => {
                program.run(&args[..self.domain.len()], &mut c[..self.range.len()])?
            }
        }
        for (v, &[l, r]) in c.iter_mut().zip(&self.range) {
            *v = v.clamp(l, r)
        }
        Ok(c)
    }
}
fn rgb([r, g, b, k]: [f64; 4], channels: usize) -> Result<[u8; 4]> {
    let [r, g, b] = match channels {
        1 => [r; 3],
        3 => [r, g, b],
        #[cfg(feature = "icc")]
        _ => {
            let [r, g, b] = super::images::icc::Profile::cmyk([r, g, b, k])?;
            return Ok([r, g, b, 255]);
        }
        #[cfg(not(feature = "icc"))]
        _ => [r, g, b].map(|v| 1. - (v + k)),
    }
    .map(|v| (v * 255.).round() as u8);
    Ok([r, g, b, 255])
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
        None => filters::decode(d, encoded, left as usize)?,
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
fn components(d: &Dict) -> Result<usize> {
    match d.req("ColorSpace")?.name()? {
        b"DeviceGray" => Ok(1),
        b"DeviceRGB" => Ok(3),
        b"DeviceCMYK" => Ok(4),
        _ => Err(Error::Unsupported("color de sombreado")),
    }
}

pub(super) fn background(doc: &Document, v: &Value) -> Result<Option<[u8; 4]>> {
    let value = doc.resolve(v)?;
    let d = value.dict()?;
    let Some(bg) = d.opt("Background") else {
        return Ok(None);
    };
    let value = doc.resolve(bg)?;
    let values = value.array()?;
    if values.len() != components(d)? {
        return Err(Error::Pdf("fondo de sombreado"));
    }
    let mut color = [0.; 4];
    for (dst, src) in color.iter_mut().zip(values) {
        *dst = src.number()?.clamp(0., 1.);
    }
    Ok(Some(rgb(color, values.len())?))
}

pub(super) fn raster(
    doc: &Document,
    v: &Value,
    m: Matrix,
    (w, h): (usize, usize),
    stats: &mut Stats,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Surface> {
    let value = doc.resolve(v)?;
    let d = value.dict()?;
    let ty = d.req("ShadingType")?.uint()?;
    let channels = components(d)?;
    if d.opt("BBox").is_some() {
        return Err(Error::Unsupported("BBox de sombreado"));
    }
    let opts = &doc.0.options;
    if w * h > opts.surface_bytes / 4 {
        return Err(Error::Limit("sombreado"));
    }
    let mut output = vec![[0; 4]; w * h];
    if matches!(ty, 4..=7) {
        if channels != 3 || d.opt("Function").is_some() {
            return Err(Error::Unsupported("color de malla"));
        }
        let bytes = stream(doc, v, d, stats, stop)?;
        mesh::draw(
            &mut output,
            w,
            d,
            m,
            &bytes,
            (stats.max_workers, opts.surface_bytes),
            stop,
        )?;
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
    let func = Function::load(
        doc,
        d.req("Function")?,
        if ty == 1 { 2 } else { 1 },
        channels,
        stats,
    )?;
    let cost = func.cost();
    stats.calculations = stats
        .calculations
        .saturating_add((cost as u64).saturating_mul((w * h) as u64));
    if stats.calculations > opts.calculations {
        return Err(Error::Limit("cálculos de sombreado"));
    }
    use super::calc::lanes::{Batch, LANES};
    let batch = if let Curve::Code(p, _) = &func.curve {
        Batch::compile(p, &func.domain)
    } else {
        None
    };
    let batch = &batch;
    // Las funciones con ramas pueden costar mucho más en el centro.
    // Repartir bandas pequeñas en orden de demanda sin compartir píxeles.
    let jobs_count = stats.max_workers.clamp(1, 32).min(h);
    let factor = if cost >= 256 && jobs_count > 1 { 12 } else { 1 };
    let rows = h.div_ceil(jobs_count * factor);
    let work = std::sync::Mutex::new(output.chunks_mut(w * rows).enumerate());
    let work = &work;
    let func = &func;
    let shape = &shape;
    let run = move || -> Result<()> {
        loop {
            let item = work.lock().map_err(|_| Error::Render)?.next();
            let Some((i, pixels)) = item else {
                return Ok(());
            };
            if let (Some(batch), Curve::Code(p, _)) = (batch, &func.curve) {
                let mut points = [[0.; 2]; LANES];
                let mut result = [[0.; 4]; LANES];
                for (block, chunk) in pixels.chunks_mut(LANES).enumerate() {
                    let mut valid = [false; LANES];
                    for k in 0..chunk.len() {
                        let j = block * LANES + k;
                        let q = inv.map([(j % w) as f64 + 0.5, (i * rows + j / w) as f64 + 0.5]);
                        if let Some(mut pt) = shape.at(q) {
                            for (v, &[l, r]) in pt.iter_mut().zip(&func.domain) {
                                *v = v.clamp(l, r)
                            }
                            points[k] = pt;
                            valid[k] = true;
                        }
                    }
                    batch.run(
                        p,
                        &points[..chunk.len()],
                        &mut result[..chunk.len()],
                        channels,
                        stop,
                    )?;
                    for (k, c) in chunk.iter_mut().enumerate() {
                        if valid[k] {
                            for (v, &[l, r]) in result[k].iter_mut().zip(&func.range) {
                                *v = v.clamp(l, r)
                            }
                            *c = rgb(result[k], channels)?
                        }
                    }
                }
                continue;
            }
            for (j, pixel) in pixels.iter_mut().enumerate() {
                if j % 256 == 0 && stop() {
                    return Err(Error::Cancelled);
                }
                let p = inv.map([(j % w) as f64 + 0.5, (i * rows + j / w) as f64 + 0.5]);
                if let Some(args) = shape.at(p) {
                    *pixel = func.sample(args)?
                }
            }
        }
    };
    std::thread::scope(|scope| -> Result<()> {
        let mut jobs = vec![];
        for _ in 1..jobs_count {
            jobs.push(std::thread::Builder::new().spawn_scoped(scope, run)?);
        }
        run()?;
        for job in jobs {
            job.join().map_err(|_| Error::Render)??
        }
        Ok(())
    })?;
    Ok(Surface {
        pixels: Arc::new(output),
        mesh: false,
    })
}
