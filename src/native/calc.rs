//! Funciones de calculadora PDF. Programa cerrado sin llamadas al sistema.
pub(super) mod lanes;
mod pieces;
pub(super) mod repeat;
mod tail;
use super::{Error, Result};
use centollo_syntax::Cursor;
const STACK: usize = 128;
/// Operaciones de un programa.
const LONGEST: usize = 2_000_000;
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Number(f64),
    Pop,
    Dup,
    Swap,
    Index,
    Copy,
    Roll,
    Add,
    Sub,
    Mul,
    Div,
    IDiv,
    Mod,
    Exp,
    Atan,
    Neg,
    Abs,
    Sqrt,
    Round,
    Floor,
    Ceil,
    Trunc,
    Sin,
    Cos,
    Ln,
    Log,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Not,
    And,
    Or,
    Xor,
    Shift,
    Jump(usize),
    Skip(usize),
}
use Op::*;
impl Op {
    fn unary(self) -> bool {
        matches!(
            self,
            Abs | Neg | Trunc | Round | Ceil | Floor | Sqrt | Ln | Log | Sin | Cos | Not
        )
    }
}
/// Sustituye un resultado que no es finito por el más parecido que lo es.
#[inline(always)]
fn bounded(v: f64) -> f64 {
    if v.is_finite() {
        v
    } else if v.is_nan() {
        0.
    } else {
        f64::from(f32::MAX).copysign(v)
    }
}
fn invalid() -> Error {
    Error::Pdf("pila de función")
}
/// Resultado de una operación aritmética o lógica. Las que tienen un solo
/// operando usan `b`, el último de la pila.
#[inline(always)]
fn value(op: Op, a: f64, b: f64) -> f64 {
    let yes = |v: bool| if v { -1. } else { 0. };
    match op {
        Neg => -b,
        Abs => b.abs(),
        Trunc => b.trunc(),
        Round => b.floor() + f64::from(b - b.floor() >= 0.5),
        Ceil => b.ceil(),
        Floor => b.floor(),
        Sqrt => b.sqrt(),
        Log => b.log10(),
        Ln => b.ln(),
        Sin => b.to_radians().sin(),
        Cos => b.to_radians().cos(),
        Not => !(b as i32) as f64,
        Add => a + b,
        Sub => a - b,
        Mul => a * b,
        Div => a / b,
        IDiv => (a / b).trunc(),
        Mod => a % b,
        Exp => a.powf(b),
        Atan => a.atan2(b).to_degrees().rem_euclid(360.),
        Lt => yes(a < b),
        Le => yes(a <= b),
        Gt => yes(a > b),
        Ge => yes(a >= b),
        Eq => yes(a == b),
        Ne => yes(a != b),
        And => ((a as i32) & (b as i32)) as f64,
        Or => ((a as i32) | (b as i32)) as f64,
        Xor => ((a as i32) ^ (b as i32)) as f64,
        Shift => {
            let count = b.abs().min(32.) as u32;
            let bits = a as i32 as u32;
            let shifted = if b < 0. {
                bits.checked_shr(count)
            } else {
                bits.checked_shl(count)
            };
            f64::from(shifted.unwrap_or(0) as i32)
        }
        Number(_) | Pop | Dup | Swap | Index | Copy | Roll | Jump(_) | Skip(_) => f64::NAN,
    }
}
/// Operaciones que se conservan y cuántas se han descartado antes de ellas. Los
/// saltos y las posiciones de reanudación cuentan también las descartadas. Al
/// final, si se toleran los resultados que no son finitos.
pub(super) struct Program(Vec<Op>, usize, bool);
fn word(w: &[u8]) -> Result<Op> {
    Ok(match w {
        b"neg" => Neg,
        b"abs" => Abs,
        b"add" => Add,
        b"sub" => Sub,
        b"mul" => Mul,
        b"div" => Div,
        b"idiv" => IDiv,
        b"mod" => Mod,
        b"atan" => Atan,
        b"exp" => Exp,
        b"dup" => Dup,
        b"exch" => Swap,
        b"pop" => Pop,
        b"roll" => Roll,
        b"index" => Index,
        b"copy" => Copy,
        b"floor" => Floor,
        b"ceiling" => Ceil,
        b"round" => Round,
        b"truncate" | b"cvi" => Trunc,
        b"sin" => Sin,
        b"cos" => Cos,
        b"sqrt" => Sqrt,
        b"ln" => Ln,
        b"log" => Log,
        b"lt" => Lt,
        b"le" => Le,
        b"gt" => Gt,
        b"ge" => Ge,
        b"eq" => Eq,
        b"ne" => Ne,
        b"not" => Not,
        b"and" => And,
        b"or" => Or,
        b"xor" => Xor,
        b"bitshift" => Shift,
        b"true" => Number(-1.),
        b"false" => Number(0.),
        _ => Number(
            std::str::from_utf8(w)
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or(Error::Pdf("operador de función"))?,
        ),
    })
}
/// Tramos ya leídos. Al desenrollar un bucle, los mismos se repiten miles de
/// veces y basta con copiar sus operaciones.
struct Known<'a> {
    source: &'a [u8],
    /// Texto, hasta un `if` incluido, y dónde empiezan y acaban sus operaciones.
    parts: Vec<(&'a [u8], usize, usize)>,
}
impl<'a> Known<'a> {
    const PARTS: usize = 16;
    const LONGEST: usize = 4096;
    fn learn(&mut self, text: std::ops::Range<usize>, from: usize, to: usize) {
        if self.parts.len() < Self::PARTS && text.len() <= Self::LONGEST {
            self.parts.push((&self.source[text], from, to));
        }
    }
    /// Copia el tramo que empieza en esta posición, si ya se conoce.
    fn repeat(&self, c: &mut Cursor, out: &mut Vec<Op>) -> bool {
        let rest = &self.source[c.pos..];
        let same = |part: &&(&[u8], usize, usize)| {
            rest.strip_prefix(part.0).is_some_and(|next| {
                let end = |b: &u8| b.is_ascii_whitespace() || b"{}%".contains(b);
                next.first().is_none_or(end)
            })
        };
        let Some(&(text, from, to)) = self.parts.iter().find(same) else {
            return false;
        };
        // Los saltos no salen del tramo.
        let shift = out.len() - from;
        for i in from..to {
            out.push(match out[i] {
                Jump(to) => Jump(to + shift),
                Skip(to) => Skip(to + shift),
                op => op,
            });
        }
        c.pos += text.len();
        true
    }
}
/// Lee un grupo desde su llave.
fn group(c: &mut Cursor, depth: usize, known: &mut Known, out: &mut Vec<Op>) -> Result<()> {
    if depth > 32 {
        return Err(Error::Limit("función anidada"));
    }
    if !c.rest().starts_with(b"{") {
        return Err(Error::Pdf("función"));
    }
    c.pos += 1;
    parse(c, depth, known, out)?;
    if c.rest().is_empty() {
        return Err(centollo_syntax::Error::Incomplete.into());
    }
    c.pos += 1;
    Ok(())
}
/// Lee operaciones hasta la llave que las cierra o hasta el final del texto.
fn parse(c: &mut Cursor, depth: usize, known: &mut Known, out: &mut Vec<Op>) -> Result<()> {
    let mut part = (c.pos, out.len());
    loop {
        if depth == 0 && part.0 == c.pos {
            while out.len() < LONGEST && known.repeat(c, out) {}
            part = (c.pos, out.len());
        }
        c.skip();
        if out.len() >= LONGEST {
            return Err(Error::Limit("programa de función"));
        }
        match c.rest().first() {
            Some(b'}') | None => return Ok(()),
            Some(b'{') => {
                let start = out.len();
                out.push(Skip(0));
                group(c, depth + 1, known, out)?;
                c.skip();
                if c.rest().starts_with(b"{") {
                    let second = out.len();
                    out[start] = Skip(second + 1);
                    out.push(Jump(0));
                    group(c, depth + 1, known, out)?;
                    out[second] = Jump(out.len());
                    c.expect(b"ifelse")?
                } else {
                    out[start] = Skip(out.len());
                    c.expect(b"if")?
                }
                if depth == 0 {
                    known.learn(part.0..c.pos, part.1, out.len());
                    part = (c.pos, out.len());
                }
            }
            _ => {
                let token = c.word()?;
                if token != b"cvr" {
                    out.push(word(token)?)
                }
            }
        }
    }
}
impl Program {
    /// Lee un programa, si es largo entre varios hilos.
    pub fn read(bytes: &[u8], workers: usize) -> Result<Self> {
        match pieces::read(bytes, workers) {
            Some(ops) => Ok(Self(ops, 0, false)),
            None => Self::parse(bytes),
        }
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(bytes);
        c.skip();
        let mut ops = vec![];
        let mut known = Known {
            source: bytes,
            parts: vec![],
        };
        group(&mut c, 0, &mut known, &mut ops)?;
        c.skip();
        if !c.rest().is_empty() {
            return Err(Error::Pdf("final de función"));
        }
        Ok(Self(ops, 0, false))
    }
    /// Para mostrar, un resultado sin límite queda en el mayor valor y uno
    /// indefinido en cero, y `Range` los recorta como a los demás.
    pub fn tolerate(&mut self) {
        self.2 = true
    }
    pub fn len(&self) -> usize {
        self.1 + self.0.len()
    }
    pub fn bytes(&self) -> usize {
        self.0.capacity() * size_of::<Op>()
    }
    /// Descarta las operaciones anteriores a una posición. Después solo se puede
    /// reanudar a partir de ella.
    pub fn discard(&mut self, end: usize) {
        self.0 = self.0.split_off(end.saturating_sub(self.1));
        self.1 = end
    }
    pub fn run(&self, args: &[f64], out: &mut [f64]) -> Result<()> {
        self.resume(0, args, out)
    }
    fn resume(&self, pc: usize, args: &[f64], out: &mut [f64]) -> Result<()> {
        let at = |pc: usize| pc.checked_sub(self.1).ok_or_else(invalid);
        let mut pc = at(pc)?;
        let mut s = [0.; STACK];
        let mut n = args.len();
        if n > STACK {
            return Err(invalid());
        }
        s[..n].copy_from_slice(args);

        while pc < self.0.len() {
            let op = self.0[pc];
            pc += 1;
            let arity = match op {
                Number(_) | Jump(_) => 0,
                Pop | Dup | Index | Copy | Skip(_) => 1,
                _ if op.unary() => 1,
                _ => 2,
            };
            if n < arity {
                return Err(invalid());
            }
            let b = s[n.saturating_sub(1)];
            let a = s[n.saturating_sub(2)];
            let v = match op {
                Number(v) => v,
                Jump(to) => {
                    pc = at(to)?;
                    continue;
                }
                Skip(to) => {
                    if b == 0. {
                        pc = at(to)?
                    }
                    n -= 1;
                    continue;
                }
                Pop => {
                    n -= 1;
                    continue;
                }
                Swap => {
                    s.swap(n - 1, n - 2);
                    continue;
                }
                Dup => {
                    if n >= STACK {
                        return Err(invalid());
                    }
                    s[n] = b;
                    n += 1;
                    continue;
                }
                Copy | Index | Roll => {
                    let k = if op == Roll { a } else { b };
                    n -= arity;
                    if k < 0. || k.fract() != 0. || k > n as f64 {
                        return Err(invalid());
                    }
                    let k = k as usize;
                    if op == Copy {
                        if n + k > STACK {
                            return Err(invalid());
                        }
                        s.copy_within(n - k..n, n);
                        n += k;
                    } else if op == Roll {
                        if k != 0 {
                            s[n - k..n].rotate_right((b as i64).rem_euclid(k as i64) as usize)
                        }
                    } else {
                        if k >= n {
                            return Err(invalid());
                        }
                        s[n] = s[n - 1 - k];
                        n += 1
                    }
                    continue;
                }
                _ => value(op, a, b),
            };
            let v = if self.2 { bounded(v) } else { v };
            n -= arity;
            if n == STACK || !v.is_finite() {
                return Err(invalid());
            }
            s[n] = v;
            n += 1;
        }
        if n != out.len() {
            return Err(invalid());
        }
        out.copy_from_slice(&s[..n]);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested() {
        let f = Program::parse(b"{ dup 0 gt { dup mul } { pop 4 } ifelse 1 add }").unwrap();
        for (x, y) in [(2., 5.), (-5., 5.), (4., 17.)] {
            let mut v = [0.];
            f.run(&[x], &mut v).unwrap();
            assert_eq!(v, [y])
        }
    }

    #[test]
    fn a_reduced_program_resumes_and_never_restarts() {
        let source = b"{ 1 add 2 mul dup 9 gt { 1 sub } { dup 4 gt { 5 add } if } ifelse 3 mul }";
        let whole = Program::parse(source).unwrap();
        // Tras `1 add 2 mul`.
        let end = 4;
        let mut rest = Program::parse(source).unwrap();
        rest.discard(end);
        assert_eq!(rest.len(), whole.len());
        assert!(rest.bytes() < whole.bytes());
        for x in [-3., 0., 1., 1.5, 7.] {
            let (mut a, mut b) = ([0.], [0.]);
            whole.run(&[x], &mut a).unwrap();
            rest.resume(end, &[(x + 1.) * 2.], &mut b).unwrap();
            assert_eq!(a, b);
            assert!(rest.run(&[x], &mut b).is_err());
            assert!(rest.resume(end - 1, &[x, 1.], &mut b).is_err());
        }
        // Descartar dos veces cuenta desde el principio original.
        rest.discard(whole.len() - 2);
        let mut out = [0.];
        rest.resume(whole.len() - 2, &[7.], &mut out).unwrap();
        assert_eq!(out, [21.]);
    }
    #[test]
    fn shifts_and_rounding_follow_postscript() {
        for (code, expected) in [
            ("7 3 bitshift", 56.),
            ("142 -3 bitshift", 17.),
            ("1 40 bitshift", 0.),
            ("5 0 bitshift", 5.),
            ("6.5 round", 7.),
            ("-6.5 round", -6.),
            ("-6.6 round", -7.),
        ] {
            let f = Program::parse(format!("{{ pop {code} }}").as_bytes()).unwrap();
            let mut v = [0.];
            f.run(&[0.], &mut v).unwrap();
            assert_eq!(v, [expected], "{code}");
        }
    }
}
