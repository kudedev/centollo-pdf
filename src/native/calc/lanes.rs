//! Baja el prefijo entero de una función a registros. Solo se admite si el
//! dominio demuestra que todos los resultados caben en un entero positivo.
//! Cada registro se evalúa para un bloque de muestras independientes.
use super::tail::{Operand, Tail};
use super::{Error, Op::*, Program, Result, STACK};

// Los programas largos dependen poco del tamaño del bloque, salvo por los
// saltos que dan entre instrucciones. Dos registros de 16 bits caben en L1.
pub(in crate::native) const LANES: usize = 2048;
const REGISTERS: usize = 16;
#[cfg(feature = "simd")]
mod masked;
#[cfg(feature = "simd")]
mod modular;
#[derive(Clone, Copy)]
enum Source {
    Raw(usize, u32),
    Register(usize, u32),
    Literal(u32),
}
use Source::*;
impl Source {
    fn bound(self) -> Option<u32> {
        match self {
            Raw(..) => None,
            Register(_, m) | Literal(m) => Some(m),
        }
    }
    fn literal(self) -> Option<usize> {
        if let Literal(v) = self {
            Some(v as usize)
        } else {
            None
        }
    }
    fn register(self) -> Option<usize> {
        if let Register(i, _) | Raw(i, _) = self {
            Some(i)
        } else {
            None
        }
    }
}
#[derive(Debug, Clone, Copy)]
enum Instr {
    Add(usize, usize),
    Mul(usize, usize),
    And(usize, usize),
    Or(usize, usize),
    Xor(usize, usize),
    OrConst(usize, u32),
    XorConst(usize, u32),
    Offset(usize, u32),
    Scale(usize, u32),
    Rem(usize, u32, u32),
    Mask(usize, u32),
    Polynomial(usize, usize, usize, u32, u32),
}
pub(in crate::native) struct Batch {
    code: Vec<(usize, Instr)>,
    narrow: bool,
    #[cfg(any(feature = "simd", feature = "offload"))]
    polynomials: Option<PolynomialPairs>,
    #[cfg(feature = "simd")]
    masked: Option<masked::Masked>,
    result: Vec<Source>,
    end: usize,
    /// Lo que queda tras el prefijo, si no tiene saltos.
    tail: Option<Tail>,
}
// Programa de dos registros que alterna polinomios con el mismo módulo.
// No se aplica a prefijos parciales ni a temporales observables. Se guarda
// el par de constantes de cada paso y se evitan las cargas de instrucciones.
#[cfg(any(feature = "simd", feature = "offload"))]
#[derive(Clone, Copy)]
struct Term {
    // Si no hay escala, el segundo factor es el propio registro.
    scale: Option<f32>,
    offset: f32,
}

