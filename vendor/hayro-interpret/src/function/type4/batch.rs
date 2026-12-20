// Added for Centollo PDF. See vendor/README.md.
//! Evaluate long, straight-line calculator code across independent samples.
//! Only use integer columns when range analysis proves every intermediate
//! is exactly representable in the ordinary f32 interpreter.
use super::{MAX_STACK_DEPTH, PostScriptOp as Op, Stack, execute};
use crate::function::Interval;

const EXACT: u32 = 1 << 24;
const LANES: usize = 256;
const COLUMNS: usize = 16;

#[derive(Clone, Copy, Debug)]
enum Value {
    Input(usize),
    Literal(i32),
    Column(usize, u32),
}

impl Value {
    fn integer(self) -> Option<i32> {
        if let Self::Literal(n) = self {
            Some(n)
        } else {
            None
        }
    }
}

// All column values have at most 24 significant bits. For a divisor d,
// choose 2^shift > d * EXACT and round its reciprocal upwards. The error
// in the quotient is strictly below 1/d, so truncation is exact.
#[derive(Clone, Copy, Debug)]
struct Divisor {
    value: u32,
    factor: u32,
    shift: u32,
}

impl Divisor {
    fn new(value: u32) -> Self {
        let shift = 25 + value.ilog2();
        let factor = (1_u64 << shift).div_ceil(u64::from(value)) as u32;
        Self {
            value,
            factor,
            shift,
        }
    }

    #[inline]
    fn remainder(self, x: u32) -> u32 {
        let q = (u64::from(x) * u64::from(self.factor)) >> self.shift;
        x - (q as u32) * self.value
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Add(usize),
    Mul(usize),
    Offset(u32),
    Scale(u32),
    Remainder(Divisor),
    ProductSum {
        rhs: usize,
        add: usize,
        bias: u32,
        divisor: Divisor,
    },
}

#[derive(Debug)]
struct Step {
    source: usize,
    dest: usize,
    action: Action,
}

#[derive(Debug)]
pub(super) struct Batch {
    steps: Vec<Step>,
    results: Vec<Value>,
    end: usize,
}

// Combine arithmetic producing a single live result. The stack allocator
// reuses registers, so each discarded destination must be dead and the
// independent addend must still refer to the original input column.
fn fuse(steps: &mut Vec<Step>, live: &[Value], source: usize, action: Action) -> (usize, Action) {
    if let Action::Remainder(divisor) = action
        && let [.., product, first, second] = steps.as_slice()
        && let Action::Mul(rhs) = product.action
        && source == second.dest
        && !live.iter().any(|v| {
            matches!(*v, Value::Column(i, _)
            if i == product.dest || i == first.dest || i == second.dest)
        })
    {
        let addend = |step: &Step, register| match step.action {
            Action::Add(n) if step.source == register && n != register => Some(n),
            Action::Add(n) if n == register && step.source != register => Some(step.source),
            _ => None,
        };
        let operands = match (first.action, second.action) {
            (Action::Offset(k), _) if first.source == product.dest => addend(second, first.dest)
                .filter(|&n| n != product.dest)
                .map(|n| (n, k)),
            (_, Action::Offset(k)) if second.source == first.dest => {
                addend(first, product.dest).map(|n| (n, k))
            }
            _ => None,
        };
        if let Some((add, bias)) = operands {
            let input = product.source;
            steps.truncate(steps.len() - 3);
            return (
                input,
                Action::ProductSum {
                    rhs,
                    add,
                    bias,
                    divisor,
                },
            );
        }
    }
    (source, action)
}

impl Batch {
    pub(super) fn compile(code: &[Op], domain: &[Interval]) -> Option<Box<Self>> {
        if code.len() < 512
            || domain.len() != 2
            || !domain
                .iter()
                .all(|d| d.min.is_sign_positive() && d.max >= d.min && d.max <= EXACT as f32)
        {
            return None;
        }
        let mut stack = vec![Value::Input(0), Value::Input(1)];
        let mut steps = Vec::new();
        let mut end = 0;
        let mut arithmetic_ops = 0;
        for &op in code {
            match op {
                Op::Number(n)
                    if n.fract() == 0.
                        && n.to_bits() != (-0.0_f32).to_bits()
                        && n.abs() <= EXACT as f32 =>
                {
                    stack.push(Value::Literal(n as i32));
                }
                Op::Cvi | Op::Truncate => {
                    let top = stack.last_mut()?;
                    if let Value::Input(i) = *top {
                        *top = Value::Column(i, domain[i].max as u32);
                    }
                }
                Op::Dup => stack.push(*stack.last()?),
                Op::Pop => {
                    stack.pop()?;
                }
                Op::Exch => {
                    let i = stack.len().checked_sub(2)?;
                    stack.swap(i, i + 1);
                }
                Op::Copy | Op::Index => {
                    let n = usize::try_from(stack.pop()?.integer()?).ok()?;
                    let i = stack.len().checked_sub(n)?;
                    if op == Op::Copy {
                        stack.extend_from_within(i..);
                    } else {
                        stack.push(stack[i.checked_sub(1)?]);
                    }
                }
                Op::Roll => {
                    let by = stack.pop()?.integer()?;
                    let n = stack.pop()?.integer()?;
                    if n <= 0 {
                        return None;
                    }
                    let start = stack.len().checked_sub(n as usize)?;
                    stack[start..].rotate_right(by.rem_euclid(n) as usize);
                }
                Op::Add | Op::Mul | Op::Mod => {
                    let (mut rhs, mut lhs) = (stack.pop()?, stack.pop()?);
                    if matches!(lhs, Value::Literal(_)) && op != Op::Mod {
                        std::mem::swap(&mut lhs, &mut rhs);
                    }
                    let Value::Column(source, max) = lhs else {
                        return None;
                    };
                    let (action, limit) = match rhs {
                        Value::Literal(v) => {
                            let n = u32::try_from(v).ok()?;
                            match op {
                                Op::Add => (Action::Offset(n), max.checked_add(n)?),
                                Op::Mul => (Action::Scale(n), max.checked_mul(n)?),
                                Op::Mod if n > 1 => {
                                    (Action::Remainder(Divisor::new(n)), max.min(n - 1))
                                }
                                _ => return None,
                            }
                        }
                        Value::Column(i, b) => match op {
                            Op::Add => (Action::Add(i), max.checked_add(b)?),
                            Op::Mul => (Action::Mul(i), max.checked_mul(b)?),
                            _ => return None,
                        },
                        _ => return None,
                    };
                    arithmetic_ops += 1;
                    if limit > EXACT || arithmetic_ops > 1_000_000 {
                        return None;
                    }
                    // Inputs can be duplicated before conversion. Keep both
                    // original columns immutable until the end of the run.
                    let dest = (2..COLUMNS).find(|j| {
                        !stack
                            .iter()
                            .any(|v| matches!(v, Value::Column(i, _) if i == j))
                    })?;
                    let (source, action) = fuse(&mut steps, &stack, source, action);
                    steps.push(Step {
                        source,
                        dest,
                        action,
                    });
                    stack.push(Value::Column(dest, limit));
                }
                _ => break,
            }
            if stack.len() > MAX_STACK_DEPTH {
                return None;
            }
            end += 1;
        }
        if arithmetic_ops < 64
            || code.len() - end > 128
            || stack.iter().any(|x| matches!(x, Value::Input(_)))
        {
            return None;
        }
        Some(Box::new(Self {
            steps,
            results: stack,
            end,
        }))
    }

