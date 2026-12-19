// Added for Centollo PDF. See vendor/README.md.
//! Fold repeated conditional blocks in long PDF calculator functions.
//! Lower constant stack shuffles to register references. The fast path is
//! optional: unknown opcodes, dynamic indices or divergent stacks stay in
//! the interpreter. No code is generated or executed outside this VM.
use super::{MAX_STACK_DEPTH, PostScriptOp as Op, Stack, execute};

const INPUTS: usize = 16;
const FIRST_RESULT: usize = 32;
const REGISTERS: usize = 64;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Arithmetic {
    Add,
    Sub,
    Mul,
    Div,
    Sin,
    Cos,
    Lt,
    Le,
    Eq,
    Ne,
}

#[derive(PartialEq, Debug, Default)]
struct Block {
    constants: Vec<u32>,
    ops: Vec<(Arithmetic, u8, u8)>,
    guard: usize,
    outputs: Vec<u8>,
    extra: usize,
}

impl Block {
    fn number(&mut self, n: f32) -> Option<u8> {
        let bits = n.to_bits();
        let k = self
            .constants
            .iter()
            .position(|v| *v == bits)
            .unwrap_or_else(|| {
                self.constants.push(bits);
                self.constants.len() - 1
            });
        (INPUTS + k < FIRST_RESULT).then_some((INPUTS + k) as u8)
    }

    fn lower(&mut self, code: &[Op], stack: &mut Vec<u8>, inputs: usize) -> Option<()> {
        for &op in code {
            let integer = |id: u8| {
                let idx = usize::from(id).checked_sub(INPUTS)?;
                let n = f32::from_bits(*self.constants.get(idx)?);
                (n.fract() == 0. && n.abs() <= MAX_STACK_DEPTH as f32).then_some(n as i32)
            };
            match op {
                Op::Number(n) => stack.push(self.number(n)?),
                Op::Dup => stack.push(*stack.last()?),
                Op::Pop => {
                    stack.pop()?;
                }
                Op::Exch => {
                    let i = stack.len().checked_sub(2)?;
                    stack.swap(i, i + 1);
                }
                Op::Copy => {
                    let count = usize::try_from(integer(stack.pop()?)?).ok()?;
                    let start = stack.len().checked_sub(count)?;
                    stack.extend_from_within(start..);
                }
                Op::Index => {
                    let count = usize::try_from(integer(stack.pop()?)?).ok()?;
                    let i = stack.len().checked_sub(count + 1)?;
                    stack.push(stack[i]);
                }
                Op::Roll => {
                    let by = integer(stack.pop()?)?;
                    let count = integer(stack.pop()?)?;
                    if count <= 0 {
                        return None;
                    }
                    let start = stack.len().checked_sub(count as usize)?;
                    stack[start..].rotate_right(by.rem_euclid(count) as usize);
                }
                _ => {
                    let mut b = stack.pop()?;
                    let mut a = if matches!(op, Op::Sin | Op::Cos) {
                        b
                    } else {
                        stack.pop()?
                    };
                    let operation = match op {
                        Op::Add => Arithmetic::Add,
                        Op::Sub => Arithmetic::Sub,
                        Op::Mul => Arithmetic::Mul,
                        Op::Div => Arithmetic::Div,
                        Op::Sin => Arithmetic::Sin,
                        Op::Cos => Arithmetic::Cos,
                        Op::Lt | Op::Gt => Arithmetic::Lt,
                        Op::Le | Op::Ge => Arithmetic::Le,
                        Op::Eq => Arithmetic::Eq,
                        Op::Ne => Arithmetic::Ne,
                        _ => return None,
                    };
                    if matches!(op, Op::Gt | Op::Ge)
                        || (a > b
                            && matches!(
                                operation,
                                Arithmetic::Add | Arithmetic::Mul | Arithmetic::Eq | Arithmetic::Ne
                            ))
                    {
                        std::mem::swap(&mut a, &mut b);
                    }
                    let reg = FIRST_RESULT + self.ops.len();
                    if reg >= REGISTERS {
                        return None;
                    }
                    self.ops.push((operation, a, b));
                    stack.push(reg as u8);
                }
            }
            self.extra = self.extra.max(stack.len().saturating_sub(inputs));
            if stack.len() > MAX_STACK_DEPTH {
                return None;
            }
        }
        Some(())
    }

