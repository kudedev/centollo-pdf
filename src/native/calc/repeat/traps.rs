//! Condiciones que echan a una órbita para siempre.
//!
//! Algunos programas miran tras cada paso si la órbita ha caído en ciertas zonas
//! del plano y, si es así, la mandan lejos del umbral. Cuando del resultado solo
//! se lee el contador, eso equivale a pararla. La condición se evalúa para
//! varias órbitas a la vez con senos aproximados y una cota de su error. Solo si
//! los dos lados quedan más cerca que esa cota decide el cálculo exacto.
use super::Op::*;
use super::{Eval, Quadratic, Row, Step};
use fearless_simd::{Simd, f64x4, mask64x4, prelude::*};

/// Valores de una condición, con las dos coordenadas.
const NODES: usize = 24;
/// Condiciones que puede llevar detrás un paso.
pub(super) const MOST: usize = 4;
/// Cota del error del seno aproximado, sin contar el de su argumento.
const SINE: f64 = 1e-9;
/// Con más error no compensa: habría demasiados casos dudosos.
const MARGIN: f64 = 1e-6;

/// Tramo del programa en el que cada paso va seguido de las mismas condiciones.
pub(super) struct Phase {
    /// Pasos dados al terminar.
    pub end: usize,
    pub traps: Vec<Trap>,
}
/// Condición sobre las dos coordenadas. Los nodos 0 y 1 son `x` e `y`.
pub(super) struct Trap {
    nodes: Vec<Eval>,
    /// Salta si el primero es menor que el segundo.
    sides: [usize; 2],
    margin: f64,
    /// Cuánto puede cambiar la diferencia de los lados por unidad de distancia.
    steep: f64,
    /// Paso original, para decidir los casos dudosos.
    step: Step,
    registers: usize,
    axes: [usize; 2],
}
/// Nodos de varios vectores a la vez.
pub(super) type Values<S, const N: usize> = [[f64x4<S>; N]; NODES];
#[inline(always)]
pub(super) fn blank<S: Simd, const N: usize>(level: S) -> [Values<S, N>; MOST] {
    [[[f64x4::splat(level, 0.); N]; NODES]; MOST]
}

