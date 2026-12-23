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
        if d.opt("Order").map(Value::uint).transpose()?.unwrap_or(1) != 1 {
            return Err(Error::Unsupported("interpolación cúbica de función"));
        }
        let bits = d.req("BitsPerSample")?.uint()?;
        if !matches!(bits, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32) {
            return Err(Error::Pdf("BitsPerSample"));
        }
        let a = d.req("Size")?.array()?;
        if a.len() != inputs || !(1..=8).contains(&inputs) {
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
        if data.len() != bytes {
            return Err(Error::Pdf("longitud de tabla de función"));
        }
        Ok(Self {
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
    // Hasta 256 esquinas. Las dimensiones con fracción nula no
    // duplican el trabajo y el presupuesto cubre el peor caso.
    fn multidimensional(&self, args: &[f64], domain: &[[f64; 2]], dest: &mut [f64; 4]) {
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
    pub fn eval(&self, args: &[f64], domain: &[[f64; 2]], dest: &mut [f64; 4]) {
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
        let items = d.req("Functions")?.array()?;
        let n = items.len();
        if n == 0 || n > loading.remaining {
            return Err(Error::Limit("subfunciones"));
        }
        let mut bounds = vec![domain[0]];
        for b in d.req("Bounds")?.array()? {
            let v = b.number()?;
            if v <= *bounds.last().unwrap() || v >= domain[1] {
                return Err(Error::Pdf("Bounds de función"));
            }
            bounds.push(v)
        }
        if bounds.len() != n {
            return Err(Error::Pdf("tramos de función"));
        }
        bounds.push(domain[1]);
        let encode = pairs(d.req("Encode")?, n)?;
        let functions = items
            .iter()
            .map(|item| Function::load_at(doc, item, 1, outputs, stats, depth + 1, loading))
            .collect::<Result<_>>()?;
        Ok(Self {
            bounds,
            encode,
            functions,
        })
    }
    pub fn eval(&self, x: f64) -> Result<[f64; 4]> {
        let i = self
            .bounds
            .partition_point(|&b| b <= x)
            .saturating_sub(1)
            .min(self.functions.len() - 1);
        let x = map(x, [self.bounds[i], self.bounds[i + 1]], self.encode[i]);
        self.functions[i].eval([x, 0.])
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
