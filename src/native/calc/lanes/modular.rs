//! Rondas `x += y·f + c` y `x += y² + c` módulo un impar de hasta 12 bits, con
//! enteros de 16 bits con signo. Caben el doble de muestras que en coma
//! flotante y basta con reducir cada registro una vez por grupo de rondas.
//!
//! Los valores se guardan multiplicados por 2¹⁶ (forma de Montgomery). Así el
//! resto de un cuadrado sale de sus dos mitades de 16 bits. Un factor constante
//! no cambia la forma, y su cociente se estima con una sola multiplicación.
use super::{Error, LANES, Result, Term};
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
use fearless_simd::Level;

/// Una ronda. Con factor cero es un cuadrado.
#[derive(Clone, Copy)]
struct Round {
    factor: i16,
    /// El factor entre el módulo, en unidades de 2⁻¹⁵.
    ratio: i16,
    offset: i16,
}
/// Rondas entre dos reducciones de cada registro. Con módulos de 12 bits los
/// valores no llegan a 2¹⁵: ver `bounds_hold_for_every_modulus`.
const GROUP: usize = 3;
pub(super) struct Modular {
    pairs: Vec<[Round; 2]>,
    modulus: u32,
}
#[derive(Clone, Copy)]
struct Constants {
    modulus: i16,
    /// Inverso del módulo entre 2¹⁶.
    inverse: i16,
    /// Una unidad entre el módulo, en unidades de 2⁻¹⁵.
    ratio: i16,
}
type Lanes = [i16; LANES];

/// Resto con el menor valor absoluto.
fn center(v: u32, m: u32) -> i16 {
    let r = (v % m) as i32;
    (if 2 * r > m as i32 { r - m as i32 } else { r }) as i16
}
fn ratio(v: i16, m: u32) -> i16 {
    (f64::from(v) * 32768. / f64::from(m)).round() as i16
}
/// Hay instrucciones para la mitad alta de un producto de 16 bits.
fn supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    return Level::new().as_avx2().is_some();
    #[cfg(target_arch = "aarch64")]
    return Level::new().as_neon().is_some();
    #[allow(unreachable_code)]
    false
}

impl Modular {
    pub(super) fn compile(pairs: &[[Term; 2]], modulus: u32) -> Option<Self> {
        if !supported() || modulus.is_multiple_of(2) || !(255..4096).contains(&modulus) {
            return None;
        }
        let round = |t: &Term| {
            let factor = match t.scale {
                // Con un factor nulo la ronda solo suma la constante.
                Some(k) => Some(center(k as u32, modulus)).filter(|&f| f != 0)?,
                None => 0,
            };
            // La constante necesita la misma forma que los registros.
            let offset = (t.offset as u64 * 65536 % u64::from(modulus)) as u32;
            Some(Round {
                factor,
                ratio: ratio(factor, modulus),
                offset: center(offset, modulus),
            })
        };
        let pairs = pairs.iter().map(|[a, b]| Some([round(a)?, round(b)?]));
        Some(Self {
            pairs: pairs.collect::<Option<_>>()?,
            modulus,
        })
    }
    pub(super) fn bytes(&self) -> usize {
        self.pairs.capacity() * size_of::<[Round; 2]>()
    }
    fn constants(&self) -> Constants {
        let m = self.modulus as i16;
        // Cada paso duplica los bits correctos. Un impar es su inverso entre 8.
        let mut inverse = m;
        for _ in 0..3 {
            inverse = inverse.wrapping_mul(2i16.wrapping_sub(m.wrapping_mul(inverse)));
        }
        Constants {
            modulus: m,
            inverse,
            ratio: ratio(1, self.modulus),
        }
    }
    /// Aplica todas las rondas. Las entradas no superan el módulo.
    pub(super) fn run(
        &self,
        x: &mut [u32; LANES],
        y: &mut [u32; LANES],
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        let m = self.modulus;
        let scale = 65536 % m;
        let mut state = [&*x, &*y].map(|r| r.map(|v| center(v * scale, m)));
        for block in self.pairs.chunks(2048 / GROUP * GROUP) {
            if stop() {
                return Err(Error::Cancelled);
            }
            apply(&mut state, block, self.constants());
        }
        // El inverso de 2¹⁶ deshace la forma.
        let back = (1..m).find(|k| scale * k % m == 1).ok_or(Error::Render)?;
        for (dst, src) in [x, y].into_iter().zip(&state) {
            for (dst, &v) in dst.iter_mut().zip(src) {
                *dst = i32::from(v).rem_euclid(m as i32) as u32 * back % m;
            }
        }
        Ok(())
    }
}

fn apply(state: &mut [Lanes; 2], pairs: &[[Round; 2]], constants: Constants) {
    #[cfg(target_arch = "x86_64")]
    if let Some(level) = Level::new().as_avx2() {
        return avx2(level, state, pairs, constants);
    }
    #[cfg(target_arch = "aarch64")]
    if let Some(level) = Level::new().as_neon() {
        return neon(level, state, pairs, constants);
    }
    portable(state, pairs, constants)
}