impl Trap {
    /// `n` es el número de registros del programa.
    pub fn compile(step: &Step, map: &Quadratic, n: usize) -> Option<Self> {
        let prefix = &step.code[..step.start];
        if step.quadratic.is_some() || step.guard.checked_sub(n)? + 1 != prefix.len() {
            return None;
        }
        // Solo cambia una coordenada, y se va más allá del umbral.
        let away = |k: usize, result: usize| {
            let Number(v) = step.code.get(result.checked_sub(n)?)?.op else {
                return None;
            };
            ((k == map.x || k == map.y) && v.is_finite() && v * v > map.bound).then_some(())
        };
        let mut changed = 0;
        for (k, &result) in step.results.iter().enumerate() {
            if result != k {
                away(k, result)?;
                changed += 1;
            }
        }
        if changed != 1 || prefix.len() + 2 > NODES {
            return None;
        }
        // Mientras la órbita sigue viva ninguna coordenada pasa del umbral.
        let reach = map.bound.sqrt() * (1. + 1e-9);
        // Valor mayor, error y pendiente de cada nodo.
        let mut bounds = vec![(reach, 0., 1.); 2];
        let mut nodes = vec![
            Eval {
                op: Pop,
                a: 0,
                b: 0
            };
            2
        ];
        let node = |k: usize| match k {
            k if k == map.x => Some(0),
            k if k == map.y => Some(1),
            k => Some(k.checked_sub(n)? + 2),
        };
        let (last, body) = prefix.split_last()?;
        for eval in body {
            let (op, unary) = match eval.op {
                Number(v) if v.is_finite() => {
                    nodes.push(Eval {
                        op: eval.op,
                        a: 0,
                        b: 0,
                    });
                    bounds.push((v.abs(), 0., 0.));
                    continue;
                }
                op @ (Add | Sub | Mul) => (op, false),
                op @ (Sin | Cos | Neg | Abs) => (op, true),
                _ => return None,
            };
            let a = node(eval.a)?;
            let b = if unary { a } else { node(eval.b)? };
            let ((va, ea, ga), (vb, eb, gb)) = (*bounds.get(a)?, *bounds.get(b)?);
            let (size, error, steep) = match op {
                Add | Sub => (va + vb, ea + eb, ga + gb),
                Mul => (va * vb, va * eb + vb * ea + ea * eb, va * gb + vb * ga),
                Sin | Cos => (1., (ea + va * 1e-15).to_radians() + SINE, ga.to_radians()),
                _ => (va, ea, ga),
            };
            // Con operandos exactos la operación redondea igual que la original.
            let error = if error > 0. { error + size * 1e-15 } else { 0. };
            if !size.is_finite() || size > 1e15 {
                return None;
            }
            nodes.push(Eval { op, a, b });
            bounds.push((size + error, error, steep * (1. + 1e-9)));
        }
        let (a, b) = (node(last.a)?, node(last.b)?);
        let sides = match last.op {
            Lt | Le => [a, b],
            Gt | Ge => [b, a],
            _ => return None,
        };
        let ((_, ea, ga), (_, eb, gb)) = (*bounds.get(a)?, *bounds.get(b)?);
        let (margin, steep) = (ea + eb, ga + gb);
        (margin < MARGIN && steep.is_finite()).then(|| Self {
            nodes,
            sides,
            margin,
            steep,
            step: step.clone(),
            registers: n,
            axes: [map.x, map.y],
        })
    }
    pub fn step(&self) -> &Step {
        &self.step
    }
    pub fn same(&self, other: &Self) -> bool {
        self.step == other.step
    }
    /// Coloca las constantes, que no cambian entre pasos.
    #[inline(always)]
    pub fn prepare<S: Simd, const N: usize>(&self, level: S, values: &mut Values<S, N>) {
        for (value, node) in values.iter_mut().zip(&self.nodes) {
            if let Number(v) = node.op {
                *value = [f64x4::splat(level, v); N];
            }
        }
    }
    /// Cuánto pasa el segundo lado del primero. Salta si es positivo.
    #[inline(always)]
    fn gaps<S: Simd, const N: usize>(
        &self,
        level: S,
        values: &mut Values<S, N>,
        at: &[[f64x4<S>; 2]; N],
    ) -> [f64x4<S>; N] {
        for v in 0..N {
            [values[0][v], values[1][v]] = at[v];
        }
        for (i, &Eval { op, a, b }) in self.nodes.iter().enumerate().skip(2) {
            let (a, b) = (values[a % NODES], values[b % NODES]);
            // Sin cierres: cada uno sería una llamada fuera del despachador.
            macro_rules! each {
                ($v:ident => $value:expr) => {
                    for $v in 0..N {
                        values[i % NODES][$v] = $value;
                    }
                };
            }
            match op {
                Add => each!(v => a[v] + b[v]),
                Sub => each!(v => a[v] - b[v]),
                Mul => each!(v => a[v] * b[v]),
                Sin => each!(v => sine(level, a[v])),
                Cos => each!(v => cosine(level, a[v])),
                Neg => each!(v => -a[v]),
                Abs => each!(v => a[v].abs()),
                _ => {}
            }
        }
        let [a, b] = self.sides;
        let (mut gaps, a) = (values[b % NODES], values[a % NODES]);
        for v in 0..N {
            gaps[v] -= a[v];
        }
        gaps
    }
    /// Órbitas en las que salta. Vale cualquier respuesta en las que ya han
    /// pasado el umbral.
    #[inline(always)]
    pub fn springs<S: Simd, const N: usize>(
        &self,
        level: S,
        values: &mut Values<S, N>,
        at: &[[f64x4<S>; 2]; N],
    ) -> [mask64x4<S>; N] {
        let gaps = self.gaps(level, values, at);
        let margin = f64x4::splat(level, self.margin);
        let zero = f64x4::splat(level, 0.);
        let mut fired = [zero.simd_gt(zero); N];
        for v in 0..N {
            fired[v] = if gaps[v].abs().simd_le(margin).any_true() {
                self.exact(level, at[v])
            } else {
                gaps[v].simd_gt(zero)
            };
        }
        fired
    }
    /// Distancia hasta la que seguro que no salta alrededor de cada órbita.
    #[inline(always)]
    pub fn room<S: Simd, const N: usize>(
        &self,
        level: S,
        values: &mut Values<S, N>,
        at: &[[f64x4<S>; 2]; N],
    ) -> [f64x4<S>; N] {
        let mut gaps = self.gaps(level, values, at);
        let margin = f64x4::splat(level, self.margin);
        let ease = f64x4::splat(level, (1. - 1e-9) / self.steep.max(1e-9));
        for gap in &mut gaps {
            *gap = (-*gap - margin) * ease;
        }
        gaps
    }
    #[cold]
    #[inline(never)]
    fn exact<S: Simd>(&self, level: S, [x, y]: [f64x4<S>; 2]) -> mask64x4<S> {
        let mut fired = [0.; 4];
        for (lane, fired) in fired.iter_mut().enumerate() {
            let mut row: Row = [0.; super::MAX];
            row[self.axes[0]] = x.as_slice()[lane];
            row[self.axes[1]] = y.as_slice()[lane];
            // Un error solo es posible fuera del umbral.
            *fired = match self.step.apply(&mut row, self.registers, 0) {
                Ok(true) => 1.,
                _ => 0.,
            };
        }
        f64x4::from_slice(level, &fired).simd_gt(0.)
    }
}

