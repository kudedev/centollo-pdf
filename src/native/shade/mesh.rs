//! Mallas libres (4) y regulares (5). Los lotes de filas de entrada
//! conservan su orden de composición incluso en una malla plegada.
use super::*;
mod patches;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Default)]
struct Vertex {
    p: Point,
    c: [f64; 3],
}
struct Mapping {
    matrix: Matrix,
    decode: [f64; 10],
}
impl Mapping {
    #[inline]
    fn vertex(&self, [a, b, c, e, r, g, blue]: [u8; 7]) -> Vertex {
        let [x0, x1, y0, y1, r0, r1, g0, g1, b0, b1] = self.decode;
        let u = u16::from_be_bytes([a, b]) as f64 / 65535.;
        let v = u16::from_be_bytes([c, e]) as f64 / 65535.;
        Vertex {
            p: self.matrix.map([x0 + (x1 - x0) * u, y0 + (y1 - y0) * v]),
            c: [
                255. * r0 + (r1 - r0) * r as f64,
                255. * g0 + (g1 - g0) * g as f64,
                255. * b0 + (b1 - b0) * blue as f64,
            ],
        }
    }
}

// En una rejilla, cada vértice se reutiliza hasta seis veces. Las
// muestras están en k + 0,5. Conservar ambos extremos al caer justo
// en el centro para respetar el orden de las caras solapadas.
#[derive(Clone, Copy, Default)]
struct GridVertex {
    value: Vertex,
    low: [u32; 2],
    high: [u32; 2],
}
impl GridVertex {
    #[inline]
    fn new(value: Vertex) -> Self {
        let low = value.p.map(|x| {
            let at = x - 0.5;
            let col = at as i32;
            (col.max(0) as u32) + u32::from(at > col as f64)
        });
        Self {
            value,
            low,
            high: value.p.map(|x| (x + 0.5) as u32),
        }
    }
}

