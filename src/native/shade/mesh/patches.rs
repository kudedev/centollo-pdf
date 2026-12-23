//! Parches de Coons y tensoriales. El orden del flujo recorre primero el
//! perímetro y después los cuatro puntos interiores de la malla bicúbica.
use super::*;

const INDEX: [usize; 16] = [0, 1, 2, 3, 7, 11, 15, 14, 13, 12, 8, 4, 5, 6, 10, 9];

struct Patch<const N: usize> {
    pts: [Point; 16],
    colors: [[f64; N]; 4],
}
const SHORT: Error = Error::Pdf("parche incompleto");

fn mix<const N: usize>(a: [f64; N], b: [f64; N], t: f64) -> [f64; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

impl<const N: usize> Patch<N> {
    fn read(data: &mut &[u8], map: &General<N>, tensor: bool, prev: Option<&Self>) -> Result<Self> {
        let mut bits = Bits { data, at: 0 };
        // Solo cuentan los dos bits inferiores del indicador.
        let flag = bits.take(map.flag).ok_or(SHORT)? & 3;
        let mut p = Self {
            pts: [[0.; 2]; 16],
            colors: [[0.; N]; 4],
        };
        let mut shared = 0;
        if flag != 0 {
            let last = prev.ok_or(Error::Pdf("continuación de parche"))?;
            let edge = flag as usize;
            for j in 0..4 {
                p.pts[j] = last.pts[INDEX[(edge * 3 + j) % 12]];
            }
            p.colors[0] = last.colors[edge];
            p.colors[1] = last.colors[(edge + 1) % 4];
            shared = 4;
        }
        let count = if tensor { 16 } else { 12 };
        for &idx in &INDEX[shared..count] {
            p.pts[idx] = map.point(&mut bits).ok_or(SHORT)?;
        }
        for color in &mut p.colors[shared / 2..] {
            *color = map.color(&mut bits).ok_or(SHORT)?;
        }
        *data = &data[bits.at.div_ceil(8)..];
        if !tensor {
            // Superficies regladas entre curvas opuestas menos el término
            // bilineal de las esquinas, en la misma base de Bernstein.
            for i in 1..=2 {
                for j in 1..=2 {
                    let u = i as f64 / 3.;
                    let v = j as f64 / 3.;
                    let a = mix(p.pts[j], p.pts[12 + j], u);
                    let b = mix(p.pts[4 * i], p.pts[4 * i + 3], v);
                    let cross = mix(mix(p.pts[0], p.pts[12], u), mix(p.pts[3], p.pts[15], u), v);
                    p.pts[4 * i + j] = std::array::from_fn(|k| a[k] + b[k] - cross[k]);
                }
            }
        }
        if !p
            .pts
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() < 1e24)
        {
            return Err(Error::Pdf("coordenadas de parche"));
        }
        Ok(p)
    }

    fn detail(&self) -> usize {
        // La diferencia entre controles y la interpolación de las esquinas
        // da una escala en píxeles para la subdivisión.
        let mut delta = 0_f64;
        for i in 0..4 {
            let t = i as f64 / 3.;
            let l = mix(self.pts[0], self.pts[12], t);
            let r = mix(self.pts[3], self.pts[15], t);
            for j in 0..4 {
                let b = mix(l, r, j as f64 / 3.);
                let a = self.pts[i * 4 + j];
                delta = delta.max((a[0] - b[0]).hypot(a[1] - b[1]));
            }
        }
        // El color se interpola bilinealmente. Un parche plano con esquinas
        // de diferente color también necesita subdivisión.
        let n = if self.colors.windows(2).all(|p| p[0] == p[1]) {
            1
        } else {
            16
        };
        (4. * delta.sqrt()).ceil().clamp(n as f64, 128.) as usize
    }

    fn at(&self, u: f64, v: f64) -> Vertex<N> {
        let basis = |x: f64| {
            let a = 1. - x;
            [a * a * a, 3. * a * a * x, 3. * a * x * x, x * x * x]
        };
        let mut p = [0.; 2];
        let bv = basis(v);
        let (rows, _) = self.pts.as_chunks::<4>();
        for (row, w) in rows.iter().zip(basis(u)) {
            for (q, t) in row.iter().zip(bv) {
                p[0] += q[0] * w * t;
                p[1] += q[1] * w * t;
            }
        }
        let [a, b, c, d] = self.colors;
        Vertex {
            p,
            c: mix(mix(a, d, u), mix(b, c, u), v),
        }
    }
}

fn visit<const N: usize>(
    data: &[u8],
    map: &General<N>,
    tensor: bool,
    stop: &dyn Fn() -> bool,
    mut f: impl FnMut(&Patch<N>) -> Result<()>,
) -> Result<()> {
    let mut data = data;
    let mut prev = None;
    while !data.is_empty() {
        if stop() {
            return Err(Error::Cancelled);
        }
        let patch = Patch::read(&mut data, map, tensor, prev.as_ref())?;
        f(&patch)?;
        prev = Some(patch);
    }
    Ok(())
}

pub(super) fn draw<const N: usize, P: Sample<N>>(
    dst: &mut Target<'_, P>,
    map: &General<N>,
    data: &[u8],
    tensor: bool,
    stop: &dyn Fn() -> bool,
) -> Result<()> {
    if data.is_empty() {
        return Err(Error::Pdf("malla vacía"));
    }
    // Una sola resolución mantiene idénticas las divisiones de aristas
    // compartidas. Dos pasadas evitan guardar una copia de todos los parches.
    let mut n = 1;
    let mut count = 0usize;
    visit(data, map, tensor, stop, |p| {
        count += 1;
        n = n.max(p.detail());
        if count * n * n > 4_000_000 {
            return Err(Error::Limit("subdivisiones de malla"));
        }
        Ok(())
    })?;
    let mut row = vec![Vertex::default(); n + 1];
    let mut prev = row.clone();
    visit(data, map, tensor, stop, |patch| {
        // Donde el parche se pliega queda el punto con mayor v y, si coincide,
        // con mayor u (ISO 32000-2, 8.7.4.5.7).
        for i in 0..=n {
            if stop() {
                return Err(Error::Cancelled);
            }
            for j in 0..=n {
                row[j] = patch.at(j as f64 / n as f64, i as f64 / n as f64);
                if i > 0 && j > 0 {
                    dst.triangle([prev[j - 1], prev[j], row[j - 1]])?;
                    dst.triangle([prev[j], row[j], row[j - 1]])?;
                }
            }
            std::mem::swap(&mut row, &mut prev);
        }
        Ok(())
    })?;
    dst.account()
}
