//! Funciones PDF de los tipos 0, 2, 3 y 4 (ISO 32000-2, 7.10): su carga, su
//! coste y su evaluación. Las usan los espacios de color con transformación de
//! tinta, los sombreados y las funciones de transferencia.
use crate::native::calc::{Program, repeat::Repeated};
#[cfg(feature = "flate")]
use crate::native::filters;
use crate::native::{Document, Error, Result, Stats};
use centollo_raster::{Point, byte64};
use centollo_syntax::{Dict, Keys, Value};

mod functions;
/// Componentes de color que admite una función.
const CHANNELS: usize = super::INKS;
enum Curve {
    Table(functions::Table),
    Segments(functions::Segments),
    Power {
        first: Vec<f64>,
        last: Vec<f64>,
        exponent: f64,
    },
    Code(Program, Option<Box<Repeated>>),
    /// Una función por componente.
    Joined(Vec<Function>),
}
pub(in crate::native) struct Function {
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
    pub(in crate::native) fn load(
        doc: &Document,
        v: &Value,
        inputs: usize,
        outputs: usize,
        stats: &mut Stats,
    ) -> Result<Self> {
        Self::load_with(doc, v, inputs, outputs, stats, &|_| {})
    }
    pub(in crate::native) fn load_with(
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
                if doc.preview() {
                    p.tolerate();
                }
                let repeated = if inputs <= 2 {
                    Repeated::compile(&p, inputs)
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
    /// Intervalo de cada entrada.
    pub(in crate::native) fn domain(&self) -> &[[f64; 2]] {
        &self.domain
    }
    /// Intervalo de cada salida.
    pub(in crate::native) fn range(&self) -> &[[f64; 2]] {
        &self.range
    }
    /// El programa de una función de calculadora, con sus bloques repetidos si
    /// se han reconocido. Nada si la función es de otro tipo.
    pub(in crate::native) fn program(&self) -> Option<(&Program, Option<&Repeated>)> {
        match &self.curve {
            Curve::Code(program, repeated) => Some((program, repeated.as_deref())),
            _ => None,
        }
    }
    /// Se queda con lo que hace falta para evaluar un programa ya analizado.
    /// Con `prefix`, la posición donde acaba lo que un lote lleva en sus
    /// constantes, descarta esa parte y los bloques repetidos, que el lote
    /// sustituye. Sin él descarta la parte que ya está en los bloques. Si una
    /// muestra necesitara lo descartado, su evaluación fallaría.
    pub(in crate::native) fn reduce(&mut self, prefix: Option<usize>) {
        if let Curve::Code(program, repeated) = &mut self.curve {
            if let Some(end) = prefix {
                *repeated = None;
                program.discard(end)
            } else if let Some(repeated) = repeated {
                program.discard(repeated.end())
            }
        }
    }
    /// Función exponencial entre dos colores, de 0 a 1.
    #[cfg(all(test, feature = "icc"))]
    pub(in crate::native) fn power(first: &[f64], last: &[f64], exponent: f64) -> Self {
        Self {
            domain: vec![[0., 1.]],
            range: vec![[0., 1.]; first.len()],
            curve: Curve::Power {
                first: first.to_vec(),
                last: last.to_vec(),
                exponent,
            },
        }
    }
    pub(in crate::native) fn cost(&self) -> usize {
        match &self.curve {
            Curve::Code(p, _) => p.len(),
            Curve::Table(t) => self.range.len().saturating_mul(t.nodes),
            Curve::Segments(s) => s.cost(),
            Curve::Joined(parts) => parts.iter().map(Self::cost).sum(),
            _ => 1,
        }
    }
    pub(in crate::native) fn sample(&self, args: Point) -> Result<[u8; 4]> {
        self.tint(&mut { args })
    }
    pub(in crate::native) fn tint_components(&self, args: &mut [f64]) -> Result<[f64; 4]> {
        let mut c = [0.; 4];
        let out = c.get_mut(..self.range.len());
        self.evaluate(args, out.ok_or(Error::Pdf("salidas de función"))?)?;
        Ok(c)
    }
    pub(in crate::native) fn tint(&self, args: &mut [f64]) -> Result<[u8; 4]> {
        rgb(&self.tint_components(args)?[..self.range.len()])
    }
    pub(in crate::native) fn evaluate(&self, args: &mut [f64], c: &mut [f64]) -> Result<()> {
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
impl Function {
    /// Parámetros entre los que cada componente solo crece o solo decrece. Nada
    /// si no se conocen o si son más de `most`.
    pub(in crate::native) fn cuts(&self, out: &mut Vec<f64>, most: usize) -> Option<()> {
        match &self.curve {
            Curve::Power { exponent, .. } => {
                (self.domain[0][0] >= 0. && *exponent > 0. && exponent.is_finite()).then_some(())?
            }
            Curve::Table(table) => table.cuts(self.domain[0], out, most)?,
            Curve::Segments(segments) => segments.cuts(out, most)?,
            Curve::Joined(parts) => parts.iter().try_for_each(|part| part.cuts(out, most))?,
            Curve::Code(..) => return None,
        }
        (out.len() <= most).then_some(())
    }
}
pub(in crate::native) fn rgb(values: &[f64]) -> Result<[u8; 4]> {
    let [r, g, b] = match *values {
        [v] => [v; 3],
        [r, g, b] => [r, g, b],
        #[cfg(feature = "icc")]
        [r, g, b, k] => {
            let [r, g, b] = super::icc::Profile::cmyk([r, g, b, k])?;
            return Ok([r, g, b, 255]);
        }
        #[cfg(not(feature = "icc"))]
        [r, g, b, k] => [r, g, b].map(|v| 1. - (v + k)),
        _ => return Err(Error::Pdf("componentes de color")),
    }
    .map(byte);
    Ok([r, g, b, 255])
}
pub(in crate::native) fn byte(v: f64) -> u8 {
    byte64(v * 255.)
}
pub(in crate::native) fn stream(
    doc: &Document,
    v: &Value,
    d: &Dict,
    stats: &mut Stats,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<u8>> {
    let opts = doc.options();
    let left = opts
        .decoded_bytes
        .saturating_sub(stats.bytes_decoded)
        .min(opts.surface_bytes as u64);
    let range = doc
        .object(v.id()?)?
        .stream
        .ok_or(Error::Pdf("flujo de sombreado"))?;
    let source =
        doc.index()
            .stream_data(doc.bytes(), v.id()?, d, range.clone(), opts.surface_bytes)?;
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
                doc.bytes()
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
