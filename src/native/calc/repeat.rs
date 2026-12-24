//! Plegado de sucesiones idénticas de bloques condicionales sin efectos
//! externos. Los operandos de pila se resuelven una vez, al leer el flujo.
//! Si el bloque cambia de forma o de aridad se conserva el evaluador general.
use super::{Error, Op, Op::*, Program, Result};
#[cfg(feature = "simd")]
mod orbits;
#[cfg(feature = "simd")]
mod traps;
mod watch;
use watch::Watch;
const WIDTH: usize = 12;
const MAX: usize = 64;
type Row = [f64; MAX];
#[derive(Clone, Copy, PartialEq, Debug)]
struct Eval {
    op: Op,
    a: usize,
    b: usize,
}
#[derive(Clone, PartialEq, Debug)]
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
        // Una comparación siempre deja 0 o -1. Su complemento es la
        // comparación inversa para operandos finitos. Otros not son enteros.
        let op = if code.get(i + 1) == Some(&Not) {
            match op {
                Lt => Ge,
                Le => Gt,
                Gt => Le,
                Ge => Lt,
                Eq => Ne,
                Ne => Eq,
                _ => op,
            }
        } else {
            op
        };
        match op {
            Not if i > 0 && matches!(code[i - 1], Lt | Le | Gt | Ge | Eq | Ne) => {}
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
// El valor absoluto puede afectar a un operando o al producto ya escalado.
// Su posición importa tanto para factores negativos como para el signo de cero.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Product {
    Plain,
    AbsX,
    AbsY,
    Absolute,
}
impl Product {
    fn compile(
        term: Eval,
        absolute: bool,
        x: usize,
        y: usize,
        get: &mut impl FnMut(usize) -> Option<Eval>,
    ) -> Option<(Self, f64)> {
        let factor = match term.op {
            Add if term.a == term.b => 2.,
            Mul => {
                let Number(factor) = get(term.a)?.op else {
                    return None;
                };
                factor
            }
            _ => return None,
        };
        let Eval { op: Mul, a, b } = get(term.b)? else {
            return None;
        };
        let product = if (a, b) == (x, y) || (a, b) == (y, x) {
            if absolute {
                Self::Absolute
            } else {
                Self::Plain
            }
        } else {
            // Los operandos conmutativos están ordenados por registro.
            // El temporal de abs siempre va después de la entrada.
            let Eval {
                op: Abs, a: input, ..
            } = get(b)?
            else {
                return None;
            };
            if absolute {
                return None;
            }
            match (a, input) {
                pair if pair == (x, y) => Self::AbsY,
                pair if pair == (y, x) => Self::AbsX,
                _ => return None,
            }
        };
        Some((product, factor))
    }
}

// Iteración de un mapa cuadrático en funciones de tipo 4. Reconocer las
// dependencias sin fijar coeficientes, umbral, posiciones ni iteraciones.
// Solo fusionar si se justifican TODAS las operaciones del paso.
#[derive(Clone, PartialEq, Debug)]
struct Quadratic {
    x: usize,
    y: usize,
    tx: usize,
    ty: usize,
    abs_difference: bool,
    product: Product,
    factor: f64,
    bound: f64,
    inclusive: bool,
    counter: Option<(usize, f64)>,
}
impl Quadratic {
    // Los dos caminos (paso suelto y bucle) mantienen el orden de los
    // productos y aplican las traslaciones después del valor absoluto.
    #[inline]
    fn terms(&self, x: f64, y: f64, difference: f64) -> (f64, f64) {
        let real = if self.abs_difference {
            difference.abs()
        } else {
            difference
        };
        let imag = match self.product {
            Product::Plain => self.factor * (x * y),
            Product::AbsX => self.factor * (x.abs() * y),
            Product::AbsY => self.factor * (x * y.abs()),
            Product::Absolute => (self.factor * (x * y)).abs(),
        };
        (real, imag)
    }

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

