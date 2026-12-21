//! Plegado de sucesiones idénticas de bloques condicionales sin efectos
//! externos. Los operandos de pila se resuelven una vez, al leer el flujo.
//! Si el bloque cambia de forma o de aridad se conserva el evaluador general.
use super::{Error, Op, Op::*, Program, Result};
const WIDTH: usize = 12;
const MAX: usize = 64;
type Row = [f64; MAX];
#[derive(Clone, Copy, PartialEq, Debug)]
struct Eval {
    op: Op,
    a: usize,
    b: usize,
}
#[derive(PartialEq, Debug)]
struct Step {
    code: Vec<Eval>,
    start: usize,
    guard: usize,
    results: Vec<usize>,
    direct: bool,
    quadratic: Option<Quadratic>,
}
fn compile(code: &[Op], n: usize) -> Option<(Step, usize)> {
    let mut step = Step {
        code: vec![],
        start: 0,
        guard: 0,
        results: vec![],
        direct: false,
        quadratic: None,
    };
    let mut s: Vec<usize> = (0..n).collect();
    let mut end = 0;
    for (i, &op) in code.iter().take(128).enumerate() {
        let len = s.len();
        if len > MAX || n + step.code.len() >= MAX {
            return None;
        }
        let int = |j: usize| match step.code.get(j.checked_sub(n)?)?.op {
            Number(k) if k.fract() == 0. && k.abs() < 1e6 => Some(k as i32),
            _ => None,
        };
        match op {
            Dup => s.push(*s.last()?),
            Swap if len >= 2 => s.swap(len - 2, len - 1),
            Copy | Index => {
                let k = usize::try_from(int(s.pop()?)?).ok()?;
                let j = s.len().checked_sub(k)?;
                if op == Copy {
                    s.extend_from_within(j..)
                } else {
                    s.push(s[j.checked_sub(1)?])
                }
            }
            Roll => {
                let offset = int(s.pop()?)?;
                let count = int(s.pop()?)?;
                if count <= 0 {
                    return None;
                }
                let j = s.len().checked_sub(count as usize)?;
                s[j..].rotate_right(offset.rem_euclid(count) as usize)
            }
            Pop => {
                s.pop()?;
            }
            Skip(next) if end == 0 => {
                step.guard = s.pop()?;
                if s.len() != n || !s.iter().copied().eq(0..n) {
                    return None;
                }
                step.start = step.code.len();
                end = next;
            }
            Number(_) | Add | Sub | Mul | Lt | Gt | Ge | Le | Eq | Ne | Sin | Cos | Neg | Abs => {
                let mut cmd = match op {
                    Number(_) => Eval { op, a: 0, b: 0 },
                    Sin | Cos | Neg | Abs => Eval {
                        op,
                        a: s.pop()?,
                        b: 0,
                    },
                    _ => {
                        let (mut b, mut a) = (s.pop()?, s.pop()?);
                        let mut kind = op;
                        if a > b {
                            kind = match op {
                                Gt => Lt,
                                Lt => Gt,
                                Ge => Le,
                                Le => Ge,
                                _ => op,
                            };
                            if op != Sub {
                                std::mem::swap(&mut a, &mut b)
                            }
                        }
                        Eval { op: kind, a, b }
                    }
                };
                if cmd.op == Neg
                    && let Some(&Eval { op: Number(k), .. }) =
                        cmd.a.checked_sub(n).and_then(|i| step.code.get(i))
                {
                    cmd = Eval {
                        op: Number(-k),
                        a: 0,
                        b: 0,
                    }
                }
                let index = step.code.iter().position(|v| *v == cmd).unwrap_or_else(|| {
                    step.code.push(cmd);
                    step.code.len() - 1
                });
                s.push(n + index)
            }
            _ => return None,
        }
        if i + 1 == end {
            if s.len() != n {
                return None;
            }
            step.results = s;
            // Quitar los enteros que solo seleccionaban posiciones de la pila.
            // Las rotaciones equivalentes dejan así el mismo bloque.
            let mut used = [false; MAX];
            used[step.guard] = true;
            for &r in &step.results {
                used[r] = true
            }
            for cmd in &step.code {
                if !matches!(cmd.op, Number(_)) {
                    used[cmd.a] = true;
                    used[cmd.b] = true
                }
            }
            let mut offsets = [0; MAX];
            for (j, slot) in offsets[..n].iter_mut().enumerate() {
                *slot = j
            }
            let mut order: Vec<_> = step
                .code
                .iter()
                .enumerate()
                .filter(|(j, cmd)| used[n + j] || !matches!(cmd.op, Number(_)))
                .collect();
            order.sort_by(|(_, a), (_, b)| match (a.op, b.op) {
                (Number(x), Number(y)) => x.total_cmp(&y),
                (Number(_), _) => std::cmp::Ordering::Less,
                (_, Number(_)) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            });
            let mut compact = Vec::new();
            let start = step.start;
            step.start = 0;
            for (j, &mut_cmd) in order {
                let mut cmd = mut_cmd;
                offsets[n + j] = n + compact.len();
                if j < start || matches!(cmd.op, Number(_)) {
                    step.start += 1
                }
                cmd.a = offsets[cmd.a];
                cmd.b = offsets[cmd.b];
                if cmd.a > cmd.b && matches!(cmd.op, Add | Mul | Eq | Ne) {
                    std::mem::swap(&mut cmd.a, &mut cmd.b)
                }
                compact.push(cmd)
            }
            step.guard = offsets[step.guard];
            for v in &mut step.results {
                *v = offsets[*v]
            }
            step.direct = step
                .results
                .iter()
                .enumerate()
                .all(|(i, &r)| r == i || r >= n);
            step.code = compact;
            step.quadratic = Quadratic::compile(&step, n);
            return Some((step, end));
        }
    }
    None
}
// Iteración de un mapa cuadrático en funciones de tipo 4.
// Reconocer la dependencia de los
// registros, sin fijar coeficientes, umbral, posiciones ni iteraciones.
// Solo fusionar si se justifican TODAS las operaciones del paso.
#[derive(PartialEq, Debug)]
struct Quadratic {
    x: usize,
    y: usize,
    tx: usize,
    ty: usize,
    factor: f64,
    bound: f64,
    inclusive: bool,
    counter: Option<(usize, f64)>,
}
impl Quadratic {
    // Las traslaciones deben permanecer constantes durante todo el bloque.
    // Un contador independiente puede actualizarse al final solo si todos
    // sus valores intermedios son enteros representables exactamente.
    fn invariant(&self, r: &Row, block: &Block) -> bool {
        let changes = |k| k == self.x || k == self.y;
        !changes(self.tx)
            && !changes(self.ty)
            && self.counter.is_none_or(|(k, delta)| {
                block.counters[k]
                    && k != self.tx
                    && k != self.ty
                    && r[k].fract() == 0.
                    && r[k].abs() + delta.abs() * (block.times as f64) < (1u64 << 52) as f64
            })
    }