    // An independent accumulator can advance through a cycle without
    // affecting the guard or any other output. Require a single use of
    // both the incoming register and the resulting sum.
    fn counter(&self) -> Option<(usize, f32)> {
        let mut uses = [0; REGISTERS];
        for &(_, a, b) in &self.ops {
            uses[a as usize] += 1;
            uses[b as usize] += 1;
        }
        for &r in &self.outputs {
            uses[r as usize] += 1;
        }
        self.outputs.iter().enumerate().find_map(|(slot, &r)| {
            let i = (r as usize).checked_sub(FIRST_RESULT)?;
            let (Arithmetic::Add, a, b) = self.ops[i] else {
                return None;
            };
            if i < self.guard || a as usize != slot || uses[slot] != 1 || uses[r as usize] != 1 {
                return None;
            }
            let k = (b as usize).checked_sub(INPUTS)?;
            Some((slot, f32::from_bits(*self.constants.get(k)?)))
        })
    }

    fn parse(code: &[Op], inputs: usize) -> Option<(Self, usize)> {
        let mut block = Self::default();
        let mut stack: Vec<_> = (0..inputs as u8).collect();
        let pc = code
            .iter()
            .take(128)
            .position(|op| matches!(op, Op::SkipUnless(_)))?;
        let Op::SkipUnless(len) = code[pc] else {
            return None;
        };
        let end = pc + 1 + len as usize;
        if end > 256 {
            return None;
        }
        block.lower(&code[..pc], &mut stack, inputs)?;
        block.guard = block.ops.len();
        // A false guard must preserve all original operands in order.
        if block.guard == 0
            || usize::from(stack.pop()?) != FIRST_RESULT + block.guard - 1
            || !stack.iter().copied().eq(0..inputs as u8)
        {
            return None;
        }
        block.lower(code.get(pc + 1..end)?, &mut stack, inputs)?;
        if stack.len() != inputs {
            return None;
        }
        // Outputs must be numbers, including after the last iteration.
        for &reg in &stack {
            if let Some(i) = usize::from(reg).checked_sub(FIRST_RESULT)
                && !matches!(
                    block.ops[i].0,
                    Arithmetic::Add
                        | Arithmetic::Sub
                        | Arithmetic::Mul
                        | Arithmetic::Div
                        | Arithmetic::Sin
                        | Arithmetic::Cos
                )
            {
                return None;
            }
        }
        // Constants consumed by stack operations disappear. Renumber only
        // live constants in order of use, independently of the shuffles.
        let mut constants = Vec::new();
        let mut remap = |slot: &mut u8| {
            let i = usize::from(*slot);
            if (INPUTS..FIRST_RESULT).contains(&i) {
                let v = block.constants[i - INPUTS];
                let idx = constants.iter().position(|&n| n == v).unwrap_or_else(|| {
                    constants.push(v);
                    constants.len() - 1
                });
                *slot = (INPUTS + idx) as u8;
            }
        };
        for (_, a, b) in &mut block.ops {
            remap(a);
            remap(b);
        }
        for reg in &mut stack {
            remap(reg);
        }
        block.constants = constants;
        block.outputs = stack;
        Some((block, end))
    }
    fn registers(&self) -> [f32; REGISTERS] {
        let mut regs = [0.; REGISTERS];
        for (dst, &v) in regs[INPUTS..].iter_mut().zip(&self.constants) {
            *dst = f32::from_bits(v);
        }
        regs
    }

