//! Se pueden ejecutar por separado un prefijo aritmético y una serie
//! de operaciones enteras que terminan en máscaras. Pasar por el registro
//! entero normalizado antes de cambiar de representación.
use super::{Error, Instr, LANES, PolynomialPairs, REGISTERS, Result};

#[derive(Clone, Copy)]
struct Step {
    factor: Option<u16>,
    add: u16,
    xor: bool,
    mask: u16,
}

pub(super) struct Masked {
    prefix: Option<PolynomialPairs>,
    first: usize,
    steps: Vec<Step>,
}

impl Masked {
    pub(super) fn compile(code: &[(usize, Instr)], domain: &[[f64; 2]]) -> Option<Self> {
        use Instr::*;
        let split = code
            .iter()
            .position(|(_, op)| matches!(op, Mask(..)))?
            .checked_sub(3)?;
        let (head, tail) = code.split_at(split);
        let prefix = if head.is_empty() {
            None
        } else {
            Some(PolynomialPairs::compile(head, domain)?)
        };
        let (blocks, rest) = tail.as_chunks::<4>();
        if blocks.len() < 2 || !rest.is_empty() {
            return None;
        }
        let first = blocks.first()?[3].0;
        if first > 1 {
            return None;
        }
        let mut steps = Vec::with_capacity(blocks.len());
        // Cada grupo define un solo registro y un temporal privado. El
        // temporal se escribe antes de leerse y no puede llegar a la salida.
        for (i, &[(t, mul), (t1, offset), (dst, mix), (dst1, mask)]) in blocks.iter().enumerate() {
            if dst != (first ^ (i & 1)) || dst1 != dst || t < 2 || t != t1 {
                return None;
            }
            let other = 1 - dst;
            let factor = match mul {
                Mul(a, b) if a == other && b == other => None,
                Scale(a, k) if a == other => Some(k as u16),
                _ => return None,
            };
            let Offset(a, add) = offset else { return None };
            let (Add(l, r) | Xor(l, r)) = mix else {
                return None;
            };
            let Mask(b, m) = mask else { return None };
            if a != t
                || b != dst
                || m > u16::MAX as u32
                || ((l, r) != (dst, t) && (l, r) != (t, dst))
            {
                return None;
            }
            // Suma, producto y XOR en los 16 bits bajos solo dependen de
            // esos mismos bits en los operandos. La máscara elimina el resto.
            steps.push(Step {
                factor,
                add: add as u16,
                xor: matches!(mix, Xor(..)),
                mask: m as u16,
            });
        }
        Some(Self {
            prefix,
            first,
            steps,
        })
    }
    pub(super) fn bytes(&self) -> usize {
        self.steps.capacity() * size_of::<Step>()
            + self.prefix.as_ref().map_or(0, PolynomialPairs::bytes)
    }

