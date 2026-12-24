//! Órbitas que ya no pueden escapar.
//!
//! Cuando del resultado solo se lee el contador, basta con saber cuántos pasos
//! da una órbita, no dónde acaba. Si una bola alrededor del estado vuelve a
//! caber en sí misma tras unos pasos, la órbita se queda ahí para siempre y los
//! da todos. Las condiciones intercaladas entre los pasos se comprueban para
//! toda la bola, con el valor en el centro y una cota de cuánto puede variar.
use super::Op::*;
#[cfg(feature = "simd")]
use super::traps::Phase;
use super::{Block, Eval, Quadratic, Row, Step};

/// Último periodo que se busca.
pub(super) const PERIOD: usize = 1024;
/// Distancia con la que empieza a buscarse una contracción.
pub(super) const NEAR: f64 = 1. / 64.;
/// Cota holgada del redondeo de un paso con las magnitudes admitidas.
pub(super) const ROUNDING: f64 = 1e-13;

/// Registros y temporales de una condición.
const VALUES: usize = 24;
/// Valor en el centro de la bola y cuánto puede variar dentro.
type Bounded = (f64, f64);

/// Programa que solo avanza un mapa cuadrático y cuenta sus pasos.
pub(super) struct Watch {
    pub map: Quadratic,
    /// Pasos que pueden interrumpirlo.
    guards: Vec<Step>,
    /// Pasos del mapa desde el principio de cada bloque hasta el final.
    left: Vec<usize>,
    counter: usize,
    delta: f64,
}
impl Watch {
    /// `initial` son los registros que no dependen de las entradas.
    pub(super) fn compile(
        blocks: &[Block],
        source: usize,
        inputs: usize,
        initial: &[f64],
    ) -> Option<Self> {
        let n = inputs + initial.len();
        let mut map: Option<&Quadratic> = None;
        let mut guards: Vec<Step> = vec![];
        let mut left = vec![];
        let mut total = 0usize;
        for block in blocks.iter().rev() {
            for step in &block.steps {
                if let Some(q) = &step.quadratic {
                    if map.is_some_and(|map| map != q) {
                        return None;
                    }
                    map = Some(q);
                    total = total.checked_add(block.times)?;
                } else if !guards.contains(step) {
                    guards.push(step.clone());
                }
            }
            left.push(total);
        }
        left.reverse();
        let map = map?.clone();
        let (counter, delta) = map.counter?;
        let start = *initial.get(counter.checked_sub(inputs)?)?;
        let fixed = |k: usize| k != map.x && k != map.y && k != counter;
        // Con la cota de la contracción las magnitudes son moderadas, y todos
        // los valores del contador son enteros exactos.
        let sound = counter == source
            && fixed(map.tx)
            && fixed(map.ty)
            && map.bound > 0.
            && map.bound <= 16.
            && map.factor.abs() <= 8.
            && start.fract() == 0.
            && start.abs() + delta.abs() * total as f64 <= (1u64 << 52) as f64
            && guards.len() <= 4
            && guards.iter().all(|step| step.watchable(n, counter));
        sound.then_some(Self {
            map,
            guards,
            left,
            counter,
            delta,
        })
    }
    /// Deja en el contador todos los pasos que faltan. Las condiciones que ya
    /// se cumplieron pudieron cambiarlo, así que se cuenta desde su valor.
    pub(super) fn close(&self, r: &mut Row, block: usize, done: usize) {
        r[self.counter] += (self.left[block] - done) as f64 * self.delta;
    }
    /// Los registros que cambian de una muestra a otra son los del mapa.
    #[cfg(feature = "simd")]
    pub(super) fn shares(&self, inputs: usize) -> bool {
        let map = &self.map;
        let own = [map.x, map.y, map.tx, map.ty];
        self.guards.is_empty() || (0..inputs).all(|k| own.contains(&k))
    }
    /// Si la órbita se queda para siempre donde está. Una condición pudo cambiar
    /// cualquier registro, así que los demás deben ser los que se prepararon.
    pub(super) fn closed(&self, state: &Watching, r: &Row, longest: usize) -> bool {
        let map = &self.map;
        let own = |k: usize| [map.x, map.y, map.tx, map.ty, self.counter].contains(&k);
        let known = |k: usize| own(k) || state.base[k].0.to_bits() == r[k].to_bits();
        (0..state.n).all(known)
            && state.closed([r[map.x], r[map.y]], [r[map.tx], r[map.ty]], longest)
    }
    /// Prepara la prueba para los demás registros de una muestra.
    pub(super) fn with(&self, r: &Row, n: usize) -> Watching<'_> {
        let mut base = [(0., 0.); VALUES];
        for (value, &v) in base[..n].iter_mut().zip(r) {
            value.0 = v;
        }
        Watching {
            watch: self,
            base,
            n,
        }
    }
}
/// Prueba con los registros que no son del mapa ya colocados.
pub(super) struct Watching<'a> {
    watch: &'a Watch,
    base: [Bounded; VALUES],
    n: usize,
}
impl Watching<'_> {
    /// Busca un periodo desde un estado y demuestra que se queda en él.
    pub(super) fn closed(&self, from: [f64; 2], shift: [f64; 2], longest: usize) -> bool {
        let map = &self.watch.map;
        if shift.iter().any(|v| v.is_nan() || v.abs() > 16.) {
            return false;
        }
        let slope = map.slope();
        let limit = map.limit();
        let ([mut x, mut y], mut scale) = (from, 1.);
        let mut tries = 0;
        for period in 1..=longest.min(PERIOD) {
            let (xx, yy) = (x * x, y * y);
            let norm = xx + yy;
            if norm.is_nan() || norm > limit {
                return false;
            }
            // Cuánto separa el mapa dos puntos cercanos, al cuadrado.
            scale = (scale * norm * slope * slope).max(1e-60);
            let (a, b) = map.terms(x, y, xx - yy);
            (x, y) = (shift[0] + a, shift[1] + b);
            let gap = (x - from[0]).abs().max((y - from[1]).abs());
            if gap <= NEAR && scale < 0.99 {
                if self.trapped(from, shift, [x, y], period) {
                    return true;
                }
                tries += 1;
                if tries == 3 {
                    return false;
                }
            }
        }
        false
    }

    /// Demuestra que la órbita que llega a `to` en un periodo no puede escapar.
    /// El jacobiano del mapa tiene filas ortogonales de normas 2|z| y |k||z|, y
    /// el valor absoluto no separa puntos, así que una bola de radio r centrada
    /// en z pasa a otra de radio max(2, |k|)(|z| + r)r como mucho. Si tras un
    /// periodo la bola cabe en sí misma, ningún estado posterior sale de ese
    /// recorrido.
    fn trapped(&self, from: [f64; 2], shift: [f64; 2], to: [f64; 2], period: usize) -> bool {
        let map = &self.watch.map;
        let gap = (to[0] - from[0]).hypot(to[1] - from[1]);
        let radii = [4., 32., 256., 2048.].map(|k| k * gap.max(1e-9));
        let mut spread = radii;
        map.walk(from, shift, period, &mut spread, |_, _| true);
        // La menor bola que vale es la que menos condiciones alcanza.
        let mut ends = spread.iter().zip(radii);
        let Some((_, radius)) = ends.find(|(end, r)| *end + gap <= *r) else {
            return false;
        };
        let guards = &self.watch.guards;
        if guards.is_empty() {
            return true;
        }
        let mut values = self.base;
        values[map.tx].0 = shift[0];
        values[map.ty].0 = shift[1];
        map.walk(from, shift, period, &mut [radius], |at, [radius]| {
            values[map.x] = (at[0], *radius);
            values[map.y] = (at[1], *radius);
            guards.iter().all(|step| step.quiet(&mut values, self.n))
        })
    }
}
/// Centro y radio de una zona del plano.
#[cfg(feature = "simd")]
pub(super) type Ball = ([f64; 2], f64);
/// Lo que les pasa a todas las órbitas de una zona.
#[cfg(feature = "simd")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fate {
    /// No escapan nunca.
    Closed,
    /// Dan exactamente estos pasos.
    Stops(usize),
}
#[cfg(feature = "simd")]
impl Watching<'_> {
    /// Destino común de las órbitas que salen de `from` con una traslación de
    /// `shift`, si la cota de un solo recorrido basta para demostrarlo.
    pub(super) fn fate(&self, phases: &[Phase], from: Ball, shift: Ball) -> Option<Fate> {
        /// Con un radio mayor ya no se va a demostrar nada.
        const WIDEST: f64 = 0.25;
        /// Estados que se guardan desde la referencia.
        const TRAIL: usize = 64;
        let map = &self.watch.map;
        let (slope, edge) = (map.slope() * (1. + 1e-9), map.bound.sqrt());
        let ([tx, ty], drift) = shift;
        if [tx, ty].iter().any(|v| v.is_nan() || v.abs() > 16.) {
            return None;
        }
        let mut values = self.base;
        values[map.tx] = (tx, drift);
        values[map.ty] = (ty, drift);
        let ([mut x, mut y], mut radius) = from;
        let mut trail = [([0.; 2], f64::NAN); TRAIL];
        let (mut anchored, mut step) = (0, 0);
        for phase in phases {
            while step < phase.end {
                if step == 0 || step >= 8 && step.is_power_of_two() {
                    // Un radio algo mayor también vale, y permite que la bola
                    // vuelva a caber en él aunque se acerque desde abajo.
                    anchored = step;
                    radius = 2. * radius + 1e-9;
                }
                let place = step - anchored;
                if let Some(slot) = trail.get_mut(place) {
                    *slot = ([x, y], radius);
                    let ([ax, ay], reach) = trail[0];
                    if place > 0
                        && (x - ax).hypot(y - ay) + radius <= reach
                        && self.calm(&mut values, &trail[..place])
                    {
                        return Some(Fate::Closed);
                    }
                }
                let (xx, yy) = (x * x, y * y);
                let size = (xx + yy).sqrt();
                if size - radius > edge + 1e-9 {
                    return Some(Fate::Stops(step));
                }
                if size + radius >= edge - 1e-9 || radius > WIDEST {
                    return None;
                }
                radius = slope * (size + radius / 2.) * radius + drift + ROUNDING;
                let (a, b) = map.terms(x, y, xx - yy);
                (x, y) = (tx + a, ty + b);
                step += 1;
                for trap in &phase.traps {
                    values[map.x] = (x, radius);
                    values[map.y] = (y, radius);
                    if trap.step().decide(&mut values, self.n)? {
                        return Some(Fate::Stops(step));
                    }
                }
            }
        }
        Some(Fate::Stops(step))
    }
    /// Ninguna condición del programa se cumple en un recorrido.
    fn calm(&self, values: &mut [Bounded; VALUES], trail: &[Ball]) -> bool {
        let map = &self.watch.map;
        trail.iter().all(|&([x, y], radius)| {
            values[map.x] = (x, radius);
            values[map.y] = (y, radius);
            let mut guards = self.watch.guards.iter();
            guards.all(|step| step.quiet(values, self.n))
        })
    }
}
impl Quadratic {
    pub(super) fn slope(&self) -> f64 {
        self.factor.abs().max(2.)
    }
    /// Recorre un periodo con el radio de cada bola. Se detiene si `visit` falla.
    fn walk<const N: usize>(
        &self,
        [mut x, mut y]: [f64; 2],
        shift: [f64; 2],
        period: usize,
        spread: &mut [f64; N],
        mut visit: impl FnMut([f64; 2], &[f64; N]) -> bool,
    ) -> bool {
        let slope = self.slope() * (1. + 1e-9);
        let room = self.bound.sqrt() - 1e-9;
        for _ in 0..period {
            if !visit([x, y], spread) {
                return false;
            }
            let (xx, yy) = (x * x, y * y);
            let size = (xx + yy).sqrt();
            for r in spread.iter_mut() {
                // Fuera del umbral la cota deja de servir para siempre.
                let reach = size + *r;
                *r = if reach < room {
                    slope * reach * *r + ROUNDING
                } else {
                    f64::INFINITY
                };
            }
            let (a, b) = self.terms(x, y, xx - yy);
            (x, y) = (shift[0] + a, shift[1] + b);
        }
        true
    }
}
impl Step {
    /// Su condición se puede acotar y no mira el contador.
    fn watchable(&self, n: usize, counter: usize) -> bool {
        n + self.start <= VALUES
            && self.guard >= n
            && self.guard < n + self.start
            && self.code[..self.start].iter().all(|&Eval { op, a, b }| {
                let known = match op {
                    Number(v) => return v.is_finite(),
                    Add | Sub | Mul | Lt | Gt | Le | Ge => b != counter,
                    Sin | Cos | Neg | Abs => true,
                    _ => false,
                };
                known && a != counter
            })
    }
    /// La condición es falsa en toda una bola.
    fn quiet(&self, values: &mut [Bounded; VALUES], n: usize) -> bool {
        self.decide(values, n) == Some(false)
    }
    /// Si la condición se cumple, cuando sale igual en toda una bola.
    fn decide(&self, values: &mut [Bounded; VALUES], n: usize) -> Option<bool> {
        for (i, &Eval { op, a, b }) in self.code[..self.start].iter().enumerate() {
            let ((a, da), (b, db)) = (values[a], values[b]);
            // Una comparación solo sirve si sale igual en toda la bola.
            let less = |a: f64, b: f64| match (b - a).abs() > da + db {
                true => Some(if a < b { -1. } else { 0. }),
                false => None,
            };
            let exact = match op {
                Lt | Le => Some(less(a, b)),
                Gt | Ge => Some(less(b, a)),
                _ => None,
            };
            let (v, d) = match (exact, op) {
                (Some(Some(v)), _) => {
                    values[n + i] = (v, 0.);
                    continue;
                }
                (Some(None), _) => return None,
                (_, Number(v)) => (v, 0.),
                (_, Add) => (a + b, da + db),
                (_, Sub) => (a - b, da + db),
                (_, Mul) => (a * b, a.abs() * db + b.abs() * da + da * db),
                (_, Sin) => (a.to_radians().sin(), da.to_radians()),
                (_, Cos) => (a.to_radians().cos(), da.to_radians()),
                (_, Neg) => (-a, da),
                (_, Abs) => (a.abs(), da),
                _ => return None,
            };
            // El redondeo de los argumentos ya cuenta en `d` del siguiente.
            let d = d + 1e-12 * (v.abs() + 1.);
            if !v.is_finite() || !d.is_finite() {
                return None;
            }
            values[n + i] = (v, d);
        }
        let (value, spread) = values[self.guard];
        (spread == 0.).then_some(value != 0.)
    }
}