    fn apply(&self, inputs: &mut [f32], regs: &mut [f32; REGISTERS]) -> bool {
        regs[..inputs.len()].copy_from_slice(inputs);
        for (i, &(op, a, b2)) in self.ops.iter().enumerate() {
            let x = regs[a as usize];
            let y = regs[b2 as usize];
            let v = match op {
                Arithmetic::Add => x + y,
                Arithmetic::Mul => x * y,
                Arithmetic::Div => x / y,
                Arithmetic::Sin => x.to_radians().sin(),
                Arithmetic::Cos => x.to_radians().cos(),
                Arithmetic::Sub => x - y,
                Arithmetic::Eq => f32::from(x == y),
                Arithmetic::Ne => f32::from(x != y),
                Arithmetic::Lt => f32::from(x < y),
                Arithmetic::Le => f32::from(x <= y),
            };
            if i + 1 == self.guard && v == 0.0 {
                return false;
            }
            regs[FIRST_RESULT + i] = v;
        }
        for (dst, &reg) in inputs.iter_mut().zip(&self.outputs) {
            *dst = regs[reg as usize];
        }

        true
    }

    fn preserves(&self, slot: usize) -> bool {
        self.outputs[slot] as usize == slot
            && self
                .ops
                .iter()
                .all(|&(_, a, b)| a as usize != slot && b as usize != slot)
            && self.outputs.iter().filter(|&&r| r as usize == slot).count() == 1
    }
}

#[derive(Debug)]
pub(super) struct Repeat {
    start: usize,
    end: usize,
    count: usize,
    counter: Option<(usize, f32)>,
    paired: Option<(Block, usize)>,
    block: Block,
}

impl Repeat {
    pub(super) fn find(code: &[Op]) -> Option<Self> {
        if code.len() < 512 {
            return None;
        }
        // Execute the prologue and first complete conditional normally.
        let pc = code
            .iter()
            .take(256)
            .position(|op| matches!(op, Op::SkipUnless(_)))?;
        let Op::SkipUnless(len) = code[pc] else {
            return None;
        };
        let start = pc + 1 + len as usize;
        if code
            .get(..start)?
            .iter()
            .any(|op| matches!(op, Op::Skip(_)))
        {
            return None;
        }
        let (mut block, n) = (1..=INPUTS).find_map(|k| Block::parse(&code[start..], k))?;
        let mut end = start + n;
        let mut count = 1;
        while let Some((mut next, n)) = Block::parse(&code[end..], block.outputs.len()) {
            block.extra = block.extra.max(next.extra);
            next.extra = block.extra;
            if next != block {
                break;
            }
            end += n;
            count += 1;
        }

        // A second independent conditional may alternate with the first.
        // Match complete pairs only, leaving any unmatched suffix to execute.
        let mut paired = None;
        if let Some((mut second, n)) = Block::parse(&code[end..], block.outputs.len()) {
            let mut cursor = end + n;
            let mut pairs = 1;
            while let Some((mut a, size)) = Block::parse(&code[cursor..], block.outputs.len()) {
                let Some((mut b, size_b)) =
                    Block::parse(&code[cursor + size..], block.outputs.len())
                else {
                    break;
                };
                block.extra = block.extra.max(a.extra);
                second.extra = second.extra.max(b.extra);
                a.extra = block.extra;
                b.extra = second.extra;
                if a != block || b != second {
                    break;
                }
                pairs += 1;
                cursor += size + size_b;
            }
            if pairs >= 8 {
                count -= 1;
                end = cursor;
                block.extra = block.extra.max(second.extra);
                paired = Some((second, pairs));
            }
        }
        (count >= 8 || paired.is_some()).then_some(Self {
            start,
            end,
            count,
            counter: block.counter(),
            block,
            paired,
        })
    }

    pub(super) fn paired(&self) -> bool {
        self.paired.is_some()
    }

