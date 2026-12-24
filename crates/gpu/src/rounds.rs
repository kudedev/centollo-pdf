//! Operación de los lotes: dos registros enteros que se actualizan por turnos.
//!
//! En las rondas pares `a ← (b·k + a + c) mod m` y en las impares
//! `b ← (a·k + b + c) mod m`. El factor `k` es una constante o el propio
//! registro, es decir, un cuadrado. Todos los intermedios caben en 24 bits.
use std::sync::atomic::{AtomicU64, Ordering};

/// Módulos admitidos. El mayor mantiene `m² + 2m` por debajo de 2²⁴.
pub const MODULUS: std::ops::RangeInclusive<u32> = 16..=4095;
/// Rondas de una operación. Sus constantes ocupan cuatro bytes cada una.
pub const MAX_ROUNDS: usize = 1 << 20;
/// Muestras de un lote. Sus estados ocupan cuatro bytes cada uno.
pub const MAX_SAMPLES: usize = 1 << 20;
/// Marca de un factor que es el propio registro.
const SQUARE: u32 = 0xffff;

/// Factor y sumando de una ronda. Sin factor, el registro se eleva al cuadrado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Term {
    pub scale: Option<u32>,
    pub offset: u32,
}

/// Motivo por el que unos datos no forman una operación válida.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid(pub &'static str);
impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "lote no válido ({})", self.0)
    }
}
impl std::error::Error for Invalid {}

/// Junta los dos registros de una muestra en un entero.
pub fn pack(a: u32, b: u32) -> u32 {
    debug_assert!(a <= *MODULUS.end() && b <= *MODULUS.end());
    a | b << 16
}
pub fn unpack(state: u32) -> [u32; 2] {
    [state & 0xffff, state >> 16]
}

/// Constantes de una función, comunes a todos los lotes de un dibujo.
#[derive(Debug)]
pub struct Rounds {
    id: u64,
    modulus: u32,
    terms: Vec<u32>,
}
impl Rounds {
    pub fn new(modulus: u32, terms: impl IntoIterator<Item = Term>) -> Result<Self, Invalid> {
        if !MODULUS.contains(&modulus) {
            return Err(Invalid("módulo"));
        }
        let pack = |t: Term| {
            // El sumando ya reducido no cambia el resto y cabe en 16 bits.
            let scale = match t.scale {
                None => SQUARE,
                Some(k) if k <= modulus => k,
                Some(_) => return Err(Invalid("factor")),
            };
            Ok(scale << 16 | (t.offset % modulus))
        };
        let terms = terms.into_iter().map(pack).collect::<Result<Vec<_>, _>>()?;
        Self::from_packed(modulus, terms)
    }