#[cfg(any(feature = "simd", feature = "offload"))]
struct PolynomialPairs {
    regs: [usize; 2],
    pairs: Vec<[Term; 2]>,
    divisor: f32,
    #[cfg(feature = "simd")]
    modular: Option<modular::Modular>,
}
#[cfg(any(feature = "simd", feature = "offload"))]
impl PolynomialPairs {
    fn bytes(&self) -> usize {
        let bytes = self.pairs.capacity() * size_of::<[Term; 2]>();
        #[cfg(feature = "simd")]
        let bytes = bytes + self.modular.as_ref().map_or(0, modular::Modular::bytes);
        bytes
    }
    fn compile(mut code: &[(usize, Instr)], domain: &[[f64; 2]]) -> Option<Self> {
        use Instr::*;
        let (a, b, m) = match *code {
            [(a, Polynomial(b, _, _, _, m)), ..] => (a, b, m),
            [(_, Scale(b, _) | Mul(b, _)), _, _, (a, Rem(_, m, _)), ..] => (a, b, m),
            _ => return None,
        };
        if !(16..=4095).contains(&m)
            || domain.iter().any(|d| d[1] > m as f64)
            || a == b
            || a >= 2
            || b >= 2
        {
            return None;
        }
        let mut pairs = Vec::with_capacity(code.len() / 4);
        while !code.is_empty() {
            let mut take = |u, v| {
                let (scale, c) = match *code {
                    [(dst, Polynomial(x, y, z, c, d)), ref rest @ ..]
                        if dst == u && x == v && y == v && z == u && m == d =>
                    {
                        code = rest;
                        (None, c)
                    }
                    // El temporal no puede ser una entrada ni escapar a la salida.
                    [
                        (t, product),
                        (t1, Offset(t2, c)),
                        (dst, Add(l, r)),
                        (dst1, Rem(z, d, _)),
                        ref rest @ ..,
                    ] if t >= 2
                        && t1 == t
                        && t2 == t
                        && dst == u
                        && dst1 == u
                        && z == u
                        && ((l, r) == (t, u) || (l, r) == (u, t))
                        && m == d =>
                    {
                        code = rest;
                        let scale = match product {
                            Scale(x, k) if x == v && k <= m => Some(k as f32),
                            Mul(x, y) if x == v && y == v => None,
                            _ => return None,
                        };
                        (scale, c)
                    }
                    _ => return None,
                };
                if c >= (1 << 24) - m * m - 2 * m {
                    return None;
                }
                Some(Term {
                    scale,
                    offset: c as f32,
                })
            };
            pairs.push([take(a, b)?, take(b, a)?]);
        }
        Some(Self {
            regs: [a, b],
            #[cfg(feature = "simd")]
            modular: modular::Modular::compile(&pairs, m),
            pairs,
            divisor: m as f32,
        })
    }
}
#[cfg(feature = "simd")]
impl PolynomialPairs {
    fn run(&self, out: &mut [[u32; LANES]; REGISTERS], stop: &dyn Fn() -> bool) -> Result<()> {
        if let Some(modular) = &self.modular {
            let regs = out.get_disjoint_mut(self.regs);
            let [x, y] = regs.map_err(|_| Error::Render)?;
            return modular.run(x, y, stop);
        }
        fearless_simd::dispatch!(fearless_simd::Level::new(), level => self.floats(level, out, stop))
    }
    #[inline(always)]
    fn floats<S: fearless_simd::Simd>(
        &self,
        level: S,
        out: &mut [[u32; LANES]; REGISTERS],
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        use fearless_simd::{f32x8, prelude::*};
        let mut regs = [[f32x8::splat(level, 0.); LANES / 8]; 2];
        // Los dos registros del programa son los dos primeros.
        for (dst, samples) in regs.iter_mut().zip(&*out) {
            for (dst, samples) in dst.iter_mut().zip(samples.as_chunks::<8>().0) {
                *dst = f32x8::from_slice(level, &samples.map(|v| v as f32));
            }
        }
        self.eval(level, &mut regs, stop)?;
        for (dst, values) in out.iter_mut().zip(regs) {
            for (dst, v) in dst.as_chunks_mut::<8>().0.iter_mut().zip(values) {
                *dst = v.to_array().map(|n| n as u32);
            }
        }
        Ok(())
    }
    #[inline(always)]
    fn eval<S: fearless_simd::Simd>(
        &self,
        level: S,
        regs: &mut [[fearless_simd::f32x8<S>; LANES / 8]],
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        use fearless_simd::{f32x8, prelude::*};
        let [a, b] = self.regs;
        let d = f32x8::splat(level, self.divisor);
        let inv = f32x8::splat(level, self.divisor.recip());
        // Usamos restos con signo durante la evaluación. Su cuadrado y su
        // suma dan el mismo resto al normalizar los dos registros al final.
        // La cota m² + 2m + c < 2²⁴ mantiene exactos v, q*m y la resta.
        // Como m >= 16, |v/m| < 2²⁰. Al sumar 1,5·2²³ la separación de
        // f32 es uno. El error combinado del recíproco y el producto es
        // inferior a 1/4. Tras redondear, el error de q es menor que uno
        // incluso sin FMA. Por inducción el resto cumple |v-q*m| < m.
        const BIAS: f32 = 12_582_912.;
        let bias = f32x8::splat(level, BIAS);
        // Mantener las operaciones en el contexto SIMD que seleccionó
        // el despachador, sin una llamada por vector y término.
        #[inline(always)]
        fn next<S: fearless_simd::Simd>(
            level: S,
            x: f32x8<S>,
            y: f32x8<S>,
            c: Term,
            inv: f32x8<S>,
            bias: f32x8<S>,
            d: f32x8<S>,
        ) -> f32x8<S> {
            let factor = match c.scale {
                None => y,
                Some(k) => f32x8::splat(level, k),
            };
            let v = y.mul_add(factor, x + c.offset);
            let q = v.mul_add(inv, bias) - bias;
            q.mul_add(-d, v)
        }
        const N: usize = 8;
        const { assert!(LANES.is_multiple_of(8 * N)) };
        for base in (0..LANES / 8).step_by(N) {
            let mut x: [_; N] = regs[a][base..base + N].try_into().unwrap();
            let mut y: [_; N] = regs[b][base..base + N].try_into().unwrap();
            for batch in self.pairs.chunks(2048) {
                if stop() {
                    return Err(Error::Cancelled);
                }
                for &[u, v] in batch {
                    for i in 0..N {
                        x[i] = next(level, x[i], y[i], u, inv, bias, d)
                    }
                    for i in 0..N {
                        y[i] = next(level, y[i], x[i], v, inv, bias, d)
                    }
                }
            }
            for r in x.iter_mut().chain(y.iter_mut()) {
                *r = r.simd_lt(0.).select(*r + d, *r)
            }
            regs[a][base..base + N].copy_from_slice(&x);
            regs[b][base..base + N].copy_from_slice(&y);
        }
        Ok(())
    }
}
/// El prefijo entero calculado fuera del motor.
#[cfg(feature = "offload")]
impl Batch {
    /// Rondas del prefijo, si se puede calcular fuera.
    pub(in crate::native) fn length(&self) -> Option<usize> {
        self.polynomials.as_ref().map(|p| 2 * p.pairs.len())
    }
    /// Constantes del prefijo, si alterna dos registros con un módulo común.
    pub(in crate::native) fn rounds(&self) -> Option<centollo_gpu::Rounds> {
        let polynomials = self.polynomials.as_ref()?;
        // Las constantes son enteros menores que 2²⁴, exactos en f32.
        let term = |t: &Term| centollo_gpu::Term {
            scale: t.scale.map(|k| k as u32),
            offset: t.offset as u32,
        };
        let terms = polynomials.pairs.iter().flatten().map(term);
        centollo_gpu::Rounds::new(polynomials.divisor as u32, terms).ok()
    }
    /// Registros de una muestra, con el que cambia primero en la parte baja.
    pub(in crate::native) fn pack(&self, point: [f64; 2]) -> u32 {
        let [a, b] = self.order();
        centollo_gpu::pack(point[a] as u32, point[b] as u32)
    }
    fn order(&self) -> [usize; 2] {
        self.polynomials.as_ref().map_or([0, 1], |p| p.regs)
    }
    /// Termina las muestras cuyo prefijo ya está calculado.
    pub(in crate::native) fn finish(
        &self,
        p: &Program,
        states: &[u32],
        dest: &mut [[f64; 4]],
        outputs: usize,
    ) -> Result<()> {
        let [a, _] = self.order();
        // El prefijo solo deja vivos esos dos registros.
        self.complete(p, dest, outputs, |r, i| {
            centollo_gpu::unpack(states[i])[usize::from(r != a)]
        })
    }
}
// Contraer productos y sumas de funciones de sombreado. Un temporal
// puede omitirse únicamente si no lo vuelve a leer ninguna instrucción.
fn contract(code: &mut Vec<(usize, Instr)>, result: &[Source]) {
    use Instr::*;
    let bit = |r: usize| 1u32 << r;
    let mut live = result
        .iter()
        .filter_map(|s| s.register())
        .fold(0, |mask, r| mask | bit(r));
    let mut n = code.len();
    let mut out = Vec::with_capacity(n);
    while n > 0 {
        let (dst, op) = code[n - 1];
        let before = live & !bit(dst);
        if n >= 4
            && let [
                (t, Mul(x, y)),
                (u, Offset(a, k)),
                (v, Add(b, c)),
                (_, Rem(d, m, _)),
            ] = code[n - 4..n]
            && a == t
            && v == d
            && (b == u || c == u)
            && ![t, u, v].iter().any(|&r| before & bit(r) != 0)
        {
            let z = if b == u { c } else { b };
            if z != t && z != u {
                out.push((dst, Polynomial(x, y, z, k, m)));
                live = before | bit(x) | bit(y) | bit(z);
                n -= 4;
                continue;
            }
        }
        live = before
            | match op {
                Add(x, y) | Mul(x, y) | And(x, y) | Or(x, y) | Xor(x, y) => bit(x) | bit(y),
                Scale(x, _)
                | Offset(x, _)
                | Rem(x, ..)
                | Mask(x, _)
                | OrConst(x, _)
                | XorConst(x, _) => bit(x),
                Polynomial(..) => unreachable!(),
            };
        out.push((dst, op));
        n -= 1;
    }
    out.reverse();
    *code = out;
}
impl Batch {
    pub(in crate::native) fn compile(program: &Program, domain: &[[f64; 2]]) -> Option<Self> {
        if program.len() < 256 || domain.len() > 2 {
            return None;
        }
        let mut stack = vec![];
        for (i, &[lo, hi]) in domain.iter().enumerate() {
            if lo < 0. || hi > i32::MAX as f64 {
                return None;
            }
            stack.push(Raw(i, hi as u32))
        }
        let mut narrow = domain.iter().all(|d| d[1] < (1 << 24) as f64);
        let mut code = vec![];
        let mut end = 0;
        for op in program.0.iter().copied() {
            let n = stack.len();
            match op {
                Number(v) if v >= 0. && v.fract() == 0. && v <= i32::MAX as f64 => {
                    stack.push(Literal(v as u32))
                }
                Number(v)
                    if v < 0.
                        && v.fract() == 0.
                        && v >= i32::MIN as f64
                        && program.0.get(end + 1) == Some(&Roll) =>
                {
                    stack.push(Literal((v as i32) as u32))
                }
                Swap if n >= 2 => stack.swap(n - 1, n - 2),
                Pop => {
                    stack.pop()?;
                }
                Dup => stack.push(*stack.last()?),
                Trunc => {
                    if let Raw(i, max) = *stack.last()? {
                        stack[n - 1] = Register(i, max)
                    }
                }
                Roll if n >= 2 => {
                    let steps = stack.pop()?.literal()? as i32;
                    let count = stack.pop()?.literal()?;
                    let k = stack.len().checked_sub(count)?;
                    if count > 0 {
                        stack[k..].rotate_right(steps.rem_euclid(count as i32) as usize)
                    }
                }
                Copy | Index => {
                    let count = stack.pop()?.literal()?;
                    let k = stack.len().checked_sub(count)?;
                    if op == Copy {
                        stack.extend_from_within(k..)
                    } else {
                        stack.push(stack[k.checked_sub(1)?])
                    }
                }
                Add | Mul | Mod | And | Or | Xor => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    let (max_a, max_b) = (a.bound()?, b.bound()?);
                    let used = stack
                        .iter()
                        .filter_map(|s| s.register())
                        .fold(0u32, |mask, r| mask | (1 << r));
                    let dest = used.trailing_ones() as usize;
                    if dest >= REGISTERS {
                        return None;
                    }
                    // El camino SIMD de coma flotante interpreta Mask como resto.
                    // Las máscaras arbitrarias requieren registros enteros.
                    if matches!(op, And | Or | Xor) {
                        narrow = false;
                    }
                    let union = || {
                        u32::MAX
                            .checked_shr((max_a | max_b).leading_zeros())
                            .unwrap_or(0)
                    };
                    let (ins, bound) = match (op, a, b) {
                        (And, Register(x, _), Register(y, _)) => {
                            (Instr::And(x, y), max_a.min(max_b))
                        }
                        (Or, Register(x, _), Register(y, _)) => (Instr::Or(x, y), union()),
                        (Xor, Register(x, _), Register(y, _)) => (Instr::Xor(x, y), union()),
                        (And, Register(x, _), Literal(k)) | (And, Literal(k), Register(x, _)) => {
                            (Instr::Mask(x, k), max_a.min(max_b))
                        }
                        (Or, Register(x, _), Literal(k)) | (Or, Literal(k), Register(x, _)) => {
                            (Instr::OrConst(x, k), union())
                        }
                        (Xor, Register(x, _), Literal(k)) | (Xor, Literal(k), Register(x, _)) => {
                            (Instr::XorConst(x, k), union())
                        }
                        (Add, Register(x, _), Register(y, _)) => {
                            (Instr::Add(x, y), max_a.checked_add(max_b)?)
                        }
                        (Mul, Register(x, _), Register(y, _)) => {
                            (Instr::Mul(x, y), max_a.checked_mul(max_b)?)
                        }
                        (Add, Register(x, _), Literal(b)) | (Add, Literal(b), Register(x, _)) => {
                            (Instr::Offset(x, b), max_a.checked_add(max_b)?)
                        }
                        (Mul, Register(x, _), Literal(b)) | (Mul, Literal(b), Register(x, _)) => {
                            (Instr::Scale(x, b), max_a.checked_mul(max_b)?)
                        }
                        (Mod, Register(x, _), Literal(m)) if m.is_power_of_two() => {
                            (Instr::Mask(x, m - 1), m - 1)
                        }
                        (Mod, Register(x, _), Literal(m)) if m > 1 => {
                            (Instr::Rem(x, m, ((1u64 << 32) / m as u64) as u32), m - 1)
                        }
                        _ => return None,
                    };
                    if bound > i32::MAX as u32 {
                        return None;
                    }
                    narrow &= bound < (1 << 24) && max_a < (1 << 24) && max_b < (1 << 24);
                    code.push((dest, ins));
                    stack.push(Register(dest, bound))
                }
                _ => break,
            }
            if stack.len() > STACK {
                return None;
            }
            end += 1;
        }
        if code.len() < 128
            || stack
                .iter()
                .any(|v| matches!(v, Raw(..) | Literal(2147483648..)))
        {
            return None;
        }
        // Sin SIMD, Rem usa el recíproco precalculado y evita dividir por muestra.
        if narrow {
            contract(&mut code, &stack);
        }
        let operand = |(i, source): (usize, &Source)| match *source {
            Literal(v) => Operand::Constant(f64::from(v)),
            Register(..) | Raw(..) => Operand::Stored(i),
        };
        let operands = stack.iter().enumerate().map(operand).collect();
        let tail = Tail::compile(program, end, operands);
        #[cfg(any(feature = "simd", feature = "offload"))]
        let two = stack.iter().filter_map(|v| v.register()).all(|i| i < 2);
        Some(Self {
            tail,
            #[cfg(any(feature = "simd", feature = "offload"))]
            polynomials: if narrow && two {
                PolynomialPairs::compile(&code, domain)
            } else {
                None
            },
            #[cfg(feature = "simd")]
            masked: if two && matches!(code.last(), Some((_, Instr::Mask(..)))) {
                masked::Masked::compile(&code, domain)
            } else {
                None
            },
            code,
            narrow,
            result: stack,
            end,
        })
    }
    /// Primera operación que no pertenece al prefijo.
    pub(in crate::native) fn end(&self) -> usize {
        self.end
    }
    /// Libera lo que no hace falta para evaluar.
    pub(in crate::native) fn reduce(&mut self) {
        // Con SIMD solo se leen las constantes empaquetadas.
        #[cfg(feature = "simd")]
        if self.polynomials.is_some() || self.masked.is_some() {
            self.code = vec![]
        }
    }
    pub(in crate::native) fn bytes(&self) -> usize {
        let code = self.code.capacity() * size_of::<(usize, Instr)>();
        #[cfg(any(feature = "simd", feature = "offload"))]
        let code = code + self.polynomials.as_ref().map_or(0, PolynomialPairs::bytes);
        #[cfg(feature = "simd")]
        let code = code + self.masked.as_ref().map_or(0, masked::Masked::bytes);
        code + self.tail.as_ref().map_or(0, Tail::bytes)
    }
    pub(in crate::native) fn run(
        &self,
        p: &Program,
        points: &[[f64; 2]],
        dest: &mut [[f64; 4]],
        outputs: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        let mut regs = [[0u32; LANES]; REGISTERS];
        for (i, pt) in points.iter().enumerate() {
            regs[0][i] = pt[0] as u32;
            regs[1][i] = pt[1] as u32
        }
        #[cfg(feature = "simd")]
        if let Some(masked) = &self.masked {
            fearless_simd::dispatch!(fearless_simd::Level::new(), level => masked.eval(level,&mut regs,stop))?;
            return self.complete(p, dest, outputs, |r, i| regs[r][i]);
        }
        #[cfg(feature = "simd")]
        if let Some(polynomials) = &self.polynomials {
            polynomials.run(&mut regs, stop)?;
            return self.complete(p, dest, outputs, |r, i| regs[r][i]);
        }
        if self.narrow && cfg!(feature = "simd") {
            #[cfg(feature = "simd")]
            fearless_simd::dispatch!(fearless_simd::Level::new(), level => self.small_int(level,&mut regs,stop))?;
            #[cfg(not(feature = "simd"))]
            self.execute(&mut regs, stop)?;
        } else {
            self.execute(&mut regs, stop)?
        }
        self.complete(p, dest, outputs, |r, i| regs[r][i])
    }
    /// Reconstruye la pila de cada muestra a partir de sus registros y ejecuta
    /// el resto del programa.
    fn complete(
        &self,
        p: &Program,
        dest: &mut [[f64; 4]],
        outputs: usize,
        register: impl Fn(usize, usize) -> u32,
    ) -> Result<()> {
        if let Some(tail) = &self.tail {
            let n = dest.len();
            return tail.run(dest, outputs, |columns| {
                for (column, source) in columns.iter_mut().zip(&self.result) {
                    if let Register(r, _) | Raw(r, _) = *source {
                        for (i, v) in column[..n].iter_mut().enumerate() {
                            *v = f64::from(register(r, i))
                        }
                    }
                }
            });
        }
        let mut stack = [0.; STACK];
        for (i, pixel) in dest.iter_mut().enumerate() {
            for (target, source) in stack.iter_mut().zip(&self.result) {
                *target = match *source {
                    Literal(v) => v,
                    Register(r, _) | Raw(r, _) => register(r, i),
                } as f64
            }
            p.resume(self.end, &stack[..self.result.len()], &mut pixel[..outputs])?
        }
        Ok(())
    }
    // Todos los intermedios de este camino caben en la mantisa de f32.
    // Una división redondeada al más próximo tampoco puede saltar al entero
    // siguiente: su error relativo máximo es 2^-24, menor que 1/n.
    #[cfg(feature = "simd")]
    #[inline(always)]
    fn small_int<S: fearless_simd::Simd>(
        &self,
        level: S,
        out: &mut [[u32; LANES]; REGISTERS],
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        use Instr::*;
        use fearless_simd::{f32x8, prelude::*};
        let mut regs = [[f32x8::splat(level, 0.); LANES / 8]; REGISTERS];
        for i in 0..2 {
            for (dst, samples) in regs[i].iter_mut().zip(out[i].as_chunks::<8>().0) {
                *dst = f32x8::from_slice(level, &samples.map(|v| v as f32));
            }
        }
        for (pc, &(dst, ref op)) in self.code.iter().enumerate() {
            if pc % 4096 == 0 && stop() {
                return Err(Error::Cancelled);
            }
            macro_rules! apply {
                ($i:ident,$v:expr) => {{
                    for $i in 0..LANES / 8 {
                        regs[dst][$i] = $v;
                    }
                }};
            }
            match *op {
                Add(x, y) => apply!(i, regs[x][i] + regs[y][i]),
                Mul(x, y) => apply!(i, regs[x][i] * regs[y][i]),
                Offset(x, k) => apply!(i, regs[x][i] + k as f32),
                Scale(x, k) => apply!(i, regs[x][i] * k as f32),
                Polynomial(x, y, z, k, m) => {
                    let d = m as f32;
                    // Redondear el recíproco hacia abajo. Como v < 2^24,
                    // el redondeo final no alcanza el entero siguiente.
                    // Con m >= 3, el error de cociente es menor que uno.
                    // El producto y la resta de la corrección son exactos.
                    let approx = d.recip();
                    let inv = if (approx as f64) * (d as f64) > 1. {
                        approx.next_down()
                    } else {
                        approx
                    };
                    apply!(i, {
                        // El análisis de rango demuestra que estos productos
                        // y sumas son enteros exactos incluso sin FMA.
                        let v = regs[x][i].mul_add(regs[y][i], regs[z][i]) + k as f32;
                        let a = (v * inv).floor().mul_add(f32x8::splat(level, -d), v);
                        a.simd_ge(d).select(a - d, a)
                    })
                }
                And(..) | Or(..) | Xor(..) | OrConst(..) | XorConst(..) => unreachable!(),
                Rem(x, k, _) | Mask(x, k) => {
                    let d = if matches!(op, Mask(..)) { k + 1 } else { k } as f32;
                    apply!(i, {
                        let v = regs[x][i];
                        v - (v / d).floor() * d
                    })
                }
            }
        }
        for item in &self.result {
            if let Register(i, _) = *item {
                for (dst, v) in out[i].as_chunks_mut::<8>().0.iter_mut().zip(regs[i]) {
                    *dst = v.to_array().map(|n| n as u32)
                }
            }
        }
        Ok(())
    }
    fn execute(&self, regs: &mut [[u32; LANES]; REGISTERS], stop: &dyn Fn() -> bool) -> Result<()> {
        use Instr::*;
        for (pc, &(dst, ref op)) in self.code.iter().enumerate() {
            if pc % 4096 == 0 && stop() {
                return Err(Error::Cancelled);
            }
            macro_rules! apply {
                ($i:ident,$v:expr) => {{
                    for $i in 0..LANES {
                        regs[dst][$i] = $v;
                    }
                }};
            }
            match *op {
                Add(x, y) => apply!(i, regs[x][i] + regs[y][i]),
                Mul(x, y) => apply!(i, regs[x][i] * regs[y][i]),
                And(x, y) => apply!(i, regs[x][i] & regs[y][i]),
                Or(x, y) => apply!(i, regs[x][i] | regs[y][i]),
                Xor(x, y) => apply!(i, regs[x][i] ^ regs[y][i]),
                OrConst(x, k) => apply!(i, regs[x][i] | k),
                XorConst(x, k) => apply!(i, regs[x][i] ^ k),
                Offset(x, k) => apply!(i, regs[x][i] + k),
                Scale(x, k) => apply!(i, regs[x][i] * k),
                Mask(x, k) => apply!(i, regs[x][i] & k),
                Polynomial(x, y, z, k, m) => {
                    apply!(i, (regs[x][i] * regs[y][i] + k + regs[z][i]) % m)
                }
                Rem(x, k, recip) => apply!(i, {
                    // El cociente aproximado queda, como máximo, una unidad por debajo.
                    let v = regs[x][i];
                    let q = ((v as u64 * recip as u64) >> 32) as u32;
                    let r = v - q * k;
                    if r >= k { r - k } else { r }
                }),
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bitwise_registers_and_constants_match_scalar() {
        // Máscara no contigua, operandos en ambos órdenes y cola fraccionaria.
        let body = "2 copy xor 170 and 3 -1 roll or exch 255 xor 1 index and 17 or exch 33 xor ";
        let src = format!(
            "{{ cvi exch cvi exch {} 255 div exch 255 div }}",
            body.repeat(48)
        );
        let p = Program::parse(src.as_bytes()).unwrap();
        let b = Batch::compile(&p, &[[0., 255.]; 2]).unwrap();
        assert!(!b.narrow);
        assert!(b.end() > 600);
        assert!(Batch::compile(&p, &[[-1., 255.]; 2]).is_none());
        let points: Vec<_> = (0..LANES - 3)
            .map(|i| [(i % 256) as f64 + 0.9, (255 - i * 7 % 256) as f64])
            .collect();
        let mut pixels = [[0.; 4]; LANES - 3];
        assert!(matches!(
            b.run(&p, &points, &mut pixels, 2, &|| true),
            Err(Error::Cancelled)
        ));
        b.run(&p, &points, &mut pixels, 2, &|| false).unwrap();
        for (pt, pixel) in points.iter().zip(pixels) {
            let mut expected = [0.; 2];
            p.run(pt, &mut expected).unwrap();
            assert_eq!(pixel[..2], expected);
        }
    }

    #[test]
    fn fused_samples_match_scalar_and_leave_live_temporaries_intact() {
        for modulus in [3, 11, 101, 257, 997, 3079, 4094] {
            let mut formula = String::from("{ cvi exch cvi exch ");
            for i in 0..96 {
                formula.push_str(&format!(
                    "dup dup mul {} add 3 -1 roll add {modulus} mod ",
                    i % modulus
                ));
            }
            formula.push('}');
            let p = Program::parse(formula.as_bytes()).unwrap();
            let b = Batch::compile(&p, &[[0., modulus as f64]; 2]).unwrap();
            assert!(
                b.code
                    .iter()
                    .any(|(_, op)| matches!(op, Instr::Polynomial(..)))
            );
            let args: Vec<_> = (0..LANES)
                .map(|i| [((i * 137) % modulus) as f64, (modulus - i % modulus) as f64])
                .collect();
            let mut out = [[0.; 4]; LANES];
            b.run(&p, &args, &mut out, 2, &|| false).unwrap();
            for (input, got) in args.iter().zip(out) {
                let mut want = [0.; 2];
                p.run(input, &mut want).unwrap();
                assert_eq!(got[..2], want);
            }
        }
        let mut code = vec![
            (2, Instr::Mul(1, 1)),
            (2, Instr::Offset(2, 5)),
            (0, Instr::Add(2, 0)),
            (0, Instr::Rem(0, 317, 0)),
        ];
        contract(&mut code, &[Register(2, 10)]);
        assert_eq!(code.len(), 4);
    }
    #[cfg(feature = "simd")]
    #[test]
    fn polynomial_pairs_check_bounds_tails_and_cancellation() {
        for modulus in [17, 127, 773, 2047, 4091, 4094] {
            let code = (0..116)
                .map(|i| {
                    format!(
                        "dup dup mul {} add 3 -1 roll add {modulus} mod ",
                        (17 * i + 5) % modulus
                    )
                })
                .collect::<String>();
            let src = format!("{{ cvi exch cvi exch {code} }}");
            let p = Program::parse(src.as_bytes()).unwrap();
            let b = Batch::compile(&p, &[[0., modulus as f64]; 2]).unwrap();
            assert!(b.polynomials.is_some());
            let mut out = [[0.; 4]; LANES];
            for count in [1, 7, 64, LANES - 1, LANES] {
                let input = (0..count)
                    .map(|i| {
                        [
                            (i * 113 % (modulus + 1)) as f64,
                            (modulus - i * 207 % modulus) as f64,
                        ]
                    })
                    .collect::<Vec<_>>();
                b.run(&p, &input, &mut out[..count], 2, &|| false).unwrap();
                for (xy, sample) in input.iter().zip(out.iter()) {
                    let mut expected = [0.; 2];
                    p.run(xy, &mut expected).unwrap();
                    assert_eq!(sample[..2], expected);
                }
            }
            assert!(matches!(
                b.run(&p, &[[0.; 2]], &mut out[..1], 2, &|| true),
                Err(Error::Cancelled)
            ));
            let pairs = &b.code;
            assert!(PolynomialPairs::compile(pairs, &[[0., modulus as f64 + 1.]; 2]).is_none());
            assert!(PolynomialPairs::compile(&pairs[..pairs.len() - 1], &[[0., 1.]; 2]).is_none());
            let mut mixed = pairs.clone();
            mixed[3].1 = Instr::Add(0, 1);
            assert!(PolynomialPairs::compile(&mixed, &[[0., 1.]; 2]).is_none());
        }
    }
    #[cfg(feature = "simd")]
    #[test]
    fn alternating_linear_and_quadratic_terms() {
        for m in [17, 1009, 3833, 4093] {
            let mut src = String::from("{ cvi exch cvi exch ");
            for i in 0..130 {
                if i % 3 == 1 {
                    src.push_str("dup dup mul ");
                } else {
                    src.push_str(&format!("dup {} mul ", (97 * i) % m));
                }
                src.push_str(&format!("{} add 3 2 roll add {m} mod ", (919 * i) % m));
            }
            src.push('}');
            let p = Program::parse(src.as_bytes()).unwrap();
            let b = Batch::compile(&p, &[[0., m as f64]; 2]).unwrap();
            assert!(b.polynomials.is_some());
            let mut out = [[0.; 4]; LANES];
            let points: Vec<_> = (0..LANES - 1)
                .map(|i| [(i * 127 % m) as f64, (m - i * 17 % m) as f64])
                .collect();
            b.run(&p, &points, &mut out[..points.len()], 2, &|| false)
                .unwrap();
            for (xy, sample) in points.iter().zip(out.iter()) {
                let mut expected = [0.; 2];
                p.run(xy, &mut expected).unwrap();
                assert_eq!(expected, sample[..2]);
            }
        }
    }

    #[test]
    fn equals_scalar() {
        let mut src = String::from("{cvi exch cvi exch ");
        for i in 0..144 {
            src.push_str(&format!("{i} add 937 mod exch 2 mul 853 mod "))
        }
        src.push_str("exch 10 div exch 12 div}");
        let p = Program::parse(src.as_bytes()).unwrap();
        let b = Batch::compile(&p, &[[0., 1000.]; 2]).unwrap();
        let args: Vec<_> = (0..LANES)
            .map(|i| [(i % 1000) as f64 + 0.1, 1000. - (i * 7 % 1001) as f64])
            .collect();
        let mut out = [[0.; 4]; LANES];
        b.run(&p, &args, &mut out, 2, &|| false).unwrap();
        for (pt, v) in args.iter().zip(out) {
            let mut scalar = [0.; 2];
            p.run(pt, &mut scalar).unwrap();
            assert_eq!(v[..2], scalar)
        }
    }
}