    // Mantener las dos coordenadas en registros y comparar los bits, incluido
    // el signo del cero. Solo se saltan periodos completos del mismo estado.
    fn repeat(&self, r: &mut Row, times: usize) -> Result<()> {
        let (mut x, mut y) = (r[self.x], r[self.y]);
        let (tx, ty) = (r[self.tx], r[self.ty]);
        let mut i = 0;
        let mut anchor = (x.to_bits(), y.to_bits());
        let mut start = 0;
        while i < times {
            if i.is_power_of_two() {
                anchor = (x.to_bits(), y.to_bits());
                start = i;
            }
            let (xx, yy) = (x * x, y * y);
            let norm = xx + yy;
            if !norm.is_finite() {
                return Err(Error::Pdf("número de función"));
            }
            if norm > self.bound || (!self.inclusive && norm == self.bound) {
                break;
            }
            let next = tx + (xx - yy);
            y = ty + self.factor * (x * y);
            x = next;
            i += 1;
            if (x.to_bits(), y.to_bits()) == anchor {
                let period = i - start;
                i += (times - i) / period * period;
            }
        }
        if !x.is_finite() || !y.is_finite() {
            return Err(Error::Pdf("número de función"));
        }
        if i != 0
            && let Some((index, delta)) = self.counter
        {
            r[index] += i as f64 * delta;
        }
        r[self.x] = x;
        r[self.y] = y;
        Ok(())
    }