    fn repeat(&self, r: &mut Row, times: usize) -> Result<()> {
        let from = [r[self.x], r[self.y]];
        let (at, steps) = self.orbit(from, [r[self.tx], r[self.ty]], times)?;
        self.store(r, at, steps);
        Ok(())
    }
    fn store(&self, r: &mut Row, [x, y]: [f64; 2], steps: usize) {
        if steps != 0
            && let Some((index, delta)) = self.counter
        {
            r[index] += steps as f64 * delta;
        }
        r[self.x] = x;
        r[self.y] = y;
    }
    // Desplazar el extremo abierto una sola vez. Los cuadrados son
    // no negativos y el umbral compilado siempre es finito.
    fn limit(&self) -> f64 {
        if self.inclusive {
            self.bound
        } else {
            self.bound.next_down()
        }
    }
    // Mantener las dos coordenadas en registros y comparar los bits, incluido
    // el signo del cero. Solo se saltan periodos completos del mismo estado.
    // Devuelve también los pasos que se han dado.
    fn orbit(
        &self,
        [mut x, mut y]: [f64; 2],
        [tx, ty]: [f64; 2],
        times: usize,
    ) -> Result<([f64; 2], usize)> {
        let mut i = 0;
        let limit = self.limit();
        'blocks: while i < times {
            let start = i;
            let end = (i * 2).max(1).min(times);
            let anchor = (x.to_bits(), y.to_bits());
            while i < end {
                let (xx, yy) = (x * x, y * y);
                let norm = xx + yy;
                if norm <= limit {
                    let (a, b) = self.terms(x, y, xx - yy);
                    x = tx + a;
                    y = ty + b;
                } else if norm.is_finite() {
                    break 'blocks;
                } else {
                    return Err(Error::Pdf("número de función"));
                }
                i += 1;
                if (x.to_bits(), y.to_bits()) == anchor {
                    let period = i - start;
                    i += (times - i) / period * period;
                    break;
                }
            }
        }
        self.check([x, y])?;
        Ok(([x, y], i))
    }
    fn check(&self, values: [f64; 2]) -> Result<()> {
        match values.iter().all(|v| v.is_finite()) {
            true => Ok(()),
            false => Err(Error::Pdf("número de función")),
        }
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
            let Eval { op, a, b } = get(src)?;
            if op == Sub && dst == a && counter.is_none() {
                let Number(delta) = get(b)?.op else {
                    return None;
                };
                counter = Some((dst, -delta));
                continue;
            }
            if op != Add || a >= n {
                return None;
            }
            let expression = get(b)?;
            if let Number(delta) = expression.op
                && dst == a
                && counter.is_none()
            {
                counter = Some((dst, delta));
                continue;
            }
            if dst != u && dst != v {
                return None;
            }
            let (absolute, expression) = match expression {
                Eval { op: Abs, a, .. } => (true, get(a)?),
                other => (false, other),
            };
            let expression = match expression {
                Eval {
                    op: Neg, a: inner, ..
                } => {
                    let Eval { op: Sub, a, b } = get(inner)? else {
                        return None;
                    };
                    // La traslación se comprueba al entrar en Repeated.
                    Eval {
                        op: Sub,
                        a: b,
                        b: a,
                    }
                }
                other => other,
            };
            match expression {
                Eval {
                    op: Sub,
                    a: l,
                    b: r,
                } => {
                    // |a - b| y |b - a| coinciden incluso para ceros con signo.
                    let squares = if dst == u { (aa, bb) } else { (bb, aa) };
                    if (l, r) != squares && !(absolute && (r, l) == squares) {
                        return None;
                    }
                    real = Some((dst, a, absolute));
                }
                _ => {
                    let x = if dst == u { v } else { u };
                    let (product, factor) =
                        Product::compile(expression, absolute, x, dst, &mut get)?;
                    imag = Some((dst, a, factor, product));
                }
            }
        }
        let (x, tx, abs_difference) = real?;
        let (y, ty, factor, product) = imag?;
        if !used[..step.code.len()].iter().all(|&b| b) {
            return None;
        }
        Some(Self {
            x,
            y,
            tx,
            ty,
            abs_difference,
            product,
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
        let (real, imag) = self.terms(x, y, xx - yy);
        let a = r[self.tx] + real;
        let b = r[self.ty] + imag;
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
    fn equivalent(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (&self.quadratic, &other.quadratic) {
            // El mapa recoge todas las operaciones, incluso las del contador.
            return a == b
                && a.factor.to_bits() == b.factor.to_bits()
                && a.counter.map(|(_, v)| v.to_bits()) == b.counter.map(|(_, v)| v.to_bits());
        }
        self == other
    }

    #[inline]
    fn apply(&self, r: &mut Row, n: usize, prefix: usize) -> Result<bool> {
        if let Some(map) = &self.quadratic {
            return map.apply(r);
        }
        for (i, &Eval { op, a, b }) in self.code.iter().enumerate().skip(prefix) {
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
    // Avanza sumando o restando una constante, `-1 sub` equivale a `1 add`.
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
                if !matches!(op, Add | Sub) || a != k || n + i != dest {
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
    constants: Vec<f64>,
}
impl Block {
    /// Ejecuta el bloque. Con `watch` se detiene, y devuelve `true`, si la
    /// órbita ya no puede escapar en lo que queda de programa.
    fn run(&self, s: &mut Row, n: usize, watch: Option<(&Watch, usize)>) -> Result<bool> {
        if let [step] = self.steps.as_slice()
            && let Some(q) = &step.quadratic
            && q.invariant(s, self)
        {
            return q.repeat(s, self.times).map(|()| false);
        }
        // Los pasos cuadráticos no usan registros temporales. Si hay
        // un único programa general, sus literales siguen vivos durante
        // todas las iteraciones. No se comparten entre pasos distintos.
        let prefix = self.constants.len();
        s[n..n + prefix].copy_from_slice(&self.constants);
        let watch = watch.map(|(watch, own)| (watch, watch.with(s, n), own));
        let mut anchor = [0.; WIDTH];
        let mut start = 0;
        let mut i = 0;
        while i < self.times {
            if i == 0 || i.is_power_of_two() {
                anchor[..n].copy_from_slice(&s[..n]);
                start = i;
                if let Some((watch, state, own)) = &watch
                    && watch.closed(state, s, 8 + 2 * i)
                {
                    let maps = self.steps.iter().filter(|s| s.quadratic.is_some());
                    watch.close(s, *own, i * maps.count());
                    return Ok(true);
                }
            }
            let mut executed = false;
            for step in &self.steps {
                executed |= step.apply(s, n, prefix)?;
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
        Ok(false)
    }
}
// Algunas funciones descartan todos los registros menos uno antes de
// convertirlo a color. Seguir únicamente permutaciones de pila comprobadas.
// La tabla pertenece a una función y se comparte entre sus bandas.
type Color = std::sync::OnceLock<([f64; 4], usize)>;
struct Palette {
    source: usize,
    pc: usize,
    colors: Box<[Color]>,
}
impl Palette {
    /// `last` es el mayor valor que se espera del registro que se conserva.
    fn compile(p: &Program, mut pc: usize, width: usize, last: usize) -> Option<Box<Self>> {
        /// Valores que se recuerdan como mucho.
        const MOST: usize = 1 << 14;
        let mut slots: Vec<_> = (0..width).collect();
        while slots.len() > 1 {
            let n = slots.len();
            match &p.0[pc..] {
                [Pop, ..] => {
                    slots.pop();
                    pc += 1;
                }
                [Swap, ..] => {
                    slots.swap(n - 1, n - 2);
                    pc += 1;
                }
                [Number(count), Number(turns), Roll, ..]
                    if *count > 0.
                        && *count <= n as f64
                        && count.fract() == 0.
                        && turns.is_finite()
                        && n + 2 <= super::STACK =>
                {
                    slots[n - *count as usize..]
                        .rotate_right((*turns as i64).rem_euclid(*count as i64) as usize);
                    pc += 3;
                }
                _ => return None,
            }
        }
        Some(Box::new(Self {
            source: *slots.first()?,
            pc,
            colors: (0..=last.min(MOST)).map(|_| Color::new()).collect(),
        }))
    }
    fn finish(&self, p: &Program, r: &Row, out: &mut [f64]) -> Result<()> {
        let v = r[self.source];
        let index = v as usize;
        // La comparación de bits distingue -0.0 de +0.0 y excluye
        // valores fraccionarios, negativos o fuera de la tabla.
        if let Some(slot) = self.colors.get(index)
            && (index as f64).to_bits() == v.to_bits()
            && out.len() <= 4
        {
            if let Some((color, len)) = slot.get()
                && *len == out.len()
            {
                out.copy_from_slice(&color[..*len]);
                return Ok(());
            }
            p.resume(self.pc, &[v], out)?;
            let mut color = [0.; 4];
            color[..out.len()].copy_from_slice(out);
            let _ = slot.set((color, out.len()));
            return Ok(());
        }
        p.resume(self.pc, &[v], out)
    }
}
pub(in crate::native) struct Repeated {
    palette: Option<Box<Palette>>,
    initial: Vec<f64>,
    signed: u16,
    blocks: Vec<Block>,
    watch: Option<Watch>,
    /// Tramos del programa, si no hace más que iterar un mapa hasta que escapa
    /// o cae en una trampa y del resultado solo se lee el contador.
    #[cfg(feature = "simd")]
    phases: Option<Vec<traps::Phase>>,
    end: usize,
}
impl Repeated {
    pub(in crate::native) fn compile(p: &Program, n: usize) -> Option<Self> {
        if p.len() < 256 || !p.0.iter().take(128).any(|op| matches!(op, Skip(_))) {
            return None;
        }
        let mut start = 0;
        let mut initial = vec![];
        let mut known = Steps::default();
        // Se conserva la dirección original de los saltos para volver al intérprete.
        loop {
            let width = n + initial.len();
            if width > WIDTH {
                return None;
            }
            if let Some(len) = known.push(p, start, width) {
                start += len;
                break;
            }
            let Number(v) = *p.0.get(start)? else {
                return None;
            };
            initial.push(v);
            start += 1
        }
        let width = n + initial.len();
        while let Some(len) = known.push(p, start, width) {
            if known.order.len() > 65536 {
                return None;
            }
            start += len;
        }
        let end = start;
        if known.signed & known.changed != 0 {
            return None;
        }
        let mut steps = known.order.as_slice();
        let mut blocks = vec![];
        while !steps.is_empty() {
            let period = (1..=4)
                .find(|&k| 2 * k <= steps.len() && steps[..k] == steps[k..2 * k])
                .unwrap_or(1);
            let (first, rest) = steps.split_at(period);
            let times = 1 + rest
                .chunks_exact(period)
                .take_while(|next| *next == first)
                .count();
            steps = &steps[times * period..];
            let group: Vec<_> = first.iter().map(|&i| known.forms[i].clone()).collect();
            let mut counters = [false; WIDTH];
            for (k, v) in counters[..width].iter_mut().enumerate() {
                *v = group.iter().all(|s| s.increment(k, width).is_some())
            }

            let mut programs = group.iter().filter(|s| s.quadratic.is_none());
            let constants = if let (Some(step), None) = (programs.next(), programs.next()) {
                step.code[..step.start]
                    .iter()
                    .map_while(|eval| match eval.op {
                        Number(v) if v.is_finite() => Some(v),
                        _ => None,
                    })
                    .collect()
            } else {
                vec![]
            };
            blocks.push(Block {
                constants,
                times,
                steps: group,
                counters,
            });
            if blocks.len() > 128 {
                return None;
            }
        }
        // Suele ser un contador de los pasos.
        let steps = blocks.iter().map(|b| b.times.saturating_mul(b.steps.len()));
        let last = steps.fold(0, usize::saturating_add);
        let palette = Palette::compile(p, end, width, last);
        let source = palette.as_ref().map(|palette| palette.source);
        let watch = source.and_then(|source| Watch::compile(&blocks, source, n, &initial));
        Some(Self {
            #[cfg(feature = "simd")]
            phases: (watch.as_ref())
                .filter(|watch| watch.shares(n))
                .and_then(|watch| Self::phases(&blocks, &watch.map, width)),
            watch,
            palette,
            initial,
            signed: known.signed,
            blocks,
            end,
        })
    }
    /// Primera operación que no está en los bloques. Las anteriores solo se leen
    /// con alguna entrada -0.
    pub(in crate::native) fn end(&self) -> usize {
        self.end
    }
    pub(in crate::native) fn bytes(&self) -> usize {
        let steps = |b: &Block| {
            let own = |s: &Step| {
                size_of::<Step>()
                    + s.code.capacity() * size_of::<Eval>()
                    + s.results.capacity() * size_of::<usize>()
            };
            b.steps.iter().map(own).sum::<usize>()
                + size_of::<Block>()
                + b.constants.capacity() * size_of::<f64>()
        };
        self.blocks.iter().map(steps).sum::<usize>()
            + self.palette.as_ref().map_or(0, |palette| {
                size_of::<Palette>() + size_of_val(&*palette.colors)
            })
    }
    pub(in crate::native) fn run(&self, p: &Program, args: &[f64], out: &mut [f64]) -> Result<()> {
        let Some((mut r, n)) = self.row(args) else {
            return p.run(args, out);
        };
        self.finish(p, &mut r, n, 0, out)
    }
    /// Registros iniciales, si esta entrada admite el plegado.
    fn row(&self, args: &[f64]) -> Option<(Row, usize)> {
        let mut r = [0.; MAX];
        let n = args.len() + self.initial.len();
        r[..args.len()].copy_from_slice(args);
        r[args.len()..n].copy_from_slice(&self.initial);
        let negative = |(i, x): (usize, &f64)| {
            self.signed & (1 << i) != 0 && x.to_bits() == (-0.0f64).to_bits()
        };
        let plain = self.signed == 0 || !r[..n].iter().enumerate().any(negative);
        plain.then_some((r, n))
    }
    /// Lo que falta desde un bloque.
    fn finish(
        &self,
        p: &Program,
        r: &mut Row,
        n: usize,
        first: usize,
        out: &mut [f64],
    ) -> Result<()> {
        for (i, block) in self.blocks.iter().enumerate().skip(first) {
            if block.run(r, n, self.watch.as_ref().map(|watch| (watch, i)))? {
                break;
            }
        }
        match &self.palette {
            Some(palette) => palette.finish(p, r, out),
            None => p.resume(self.end, &r[..n], out),
        }
    }
    /// Evalúa las muestras que entrega `next`, varias a la vez, y pasa a `done`
    /// el número y los colores de cada una, en cualquier orden. Nada si el
    /// programa no empieza por un mapa que lo permita.
    #[cfg(feature = "simd")]
    pub(in crate::native) fn stream(
        &self,
        p: &Program,
        outputs: usize,
        next: &mut dyn FnMut() -> Option<(usize, [f64; 2])>,
        done: &mut dyn FnMut(usize, [f64; 4]) -> Result<()>,
        stop: &dyn Fn() -> bool,
    ) -> Option<Result<()>> {
        let (map, block) = self.map()?;
        if outputs > 4 {
            return None;
        }
        let whole = [traps::Phase {
            end: block.times,
            traps: Vec::new(),
        }];
        let (row, n) = self.row(&[1.; 2])?;
        let watch = self.watch.as_ref().filter(|watch| watch.shares(2));
        let watch = watch.map(|watch| watch.with(&row, n));
        let mut samples = Stream {
            repeated: self,
            program: p,
            map,
            outputs,
            closed: None,
            next,
            done,
        };
        let phases = (
            self.phases.as_deref().unwrap_or(&whole),
            self.phases.is_some(),
        );
        Some(map.orbits(phases, watch, &mut samples, stop))
    }
    /// Prueba para `uniform`, si el programa la admite.
    #[cfg(feature = "simd")]
    pub(in crate::native) fn zones<'a>(
        &'a self,
        program: &'a Program,
        outputs: usize,
    ) -> Option<Zones<'a>> {
        let phases = self.phases.as_deref()?;
        let palette = self.palette.as_ref()?;
        let watch = self.watch.as_ref()?;
        let (map, _) = self.map()?;
        let (row, n) = self.row(&[1.; 2])?;
        // Cada coordenada de la traslación viene de una entrada distinta.
        // Las trampas suelen estar más juntas que los píxeles de un cuadro.
        let fits = outputs <= 4
            && map.tx < 2
            && map.ty < 2
            && map.tx != map.ty
            && phases.iter().all(|phase| phase.traps.is_empty());
        fits.then(|| Zones {
            state: watch.with(&row, n),
            program,
            repeated: self,
            palette,
            phases,
            map,
            outputs,
        })
    }
    /// Primer bloque, si es un mapa cuyo contador empieza igual en todas las
    /// muestras de dos entradas.
    #[cfg(feature = "simd")]
    fn map(&self) -> Option<(&Quadratic, &Block)> {
        let block = self.blocks.first()?;
        let [step] = block.steps.as_slice() else {
            return None;
        };
        let map = step.quadratic.as_ref()?;
        let (row, _) = self.row(&[1.; 2])?;
        let same = map.counter.is_none_or(|(k, _)| k >= 2);
        (same && map.bound > 0. && map.invariant(&row, block)).then_some((map, block))
    }
    /// Agrupa los pasos en tramos, si todos avanzan el mismo mapa. Una condición
    /// mira el estado que deja el paso anterior, aunque esté en otro bloque.
    #[cfg(feature = "simd")]
    fn phases(blocks: &[Block], map: &Quadratic, n: usize) -> Option<Vec<traps::Phase>> {
        // Pasos seguidos con las mismas condiciones detrás.
        let mut runs: Vec<(usize, Vec<&Step>)> = Vec::new();
        for block in blocks {
            let maps = |step: &Step| step.quadratic.as_ref() == Some(map);
            let first = block.steps.iter().position(maps);
            let (before, after) = block.steps.split_at(first.unwrap_or(block.steps.len()));
            for guard in before {
                let (count, guards) = runs.last_mut()?;
                if guards.contains(&guard) {
                    continue;
                }
                let mut guards = guards.clone();
                guards.push(guard);
                *count -= 1;
                runs.push((1, guards));
            }
            let Some((_, after)) = after.split_first() else {
                continue;
            };
            let after: Vec<_> = after.iter().collect();
            let all = after.iter().copied().chain(before).collect();
            runs.push((block.times - 1, all));
            runs.push((1, after));
        }
        let mut phases: Vec<(usize, Vec<&Step>)> = Vec::new();
        for (count, guards) in runs {
            match phases.last_mut() {
                _ if count == 0 => {}
                Some(last) if last.1 == guards => last.0 += count,
                _ => phases.push((count, guards)),
            }
        }
        let mut end = 0;
        let phases = phases.into_iter().map(|(count, guards)| {
            end += count;
            let traps = guards.iter().map(|step| traps::Trap::compile(step, map, n));
            let traps = traps.collect::<Option<Vec<_>>>()?;
            (traps.len() <= traps::MOST).then_some(traps::Phase { end, traps })
        });
        phases.collect()
    }
    /// Si se puede evaluar con `stream`.
    #[cfg(feature = "simd")]
    pub(in crate::native) fn streams(&self, outputs: usize) -> bool {
        outputs <= 4 && self.map().is_some()
    }
}
/// Demuestra que muchas muestras cercanas dan el mismo resultado.
#[cfg(feature = "simd")]
pub(in crate::native) struct Zones<'a> {
    state: watch::Watching<'a>,
    program: &'a Program,
    repeated: &'a Repeated,
    palette: &'a Palette,
    phases: &'a [traps::Phase],
    map: &'a Quadratic,
    outputs: usize,
}
#[cfg(feature = "simd")]
impl Zones<'_> {
    /// Resultado de todas las entradas a menos de `radius` de un punto.
    pub fn uniform(&self, center: [f64; 2], radius: f64) -> Option<[f64; 4]> {
        let map = self.map;
        let (mut r, _) = self.repeated.row(&center)?;
        let radius = radius * (1. + 1e-9) + 1e-12;
        // Las coordenadas que no son entradas empiezan igual en todas.
        let loose = map.x < 2 || map.y < 2;
        let from = ([r[map.x], r[map.y]], if loose { radius } else { 0. });
        let shift = ([r[map.tx], r[map.ty]], radius);
        let steps = match self.state.fate(self.phases, from, shift)? {
            watch::Fate::Closed => self.phases.last()?.end,
            watch::Fate::Stops(steps) => steps,
        };
        map.store(&mut r, [0.; 2], steps);
        let mut out = [0.; 4];
        let part = &mut out[..self.outputs];
        self.palette.finish(self.program, &r, part).ok()?;
        Some(out)
    }
}
#[cfg(feature = "simd")]
struct Stream<'a> {
    repeated: &'a Repeated,
    program: &'a Program,
    map: &'a Quadratic,
    outputs: usize,
    /// Color de las órbitas que dan todos los pasos.
    closed: Option<[f64; 4]>,
    next: &'a mut dyn FnMut() -> Option<(usize, [f64; 2])>,
    done: &'a mut dyn FnMut(usize, [f64; 4]) -> Result<()>,
}
#[cfg(feature = "simd")]
impl orbits::Samples for Stream<'_> {
    fn next(&mut self) -> Result<Option<(orbits::Sample, orbits::Orbit)>> {
        while let Some((id, args)) = (self.next)() {
            if let Some((r, _)) = self.repeated.row(&args) {
                let map = self.map;
                let shift = [r[map.tx], r[map.ty]];
                if self.repeated.phases.is_some() && !shift.iter().all(|v| v.abs() <= 16.) {
                    // Las cotas de las trampas suponen magnitudes moderadas.
                    let mut out = [0.; 4];
                    self.repeated
                        .run(self.program, &args, &mut out[..self.outputs])?;
                    (self.done)(id, out)?;
                    continue;
                }
                let orbit = orbits::Orbit {
                    at: [r[map.x], r[map.y]],
                    shift,
                    steps: 0,
                    closed: false,
                };
                return Ok(Some(((id, args), orbit)));
            }
            let mut out = [0.; 4];
            self.program.run(&args, &mut out[..self.outputs])?;
            (self.done)(id, out)?;
        }
        Ok(None)
    }
    fn done(&mut self, (id, args): orbits::Sample, orbit: orbits::Orbit) -> Result<()> {
        if let Some(color) = self.closed.filter(|_| orbit.closed) {
            return (self.done)(id, color);
        }
        let (mut r, n) = self.repeated.row(&args).ok_or(Error::Render)?;
        let mut first = 1;
        if let Some(watch) = self.repeated.watch.as_ref().filter(|_| orbit.closed) {
            // Desde el principio: en el primer bloque nada la interrumpe.
            watch.close(&mut r, 0, 0);
            first = self.repeated.blocks.len();
        } else {
            self.map.store(&mut r, orbit.at, orbit.steps);
        }
        if self.repeated.phases.is_some() {
            first = self.repeated.blocks.len();
        }
        let mut out = [0.; 4];
        let part = &mut out[..self.outputs];
        self.repeated.finish(self.program, &mut r, n, first, part)?;
        if orbit.closed {
            self.closed = Some(out);
        }
        (self.done)(id, out)
    }
}
/// Pasos de un programa. Suelen ser unas pocas formas repetidas miles de veces.
#[derive(Default)]
struct Steps {
    /// Pasos distintos. Los equivalentes comparten el primero.
    forms: Vec<Step>,
    /// Forma de cada paso.
    order: Vec<usize>,
    /// Operaciones ya compiladas, con los saltos relativos, y su forma.
    texts: Vec<(Vec<Op>, usize)>,
    // -(b-a) y a-b pueden diferir en el signo de un cero. La suma
    // posterior lo elimina salvo al sumar -0. Si la traslación cambia
    // o llega ese valor, conservar la ejecución original.
    signed: u16,
    changed: u16,
}
impl Steps {
    /// Añade el paso que empieza en `start`. Devuelve cuántas operaciones ocupa.
    fn push(&mut self, p: &Program, start: usize, n: usize) -> Option<usize> {
        let slice = &p.0[start..p.len().min(start + 128)];
        let same = |(ops, _): &&(Vec<Op>, usize)| {
            slice.get(..ops.len()).is_some_and(|slice| {
                slice.iter().zip(ops).all(|(a, b)| match (*a, *b) {
                    (Skip(a), Skip(b)) => a == b + start,
                    // Un cero negativo no equivale a uno positivo.
                    (Number(a), Number(b)) => a.to_bits() == b.to_bits(),
                    (a, b) => a == b,
                })
            })
        };
        if let Some((ops, form)) = self.texts.iter().find(same) {
            self.order.push(*form);
            return Some(ops.len());
        }
        let stop = slice.iter().position(|op| matches!(op, Skip(_)))?;
        let Skip(end) = slice[stop] else { return None };
        if end > start + slice.len() {
            return None;
        }
        let mut local = slice[..end - start].to_vec();
        local[stop] = Skip(end - start);
        let (step, len) = compile(&local, n)?;
        if let Some(q) = &step.quadratic
            && !q.abs_difference
            && step.code.iter().any(|e| e.op == Neg)
        {
            self.signed |= 1 << q.tx;
        }
        for (dst, &src) in step.results.iter().enumerate() {
            if dst != src {
                self.changed |= 1 << dst;
            }
        }
        let known = self.forms.iter().position(|other| other.equivalent(&step));
        let form = known.unwrap_or(self.forms.len());
        if known.is_none() {
            // Con más, los bloques repetidos no llegarían a compensar.
            if self.forms.len() == 512 {
                return None;
            }
            self.forms.push(step);
        }
        if self.texts.len() < 32 {
            local.truncate(len);
            self.texts.push((local, form));
        }
        self.order.push(form);
        Some(len)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    // Pila de entrada y salida: tx ty contador x y.
    fn iteration(product: &str, difference: &str, advance: &str) -> String {
        format!(
            "2 copy dup mul exch dup mul add 4 lt {{ 2 copy {product} 3 1 roll dup mul exch dup mul {difference} 4 index add exch 3 index add 3 2 roll {advance} 3 1 roll }} if "
        )
    }

    fn compare(p: &Program, repeated: &Repeated, args: &[f64]) -> [f64; 5] {
        let mut expected = [0.; 5];
        let mut actual = [0.; 5];
        p.run(args, &mut expected).unwrap();
        repeated.run(p, args, &mut actual).unwrap();
        assert_eq!(
            expected.map(f64::to_bits),
            actual.map(f64::to_bits),
            "{args:?}"
        );
        actual
    }

    #[test]
    fn absolute_terms_preserve_operand_order_and_cycles() {
        for (product, kind) in [
            ("mul -1.93 mul", Product::Plain),
            ("mul -1.93 mul abs", Product::Absolute),
            ("abs mul -1.93 mul", Product::AbsY),
            ("exch abs mul -1.93 mul", Product::AbsX),
        ] {
            for absolute in [false, true] {
                let mut body = String::from("{ ");
                for i in 0..257 {
                    let difference = match (absolute, i % 3) {
                        (true, 0) => "sub neg abs",
                        (true, 1) => "exch sub abs",
                        (true, _) => "sub abs",
                        (false, 0) => "sub neg",
                        (false, _) => "exch sub",
                    };
                    let advance = if i % 2 == 0 { "-1 sub" } else { "1 add" };
                    body.push_str(&iteration(product, difference, advance));
                }
                body.push('}');
                let p = Program::parse(body.as_bytes()).unwrap();
                let repeated = Repeated::compile(&p, 5).unwrap();
                assert_eq!(repeated.blocks.len(), 1);
                let block = &repeated.blocks[0];
                assert_eq!(block.times, 257);
                let q = block.steps[0].quadratic.as_ref().unwrap();
                assert_eq!(q.abs_difference, absolute);
                assert_eq!(q.product, kind);
                assert_eq!(repeated.signed != 0, !absolute);
                for (tx, ty) in [(-0., -0.), (0., 0.), (-0.13, 0.3), (0.25, -0.75)] {
                    for (x, y) in [(-0., 0.), (0., -0.), (-0.2, -0.4), (-1., 0.5), (2., 0.)] {
                        compare(&p, &repeated, &[tx, ty, 0., x, y]);
                        // El contador fraccionario fuerza la evaluación paso a paso.
                        compare(&p, &repeated, &[tx, ty, 0.25, x, y]);
                    }
                }
            }
        }
    }

    #[test]
    fn cycles_stop_at_a_change_of_formula_or_condition() {
        let mut body = String::from("{ 0 0 0 ");
        for (product, difference) in [
            ("mul 2 mul", "exch sub"),
            ("mul 2 mul", "exch sub abs"),
            ("mul 2 mul abs", "exch sub abs"),
            ("abs mul 2 mul", "exch sub abs"),
        ] {
            body.push_str(&iteration(product, difference, "1 add").repeat(43));
        }
        let last = iteration("abs mul 2 mul", "exch sub abs", "1 add");
        body.push_str(&format!("{last}dup 0 eq {{ pop 100 }} if ").repeat(193));
        body.push('}');
        let p = Program::parse(body.as_bytes()).unwrap();
        let repeated = Repeated::compile(&p, 2).unwrap();
        // El punto fijo del primer tramo deja de serlo al entrar la condición.
        let result = compare(&p, &repeated, &[0., 0.]);
        assert_eq!(result[2], 4. * 43. + 1.);
        assert_eq!(result[4], 100.);
        for args in [[0.1, -0.11], [-0.2, 0.33], [-1.25, -0.5]] {
            compare(&p, &repeated, &args);
        }
    }

    #[test]
    fn absolute_values_on_other_expressions_do_not_match() {
        for (product, difference) in [
            ("mul abs -2 mul", "exch sub"),
            ("mul 2 mul", "exch sub abs neg"),
            ("mul 2 mul", "pop dup sub abs"),
            ("pop dup abs mul 2 mul", "exch sub"),
            ("mul 2 mul abs", "exch sub abs dup sin pop"),
        ] {
            let step = iteration(product, difference, "1 add");
            let p = Program::parse(format!("{{ {} }}", step.repeat(32)).as_bytes()).unwrap();
            let repeated = Repeated::compile(&p, 5).unwrap();
            assert!(repeated.blocks[0].steps[0].quadratic.is_none(), "{step}");
            compare(&p, &repeated, &[0.2, -0.2, 0., -0.1, 0.4]);
        }
    }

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
                    assert_eq!(
                        step.apply(&mut a, 5, 0).unwrap(),
                        map.apply(&mut b).unwrap()
                    );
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
            abs_difference: false,
            product: Product::Plain,
            factor: 2.,
            bound: 4.,
            inclusive: false,
            counter: Some((4, -3.)),
        };
        let mut block = Block {
            constants: vec![],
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
    fn palette_preserves_stack_order_signed_zero_and_failures() {
        let p = Program::parse(b"{ pop pop 3 -2 roll pop pop dup sin }").unwrap();
        let palette = Palette::compile(&p, 0, 5, 127).unwrap();
        let mut r = [0.; MAX];
        for v in [0., -0., 31., 31., 127., 128., 7.25, -8.] {
            r[..5].copy_from_slice(&[42., 3., v, 1., 2.]);
            let mut expected = [0.; 2];
            let mut actual = [0.; 2];
            p.run(&r[..5], &mut expected).unwrap();
            palette.finish(&p, &r, &mut actual).unwrap();
            assert_eq!(expected.map(f64::to_bits), actual.map(f64::to_bits));
            assert!(palette.finish(&p, &r, &mut [0.]).is_err());
        }
        assert!(palette.colors[31].get().is_some());
        for body in [
            b"{ 3 1 roll pop }".as_slice(),
            b"{ add }",
            b"{ 1.5 0 roll pop }",
        ] {
            assert!(Palette::compile(&Program::parse(body).unwrap(), 0, 2, 9).is_none());
        }
        let p = Program::parse(b"{ exch pop 0 div }").unwrap();
        let palette = Palette::compile(&p, 0, 2, 9).unwrap();
        assert!(palette.finish(&p, &r, &mut [0.]).is_err());
        assert!(palette.colors.iter().all(|slot| slot.get().is_none()));
    }

    #[test]
    fn literal_registers_are_private_to_one_repeated_program() {
        for (step, saved) in [
            ("dup 13 lt { 2 add } if ", true),
            ("dup 13 lt { 2 add } if dup 7 gt { 3 sub } if ", false),
        ] {
            let code = format!("{{ {} }}", step.repeat(70));
            let p = Program::parse(code.as_bytes()).unwrap();
            let repeated = Repeated::compile(&p, 1).unwrap();
            assert_eq!(repeated.blocks.len(), 1);
            assert_eq!(!repeated.blocks[0].constants.is_empty(), saved);
            for v in [-20., 0., 12.99, 13., 96.] {
                let mut expected = [0.];
                let mut got = [0.];
                p.run(&[v], &mut expected).unwrap();
                repeated.run(&p, &[v], &mut got).unwrap();
                assert_eq!(expected, got);
            }
        }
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

    // Si una escritura del contador no se reconoce, el resultado sigue siendo
    // correcto pero se recorren todas las iteraciones de cada píxel.
    #[test]
    fn every_counter_spelling_keeps_cycle_detection() {
        for (advance, delta) in [
            ("1 add", 1.),
            ("1 exch add", 1.),
            ("-1 sub", 1.),
            ("1 neg sub", 1.),
            ("1 sub", -1.),
            ("1 neg add", -1.),
        ] {
            let step = format!(
                "2 copy dup mul exch dup mul add 4 lt {{ 2 copy mul 2 mul 3 1 roll dup mul exch dup mul exch sub 4 index add exch 3 index add 3 2 roll {advance} 3 1 roll }} if "
            );
            let p = Program::parse(format!("{{ 0 0 0 {} }}", step.repeat(301)).as_bytes()).unwrap();
            let repeated = Repeated::compile(&p, 2).unwrap();
            assert_eq!(repeated.blocks.len(), 1);
            let block = &repeated.blocks[0];
            let map = block.steps[0].quadratic.as_ref().unwrap();
            assert_eq!(map.counter, Some((2, delta)), "{advance}");
            // Punto fijo, ciclo de dos pasos, convergencia y escape.
            for args in [[0., 0.], [-1., 0.], [-0.1, 0.2], [0.5, 0.5]] {
                let mut row = [0.; MAX];
                row[..2].copy_from_slice(&args);
                assert!(map.invariant(&row, block), "{advance}");
                let mut expected = [0.; 5];
                let mut actual = [0.; 5];
                p.run(&args, &mut expected).unwrap();
                repeated.run(&p, &args, &mut actual).unwrap();
                assert_eq!(expected.map(f64::to_bits), actual.map(f64::to_bits));
            }

            // Programa general, con un registro que alterna de signo.
            let step = format!("1 index 23 lt {{ {advance} exch neg exch }} if ");
            let p = Program::parse(format!("{{ 0 {} }}", step.repeat(601)).as_bytes()).unwrap();
            let repeated = Repeated::compile(&p, 1).unwrap();
            assert!(repeated.blocks[0].counters[1], "{advance}");
            for x in [0., 3., -7.5, -40., 40.] {
                let mut expected = [0.; 2];
                let mut actual = [0.; 2];
                p.run(&[x], &mut expected).unwrap();
                repeated.run(&p, &[x], &mut actual).unwrap();
                assert_eq!(expected.map(f64::to_bits), actual.map(f64::to_bits));
            }
        }
    }

    // Con el otro registro fijo, extrapolar 1 - k o 2k como si fueran un
    // contador daría un resultado distinto del que se obtiene paso a paso.
    #[test]
    fn other_updates_are_not_counters() {
        for advance in ["1 exch sub", "dup sub", "-0.5 sub", "2000000 sub", "2 mul"] {
            let step = format!("1 index 23 lt {{ {advance} exch abs exch }} if ");
            let p = Program::parse(format!("{{ 1 {} }}", step.repeat(601)).as_bytes()).unwrap();
            let repeated = Repeated::compile(&p, 1).unwrap();
            assert!(!repeated.blocks[0].counters[1], "{advance}");
            for x in [0., 3., 40.] {
                let mut expected = [0.; 2];
                let mut actual = [0.; 2];
                p.run(&[x], &mut expected).unwrap();
                repeated.run(&p, &[x], &mut actual).unwrap();
                assert_eq!(expected.map(f64::to_bits), actual.map(f64::to_bits));
            }
        }
    }

    // Saltar el ciclo de los demás registros pasaría de largo la iteración en
    // la que la condición detiene el programa.
    #[test]
    fn registers_read_by_the_condition_are_not_counters() {
        for (start, condition, advance) in [
            (100, "dup", "1 sub"),
            (100, "dup 0 gt", "1 sub"),
            (100, "dup 5 sub 0 gt", "1 sub"),
            (0, "dup 100 lt", "1 add"),
            (0, "dup 100 sub 0 lt", "-1 sub"),
        ] {
            let step = format!("{condition} {{ {advance} exch neg exch }} if ");
            let source = format!("{{ {start} {} }}", step.repeat(601));
            let p = Program::parse(source.as_bytes()).unwrap();
            let repeated = Repeated::compile(&p, 1).unwrap();
            assert!(!repeated.blocks[0].counters[1], "{condition}");
            for x in [0., 3., -7.5] {
                let mut expected = [0.; 2];
                let mut actual = [0.; 2];
                p.run(&[x], &mut expected).unwrap();
                repeated.run(&p, &[x], &mut actual).unwrap();
                assert_eq!(expected.map(f64::to_bits), actual.map(f64::to_bits));
            }
        }
    }

    #[test]
    fn equivalent_steps_preserve_finite_inputs_and_signed_zero() {
        let mut body = String::from("{ 0 0 0 ");
        for i in 0..151 {
            let comparison = if i % 3 == 0 { "3 ge not" } else { "3 lt" };
            let double = if i % 5 == 0 { "dup add" } else { "2 mul" };
            let diff = if i % 7 == 0 { "sub neg" } else { "exch sub" };
            let advance = if i % 2 == 0 { "-2 sub" } else { "2 add" };
            body.push_str(&format!("2 copy dup mul exch dup mul add {comparison} {{ 2 copy mul {double} 3 1 roll dup mul exch dup mul {diff} 4 index add exch 3 index add 3 2 roll {advance} 3 1 roll }} if "));
        }
        body.push('}');
        let p = Program::parse(body.as_bytes()).unwrap();
        let repeated = Repeated::compile(&p, 2).unwrap();
        assert_eq!(repeated.blocks.len(), 1);
        assert_eq!(repeated.blocks[0].times, 151);
        for x in [-2., -0.1, -0., 0., 0.3, 1.] {
            for y in [-1.25, -0., 0., 0.0007, 0.42] {
                let mut expected = [0.; 5];
                let mut actual = [0.; 5];
                p.run(&[x, y], &mut expected).unwrap();
                repeated.run(&p, &[x, y], &mut actual).unwrap();
                assert_eq!(expected.map(f64::to_bits), actual.map(f64::to_bits));
            }
        }
        let code = format!("{{ {} }}", "dup not { 1 add } if ".repeat(81));
        assert!(Repeated::compile(&Program::parse(code.as_bytes()).unwrap(), 1).is_none());
    }
}