    pub(super) fn eval(
        &self,
        code: &[Op],
        domain: &[Interval],
        input: &[f32],
        range: &[Interval],
        output: &mut [f32],
    ) -> Option<()> {
        let mut columns = [[0_u32; LANES]; COLUMNS];
        let mut stack = Stack::new();
        let n = range.len();
        for (src, dst) in input.chunks(2 * LANES).zip(output.chunks_mut(n * LANES)) {
            for (i, pair) in src.chunks_exact(2).enumerate() {
                columns[0][i] = domain[0].clamp(pair[0]) as u32;
                columns[1][i] = domain[1].clamp(pair[1]) as u32;
            }
            fearless_simd::dispatch!(fearless_simd::Level::new(), _simd => {
                for step in &self.steps {
                    let a = &columns[step.source];
                    columns[step.dest] = match step.action {
                        Action::Add(b) => std::array::from_fn(|i| a[i] + columns[b][i]),
                        Action::Mul(b) => std::array::from_fn(|i| a[i] * columns[b][i]),
                        Action::Offset(k) => std::array::from_fn(|i| a[i] + k),
                        Action::Scale(k) => std::array::from_fn(|i| a[i] * k),
                        Action::Remainder(d) => std::array::from_fn(|i| d.remainder(a[i])),
                        Action::ProductSum { rhs, add, bias, divisor } => {
                            let b = &columns[rhs];
                            let c = &columns[add];
                            std::array::from_fn(|i| divisor.remainder(a[i] * b[i] + c[i] + bias))
                        }
                    };
                }
            });
            for (lane, pixel) in dst.chunks_exact_mut(n).enumerate() {
                stack.len = self.results.len();
                stack.bools[..stack.len].fill(false);
                for (value, slot) in self.results.iter().zip(&mut stack.values) {
                    *slot = match *value {
                        Value::Literal(x) => x as f32,
                        Value::Column(j, _) => columns[j][lane] as f32,
                        Value::Input(_) => return None,
                    };
                }
                execute(&code[self.end..], &mut stack)?;
                let start = stack.len.checked_sub(n)?;
                for ((channel, d), &v) in pixel
                    .iter_mut()
                    .zip(range)
                    .zip(&stack.values[start..stack.len])
                {
                    *channel = d.clamp(v);
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::type4::parse_procedure;

    #[test]
    fn batched_columns_match_scalar_including_partial_lanes_and_shuffles() {
        let domain = [Interval { min: 0., max: 500. }; 2];
        let range = [Interval { min: 0., max: 0.9 }; 2];
        let code = parse_procedure(
            format!(
                "{{ cvi exch truncate exch {} exch 977 div exch 997 div }}",
                "1 copy mul 13 exch add 997 mod 2 -1 roll 0 index 7 mul add 977 mod ".repeat(70)
            )
            .as_bytes(),
        )
        .unwrap();
        let batch = Batch::compile(&code, &domain).unwrap();
        let input: Vec<_> = (0..LANES * 2 + 3)
            .flat_map(|i| [i as f32 + 0.75, 460.1 - i as f32])
            .collect();
        let mut output = vec![0.; input.len()];
        batch
            .eval(&code, &domain, &input, &range, &mut output)
            .unwrap();
        for (pair, result) in input.chunks_exact(2).zip(output.chunks_exact(2)) {
            let mut s = Stack::new();
            s.len = 2;
            for i in 0..2 {
                s.values[i] = domain[i].clamp(pair[i]);
            }
            execute(&code, &mut s).unwrap();
            assert_eq!(
                result,
                [range[0].clamp(s.values[0]), range[1].clamp(s.values[1])]
            );
        }
    }

    #[test]
    fn quotient_is_exact_at_boundaries() {
        for d in (2..=65537).chain([EXACT / 2 - 1, EXACT - 1, EXACT]) {
            let divisor = Divisor::new(d);
            let multiple = EXACT / d * d;
            for x in [
                0,
                1,
                d - 1,
                d,
                d + 1,
                multiple - 1,
                multiple,
                EXACT - 1,
                EXACT,
            ] {
                if x <= EXACT {
                    assert_eq!(divisor.remainder(x), x % d, "{x} mod {d}");
                }
            }
        }
    }

    #[test]
    fn fused_arithmetic_matches_scalar_with_distinct_operands() {
        let domain = [Interval { min: 0., max: 900. }; 2];
        for body in [
            "2 copy mul 31 add 2 index add 701 mod exch pop ",
            "2 copy mul 1 index exch add 19 add 733 mod exch pop ",
        ] {
            let code =
                parse_procedure(format!("{{ cvi exch cvi exch {} }}", body.repeat(100)).as_bytes())
                    .unwrap();
            let batch = Batch::compile(&code, &domain).unwrap();
            assert!(
                batch
                    .steps
                    .iter()
                    .any(|s| matches!(s.action, Action::ProductSum { .. }))
            );
            let input: Vec<_> = (0..LANES + 7)
                .flat_map(|i| [i as f32, 800.25 - i as f32])
                .collect();
            let mut output = vec![0.; input.len()];
            batch
                .eval(&code, &domain, &input, &domain, &mut output)
                .unwrap();
            for (pair, result) in input.chunks_exact(2).zip(output.chunks_exact(2)) {
                let mut s = Stack::new();
                s.len = 2;
                s.values[..2].copy_from_slice(pair);
                execute(&code, &mut s).unwrap();
                assert_eq!(result, &s.values[..2]);
            }
        }
    }

    #[test]
    fn refuses_rounded_values_dynamic_operands_and_overflow() {
        let domain = [Interval {
            min: 0.,
            max: 4096.,
        }; 2];
        for body in [
            "dup mul 1 add 17 mod ",
            "0 mod ",
            "0.5 mul ",
            "dup index ",
            "dup ",
        ] {
            let code =
                parse_procedure(format!("{{ cvi exch cvi exch {} }}", body.repeat(300)).as_bytes())
                    .unwrap();
            assert!(Batch::compile(&code, &domain).is_none());
        }
    }
}