    /// Reconstruye las constantes recibidas de otro proceso.
    pub(crate) fn from_packed(modulus: u32, terms: Vec<u32>) -> Result<Self, Invalid> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if !MODULUS.contains(&modulus) {
            return Err(Invalid("módulo"));
        }
        if terms.is_empty() || !terms.len().is_multiple_of(2) || terms.len() > MAX_ROUNDS {
            return Err(Invalid("rondas"));
        }
        let fits = |t: &u32| {
            let scale = t >> 16;
            (scale == SQUARE || scale <= modulus) && t & 0xffff < modulus
        };
        if !terms.iter().all(fits) {
            return Err(Invalid("constantes"));
        }
        Ok(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            modulus,
            terms,
        })
    }

    /// Identidad dentro del proceso, para reutilizar las constantes ya subidas.
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn modulus(&self) -> u32 {
        self.modulus
    }
    /// Constantes empaquetadas, con el factor en los 16 bits altos.
    pub fn terms(&self) -> &[u32] {
        &self.terms
    }
    pub fn len(&self) -> usize {
        self.terms.len()
    }
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Los registros de entrada pueden valer el módulo, que es el extremo del
    /// dominio. Los de salida siempre son menores.
    pub fn accepts(&self, states: &[u32]) -> bool {
        states
            .iter()
            .all(|&s| unpack(s).iter().all(|&v| v <= self.modulus))
    }
    pub fn returns(&self, states: &[u32]) -> bool {
        states
            .iter()
            .all(|&s| unpack(s).iter().all(|&v| v < self.modulus))
    }

    /// Resultado de referencia, calculado muestra a muestra en la CPU.
    pub fn evaluate(&self, state: u32) -> u32 {
        let next = |x: u32, y: u32, term: u32| {
            let scale = term >> 16;
            let factor = if scale == SQUARE { y } else { scale };
            (factor * y + (term & 0xffff) + x) % self.modulus
        };
        let [mut a, mut b] = unpack(state);
        for pair in self.terms.as_chunks::<2>().0 {
            a = next(a, b, pair[0]);
            b = next(b, a, pair[1]);
        }
        pack(a, b)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Rondas variadas con cuadrados, factores y los valores de los extremos.
    pub(crate) fn sample(modulus: u32, count: usize) -> Rounds {
        let terms = (0..count as u32).map(|i| Term {
            scale: match i % 5 {
                0 | 3 => None,
                1 => Some(i * 97 % (modulus + 1)),
                2 => Some(modulus),
                _ => Some(0),
            },
            offset: match i % 7 {
                0 => modulus - 1,
                1 => 0,
                _ => i * 919,
            },
        });
        Rounds::new(modulus, terms).unwrap()
    }

    #[test]
    fn terms_are_checked_before_they_are_packed() {
        let term = |scale, offset| [Term { scale, offset }; 2];
        assert_eq!(Rounds::new(15, term(None, 0)).unwrap_err().0, "módulo");
        assert_eq!(Rounds::new(4096, term(None, 0)).unwrap_err().0, "módulo");
        assert_eq!(Rounds::new(97, term(Some(98), 0)).unwrap_err().0, "factor");
        // La marca de cuadrado no se confunde con un factor.
        assert_eq!(
            Rounds::new(97, term(Some(SQUARE), 0)).unwrap_err().0,
            "factor"
        );
        assert_eq!(Rounds::new(97, []).unwrap_err().0, "rondas");
        assert_eq!(
            Rounds::new(97, vec![term(None, 0)[0]; 3]).unwrap_err().0,
            "rondas"
        );
        assert!(Rounds::new(97, vec![term(None, 0)[0]; MAX_ROUNDS + 2]).is_err());
        let r = Rounds::new(97, term(Some(97), u32::MAX)).unwrap();
        assert_eq!(r.terms(), [(97 << 16) | (u32::MAX % 97); 2]);
        assert!(Rounds::from_packed(97, vec![97; 2]).is_err());
        assert!(Rounds::from_packed(97, vec![98 << 16; 2]).is_err());
        assert_ne!(r.id(), sample(97, 2).id());
    }

    #[test]
    fn evaluation_follows_the_definition() {
        for modulus in [16, 17, 997, 3793, 4095] {
            let r = sample(modulus, 64);
            for (a, b) in [(0, 0), (modulus, modulus), (1, modulus - 1), (modulus, 0)] {
                let (mut x, mut y) = (a as u64, b as u64);
                for (i, t) in r.terms().iter().enumerate() {
                    let (u, v) = if i % 2 == 0 { (x, y) } else { (y, x) };
                    let k = if t >> 16 == SQUARE {
                        v
                    } else {
                        (t >> 16) as u64
                    };
                    let n = (k * v + u + (t & 0xffff) as u64) % modulus as u64;
                    if i % 2 == 0 { x = n } else { y = n }
                }
                let out = r.evaluate(pack(a, b));
                assert_eq!(unpack(out), [x as u32, y as u32]);
                assert!(r.returns(&[out]) && r.accepts(&[pack(a, b)]));
            }
            assert!(!r.accepts(&[modulus + 1]) && !r.returns(&[modulus << 16]));
        }
    }
}