    fn compile(step: &Step, n: usize) -> Option<Self> {
        let mut used = [false; MAX];
        let mut get = |i: usize| {
            let at = i.checked_sub(n)?;
            let cmd = *step.code.get(at)?;
            used[at] = true;
            Some(cmd)
        };
        let Eval {
            op,
            a: norm,
            b: limit,
        } = get(step.guard)?;
        // Un cálculo ajeno al predicado, si se ejecuta antes del salto,
        // podría fallar incluso cuando no se ejecuta el cuerpo.
        if !matches!(op, Lt | Le)
            || step.guard >= n + step.start
            || step.code[..step.start]
                .iter()
                .filter(|v| !matches!(v.op, Number(_)))
                .count()
                != 4
        {
            return None;
        }
        let Number(bound) = get(limit)?.op else {
            return None;
        };
        let Eval {
            op: Add,
            a: aa,
            b: bb,
        } = get(norm)?
        else {
            return None;
        };
        let Eval {
            op: Mul,
            a: u,
            b: u2,
        } = get(aa)?
        else {
            return None;
        };
        let Eval {
            op: Mul,
            a: v,
            b: v2,
        } = get(bb)?
        else {
            return None;
        };
        if u != u2 || v != v2 || u == v || u >= n || v >= n {
            return None;
        }
        let mut real = None;
        let mut imag = None;
        let mut counter = None;
        for (dst, &src) in step.results.iter().enumerate() {
            if dst == src {
                continue;
            }
            let Eval { op: Add, a, b } = get(src)? else {
                return None;
            };
            if a >= n {
                return None;
            }
            match get(b)? {
                Eval {
                    op: Sub,
                    a: l,
                    b: r,
                } if (l, r) == (aa, bb) && dst == u || (l, r) == (bb, aa) && dst == v => {
                    real = Some((dst, a));
                }
                Eval {
                    op: Mul,
                    a: k,
                    b: m,
                } if dst == v || dst == u => {
                    let Number(factor) = get(k)?.op else {
                        return None;
                    };
                    let Eval {
                        op: Mul,
                        a: i,
                        b: j,
                    } = get(m)?
                    else {
                        return None;
                    };
                    if !((i, j) == (u, v) || (i, j) == (v, u)) {
                        return None;
                    }
                    imag = Some((dst, a, factor));
                }
                Eval {
                    op: Number(delta), ..
                } if dst == a && counter.is_none() => counter = Some((dst, delta)),
                _ => return None,
            }
        }
        let (x, tx) = real?;
        let (y, ty, factor) = imag?;
        if !used[..step.code.len()].iter().all(|&b| b) {
            return None;
        }
        Some(Self {
            x,
            y,
            tx,
            ty,
            factor,
            bound,
            inclusive: op == Le,
            counter,
        })
    }
    #[inline]
    fn apply(&self, r: &mut Row) -> Result<bool> {
        let (x, y) = (r[self.x], r[self.y]);
        let (xx, yy) = (x * x, y * y);
        let norm = xx + yy;
        if !norm.is_finite() {
            return Err(Error::Pdf("número de función"));
        }
        if norm > self.bound || (!self.inclusive && norm == self.bound) {
            return Ok(false);
        }
        let a = r[self.tx] + (xx - yy);
        let b = r[self.ty] + self.factor * (x * y);
        if !a.is_finite() || !b.is_finite() {
            return Err(Error::Pdf("número de función"));
        }
        if let Some((index, delta)) = self.counter {
            let next = r[index] + delta;
            if !next.is_finite() {
                return Err(Error::Pdf("número de función"));
            }
            r[index] = next;
        }
        r[self.x] = a;
        r[self.y] = b;
        Ok(true)
    }
}
impl Step {
    #[inline]
    fn apply(&self, r: &mut Row, n: usize) -> Result<bool> {
        if let Some(map) = &self.quadratic {
            return map.apply(r);
        }
        for (i, &Eval { op, a, b }) in self.code.iter().enumerate() {
            if i == self.start && r[self.guard] == 0. {
                return Ok(false);
            }
            let (a, b) = (r[a], r[b]);
            let yes = |v: bool| if v { -1. } else { 0. };
            let v = match op {
                Number(x) => x,
                Add => a + b,
                Sub => a - b,
                Mul => a * b,
                Sin => a.to_radians().sin(),
                Cos => a.to_radians().cos(),
                Neg => -a,
                Abs => a.abs(),
                Lt => yes(a < b),
                Gt => yes(a > b),
                Le => yes(a <= b),
                Ge => yes(a >= b),
                Eq => yes(a == b),
                Ne => yes(a != b),
                _ => return Err(Error::Pdf("instrucción de función")),
            };
            if !v.is_finite() {
                return Err(Error::Pdf("número de función"));
            }
            r[n + i] = v;
        }
        if r[self.guard] == 0. {
            return Ok(false);
        }
        if self.direct {
            // Si cada salida lee su posición o un temporal, no existe
            // riesgo de pisar el valor anterior de otra salida.
            for (k, &index) in self.results.iter().enumerate() {
                r[k] = r[index]
            }
        } else {
            let mut temp = [0.; WIDTH];
            for (k, &index) in self.results.iter().enumerate() {
                temp[k] = r[index]
            }
            r[..n].copy_from_slice(&temp[..n])
        }
        Ok(true)
    }
    // Un contador entero no puede influir en la condición ni en otra salida.
    fn increment(&self, k: usize, n: usize) -> Option<f64> {
        if self.guard == k {
            return None;
        }
        let dest = self.results[k];
        let mut delta = 0.;
        for (i, &Eval { op, a, b }) in self.code.iter().enumerate() {
            if matches!(op, Number(_)) {
                continue;
            }
            if a == k || (b == k && !matches!(op, Sin | Cos | Abs | Neg)) {
                if op != Add || a != k || n + i != dest {
                    return None;
                }
                let Number(v) = self.code.get(b.checked_sub(n)?)?.op else {
                    return None;
                };
                if v.fract() != 0. || v.abs() > 1e6 {
                    return None;
                }
                delta = v.abs();
            } else if dest != k && (a == dest || b == dest) {
                return None;
            }
        }
        if dest != k && (delta == 0. || self.guard == dest) {
            return None;
        }
        if self
            .results
            .iter()
            .enumerate()
            .any(|(i, &r)| i != k && (r == k || r == dest))
        {
            return None;
        }
        Some(delta)
    }
}
struct Block {
    times: usize,
    steps: Vec<Step>,
    counters: [bool; WIDTH],
}
impl Block {
    fn run(&self, s: &mut Row, n: usize) -> Result<()> {
        if let [step] = self.steps.as_slice()
            && let Some(q) = &step.quadratic
            && q.invariant(s, self)
        {
            return q.repeat(s, self.times);
        }
        let mut anchor = [0.; WIDTH];
        let mut start = 0;
        let mut i = 0;
        while i < self.times {
            if i == 0 || i.is_power_of_two() {
                anchor[..n].copy_from_slice(&s[..n]);
                start = i
            }
            let mut executed = false;
            for step in &self.steps {
                executed |= step.apply(s, n)?;
            }
            if !executed {
                break;
            }
            i += 1;
            // Comparar el estado completo salvo contadores enteros independientes.
            // El mismo estado repite hasta el redondeo en coma flotante.
            if i < self.times
                && (0..n).all(|k| {
                    s[k].to_bits() == anchor[k].to_bits()
                        || self.counters[k] && anchor[k].fract() == 0. && anchor[k].abs() < 1e12
                })
            {
                let extra = (self.times - i) / (i - start);
                if extra > 0 {
                    for k in 0..n {
                        if self.counters[k] {
                            s[k] += (s[k] - anchor[k]) * extra as f64
                        }
                    }
                    i += extra * (i - start)
                }
            }
        }
        Ok(())
    }
}
pub(in crate::native) struct Repeated {
    initial: Vec<f64>,
    blocks: Vec<Block>,
    end: usize,
}
impl Repeated {
    pub(in crate::native) fn compile(p: &Program, n: usize) -> Option<Self> {
        if p.len() < 256 || !p.0.iter().take(128).any(|op| matches!(op, Skip(_))) {
            return None;
        }
        let mut start = 0;
        let mut initial = vec![];
        let mut steps = vec![];
        let mut ends = vec![];
        // Se conserva la dirección original de los saltos para volver al intérprete.
        loop {
            let width = n + initial.len();
            if width > WIDTH {
                return None;
            }
            if let Some((step, len)) = p.step(start, width) {
                steps.push(step);
                start += len;
                ends.push(start);
                break;
            }
            let Number(v) = *p.0.get(start)? else {
                return None;
            };
            initial.push(v);
            start += 1
        }
        let width = n + initial.len();
        while let Some((step, len)) = p.step(start, width) {
            if steps.len() >= 65536 {
                return None;
            }
            steps.push(step);
            start += len;
            ends.push(start)
        }
        let mut blocks = vec![];
        let first = 0;
        while !steps.is_empty() {
            let period = (1..=4)
                .find(|&k| {
                    first + 2 * k <= steps.len()
                        && steps[first..first + k] == steps[first + k..first + 2 * k]
                })
                .unwrap_or(1);
            let mut times = 1;
            while first + (times + 1) * period <= steps.len()
                && steps[first..first + period]
                    == steps[first + times * period..first + (times + 1) * period]
            {
                times += 1
            }
            let group: Vec<_> = steps.drain(first..first + period).collect();
            steps.drain(first..first + (times - 1) * period);
            let mut counters = [false; WIDTH];
            for (k, v) in counters[..width].iter_mut().enumerate() {
                *v = group.iter().all(|s| s.increment(k, width).is_some())
            }

            blocks.push(Block {
                times,
                steps: group,
                counters,
            });
            if blocks.len() > 128 {
                return None;
            }
        }
        Some(Self {
            initial,
            blocks,
            end: *ends.last()?,
        })
    }
    pub(in crate::native) fn run(&self, p: &Program, args: &[f64], out: &mut [f64]) -> Result<()> {
        let mut r = [0.; MAX];
        let n = args.len() + self.initial.len();
        r[..args.len()].copy_from_slice(args);
        r[args.len()..n].copy_from_slice(&self.initial);
        for block in &self.blocks {
            block.run(&mut r, n)?
        }
        p.resume(self.end, &r[..n], out)
    }
}
impl Program {
    fn step(&self, start: usize, n: usize) -> Option<(Step, usize)> {
        let slice = &self.0[start..self.len().min(start + 128)];
        let stop = slice.iter().position(|op| matches!(op, Skip(_)))?;
        let Skip(end) = slice[stop] else { return None };
        if end > start + slice.len() {
            return None;
        }
        let mut local = slice[..end - start].to_vec();
        local[stop] = Skip(end - start);
        compile(&local, n)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quadratic_matches_registers_and_rejects_extra_operations() {
        let mut step = Step {
            code: vec![
                (Number(1.75), 0, 0),
                (Number(-0.25), 0, 0),
                (Number(2.25), 0, 0),
                (Mul, 1, 1),
                (Mul, 0, 0),
                (Add, 8, 9),
                (Le, 10, 7),
                (Mul, 0, 1),
                (Mul, 5, 12),
                (Sub, 9, 8),
                (Add, 2, 14),
                (Add, 3, 13),
                (Add, 4, 6),
            ]
            .into_iter()
            .map(|(op, a, b)| Eval { op, a, b })
            .collect(),
            start: 7,
            guard: 11,
            results: vec![15, 16, 2, 3, 17],
            direct: true,
            quadratic: None,
        };
        let map = Quadratic::compile(&step, 5).unwrap();
        for x in [-2., -1.5, -0., 0.1, 1.5, 2.] {
            for y in [-0.5, 0., 0.25] {
                let mut a = [0.; MAX];
                a[..5].copy_from_slice(&[x, y, 0.12, -0.46, 7.]);
                let mut b = a;
                for _ in 0..40 {
                    assert_eq!(step.apply(&mut a, 5).unwrap(), map.apply(&mut b).unwrap());
                    assert!(
                        a[..5]
                            .iter()
                            .zip(b)
                            .all(|(p, q)| p.to_bits() == q.to_bits())
                    );
                }
            }
        }
        let mut overflow = [f64::MAX; MAX];
        assert!(map.apply(&mut overflow).is_err());
        step.code.push(Eval {
            op: Mul,
            a: 2,
            b: 2,
        });
        assert!(Quadratic::compile(&step, 5).is_none());
    }
    #[test]
    fn repeated_map_matches_individual_steps() {
        let mut map = Quadratic {
            x: 0,
            y: 1,
            tx: 2,
            ty: 3,
            factor: 2.,
            bound: 4.,
            inclusive: false,
            counter: Some((4, -3.)),
        };
        let mut block = Block {
            times: 0,
            steps: vec![],
            counters: [false; WIDTH],
        };
        block.counters[4] = true;
        for times in [0, 1, 2, 7, 128, 513] {
            block.times = times;
            for inclusive in [false, true] {
                map.inclusive = inclusive;
                for args in [
                    [0., -0., 0., -0., 1.],
                    [0., 0., -1., 0., -2.],
                    [2., 0., 0., 0., -0.],
                    [-0.3, 0.2, 0.35, -0.15, 7.],
                    [0.2, 0.9, -0.2, 0.9, 0.],
                ] {
                    let mut expected = [0.; MAX];
                    expected[..5].copy_from_slice(&args);
                    let mut result = expected;
                    assert!(map.invariant(&result, &block));
                    for _ in 0..times {
                        map.apply(&mut expected).unwrap();
                    }
                    map.repeat(&mut result, times).unwrap();
                    assert_eq!(expected.map(f64::to_bits), result.map(f64::to_bits));
                }
            }
        }
        let mut values = [0.; MAX];
        for v in [0.25, (1u64 << 52) as f64] {
            values[4] = v;
            assert!(!map.invariant(&values, &block));
        }
        values[4] = 0.;
        block.counters[4] = false;
        assert!(!map.invariant(&values, &block));
        block.counters[4] = true;
        for k in [0, 1, 4] {
            map.tx = k;
            assert!(!map.invariant(&values, &block));
        }
        map.tx = 2;
        map.counter = None;
        assert!(map.invariant(&values, &block));
        values[0] = f64::MAX;
        assert!(map.repeat(&mut values, 1).is_err());
        values[0] = 1.;
        values[1] = 1.25;
        map.factor = f64::MAX;
        assert!(map.repeat(&mut values, 1).is_err());
    }

    #[test]
    fn step_and_counter() {
        let source = format!(
            "{{ 0 {} }}",
            "1 index 23 lt { 1 add exch 2 mul exch } if ".repeat(600)
        );
        let p = Program::parse(source.as_bytes()).unwrap();
        let b = Repeated::compile(&p, 1).unwrap();
        for x in [0., 1., 3., 100.] {
            let mut a = [0.; 2];
            let mut r = a;
            p.run(&[x], &mut a).unwrap();
            b.run(&p, &[x], &mut r).unwrap();
            assert_eq!(a, r)
        }
    }
}