/// Las mismas operaciones, una a una. Es la referencia de las pruebas.
fn portable(state: &mut [Lanes; 2], pairs: &[[Round; 2]], c: Constants) {
    let high = |a: i16, b: i16| ((i32::from(a) * i32::from(b)) >> 16) as i16;
    let rounded = |a: i16, b: i16| ((i32::from(a) * i32::from(b) + (1 << 14)) >> 15) as i16;
    let step = |x: &mut Lanes, y: &Lanes, r: Round| {
        for (x, &y) in x.iter_mut().zip(y) {
            let low = y.wrapping_mul(if r.factor == 0 { y } else { r.factor });
            let rest = if r.factor == 0 {
                let q = low.wrapping_mul(c.inverse);
                high(y, y) - high(q, c.modulus)
            } else {
                low.wrapping_sub(rounded(y, r.ratio).wrapping_mul(c.modulus))
            };
            *x = x.wrapping_add(r.offset).wrapping_add(rest);
        }
    };
    let [x, y] = state;
    for group in pairs.chunks(GROUP) {
        for &[u, v] in group {
            step(x, y, u);
            step(y, x, v);
        }
        for v in x.iter_mut().chain(y.iter_mut()) {
            *v = v.wrapping_sub(rounded(*v, c.ratio).wrapping_mul(c.modulus));
        }
    }
}

/// El bucle de las rondas con los vectores y las operaciones de un procesador.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
macro_rules! rounds {
    (
        $level:ident, $state:ident, $pairs:ident, $c:ident, $lanes:literal,
        $wide:ident, $raw:ty, $splat:ident,
        linear($x:ident, $y:ident, $f:ident, $h:ident, $k:ident, $m:ident) $linear:expr,
        square($i:ident) $square:expr,
        reduce($q:ident) $reduce:expr
    ) => {{
        const N: usize = LANES / $lanes;
        let load = |lanes: &Lanes| -> [$raw; N] {
            let lanes = lanes.as_chunks::<$lanes>().0;
            std::array::from_fn(|i| $wide::from_slice($level, &lanes[i]).into())
        };
        let [mut a, mut b] = [load(&$state[0]), load(&$state[1])];
        let ($m, $i, $q) = ($splat($c.modulus), $splat($c.inverse), $splat($c.ratio));
        // Cada grupo de vectores contiene muestras independientes. Al
        // recorrerlas juntas se solapan sus operaciones y se hacen menos
        // saltos. El tipo de la ronda se consulta una vez por bloque.
        const WIDTH: usize = 8;
        const { assert!(N.is_multiple_of(WIDTH)) };
        macro_rules! step {
            ($to:ident, $from:ident, $round:ident) => {{
                let $k = $splat($round.offset);
                let out = $to.as_chunks_mut::<WIDTH>().0;
                let input = $from.as_chunks::<WIDTH>().0;
                if $round.factor == 0 {
                    for (dst, src) in out.iter_mut().zip(input) {
                        for (to, &$y) in dst.iter_mut().zip(src) {
                            let $x = *to;
                            *to = $square;
                        }
                    }
                } else {
                    let ($f, $h) = ($splat($round.factor), $splat($round.ratio));
                    for (dst, src) in out.iter_mut().zip(input) {
                        for (to, &$y) in dst.iter_mut().zip(src) {
                            let $x = *to;
                            *to = $linear;
                        }
                    }
                }
            }};
        }
        for group in $pairs.chunks(GROUP) {
            for &[u, v] in group {
                step!(a, b, u);
                step!(b, a, v);
            }
            for v in a.iter_mut().chain(&mut b) {
                let $x = *v;
                *v = $reduce;
            }
        }
        for (lanes, values) in $state.iter_mut().zip([a, b]) {
            for (lanes, v) in lanes.as_chunks_mut::<$lanes>().0.iter_mut().zip(values) {
                let v: $wide<_> = v.simd_into($level);
                *lanes = v.to_array();
            }
        }
    }};
}

#[cfg(target_arch = "x86_64")]
fearless_simd::kernel!(
    fn avx2(level: Avx2, state: &mut [Lanes; 2], pairs: &[[Round; 2]], c: Constants) {
        use fearless_simd::{i16x16, prelude::*};
        use std::arch::x86_64::*;
        rounds!(
            level, state, pairs, c, 16, i16x16, __m256i, _mm256_set1_epi16,
            linear(x, y, f, h, k, m) {
                let q = _mm256_mullo_epi16(_mm256_mulhrs_epi16(y, h), m);
                let rest = _mm256_sub_epi16(_mm256_mullo_epi16(y, f), q);
                _mm256_add_epi16(_mm256_add_epi16(x, k), rest)
            },
            square(inverse) {
                let q = _mm256_mullo_epi16(_mm256_mullo_epi16(y, y), inverse);
                let rest = _mm256_sub_epi16(_mm256_mulhi_epi16(y, y), _mm256_mulhi_epi16(q, m));
                _mm256_add_epi16(_mm256_add_epi16(x, k), rest)
            },
            reduce(ratio) {
                _mm256_sub_epi16(x, _mm256_mullo_epi16(_mm256_mulhrs_epi16(x, ratio), m))
            }
        )
    }
);