    #[inline(always)]
    pub(super) fn eval<S: fearless_simd::Simd>(
        &self,
        level: S,
        out: &mut [[u32; LANES]; REGISTERS],
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        use fearless_simd::{f32x8, prelude::*, u16x16};
        if let Some(prefix) = &self.prefix {
            let mut regs = [[f32x8::splat(level, 0.); LANES / 8]; 2];
            for i in 0..2 {
                for (dst, samples) in regs[i].iter_mut().zip(out[i].as_chunks::<8>().0) {
                    *dst = f32x8::from_slice(level, &samples.map(|v| v as f32));
                }
            }
            prefix.eval(level, &mut regs, stop)?;
            for i in 0..2 {
                for (dst, v) in out[i].as_chunks_mut::<8>().0.iter_mut().zip(regs[i]) {
                    *dst = v.to_array().map(|n| n as u32);
                }
            }
        }
        const N: usize = 4;
        #[inline(always)]
        fn apply<S: fearless_simd::Simd>(
            level: S,
            x: &mut [u16x16<S>; N],
            y: &[u16x16<S>; N],
            s: Step,
        ) {
            let offset = u16x16::splat(level, s.add);
            let mask = u16x16::splat(level, s.mask);
            for i in 0..N {
                let k = match s.factor {
                    Some(f) => u16x16::splat(level, f),
                    None => y[i],
                };
                let v = y[i] * k + offset;
                let combined = if s.xor { x[i] ^ v } else { x[i] + v };
                x[i] = combined & mask;
            }
        }
        const { assert!(LANES.is_multiple_of(N * 16)) };
        for start in (0..LANES).step_by(N * 16) {
            let read = |reg: usize| -> [_; N] {
                std::array::from_fn(|i| {
                    let v: [u32; 16] = out[reg][start + i * 16..][..16].try_into().unwrap();
                    u16x16::from_slice(level, &v.map(|n| n as u16))
                })
            };
            let mut x = read(self.first);
            let mut y = read(1 - self.first);
            for batch in self.steps.chunks(2048) {
                if stop() {
                    return Err(Error::Cancelled);
                }
                let (pairs, remaining) = batch.as_chunks::<2>();
                for &[u, v] in pairs {
                    apply(level, &mut x, &y, u);
                    apply(level, &mut y, &x, v);
                }
                if let [s] = remaining {
                    apply(level, &mut x, &y, *s);
                }
            }
            for (reg, values) in [(self.first, x), (1 - self.first, y)] {
                for (dst, v) in out[reg][start..].chunks_exact_mut(16).zip(values) {
                    dst.copy_from_slice(&v.to_array().map(u32::from));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Batch, Program};
    use super::*;
    use std::fmt::Write;

    #[test]
    fn mixed_integer_sections_match_the_interpreter_even_after_reduction() {
        for (prefix, steps, reverse) in [
            (0, 67, false),
            (0, 128, true),
            (40, 53, true),
            (62, 2049, false),
        ] {
            let mut formula = String::from("{ cvi exch cvi exch ");
            if reverse {
                formula.push_str("exch ");
            }
            for i in 0..prefix + steps {
                if i % 3 == 0 {
                    formula.push_str("dup dup mul ");
                } else {
                    formula.push_str("dup 83 mul ");
                }
                if i < prefix {
                    write!(formula, "{} add 3 -1 roll add 701 mod ", i * 5).unwrap();
                } else {
                    let combine = if i % 3 == 1 { "xor" } else { "add" };
                    let mask = if i % 5 == 1 { "2048 mod" } else { "3963 and" };
                    write!(formula, "{} add 3 -1 roll {combine} {mask} ", 66000 + i).unwrap();
                }
            }
            formula.push_str("exch 4096 div exch 4096 div }");
            let p = Program::parse(formula.as_bytes()).unwrap();
            let mut batch = Batch::compile(&p, &[[0., 700.]; 2]).unwrap();
            assert!(batch.masked.is_some());
            batch.reduce();
            assert!(batch.code.is_empty());
            let mut out = [[0.; 4]; LANES];
            let points: Vec<_> = (0..LANES - 1)
                .map(|i| [i as f64 + 0.125, 700. - i as f64])
                .collect();
            batch
                .run(&p, &points, &mut out[..points.len()], 2, &|| false)
                .unwrap();
            for (pnt, value) in points.iter().zip(out.iter()) {
                let mut expected = [0.; 2];
                p.run(pnt, &mut expected).unwrap();
                assert_eq!(expected, value[..2]);
            }
            assert!(matches!(
                batch.run(&p, &points, &mut out[..points.len()], 2, &|| true),
                Err(Error::Cancelled)
            ));
        }
    }

    #[test]
    fn rejects_live_inputs_instead_of_temporaries_and_wide_masks() {
        use Instr::*;
        let code = [
            (2, Mul(1, 1)),
            (2, Offset(2, 7)),
            (0, Add(2, 0)),
            (0, Mask(0, 127)),
            (2, Scale(0, 23)),
            (2, Offset(2, 4)),
            (1, Xor(1, 2)),
            (1, Mask(1, 255)),
        ];
        let domain = [[0., 64.]; 2];
        assert!(Masked::compile(&code, &domain).is_some());
        assert!(Masked::compile(&code[..4], &domain).is_none());
        for (index, op) in [
            (0, (0, Mul(1, 1))),
            (3, (0, Mask(0, 65536))),
            (5, (2, Offset(0, 4))),
            (6, (1, Xor(1, 0))),
            (7, (0, Mask(1, 255))),
        ] {
            let mut broken = code;
            broken[index] = op;
            assert!(Masked::compile(&broken, &domain).is_none());
        }
    }
}
