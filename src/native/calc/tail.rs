//! Evalúa por columnas el final de una función que no tiene saltos. La pila se
//! resuelve al compilar, así que mover operandos no cuesta nada al dibujar.
//! Cada muestra pasa por las mismas operaciones y en el mismo orden que en el
//! evaluador general, con el mismo resultado y los mismos errores.
use super::lanes::LANES;
use super::{Op, Op::*, Program, Result, STACK, bounded, invalid, value};

/// Valores de un operando para un bloque de muestras.
pub(super) type Column = [f64; LANES];
#[derive(Clone, Copy)]
pub(super) enum Operand {
    Stored(usize),
    Constant(f64),
}
use Operand::*;
const _: () = assert!(STACK <= u128::BITS as usize);
struct Step {
    op: Op,
    dest: usize,
    /// Las operaciones de un operando solo usan el segundo.
    operands: [Operand; 2],
}
pub(super) struct Tail {
    steps: Vec<Step>,
    columns: usize,
    results: Vec<Operand>,
    /// Los resultados que no son finitos se sustituyen.
    loose: bool,
}
impl Tail {
    /// `stack` es la pila al llegar a `from`, con sus valores en las primeras
    /// columnas. Un programa con saltos, o que siempre falla, queda para el
    /// evaluador general.
    pub fn compile(p: &Program, from: usize, mut stack: Vec<Operand>) -> Option<Self> {
        let mut columns = stack.len();
        let mut steps = vec![];
        for &op in p.0.get(from..)? {
            let count = |v: Operand, most: usize| match v {
                Constant(k) if k >= 0. && k.fract() == 0. && k <= most as f64 => Some(k as usize),
                _ => None,
            };
            match op {
                Jump(_) | Skip(_) => return None,
                Number(v) => stack.push(Constant(v)),
                Pop => {
                    stack.pop()?;
                }
                Dup => stack.push(*stack.last()?),
                Swap => {
                    let last = stack.len().checked_sub(2)?;
                    stack[last..].reverse();
                }
                Copy => {
                    let top = stack.pop()?;
                    let k = count(top, stack.len())?;
                    stack.extend_from_within(stack.len() - k..);
                }
                Index => {
                    let top = stack.pop()?;
                    let k = count(top, stack.len().checked_sub(1)?)?;
                    stack.push(stack[stack.len() - 1 - k]);
                }
                Roll => {
                    let Constant(steps) = stack.pop()? else {
                        return None;
                    };
                    let top = stack.pop()?;
                    let k = count(top, stack.len())?;
                    let part = stack.len() - k;
                    if k > 0 {
                        let turn = (steps as i64).rem_euclid(k as i64) as usize;
                        stack[part..].rotate_right(turn);
                    }
                }
                _ => {
                    let b = stack.pop()?;
                    let a = if op.unary() { b } else { stack.pop()? };
                    if let (Constant(a), Constant(b)) = (a, b) {
                        stack.push(Constant(value(op, a, b)));
                    } else {
                        // La primera columna que no usa la pila. Nunca hay más
                        // columnas que operandos, así que caben en una palabra.
                        let used = stack.iter().fold(0u128, |mask, v| match v {
                            Stored(c) => mask | 1 << c,
                            Constant(_) => mask,
                        });
                        let dest = used.trailing_ones() as usize;
                        columns = columns.max(dest + 1);
                        steps.push(Step {
                            op,
                            dest,
                            operands: [a, b],
                        });
                        stack.push(Stored(dest));
                    }
                }
            }
            let finite = !matches!(stack.last(), Some(Constant(v)) if !v.is_finite());
            if stack.len() > STACK || !finite {
                return None;
            }
        }
        Some(Self {
            steps,
            columns,
            results: stack,
            loose: p.2,
        })
    }
    pub fn bytes(&self) -> usize {
        self.steps.capacity() * size_of::<Step>()
    }
    /// Evalúa un bloque. `load` llena las primeras columnas con las `n`
    /// muestras.
    pub fn run(
        &self,
        dest: &mut [[f64; 4]],
        outputs: usize,
        load: impl Fn(&mut [Column]),
    ) -> Result<()> {
        if self.results.len() != outputs || outputs > 4 {
            return Err(invalid());
        }
        let n = dest.len();
        let mut columns = vec![[0.; LANES]; self.columns];
        load(&mut columns);
        if n < LANES {
            // Las posiciones sin muestra repiten una válida, para que no fallen.
            for column in &mut columns {
                let valid = column[0];
                column[n..].fill(valid);
            }
        }
        let read = |columns: &[Column], v: Operand| match v {
            Stored(c) => columns[c],
            Constant(v) => [v; LANES],
        };
        for step in &self.steps {
            let [a, b] = step.operands.map(|v| read(&columns, v));
            let dest = &mut columns[step.dest];
            if !apply(step.op, &a, &b, dest) {
                if !self.loose {
                    return Err(invalid());
                }
                *dest = dest.map(bounded);
            }
        }
        for (k, &result) in self.results.iter().enumerate() {
            let column = read(&columns, result);
            for (out, v) in dest.iter_mut().zip(column) {
                out[k] = v;
            }
        }
        Ok(())
    }
}
/// Aplica una operación a todo el bloque. Falso si algún resultado no es finito.
fn apply(op: Op, a: &Column, b: &Column, dest: &mut Column) -> bool {
    // Con la operación fija dentro de cada bucle, el compilador lo vectoriza.
    macro_rules! each {
        ($($name:ident)*) => {
            match op {
                $($name => {
                    let mut finite = true;
                    for ((v, &a), &b) in dest.iter_mut().zip(a).zip(b) {
                        *v = value($name, a, b);
                        finite &= v.is_finite();
                    }
                    finite
                })*
                _ => false,
            }
        };
    }
    each!(Add Sub Mul Div IDiv Mod Exp Atan Neg Abs Sqrt Round Floor Ceil Trunc
        Sin Cos Ln Log Eq Ne Lt Le Gt Ge Not And Or Xor Shift)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sucesión reproducible, sin dependencias.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
            (self.0 >> 33) as usize % sides
        }
        fn value(&mut self) -> f64 {
            const SPECIAL: [f64; 12] = [
                0.,
                -0.,
                1.,
                -1.,
                0.5,
                -2.5,
                3792.,
                1e-300,
                1e300,
                90.,
                0.1,
                2147483648.,
            ];
            match self.roll(3) {
                0 => SPECIAL[self.roll(SPECIAL.len())],
                1 => self.roll(4000) as f64,
                _ => self.roll(1 << 20) as f64 / 1024. - 500.,
            }
        }
    }
    const ALL: [Op; 29] = [
        Add, Sub, Mul, Div, IDiv, Mod, Exp, Atan, Neg, Abs, Sqrt, Round, Floor, Ceil, Trunc, Sin,
        Cos, Ln, Log, Eq, Ne, Lt, Le, Gt, Ge, Not, And, Or, Xor,
    ];

    #[test]
    fn columns_match_the_scalar_program_bit_by_bit() {
        let mut dice = Dice(1);
        let (mut compiled, mut failed, mut used) = (0, 0, [0; ALL.len()]);
        for turn in 0..6000 {
            let inputs = dice.roll(4);
            let mut depth = inputs as i32;
            let mut ops = vec![];
            for _ in 0..1 + dice.roll(24) {
                let op = match dice.roll(10) {
                    0 | 1 => Number(dice.value()),
                    2 => Dup,
                    3 if depth > 1 => Swap,
                    4 if depth > 0 => {
                        let k = dice.roll(depth as usize + 1);
                        ops.push(Number(k as f64));
                        [Copy, Index][dice.roll(2)]
                    }
                    5 if depth > 0 => {
                        ops.push(Number(dice.roll(depth as usize + 1) as f64));
                        ops.push(Number(dice.roll(9) as f64 - 4.));
                        Roll
                    }
                    6 if depth > 1 => Pop,
                    _ => ALL[dice.roll(ALL.len())],
                };
                depth += match op {
                    Number(_) | Dup => 1,
                    Copy => match ops.last() {
                        Some(Number(k)) => *k as i32,
                        _ => 0,
                    },
                    Index => 1,
                    Pop => -1,
                    Swap | Roll => 0,
                    _ if op.unary() => 0,
                    _ => -1,
                };
                ops.push(op);
            }
            for _ in 4..depth {
                ops.push(Pop);
            }
            let outputs = depth.clamp(0, 4) as usize;
            let program = Program(ops, 0, false);
            let n = [1, 7, LANES - 1, LANES][turn % 4];
            let rows: Vec<Vec<f64>> = (0..n)
                .map(|_| (0..inputs).map(|_| dice.value()).collect())
                .collect();
            let expected: Result<Vec<_>> = rows
                .iter()
                .map(|row| {
                    let mut out = [0.; 4];
                    program.run(row, &mut out[..outputs]).map(|()| out)
                })
                .collect();
            let Some(tail) = Tail::compile(&program, 0, (0..inputs).map(Stored).collect()) else {
                // Solo se renuncia a los programas que siempre fallan.
                assert!(expected.is_err(), "{:?}", program.0);
                continue;
            };
            compiled += 1;
            for step in &tail.steps {
                used[ALL.iter().position(|&op| op == step.op).unwrap()] += 1;
            }
            let mut got = vec![[0.; 4]; n];
            let result = tail.run(&mut got, outputs, |columns| {
                for (k, column) in columns.iter_mut().take(inputs).enumerate() {
                    for (v, row) in column.iter_mut().zip(&rows) {
                        *v = row[k]
                    }
                }
            });
            match expected {
                Ok(expected) => {
                    result.unwrap();
                    let bits = |list: &[[f64; 4]]| {
                        list.iter().map(|v| v.map(f64::to_bits)).collect::<Vec<_>>()
                    };
                    assert_eq!(bits(&got), bits(&expected), "{:?}", program.0);
                }
                Err(_) => {
                    failed += 1;
                    assert!(result.is_err(), "{:?}", program.0);
                }
            }
        }
        assert!(compiled > 2000 && failed > 200, "{compiled} {failed}");
        assert!(used.iter().all(|&n| n > 20), "{used:?}");
    }

    #[test]
    fn a_full_stack_uses_one_column_per_value() {
        // Cada valor de la pila es distinto y todos siguen vivos hasta el final.
        let body = format!(
            "{{ {} {} }}",
            "dup 1.5 mul 1 add ".repeat(STACK - 2),
            "sub ".repeat(STACK - 2)
        );
        let program = Program::parse(body.as_bytes()).unwrap();
        let tail = Tail::compile(&program, 0, vec![Stored(0)]).unwrap();
        assert_eq!(tail.columns, STACK - 1);
        let mut got = [[0.; 4]; 3];
        let inputs = [0.25, -3., 7.];
        tail.run(&mut got, 1, |c| c[0][..3].copy_from_slice(&inputs))
            .unwrap();
        for (x, row) in inputs.iter().zip(&got) {
            let mut out = [0.];
            program.run(&[*x], &mut out).unwrap();
            assert_eq!(out[0].to_bits(), row[0].to_bits());
        }
    }

    #[test]
    fn jumps_and_computed_positions_stay_in_the_general_program() {
        for body in [
            "{ dup 0 gt { 2 mul } if }",
            "{ dup 0 gt { 2 mul } { neg } ifelse }",
            "{ 1 2 3 4 index }",
            "{ 1 index }",
            "{ 1 2 3 dup roll }",
            "{ 0 div }",
            "{ 1 0 div add }",
            "{ pop pop }",
        ] {
            let program = Program::parse(body.as_bytes()).unwrap();
            let tail = Tail::compile(&program, 0, vec![Stored(0)]);
            let whole = tail.is_some_and(|tail| {
                let mut out = [[0.; 4]; 1];
                tail.run(&mut out, 1, |c| c[0][0] = 5.).is_ok()
            });
            assert!(!whole, "{body}");
        }
        // La pila no puede pasar de su límite ni durante un momento.
        let deep = |n: usize| {
            let body = format!("{{ {} {} }}", "dup ".repeat(n), "pop ".repeat(n));
            let program = Program::parse(body.as_bytes()).unwrap();
            let mut out = [0.];
            let tail = Tail::compile(&program, 0, vec![Stored(0)]);
            (program.run(&[1.], &mut out).is_ok(), tail.is_some())
        };
        assert_eq!(deep(STACK - 1), (true, true));
        assert_eq!(deep(STACK), (false, false));
    }
}