#[cfg(target_arch = "aarch64")]
fearless_simd::kernel!(
    fn neon(level: Neon, state: &mut [Lanes; 2], pairs: &[[Round; 2]], c: Constants) {
        use fearless_simd::{i16x8, prelude::*};
        use std::arch::aarch64::*;
        rounds!(
            level, state, pairs, c, 8, i16x8, int16x8_t, vdupq_n_s16,
            linear(x, y, f, h, k, m) {
                vmlsq_s16(vmlaq_s16(vaddq_s16(x, k), y, f), vqrdmulhq_s16(y, h), m)
            },
            // La mitad alta sale duplicada. Las dos coinciden en su bit bajo.
            square(inverse) {
                let q = vmulq_s16(vmulq_s16(y, y), inverse);
                let rest = vhsubq_s16(vqdmulhq_s16(y, y), vqdmulhq_s16(q, m));
                vaddq_s16(vaddq_s16(x, k), rest)
            },
            reduce(ratio) vmlsq_s16(x, vqrdmulhq_s16(x, ratio), m)
        )
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_hold_for_every_modulus() {
        // Cotas del peor caso, con las constantes y restos más grandes.
        for m in (255..4096u32).step_by(2) {
            let limit = f64::from(m);
            let most = 32767.;
            // Error de estimar el cociente con un factor redondeado a entero.
            let error = (f64::from(ratio(1, m)) - 32768. / limit).abs() / 32768.;
            let reduced = |v: f64| limit * (0.5 + v * error) + 1.;
            let [mut x, mut y] = [reduced(most); 2];
            let grow = |v: f64| {
                let square = v * v / 65536. + limit / 2.;
                let linear = limit * (0.5 + v / 65536.) + 1.;
                square.max(linear) + limit / 2. + 1.
            };
            for _ in 0..GROUP {
                x += grow(y);
                y += grow(x);
            }
            assert!(x.max(y) < most, "{m}: {x} {y}");
        }
    }

    #[test]
    fn rounds_match_exact_arithmetic() {
        let mut seed = 5u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for m in [255u32, 1001, 3001, 3855, 4093, 4095] {
            for count in [1, 2, 3, 40, 2051] {
                let pairs: Vec<[Term; 2]> = (0..count)
                    .map(|_| {
                        std::array::from_fn(|_| Term {
                            scale: (next(2) == 0).then(|| (1 + next(u64::from(m) - 1)) as f32),
                            offset: next(100_000) as f32,
                        })
                    })
                    .collect();
                let start: [[u32; LANES]; 2] = std::array::from_fn(|k| {
                    std::array::from_fn(|i| match i {
                        // Los extremos dan los valores más grandes.
                        0 => m,
                        1 => 0,
                        2 => m / 2 + k as u32,
                        _ => next(u64::from(m) + 1) as u32,
                    })
                });
                let mut expected = start;
                let exact = |x: &mut u32, y: u32, t: Term| {
                    let factor = t.scale.map_or(y, |k| k as u32);
                    let sum = u64::from(y) * u64::from(factor) + t.offset as u64 + u64::from(*x);
                    *x = (sum % u64::from(m)) as u32;
                };
                for i in 0..LANES {
                    let [mut x, mut y] = [start[0][i], start[1][i]];
                    for &[u, v] in &pairs {
                        exact(&mut x, y, u);
                        exact(&mut y, x, v);
                    }
                    [expected[0][i], expected[1][i]] = [x, y];
                }
                let Some(modular) = Modular::compile(&pairs, m) else {
                    return;
                };
                let [mut x, mut y] = start;
                modular.run(&mut x, &mut y, &|| false).unwrap();
                assert!([x, y] == expected, "{m} {count}");
                // Las instrucciones dan lo mismo que su definición.
                let seed = start.map(|r| r.map(|v| center(v, m)));
                let [mut wide, mut scalar] = [seed; 2];
                apply(&mut wide, &modular.pairs, modular.constants());
                portable(&mut scalar, &modular.pairs, modular.constants());
                assert!(wide == scalar);
                let stopped = modular.run(&mut x, &mut y, &|| true);
                assert!(matches!(stopped, Err(Error::Cancelled)));
            }
        }
        let square = Term {
            scale: None,
            offset: 0.,
        };
        assert!(Modular::compile(&[[square; 2]], 4094).is_none());
        let zero = Term {
            scale: Some(0.),
            offset: 1.,
        };
        assert!(Modular::compile(&[[square, zero]], 4093).is_none());
    }
}