    pub(super) fn run(&self, code: &[Op], stack: &mut Stack) -> Option<()> {
        execute(&code[..self.start], stack)?;
        let b = &self.block;
        let Some(base) = stack.len.checked_sub(b.outputs.len()) else {
            return execute(&code[self.start..], stack);
        };
        if stack.len + b.extra > MAX_STACK_DEPTH || stack.bools[base..stack.len].contains(&true) {
            return execute(&code[self.start..], stack);
        }

        let inputs = &mut stack.values[base..stack.len];
        self.run_blocks(inputs, self.count, None);
        if let Some((second, pairs)) = &self.paired {
            self.run_blocks(inputs, *pairs, Some(second));
        }
        execute(&code[self.end..], stack)
    }

    fn run_blocks(&self, inputs: &mut [f32], count: usize, second: Option<&Block>) {
        if count == 0 {
            return;
        }
        let mut regs = self.block.registers();
        let mut other = second.map(Block::registers);
        let counter = self
            .counter
            .filter(|&(slot, _)| second.is_none_or(|b| b.preserves(slot)));
        // Brent's cycle detection on the actual f32 state. Never treat
        // close coordinates or different signed zeroes as identical.
        let mut snapshot = [0_u32; INPUTS];
        let mut saved = 0;
        let mut left = count;
        while left != 0 {
            let step = count - left;
            if step >= 16 {
                if step.is_power_of_two() {
                    saved = step;
                    for (dst, v) in snapshot.iter_mut().zip(inputs.iter()) {
                        *dst = v.to_bits();
                    }
                } else if saved != 0
                    && inputs.iter().enumerate().all(|(i, v)| {
                        v.to_bits() == snapshot[i] || counter.is_some_and(|(slot, _)| slot == i)
                    })
                {
                    let period = step - saved;
                    let remainder = left % period;
                    if let Some((slot, delta)) = counter {
                        // Keep the original addition order, even after
                        // precision loss or saturation at a large value.
                        for _ in 0..left - remainder {
                            inputs[slot] += delta;
                        }
                    }
                    left = remainder;
                    saved = 0;
                    if left == 0 {
                        break;
                    }
                }
            }
            left -= 1;

            let changed = self.block.apply(inputs, &mut regs);
            let changed_again = match (second, &mut other) {
                (Some(block), Some(regs)) => block.apply(inputs, regs),
                _ => false,
            };
            if !changed {
                if !changed_again {
                    break;
                }
                // The independent accumulator did not advance on this step.
                saved = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::type4::parse_procedure;

    #[test]
    fn alternating_conditions_match_independent_interpretation() {
        // The second guard can fire when the first is false, read the
        // accumulator, or change the trajectory on a later iteration.
        for pair in [
            "dup 4 lt {1 add} if dup 4 eq {pop 8} if ",
            "dup 1 lt {2 add} if dup 10 gt {pop 0} if ",
            "dup 90 lt {1 add} if dup sin 0.9 gt {pop 100} if ",
            "dup 0 ge {exch 1 add exch} if 1 index 47 eq {pop -1} if ",
        ] {
            let code =
                parse_procedure(format!("{{ {} 1 add }}", pair.repeat(101)).as_bytes()).unwrap();
            let repeated = Repeat::find(&code).unwrap();
            assert!(repeated.paired());
            for value in [-2., 0., 0.75, 4., 12., 90.] {
                let initial = || {
                    let mut s = Stack::new();
                    s.len = 2;
                    s.values[1] = value;
                    s
                };
                let (mut reference, mut actual) = (initial(), initial());
                execute(&code, &mut reference).unwrap();
                repeated.run(&code, &mut actual).unwrap();
                assert_eq!(
                    &reference.values[..reference.len],
                    &actual.values[..actual.len]
                );
                assert_eq!(
                    &reference.bools[..reference.len],
                    &actual.bools[..actual.len]
                );
            }
        }
    }
}
