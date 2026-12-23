use super::calc::lanes::{Batch, LANES};
use super::{Document, Error, Result, Stats, calc::Program, filters};
use crate::trace::{Stage, stage};
use centollo_raster::{Matrix, Point, byte64};
use centollo_syntax::{Dict, Keys, Value};
use std::sync::Arc;
pub(super) type Pixels = Arc<Vec<[u8; 4]>>;

mod functions;
mod mesh;
mod programs;
pub(super) use programs::Memory;
use programs::Ready;
#[cfg(feature = "offload")]
mod split;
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
            remaining: 256,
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
                doc, d, domain[0], outputs, stats, depth, loading,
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
                (loading.program)(&data);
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
    .map(byte);
    Ok([r, g, b, 255])
}
fn byte(v: f64) -> u8 {
    byte64(v * 255.)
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
    memory: &Memory,
) -> Result<Surface> {
    let _stage = stage(Stage::Shade);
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
    if matches!(ty, 4..=7) {
        if channels != 3 || d.opt("Function").is_some() {
            return Err(Error::Unsupported("color de malla"));
        }
        let bytes = stream(doc, v, d, stats, stop)?;
        let _stage = stage(Stage::Mesh);
        let mut output = vec![[0; 4]; w * h];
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
    // Las funciones con ramas pueden costar mucho más en el centro.
    // Repartir bandas pequeñas en orden de demanda sin compartir píxeles.
    let jobs_count = stats.max_workers.clamp(1, 32).min(h);
    let source = d.req("Function")?;
    let inputs = if ty == 1 { 2 } else { 1 };
    let area = Area {
        #[cfg(feature = "offload")]
        engine: (doc, &memory.link),
        shape: &shape,
        inverse: inv,
        size: [w, h],
        jobs: jobs_count,
        stop,
    };
    let charge = |function: &Function, stats: &mut Stats| {
        stats.calculations = stats
            .calculations
            .saturating_add((function.cost() as u64).saturating_mul((w * h) as u64));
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
    #[cfg(feature = "offload")]
    engine: (&'a Document, &'a crate::native::offload::Link),
    shape: &'a Shape,
    inverse: Matrix,
    size: [usize; 2],
    jobs: usize,
    stop: &'a (dyn Fn() -> bool + Sync),
}
impl Area<'_> {
    fn paint(&self, ready: &Ready) -> Result<Vec<[u8; 4]>> {
        let ([w, h], stop) = (self.size, self.stop);
        let mut output = vec![[0; 4]; w * h];
        let func = &ready.function;
        let cost = func.cost();
        let grid = Grid {
            shape: self.shape,
            inverse: self.inverse,
            width: w,
        };
        let field = match (&ready.batch, &func.curve) {
            (Some(batch), Curve::Code(program, _)) => Some(Field {
                grid,
                function: func,
                program,
                batch,
            }),
            _ => None,
        };
        let factor = if cost >= 256 && self.jobs > 1 { 12 } else { 1 };
        let band = w * h.div_ceil(self.jobs * factor);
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
        let bands = std::sync::Mutex::new(output.chunks_mut(unit).enumerate());
        everywhere(self.jobs, &|| {
            let _stage = stage(Stage::Shade);
            loop {
                let item = bands.lock().map_err(|_| Error::Render)?.next();
                let Some((i, pixels)) = item else {
                    return Ok(());
                };
                if let Some(field) = &field {
                    field.compute(i * unit, pixels, stop)?;
                    continue;
                }
                let inputs = grid.walk(i * unit);
                for (j, (pixel, input)) in pixels.iter_mut().zip(inputs).enumerate() {
                    if j % 256 == 0 && stop() {
                        return Err(Error::Cancelled);
                    }
                    if let Some(args) = input {
                        *pixel = func.sample(args)?
                    }
                }
            }
        })?;
        Ok(output)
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
    width: usize,
}
impl Grid<'_> {
    /// Entradas de la función en el centro de cada píxel a partir de uno. No la
    /// hay donde el sombreado no cubre.
    fn walk(&self, first: usize) -> impl Iterator<Item = Option<Point>> {
        let (mut x, mut y) = (first % self.width, first / self.width);
        std::iter::repeat_with(move || {
            let center = [x as f64 + 0.5, y as f64 + 0.5];
            x += 1;
            if x == self.width {
                (x, y) = (0, y + 1)
            }
            self.shape.at(self.inverse.map(center))
        })
    }
}
/// Función con un prefijo entero que se evalúa por bloques de muestras.
#[derive(Clone, Copy)]
struct Field<'a> {
    grid: Grid<'a>,
    function: &'a Function,
    program: &'a Program,
    batch: &'a Batch,
}
impl Field<'_> {
    /// Entradas a partir de un píxel, dentro del dominio de la función.
    fn points(&self, from: usize) -> impl Iterator<Item = Option<Point>> {
        self.grid.walk(from).map(|input| {
            let mut point = input?;
            for (v, &[l, r]) in point.iter_mut().zip(&self.function.domain) {
                *v = v.clamp(l, r)
            }
            Some(point)
        })
    }
    fn color(&self, mut value: [f64; 4]) -> Result<[u8; 4]> {
        let range = &self.function.range;
        for (v, &[l, r]) in value.iter_mut().zip(range) {
            *v = v.clamp(l, r)
        }
        rgb(value, range.len())
    }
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
        let points = self.points(from).take(pixels.len());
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
                pixels[place] = self.color(value)?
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
                *pixel = self.color(value)?
            }
        }
        Ok(())
    }
}
