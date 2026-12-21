//! Funciones de calculadora PDF. Programa cerrado sin llamadas al sistema.
pub(super) mod lanes;
pub(super) mod repeat;
use super::{Error, Result};
use centollo_syntax::Cursor;
const STACK: usize = 96;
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
    Jump(usize),
    Skip(usize),
}
use Op::*;
pub(super) struct Program(Vec<Op>);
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
        b"true" => Number(-1.),
        b"false" => Number(0.),
        _ => Number(
            std::str::from_utf8(w)
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or(Error::Unsupported("operador de función"))?,
        ),
    })
}
fn parse(c: &mut Cursor, depth: usize, out: &mut Vec<Op>) -> Result<()> {
    if depth > 32 {
        return Err(Error::Limit("función anidada"));
    }
    if !c.rest().starts_with(b"{") {
        return Err(Error::Pdf("función"));
    }
    c.pos += 1;
    loop {
        c.skip();
        if out.len() >= 2_000_000 {
            return Err(Error::Limit("programa de función"));
        }
        match c.rest().first() {
            Some(b'}') => {
                c.pos += 1;
                return Ok(());
            }
            Some(b'{') => {
                let start = out.len();
                out.push(Skip(0));
                parse(c, depth + 1, out)?;
                c.skip();
                if c.rest().starts_with(b"{") {
                    let second = out.len();
                    out[start] = Skip(second + 1);
                    out.push(Jump(0));
                    parse(c, depth + 1, out)?;
                    out[second] = Jump(out.len());
                    c.expect(b"ifelse")?
                } else {
                    out[start] = Skip(out.len());
                    c.expect(b"if")?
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
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(bytes);
        c.skip();
        let mut ops = vec![];
        parse(&mut c, 0, &mut ops)?;
        c.skip();
        if !c.rest().is_empty() {
            return Err(Error::Pdf("final de función"));
        }
        Ok(Self(ops))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn run(&self, args: &[f64], out: &mut [f64]) -> Result<()> {
        self.resume(0, args, out)
    }
    fn resume(&self, mut pc: usize, args: &[f64], out: &mut [f64]) -> Result<()> {
        let error = || Error::Pdf("pila de función");
        let mut s = [0.; STACK];
        let mut n = args.len();
        if n > STACK {
            return Err(error());
        }
        s[..n].copy_from_slice(args);

        while pc < self.0.len() {
            let op = self.0[pc];
            pc += 1;
            let unary = matches!(
                op,
                Abs | Neg | Trunc | Round | Ceil | Floor | Sqrt | Ln | Log | Sin | Cos | Not
            );
            let arity = match op {
                Number(_) | Jump(_) => 0,
                Pop | Dup | Index | Copy | Skip(_) => 1,
                _ if unary => 1,
                _ => 2,
            };
            if n < arity {
                return Err(error());
            }
            let b = s[n.saturating_sub(1)];
            let a = s[n.saturating_sub(2)];
            let yes = |v: bool| if v { -1. } else { 0. };
            let v = match op {
                Number(v) => v,
                Jump(to) => {
                    pc = to;
                    continue;
                }
                Skip(to) => {
                    if b == 0. {
                        pc = to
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
                        return Err(error());
                    }
                    s[n] = b;
                    n += 1;
                    continue;
                }
                Copy | Index | Roll => {
                    let k = if op == Roll { a } else { b };
                    n -= arity;
                    if k < 0. || k.fract() != 0. || k > n as f64 {
                        return Err(error());
                    }
                    let k = k as usize;
                    if op == Copy {
                        if n + k > STACK {
                            return Err(error());
                        }
                        s.copy_within(n - k..n, n);
                        n += k;
                    } else if op == Roll {
                        if k != 0 {
                            s[n - k..n].rotate_right((b as i64).rem_euclid(k as i64) as usize)
                        }
                    } else {
                        if k >= n {
                            return Err(error());
                        }
                        s[n] = s[n - 1 - k];
                        n += 1
                    }
                    continue;
                }
                Neg => -b,
                Abs => b.abs(),
                Trunc => b.trunc(),
                Round => b.round(),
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
            };
            n -= arity;
            if n == STACK || !v.is_finite() {
                return Err(error());
            }
            s[n] = v;
            n += 1;
        }
        if n != out.len() {
            return Err(error());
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
}
