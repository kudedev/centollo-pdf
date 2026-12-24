//! Interpolación multilineal para una a ocho dimensiones. El primer
//! índice de la tabla es el que varía más rápido. Se conserva la precisión
//! hasta la conversión final al espacio de salida.
use super::*;

fn pairs(v: &Value, count: usize) -> Result<Vec<[f64; 2]>> {
    let (pairs, remainder) = v.array()?.as_chunks::<2>();
    if !remainder.is_empty() || pairs.len() != count {
        return Err(Error::Pdf("Encode o Decode"));
    }
    pairs
        .iter()
        .map(|[a, b]| Ok([a.number()?, b.number()?]))
        .collect()
}
fn map(v: f64, [lo, hi]: [f64; 2], [a, b]: [f64; 2]) -> f64 {
    if lo == hi {
        a
    } else {
        a + (v - lo) / (hi - lo) * (b - a)
    }
}

pub(super) struct Table {
    size: Vec<usize>,
    bits: usize,
    encode: Vec<[f64; 2]>,
    decode: Vec<[f64; 2]>,
    data: Vec<u8>,
    /// Order 3 en alguna dimensión con cuatro muestras o más.
    pub cubic: bool,
    /// Muestras que intervienen en cada valor.
    pub nodes: usize,
}
impl Table {
    pub fn load(
        doc: &Document,
        v: &Value,
        d: &Dict,
        inputs: usize,
        range: &[[f64; 2]],
        stats: &mut Stats,
    ) -> Result<Self> {
        let cubic = match d.opt("Order").map(Value::uint).transpose()? {
            None | Some(1) => false,
            Some(3) => true,
            _ => return Err(Error::Pdf("Order de función")),
        };
        let bits = d.req("BitsPerSample")?.uint()?;
        if !matches!(bits, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32) {
            return Err(Error::Pdf("BitsPerSample"));
        }
        let a = d.req("Size")?.array()?;
        if a.len() != inputs || !(1..=super::CHANNELS).contains(&inputs) {
            return Err(Error::Pdf("Size de función"));
        }
        let mut size = vec![1; inputs.max(2)];
        for (n, v) in size.iter_mut().zip(a) {
            *n = v.uint()?;
            if *n == 0 {
                return Err(Error::Pdf("dimensiones de función"));
            }
        }
        let bytes = size
            .iter()
            .copied()
            .try_fold(1usize, usize::checked_mul)
            .and_then(|n| n.checked_mul(bits * range.len()))
            .ok_or(Error::TooLarge)?
            .div_ceil(8);
        if bytes > doc.0.options.surface_bytes {
            return Err(Error::Limit("tabla de función"));
        }
        let encode = if let Some(v) = d.opt("Encode") {
            pairs(v, inputs)?
        } else {
            size[..inputs]
                .iter()
                .map(|n| [0., (n - 1) as f64])
                .collect()
        };
        let decode = if let Some(v) = d.opt("Decode") {
            pairs(v, range.len())?
        } else {
            range.to_vec()
        };
        let data = stream(doc, v, d, stats, &|| false)?;
        if data.len() < bytes {
            return Err(Error::Pdf("longitud de tabla de función"));
        }
        let cubic = cubic && size.iter().any(|&n| n >= 4);
        // Nunca más que las muestras de la tabla, que ya están acotadas.
        let node = |n: &usize| if cubic && *n >= 4 { 4 } else { 2.min(*n) };
        Ok(Self {
            cubic,
            nodes: size.iter().map(node).product(),
            size,
            bits,
            encode,
            decode,
            data,
        })
    }
    fn value(&self, index: usize) -> f64 {
        if self.bits == 8 {
            return self.data[index] as f64 / 255.;
        }
        let mut value = 0u32;
        let start = index * self.bits;
        for i in start..start + self.bits {
            value = (value << 1) | u32::from((self.data[i / 8] >> (7 - i % 8)) & 1);
        }
        value as f64 / ((1u64 << self.bits) - 1) as f64
    }
    /// Interpolación con N dimensiones como mucho. Con Order 3, un spline de
    /// Catmull-Rom en cada una. Con menos de cuatro muestras es lineal
    /// (ISO 32000-2, 7.10.2). La norma no fija la curva y esta es la que
    /// también usa Ghostscript.
    fn spline<const N: usize>(&self, args: &[f64], domain: &[[f64; 2]], dest: &mut [f64]) {
        let mut nodes = [[(0usize, 0.); 4]; N];
        let mut stride = self.decode.len();
        for (i, &interval) in domain.iter().enumerate() {
            let last = self.size[i] - 1;
            let at = map(args[i], interval, self.encode[i]).clamp(0., last as f64);
            let low = (at as usize).min(last.saturating_sub(1));
            let t = at - low as f64;
            let weights = if last < 3 || !self.cubic {
                [0., 1. - t, t, 0.]
            } else {
                [
                    t * (t * (2. - t) - 1.) / 2.,
                    (t * t * (3. * t - 5.) + 2.) / 2.,
                    t * (t * (4. - 3. * t) + 1.) / 2.,
                    t * t * (t - 1.) / 2.,
                ]
            };
            nodes[i] = std::array::from_fn(|k| {
                let index = (low + k).saturating_sub(1).min(last);
                (index * stride, weights[k])
            });
            stride *= self.size[i];
        }
        for (k, (dest, &[lo, hi])) in dest.iter_mut().zip(&self.decode).enumerate() {
            let value = self.blend(&nodes[..domain.len()], k);
            *dest = lo + value * (hi - lo)
        }
    }
    fn blend(&self, nodes: &[[(usize, f64); 4]], index: usize) -> f64 {
        let Some((first, rest)) = nodes.split_first() else {
            return self.value(index);
        };
        let used = first.iter().filter(|(_, weight)| *weight != 0.);
        used.map(|(offset, weight)| weight * self.blend(rest, index + offset))
            .sum()
    }
    // Hasta 256 esquinas. Las dimensiones con fracción nula no
    // duplican el trabajo y el presupuesto cubre el peor caso.
    fn multidimensional(&self, args: &[f64], domain: &[[f64; 2]], dest: &mut [f64]) {
        let mut corners = [(0usize, 0.); 256];
        corners[0].1 = 1.;
        let mut count = 1;
        let mut stride = self.decode.len();
        for (i, &interval) in domain.iter().enumerate() {
            let last = self.size[i] - 1;
            let at = map(args[i], interval, self.encode[i]).clamp(0., last as f64);
            let low = at as usize;
            let fraction = at.fract();
            let split = low < last && fraction > 0.;
            for j in 0..count {
                let (offset, weight) = corners[j];
                let base = offset + low * stride;
                corners[j] = (
                    base,
                    if split {
                        weight * (1. - fraction)
                    } else {
                        weight
                    },
                );
                if split {
                    corners[j + count] = (base + stride, weight * fraction);
                }
            }
            if split {
                count *= 2;
            }
            stride *= self.size[i];
        }
        for (k, &[lo, hi]) in self.decode.iter().enumerate() {
            let value = corners[..count]
                .iter()
                .map(|&(i, w)| w * self.value(i + k))
                .sum::<f64>();
            dest[k] = lo + value * (hi - lo)
        }
    }
    /// Entradas en las que cambia de tramo recto una tabla de una dimensión.
    pub fn cuts(&self, domain: [f64; 2], out: &mut Vec<f64>, most: usize) -> Option<()> {
        let last = self.size[0] - 1;
        if self.cubic || self.encode.len() != 1 || last > most {
            return None;
        }
        let [a, b] = self.encode[0];
        // Con los dos extremos iguales toda la entrada da el mismo valor.
        if a != b {
            out.extend((0..=last).map(|i| map(i as f64, [a, b], domain)));
        }
        Some(())
    }
    pub fn eval(&self, args: &[f64], domain: &[[f64; 2]], dest: &mut [f64]) {
        if domain.len() > 8 {
            return self.spline::<{ super::CHANNELS }>(args, domain, dest);
        }
        if self.cubic {
            return self.spline::<8>(args, domain, dest);
        }
        if domain.len() > 2 {
            return self.multidimensional(args, domain, dest);
        }
        let mut pos = [[0; 2]; 2];
        let mut frac = [0.; 2];
        for i in 0..domain.len() {
            let last = self.size[i] - 1;
            let x = map(args[i], domain[i], self.encode[i]).clamp(0., last as f64);
            pos[i] = [x as usize, (x as usize + 1).min(last)];
            frac[i] = x.fract();
        }
        for (k, &[lo, hi]) in self.decode.iter().enumerate() {
            let row = |y| {
                let at = |x: usize| self.value((y * self.size[0] + x) * self.decode.len() + k);
                let [a, b] = pos[0].map(at);
                a + (b - a) * frac[0]
            };
            let [a, b] = pos[1].map(row);
            dest[k] = lo + (a + (b - a) * frac[1]) * (hi - lo)
        }
    }
}