/// Seno de un cuarto de vuelta a cada lado, con el argumento en vueltas.
#[inline(always)]
fn quarter<S: Simd>(level: S, turns: f64x4<S>) -> f64x4<S> {
    // Serie de Taylor de sin(2πt). El primer término omitido no llega a 7e-10.
    const TERMS: [f64; 7] = {
        let mut terms = [0.; 7];
        let step = std::f64::consts::TAU * std::f64::consts::TAU;
        let (mut term, mut k) = (std::f64::consts::TAU, 0);
        while k < 7 {
            terms[k] = term;
            term = -term * step / ((2 * k + 2) * (2 * k + 3)) as f64;
            k += 1;
        }
        terms
    };
    let square = turns * turns;
    let mut sum = f64x4::splat(level, TERMS[6]);
    for term in TERMS[..6].iter().rev() {
        sum = sum.mul_add(square, f64x4::splat(level, *term));
    }
    sum * turns
}
/// Parte de la vuelta que recorre un ángulo en grados, entre -1/2 y 1/2.
#[inline(always)]
fn turn<S: Simd>(degrees: f64x4<S>) -> f64x4<S> {
    let turns = degrees * (1. / 360.);
    turns - turns.round_ties_even()
}
#[inline(always)]
fn sine<S: Simd>(level: S, degrees: f64x4<S>) -> f64x4<S> {
    let turns = turn(degrees);
    let size = turns.abs();
    // Más allá de un cuarto de vuelta se repiten los mismos valores.
    let folded = size.min(f64x4::splat(level, 0.5) - size);
    quarter(level, folded).copysign(turns)
}
#[inline(always)]
fn cosine<S: Simd>(level: S, degrees: f64x4<S>) -> f64x4<S> {
    quarter(level, f64x4::splat(level, 0.25) - turn(degrees).abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approximate_sines_stay_within_their_bound() {
        fearless_simd::dispatch!(fearless_simd::Level::new(), level => {
            for i in 0..200_000 {
                let degrees = (f64::from(i) - 1e5) * 1.2345;
                let v = f64x4::splat(level, degrees);
                // El argumento también redondea.
                let bound = SINE + degrees.abs().to_radians() * 1e-15;
                let (s, c) = (sine(level, v).as_slice()[0], cosine(level, v).as_slice()[0]);
                assert!((s - degrees.to_radians().sin()).abs() <= bound, "{degrees}");
                assert!((c - degrees.to_radians().cos()).abs() <= bound, "{degrees}");
            }
        })
    }
}