struct Target<'a> {
    out: &'a mut [[u8; 4]],
    width: usize,
    height: usize,
    budget: &'a AtomicU64,
    work: u64,
    touched: std::ops::Range<usize>,
}
impl<'a> Target<'a> {
    fn new(out: &'a mut [[u8; 4]], width: usize, budget: &'a AtomicU64) -> Self {
        Self {
            touched: out.len()..0,
            height: out.len() / width,
            width,
            out,
            budget,
            work: 0,
        }
    }
    fn account(&mut self) -> Result<()> {
        let amount = std::mem::take(&mut self.work);
        self.budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
                b.checked_sub(amount)
            })
            .map_err(|_| Error::Limit("triángulos"))?;
        Ok(())
    }
    #[inline]
    fn triangle(&mut self, [a, b, c]: [Vertex; 3]) -> Result<()> {
        let [x, y] = a.p;
        let [u, v] = b.p;
        let [i, j] = c.p;
        let w = self.width;
        let h = self.height;
        // El centro de la primera muestra está en k + 0,5. Al acotar
        // antes del incremento evitamos desbordamientos incluso fuera de la vista.
        let first = |v: f64, limit: usize| {
            let at = v - 0.5;
            let col = (at as usize).min(limit);
            col + usize::from(col < limit && at > col as f64)
        };
        let l = first(x.min(u).min(i), w);
        let r = ((x.max(u).max(i) + 0.5) as usize).min(w);
        if l >= r {
            return Ok(());
        }
        let t = first(y.min(v).min(j), h);
        let bottom = ((y.max(v).max(j) + 0.5) as usize).min(h);
        if t >= bottom {
            return Ok(());
        }
        self.paint([a, b, c], [l, r, t, bottom])
    }
    #[inline]
    fn cell(&mut self, [a, b, c]: [GridVertex; 3]) -> Result<()> {
        let l = a.low[0].min(b.low[0]).min(c.low[0]) as usize;
        let r = (a.high[0].max(b.high[0]).max(c.high[0]) as usize).min(self.width);
        if l >= r {
            return Ok(());
        }
        let t = a.low[1].min(b.low[1]).min(c.low[1]) as usize;
        let bottom = (a.high[1].max(b.high[1]).max(c.high[1]) as usize).min(self.height);
        if t >= bottom {
            return Ok(());
        }
        self.paint([a.value, b.value, c.value], [l, r, t, bottom])
    }
    #[inline]
    fn paint(&mut self, [a, b, c]: [Vertex; 3], [l, r, t, bottom]: [usize; 4]) -> Result<()> {
        let [x, y] = a.p;
        let [u, v] = b.p;
        let [i, j] = c.p;
        let w = self.width;
        self.touched.start = self.touched.start.min(t * w);
        self.touched.end = self.touched.end.max(bottom * w);
        self.work += ((r - l) * (bottom - t)) as u64;
        if self.work >= 65536 {
            self.account()?
        }
        let (u, v, i, j) = (u - x, v - y, i - x, j - y);
        let det = u * j - v * i;
        if det.abs() < 1e-15 {
            return Ok(());
        }
        for yy in t..bottom {
            let dy = yy as f64 + 0.5 - y;
            for xx in l..r {
                let dx = xx as f64 + 0.5 - x;
                let wb = (dx * j - dy * i) / det;
                let wc = (dy * u - dx * v) / det;
                let wa = 1. - wb - wc;
                if wa.min(wb).min(wc) >= -1e-10 {
                    let dest = &mut self.out[yy * w + xx];
                    for (k, ch) in dest[..3].iter_mut().enumerate() {
                        *ch = (a.c[k] * wa + b.c[k] * wb + c.c[k] * wc).round() as u8
                    }
                    dest[3] = 255
                }
            }
        }
        Ok(())
    }
    fn grid(&mut self, m: &Mapping, n: usize, bytes: &[u8], stop: &dyn Fn() -> bool) -> Result<()> {
        let mut prev = vec![GridVertex::default(); n];
        let mut row = prev.clone();
        for (line, stripe) in bytes.chunks_exact(7 * n).enumerate() {
            if stop() {
                return Err(Error::Cancelled);
            }
            for (dest, &coords) in row.iter_mut().zip(stripe.as_chunks::<7>().0) {
                *dest = GridVertex::new(m.vertex(coords));
            }
            if line > 0 {
                for k in 1..n {
                    // Ambas caras comparten la diagonal. Si el cuadrilátero
                    // entero queda entre dos centros de muestra, ninguna
                    // cara contribuye, aunque la rejilla esté plegada.
                    let (a, b, c, d) = (&prev[k - 1], &prev[k], &row[k - 1], &row[k]);
                    let empty = |axis: usize| {
                        a.low[axis]
                            .min(b.low[axis])
                            .min(c.low[axis])
                            .min(d.low[axis])
                            >= a.high[axis]
                                .max(b.high[axis])
                                .max(c.high[axis])
                                .max(d.high[axis])
                    };
                    if empty(1) || empty(0) {
                        continue;
                    }
                    self.cell([*a, *b, *c])?;
                    self.cell([*b, *d, *c])?;
                }
            }
            std::mem::swap(&mut row, &mut prev);
        }
        self.account()
    }
    fn free(
        &mut self,
        m: &Mapping,
        bits: usize,
        bytes: &[u8],
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        if !matches!(bits, 2 | 4 | 8) {
            return Err(Error::Unsupported("BitsPerFlag"));
        }
        let (points, rest) = bytes.as_chunks::<8>();
        if !rest.is_empty() || points.len() < 3 {
            return Err(Error::Pdf("malla libre incompleta"));
        }
        let decode = |p: &[u8; 8]| {
            let word = u64::from_be_bytes(*p);
            let flag = (word >> (64 - bits)) as u8;
            let data = (word << bits).to_be_bytes();
            (flag, m.vertex(*data.first_chunk::<7>().unwrap()))
        };
        let mut points = points.iter();
        let mut prev: Option<[Vertex; 3]> = None;
        while let Some(p) = points.next() {
            if stop() {
                return Err(Error::Cancelled);
            }
            let (flag, v) = decode(p);
            let tri = match (flag, prev) {
                (0, _) => {
                    let b = points.next().ok_or(Error::Pdf("vértice B"))?;
                    let c = points.next().ok_or(Error::Pdf("vértice C"))?;
                    [v, decode(b).1, decode(c).1]
                }
                (1, Some([_, b, c])) => [b, c, v],
                (2, Some([a, _, c])) => [a, c, v],
                _ => return Err(Error::Pdf("continuación de malla")),
            };
            self.triangle(tri)?;
            prev = Some(tri);
        }
        self.account()
    }
}