pub(super) struct Segments {
    bounds: Vec<f64>,
    encode: Vec<[f64; 2]>,
    functions: Vec<Function>,
}
impl Segments {
    pub fn load(
        doc: &Document,
        d: &Dict,
        domain: [f64; 2],
        outputs: usize,
        stats: &mut Stats,
        depth: usize,
        loading: &mut Loading,
    ) -> Result<Self> {
        // No copiar árboles de subfunciones directos en cada nivel.
        let array = |key| -> Result<std::borrow::Cow<'_, Value>> {
            let value = d.req(key)?;
            Ok(if matches!(value, Value::Ref(_)) {
                std::borrow::Cow::Owned(doc.resolve(value)?)
            } else {
                std::borrow::Cow::Borrowed(value)
            })
        };
        let functions = array("Functions")?;
        let items = functions.array()?;
        let n = items.len();
        if n == 0 || n > loading.remaining {
            return Err(Error::Limit("subfunciones"));
        }
        let limits = array("Bounds")?;
        let limits = limits.array()?;
        if limits.len() != n - 1 {
            return Err(Error::Pdf("tramos de función"));
        }
        let mut bounds = vec![domain[0]];
        for b in limits {
            let v = b.number()?;
            // Los tramos de ancho cero se saltan con partition_point.
            if v < *bounds.last().unwrap() || v > domain[1] {
                return Err(Error::Pdf("Bounds de función"));
            }
            bounds.push(v)
        }
        bounds.push(domain[1]);
        let mut encode = pairs(array("Encode")?.as_ref(), n)?;
        let mut functions: Vec<_> = items
            .iter()
            .map(|item| Function::load_at(doc, item, 1, outputs, stats, depth + 1, loading))
            .collect::<Result<_>>()?;
        // En el extremo derecho se usa el último tramo de ancho positivo.
        while functions.len() > 1 && bounds[functions.len() - 1] == domain[1] {
            functions.pop();
            bounds.pop();
            encode.pop();
        }
        Ok(Self {
            bounds,
            encode,
            functions,
        })
    }
    /// Límites de los tramos y cortes de sus funciones.
    pub fn cuts(&self, out: &mut Vec<f64>, most: usize) -> Option<()> {
        out.extend(&self.bounds);
        let tracts = self.bounds.array_windows().zip(&self.encode);
        for ((&[lo, hi], &[a, b]), function) in tracts.zip(&self.functions) {
            if lo == hi || a == b {
                continue;
            }
            let first = out.len();
            function.cuts(out, most)?;
            for cut in &mut out[first..] {
                *cut = map(*cut, [a, b], [lo, hi]);
            }
        }
        Some(())
    }
    pub fn eval(&self, x: f64, dest: &mut [f64]) -> Result<()> {
        let i = self
            .bounds
            .partition_point(|&b| b <= x)
            .saturating_sub(1)
            .min(self.functions.len() - 1);
        let x = map(x, [self.bounds[i], self.bounds[i + 1]], self.encode[i]);
        self.functions[i].evaluate(&mut [x, 0.], dest)
    }
    pub fn cost(&self) -> usize {
        self.functions
            .iter()
            .map(Function::cost)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }
}