pub(super) fn draw(
    out: &mut [[u8; 4]],
    w: usize,
    d: &Dict,
    matrix: Matrix,
    bytes: &[u8],
    (workers, limit): (usize, usize),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<()> {
    if d.req("BitsPerCoordinate")?.uint()? != 16 || d.req("BitsPerComponent")?.uint()? != 8 {
        return Err(Error::Unsupported("precisión de malla"));
    }
    let map = Mapping {
        matrix,
        decode: d.req("Decode")?.numbers()?,
    };
    let budget = AtomicU64::new(500_000_000);
    let kind = d.req("ShadingType")?.uint()?;
    if matches!(kind, 6 | 7) {
        if d.req("BitsPerFlag")?.uint()? != 8 {
            return Err(Error::Unsupported("bandera de parche"));
        }
        return patches::draw(
            &mut Target::new(out, w, &budget),
            &map,
            bytes,
            kind == 7,
            stop,
        );
    }
    if kind == 4 {
        return Target::new(out, w, &budget).free(&map, d.req("BitsPerFlag")?.uint()?, bytes, stop);
    }
    let n = d.req("VerticesPerRow")?.uint()?;
    if !(2..=65536).contains(&n) || bytes.len() < 14 * n || !bytes.len().is_multiple_of(7 * n) {
        return Err(Error::Pdf("rejilla de malla"));
    }
    let stride = 7 * n;
    let pairs = bytes.len() / stride - 1;
    let scratch = 2 * n * size_of::<GridVertex>();
    let cost = size_of_val(out) + scratch;
    let available = limit.saturating_sub(bytes.len()) / cost;
    if available == 0 {
        return Err(Error::Limit("malla"));
    }
    // Cada tarea necesita su propia superficie RGBA completa.
    let jobs = workers
        .min(12)
        .min(available)
        .min(bytes.len().div_ceil(2 << 20))
        .min(pairs)
        .max(1);
    if jobs == 1 {
        return Target::new(out, w, &budget).grid(&map, n, bytes, stop);
    }
    let rows = pairs.div_ceil(jobs);
    let len = out.len();
    let map = &map;
    let budget = &budget;
    std::thread::scope(|scope| -> Result<()> {
        let mut parts = vec![];
        // Cada lote necesita una fila de solape de entrada para el primer
        // par de triángulos. El último triángulo que cubre un píxel gana.
        for start in (rows..pairs).step_by(rows) {
            let data = &bytes[stride * start..stride * ((start + rows).min(pairs) + 1)];
            parts.push(
                std::thread::Builder::new().spawn_scoped(scope, move || -> Result<_> {
                    let mut local = vec![[0; 4]; len];
                    let mut target = Target::new(&mut local, w, budget);
                    target.grid(map, n, data, stop)?;
                    let touched = target.touched;
                    Ok((local, touched))
                })?,
            );
        }
        Target::new(out, w, budget).grid(map, n, &bytes[..(rows + 1) * stride], stop)?;
        for part in parts {
            let (layer, touched) = part.join().map_err(|_| Error::Render)??;
            if stop() {
                return Err(Error::Cancelled);
            }
            if touched.is_empty() {
                continue;
            }
            for (dst, src) in out[touched.clone()].iter_mut().zip(layer[touched].iter()) {
                if src[3] != 0 {
                    *dst = *src
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipped_bounds_include_centres_on_and_around_half_pixels() {
        let coords = [
            -4.,
            -0.5,
            0.,
            0.5f64.next_down(),
            0.5,
            0.5f64.next_up(),
            1.5,
            2.1,
            3.5,
            4.,
            5.,
        ];
        let vertex = |x, y| Vertex {
            p: [x, y],
            c: [255.; 3],
        };
        for x in coords {
            for y in coords {
                let mut out = [[0; 4]; 16];
                let budget = AtomicU64::new(1024);
                let mut target = Target::new(&mut out, 4, &budget);
                target
                    .triangle([vertex(x, y), vertex(5., y), vertex(x, 5.)])
                    .unwrap();
                let width = 4 - ((x - 0.5).ceil() as usize).min(4);
                let height = 4 - ((y - 0.5).ceil() as usize).min(4);
                assert_eq!(target.work, (width * height) as u64);
            }
        }
    }

    #[test]
    fn folded_grid_preserves_order_and_checks_cancel() {
        let n = 512;
        let mut bytes = Vec::new();
        for row in 0..1800usize {
            for x in 0..n {
                let v = ((x * 65535) / (n - 1)) as u16;
                bytes.extend(v.to_be_bytes());
                bytes.extend(if row % 2 == 0 { [0; 2] } else { [255; 2] });
                bytes.extend([row as u8, x as u8, 17]);
            }
        }
        let d = Dict::from([
            (b"ShadingType".to_vec(), Value::Num(5.)),
            (b"VerticesPerRow".to_vec(), Value::Num(n as f64)),
            (b"BitsPerCoordinate".to_vec(), Value::Num(16.)),
            (b"BitsPerComponent".to_vec(), Value::Num(8.)),
            (
                b"Decode".to_vec(),
                Value::Array(
                    [0., 16., 0., 16., 0., 1., 0., 1., 0., 1.]
                        .map(Value::Num)
                        .to_vec(),
                ),
            ),
        ]);
        let render = |threads, stop| {
            let mut out = vec![[0; 4]; 256];
            draw(
                &mut out,
                16,
                &d,
                Matrix::default(),
                &bytes,
                (threads, 32 << 20),
                stop,
            )?;
            Ok::<_, Error>(out)
        };
        let single = render(1, &|| false).unwrap();
        assert!(single.iter().all(|v| v[3] == 255));
        assert_eq!(single, render(4, &|| false).unwrap());
        assert!(matches!(render(4, &|| true), Err(Error::Cancelled)));
    }
}
