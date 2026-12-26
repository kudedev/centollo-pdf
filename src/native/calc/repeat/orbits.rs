//! Iteración de un mapa cuadrático para muchas muestras a la vez.
//!
//! Cada paso depende del anterior, así que una muestra sola deja ociosa casi
//! toda la CPU. Aquí avanza un bloque entero con las mismas operaciones, y por
//! tanto los mismos bits, que `Quadratic::orbit`. Tras cada ronda se retiran
//! las que acaban, y las rondas se alargan: casi todas escapan en pocos pasos.
use super::traps::{MOST, Phase, Trap, Values, blank};
use super::watch::{NEAR, ROUNDING, Watching};
use super::{Error, Product, Quadratic, Result};
use fearless_simd::{Simd, f64x4, prelude::*};

/// Muestras de un bloque.
const BLOCK: usize = 1024;
/// Vectores que se intercalan para cubrir la latencia de cada paso.
const VECTORS: usize = 4;
const GROUP: usize = 4 * VECTORS;
/// Pasos entre dos revisiones de un grupo.
const STRIDE: usize = 16;
/// Pasos de las rondas anteriores a buscar ciclos.
const OPENING: [usize; 1] = [16];
/// Hasta aquí es fácil que escape alguna órbita de cada grupo.
const ROUGH: usize = 64;
/// Último periodo que se busca para todo un grupo a la vez.
const SHORT: usize = 32;

/// Muestra de la función: su número y sus entradas.
pub(super) type Sample = (usize, [f64; 2]);
/// De dónde salen las órbitas y adónde van, en cualquier orden.
pub(super) trait Samples {
    fn next(&mut self) -> Result<Option<(Sample, Orbit)>>;
    fn done(&mut self, sample: Sample, orbit: Orbit) -> Result<()>;
}
/// Órbita antes o después de iterar.
#[derive(Clone, Copy)]
pub(super) struct Orbit {
    pub at: [f64; 2],
    pub shift: [f64; 2],
    pub steps: usize,
    /// Da todos los pasos del programa: ya no puede escapar.
    pub closed: bool,
}

type Lanes = [f64; GROUP];
type Vectors<S> = [f64x4<S>; VECTORS];
// Funciones y no cierres, ni `map` o `from_fn`: el compilador puede sacar esos
// de aquí, y fuera del despachador se quedan sin las instrucciones anchas.
#[inline(always)]
fn read<S: Simd>(level: S, lanes: &Lanes) -> Vectors<S> {
    let mut vectors = [f64x4::splat(level, 0.); VECTORS];
    for (vector, lanes) in vectors.iter_mut().zip(lanes.as_chunks::<4>().0) {
        *vector = f64x4::from_slice(level, lanes);
    }
    vectors
}
#[inline(always)]
fn pairs<S: Simd>(level: S, x: &Lanes, y: &Lanes) -> [[f64x4<S>; 2]; VECTORS] {
    let (x, y) = (read(level, x), read(level, y));
    let mut pairs = [[x[0]; 2]; VECTORS];
    for v in 0..VECTORS {
        pairs[v] = [x[v], y[v]];
    }
    pairs
}
/// Órbitas que avanzan a la vez.
#[derive(Clone, Copy)]
struct Group {
    x: Lanes,
    y: Lanes,
    tx: Lanes,
    ty: Lanes,
    /// Estado de referencia para reconocer los ciclos.
    ax: Lanes,
    ay: Lanes,
    /// Producto de |z|² desde la referencia: mide cuánto se contrae.
    scale: Lanes,
    /// Distancia a la referencia con la que se mira si hay un ciclo.
    near: Lanes,
}
const IDLE: Group = Group {
    x: [0.; GROUP],
    y: [0.; GROUP],
    tx: [0.; GROUP],
    ty: [0.; GROUP],
    ax: [f64::NAN; GROUP],
    ay: [f64::NAN; GROUP],
    scale: [1.; GROUP],
    near: [0.; GROUP],
};
impl Group {
    /// Deja un carril en un punto fijo del que no vuelve a dar noticia.
    fn rest(&mut self, lane: usize) {
        self.load(lane, [0.; 2], [0.; 2]);
        self.ax[lane] = f64::NAN;
    }
    fn load(&mut self, lane: usize, at: [f64; 2], shift: [f64; 2]) {
        [self.x[lane], self.y[lane]] = at;
        [self.tx[lane], self.ty[lane]] = shift;
    }
    fn orbit(&self, lane: usize, steps: usize) -> Orbit {
        Orbit {
            at: [self.x[lane], self.y[lane]],
            shift: [self.tx[lane], self.ty[lane]],
            steps,
            closed: false,
        }
    }
    /// Toma el estado actual como referencia.
    fn anchor(&mut self, near: f64) {
        (self.ax, self.ay) = (self.x, self.y);
        self.scale = [1.; GROUP];
        self.near = [near; GROUP];
    }
}
/// Órbitas vivas de un bloque, contiguas desde la primera.
struct Block {
    groups: [Group; BLOCK / GROUP],
    samples: [Sample; BLOCK],
    count: usize,
}
impl Block {
    fn groups(&self) -> usize {
        self.count.div_ceil(GROUP)
    }
    /// Carriles ocupados de un grupo.
    fn lanes(&self, group: usize) -> u32 {
        let count = (self.count - group * GROUP).min(GROUP);
        ((1u64 << count) - 1) as u32
    }
    /// Junta las órbitas que siguen vivas.
    fn compact(&mut self, live: &[u32; BLOCK / GROUP]) {
        let mut count = 0;
        for (g, &live) in live[..self.groups()].iter().enumerate() {
            let mut left = live;
            while left != 0 {
                let lane = left.trailing_zeros() as usize;
                left &= left - 1;
                let from = g * GROUP + lane;
                if from != count {
                    let orbit = self.groups[g].orbit(lane, 0);
                    self.groups[count / GROUP].load(count % GROUP, orbit.at, orbit.shift);
                    self.samples[count] = self.samples[from];
                }
                count += 1;
            }
        }
        self.count = count;
        self.fill();
    }
    fn push(&mut self, sample: Sample, orbit: Orbit) {
        let i = self.count;
        self.groups[i / GROUP].load(i % GROUP, orbit.at, orbit.shift);
        self.samples[i] = sample;
        self.count += 1;
    }
    /// Deja en reposo el resto del último grupo.
    fn fill(&mut self) {
        for lane in self.count..self.count.next_multiple_of(GROUP) {
            self.groups[lane / GROUP].rest(lane % GROUP);
        }
    }
}

impl Quadratic {
    /// Itera todas las órbitas. Con `watch`, la que ya no puede escapar acaba
    /// antes y su posición final queda sin calcular. Solo puede haber trampas si
    /// de una órbita se leen los pasos.
    pub(super) fn orbits(
        &self,
        (phases, counted): (&[Phase], bool),
        watch: Option<Watching>,
        samples: &mut impl Samples,
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        let mut traps: Vec<&Trap> = Vec::new();
        for trap in phases.iter().flat_map(|phase| &phase.traps) {
            if !traps.iter().any(|known| known.same(trap)) {
                traps.push(trap);
            }
        }
        let run = Run {
            map: self,
            phases,
            counted: counted && watch.is_some() && traps.len() <= MOST,
            traps,
            near: if watch.is_some() { NEAR } else { 0. },
            watch,
        };
        fearless_simd::dispatch!(fearless_simd::Level::new(), level => {
            match (self.product, self.abs_difference) {
                (Product::Plain, false) => run.all::<_, 0, false>(level, samples, stop),
                (Product::Plain, true) => run.all::<_, 0, true>(level, samples, stop),
                (Product::AbsX, false) => run.all::<_, 1, false>(level, samples, stop),
                (Product::AbsX, true) => run.all::<_, 1, true>(level, samples, stop),
                (Product::AbsY, false) => run.all::<_, 2, false>(level, samples, stop),
                (Product::AbsY, true) => run.all::<_, 2, true>(level, samples, stop),
                (Product::Absolute, false) => run.all::<_, 3, false>(level, samples, stop),
                (Product::Absolute, true) => run.all::<_, 3, true>(level, samples, stop),
            }
        })
    }
}

/// Constantes de las condiciones del tramo actual y de todo el programa.
struct Nodes<S: Simd> {
    now: [Values<S, VECTORS>; MOST],
    all: [Values<S, VECTORS>; MOST],
}
struct Run<'a> {
    map: &'a Quadratic,
    phases: &'a [Phase],
    /// Solo se leen los pasos, y estas son todas las trampas.
    counted: bool,
    traps: Vec<&'a Trap>,
    watch: Option<Watching<'a>>,
    near: f64,
}
impl Run<'_> {
    // Sin optimización, incrustar las ocho variantes en el selector SIMD
    // suma sus variables locales en el mismo marco de pila.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn all<S: Simd, const PRODUCT: u8, const ABS: bool>(
        &self,
        level: S,
        samples: &mut impl Samples,
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        let (Some(first), Some(last)) = (self.phases.first(), self.phases.last()) else {
            return Ok(());
        };
        let times = last.end;
        let mut nodes = Nodes {
            now: blank(level),
            all: blank(level),
        };
        for (trap, values) in self.traps.iter().zip(&mut nodes.all) {
            trap.prepare(level, values);
        }
        let mut block = Block {
            groups: [IDLE; BLOCK / GROUP],
            samples: [(0, [0.; 2]); BLOCK],
            count: 0,
        };
        // A los tramos con trampas llegan pocas órbitas de cada bloque: esperan
        // aquí hasta llenar otro.
        let trapped = self.phases.iter().position(|p| !p.traps.is_empty());
        let gather = trapped
            .and_then(|phase| phase.checked_sub(1))
            .map_or(times, |last| self.phases[last].end);
        let mut late: Vec<(Sample, Orbit)> = Vec::new();
        let mut more = true;
        loop {
            block.count = 0;
            let mut steps = 0;
            while more && late.len() < BLOCK && block.count < BLOCK {
                let Some((sample, orbit)) = samples.next()? else {
                    more = false;
                    break;
                };
                block.push(sample, orbit);
            }
            if block.count == 0 {
                steps = gather;
                for (sample, orbit) in late.drain(late.len().saturating_sub(BLOCK)..) {
                    block.push(sample, orbit);
                }
            }
            if block.count == 0 {
                return Ok(());
            }
            block.fill();
            let fresh = steps == 0;
            for size in OPENING {
                if !fresh || steps + size > first.end || !first.traps.is_empty() {
                    break;
                }
                let mut live = [0; BLOCK / GROUP];
                for (g, live) in live[..block.groups()].iter_mut().enumerate() {
                    let lanes = block.lanes(g);
                    let group = &mut block.groups[g];
                    *live = self.careful::<S, PRODUCT, ABS, false>(
                        level,
                        group,
                        size,
                        (&[], &mut nodes.now),
                        |lane, orbit| {
                            self.escape(orbit)?;
                            let orbit = Orbit {
                                steps: steps + orbit.steps,
                                ..orbit
                            };
                            samples.done(block.samples[g * GROUP + lane], orbit)
                        },
                    )? & lanes;
                }
                block.compact(&live);
                steps += size;
            }
            while block.count > 0 && steps < times {
                if stop() {
                    return Err(Error::Cancelled);
                }
                if fresh && steps == gather {
                    for i in 0..block.count {
                        let orbit = block.groups[i / GROUP].orbit(i % GROUP, steps);
                        late.push((block.samples[i], orbit));
                    }
                    block.count = 0;
                    break;
                }
                let phase = self.phases.partition_point(|phase| phase.end <= steps);
                let end = self.phases[phase].end;
                let start = if fresh { 0 } else { gather };
                let goal = (steps + (steps - start).max(STRIDE)).min(end);
                for (trap, values) in self.phases[phase].traps.iter().zip(&mut nodes.now) {
                    trap.prepare(level, values);
                }
                let mut live = [0; BLOCK / GROUP];
                for (g, live) in live[..block.groups()].iter_mut().enumerate() {
                    *live = block.lanes(g);
                    let group = &mut block.groups[g];
                    group.anchor(self.near);
                    let mut done =
                        |lane, orbit| samples.done(block.samples[g * GROUP + lane], orbit);
                    self.group::<S, PRODUCT, ABS>(
                        level,
                        group,
                        live,
                        (steps, goal, phase),
                        &mut nodes,
                        &mut done,
                    )?;
                }
                block.compact(&live);
                steps = goal;
            }
            for i in 0..block.count {
                let orbit = block.groups[i / GROUP].orbit(i % GROUP, times);
                self.map.check(orbit.at)?;
                samples.done(block.samples[i], orbit)?;
            }
        }
    }
    /// Una órbita solo puede pararse por encima del umbral.
    fn escape(&self, orbit: Orbit) -> Result<()> {
        self.map.check(orbit.at)?;
        let [x, y] = orbit.at;
        self.map.check([x * x + y * y, 0.])
    }

    /// Lleva las órbitas vivas de un grupo desde un paso hasta otro.
    #[inline(always)]
    fn group<S: Simd, const PRODUCT: u8, const ABS: bool>(
        &self,
        level: S,
        group: &mut Group,
        live: &mut u32,
        (from, goal, phase): (usize, usize, usize),
        nodes: &mut Nodes<S>,
        done: &mut impl FnMut(usize, Orbit) -> Result<()>,
    ) -> Result<()> {
        let slope = self.map.slope().powi(2 * STRIDE as i32);
        let traps = self.phases[phase].traps.as_slice();
        let (mut steps, mut anchored) = (from, from);
        while steps < goal && *live != 0 {
            let size = STRIDE.min(goal - steps);
            let mut close = None;
            // Con trampas casi siempre acaba alguna órbita del grupo.
            let measured = size == STRIDE;
            if measured && traps.is_empty() && steps >= ROUGH {
                close = self.stride::<S, PRODUCT, ABS>(level, group, slope);
            }
            if close.is_none() {
                let mut ended = 0;
                let mut stopped = |lane, orbit: Orbit| {
                    ended |= 1 << lane;
                    self.escape(orbit)?;
                    let steps = steps + orbit.steps;
                    done(lane, Orbit { steps, ..orbit })
                };
                let left = if traps.is_empty() && !measured {
                    self.careful::<S, PRODUCT, ABS, false>(
                        level,
                        group,
                        size,
                        (&[], &mut nodes.now),
                        &mut stopped,
                    )?
                } else {
                    self.careful::<S, PRODUCT, ABS, true>(
                        level,
                        group,
                        size,
                        (traps, &mut nodes.now),
                        &mut stopped,
                    )?
                };
                *live &= left;
                for lane in 0..GROUP {
                    if ended & 1 << lane != 0 {
                        group.rest(lane);
                    }
                }
                if measured {
                    close = Some(self.close(level, group, slope));
                }
            }
            if let Some(close) = close {
                steps += size;
                let mut close = close & *live;
                let mut sealed = 0;
                let mut tried = 0;
                if close != 0 && self.counted {
                    [sealed, tried] =
                        self.seal::<S, PRODUCT, ABS>(level, group, close, &mut nodes.all);
                }
                while close != 0 {
                    let lane = close.trailing_zeros() as usize;
                    close &= close - 1;
                    let orbit = if sealed & 1 << lane != 0 {
                        Some(Orbit {
                            closed: true,
                            ..group.orbit(lane, steps)
                        })
                    } else {
                        let tried = tried & 1 << lane != 0;
                        self.settle(group, lane, (steps, steps - anchored), phase, tried)?
                    };
                    if let Some(orbit) = orbit {
                        done(lane, orbit)?;
                        group.rest(lane);
                        *live &= !(1 << lane);
                    }
                }
                continue;
            }
            steps += size;
            // La medida de la contracción no cuenta estos pasos.
            group.anchor(self.near);
            anchored = steps;
        }
        Ok(())
    }

    /// Un paso del mapa: |z|² y el estado siguiente.
    #[inline(always)]
    fn step<S: Simd, const PRODUCT: u8, const ABS: bool>(
        factor: f64x4<S>,
        [x, y]: [f64x4<S>; 2],
        [tx, ty]: [f64x4<S>; 2],
    ) -> (f64x4<S>, [f64x4<S>; 2]) {
        let (xx, yy) = (x * x, y * y);
        let real = if ABS { (xx - yy).abs() } else { xx - yy };
        let imag = match PRODUCT {
            0 => factor * (x * y),
            1 => factor * (x.abs() * y),
            2 => factor * (x * y.abs()),
            _ => (factor * (x * y)).abs(),
        };
        (xx + yy, [tx + real, ty + imag])
    }

    /// Avanza sin mirar qué órbitas se paran y devuelve las que están cerca de
    /// su referencia. Si alguna pasa el umbral, deja el grupo como estaba.
    #[inline(always)]
    fn stride<S: Simd, const PRODUCT: u8, const ABS: bool>(
        &self,
        level: S,
        group: &mut Group,
        slope: f64,
    ) -> Option<u32> {
        let mut at = pairs(level, &group.x, &group.y);
        let shift = pairs(level, &group.tx, &group.ty);
        let mut scale = read(level, &group.scale);
        let factor = f64x4::splat(level, self.map.factor);
        let mut top = [f64x4::splat(level, 0.); VECTORS];
        for _ in 0..STRIDE {
            for v in 0..VECTORS {
                let (norm, next) = Self::step::<S, PRODUCT, ABS>(factor, at[v], shift[v]);
                at[v] = next;
                top[v] = top[v].max(norm);
                scale[v] *= norm;
            }
        }
        // Pasado el umbral, la norma crece o vuelve; el máximo no lo olvida.
        // Un valor no finito acaba también en la posición.
        let limit = f64x4::splat(level, self.map.limit());
        let endless = f64x4::splat(level, f64::INFINITY);
        let mut inside = f64x4::splat(level, 0.).simd_eq(0.);
        for v in 0..VECTORS {
            inside &= top[v].simd_le(limit);
            inside &= at[v][0].abs().simd_lt(endless) & at[v][1].abs().simd_lt(endless);
        }
        if !inside.all_true() {
            return None;
        }
        for v in 0..VECTORS {
            at[v][0].store_slice(&mut group.x[4 * v..4 * v + 4]);
            at[v][1].store_slice(&mut group.y[4 * v..4 * v + 4]);
            scale[v].store_slice(&mut group.scale[4 * v..4 * v + 4]);
        }
        Some(self.close(level, group, slope))
    }

    /// Órbitas que están cerca de su referencia tras `STRIDE` pasos.
    #[inline(always)]
    fn close<S: Simd>(&self, level: S, group: &mut Group, slope: f64) -> u32 {
        let mut close = 0;
        let least = f64x4::splat(level, 1e-60);
        let (scales, near) = (read(level, &group.scale), read(level, &group.near));
        let at = pairs(level, &group.x, &group.y);
        let anchor = pairs(level, &group.ax, &group.ay);
        for v in 0..VECTORS {
            // Muy por debajo de uno da igual cuánto, y así no hay subnormales.
            let scale = (scales[v] * slope).max(least);
            scale.store_slice(&mut group.scale[4 * v..4 * v + 4]);
            let dx = (at[v][0] - anchor[v][0]).abs();
            let dy = (at[v][1] - anchor[v][1]).abs();
            // Un estado repetido siempre cuenta; uno cercano, si se contrae.
            let zero = f64x4::splat(level, 0.);
            let same = dx.simd_le(zero) & dy.simd_le(zero);
            let shrinks = scale.simd_lt(f64x4::splat(level, 0.99));
            let mask = same | (dx.simd_le(near[v]) & dy.simd_le(near[v]) & shrinks);
            close |= (mask.to_bitmask() as u32) << (4 * v);
        }
        close
    }

    /// Avanza `size` pasos, para cada órbita donde pasa el umbral y la entrega
    /// con los pasos que ha dado. Devuelve las que siguen. Con `TRAPS` también
    /// la para en el paso que la deja en una trampa, y mide la contracción.
    #[inline(always)]
    fn careful<S: Simd, const PRODUCT: u8, const ABS: bool, const TRAPS: bool>(
        &self,
        level: S,
        group: &mut Group,
        size: usize,
        (traps, values): (&[Trap], &mut [Values<S, VECTORS>; MOST]),
        mut ended: impl FnMut(usize, Orbit) -> Result<()>,
    ) -> Result<u32> {
        let mut at = pairs(level, &group.x, &group.y);
        let shift = pairs(level, &group.tx, &group.ty);
        let factor = f64x4::splat(level, self.map.factor);
        let limit = f64x4::splat(level, self.map.limit());
        let one = f64x4::splat(level, 1.);
        let mut steps = [f64x4::splat(level, 0.); VECTORS];
        let mut live = [one.simd_eq(one); VECTORS];
        let mut scale = read(level, &group.scale);
        for i in 0..size {
            for v in 0..VECTORS {
                let (norm, next) = Self::step::<S, PRODUCT, ABS>(factor, at[v], shift[v]);
                live[v] &= norm.simd_le(limit);
                at[v] = [
                    live[v].select(next[0], at[v][0]),
                    live[v].select(next[1], at[v][1]),
                ];
                steps[v] = live[v].select(steps[v] + one, steps[v]);
                if TRAPS {
                    scale[v] *= norm;
                }
            }
            if TRAPS {
                for (trap, values) in traps.iter().zip(values.iter_mut()) {
                    let springs = trap.springs(level, values, &at);
                    for (live, springs) in live.iter_mut().zip(springs) {
                        *live &= !springs;
                    }
                }
            }
            if i % 4 == 3 && !live.iter().any(|live| live.any_true()) {
                break;
            }
        }
        let mut counts = [0.; GROUP];
        let mut left = 0;
        for v in 0..VECTORS {
            at[v][0].store_slice(&mut group.x[4 * v..4 * v + 4]);
            at[v][1].store_slice(&mut group.y[4 * v..4 * v + 4]);
            steps[v].store_slice(&mut counts[4 * v..4 * v + 4]);
            if TRAPS {
                scale[v].store_slice(&mut group.scale[4 * v..4 * v + 4]);
            }
            left |= (live[v].to_bitmask() as u32) << (4 * v);
        }
        let mut stopped = !left & ((1 << GROUP) - 1);
        while stopped != 0 {
            let lane = stopped.trailing_zeros() as usize;
            stopped &= stopped - 1;
            ended(lane, group.orbit(lane, counts[lane] as usize))?;
        }
        Ok(left)
    }

    /// Busca el periodo de las órbitas de `lanes` y demuestra, como
    /// `Watching::trapped`, que no salen de él ni caen en una trampa. Devuelve
    /// las demostradas y las que ha llegado a probar.
    #[inline(always)]
    fn seal<S: Simd, const PRODUCT: u8, const ABS: bool>(
        &self,
        level: S,
        group: &Group,
        lanes: u32,
        values: &mut [Values<S, VECTORS>; MOST],
    ) -> [u32; 2] {
        /// Radios que se prueban, en distancias tras un periodo.
        const RADII: [f64; 2] = [4., 64.];
        let from = pairs(level, &group.x, &group.y);
        let shift = pairs(level, &group.tx, &group.ty);
        let splat = |v: f64| f64x4::splat(level, v);
        let (zero, factor) = (splat(0.), splat(self.map.factor));
        let square = splat(self.map.slope() * self.map.slope());
        let (least, near) = (splat(1e-60), splat(NEAR));
        let mut at = from;
        let mut scale = [splat(1.); VECTORS];
        let mut period = [zero; VECTORS];
        let mut gap = [zero; VECTORS];
        let mut longest = 0;
        for step in 1..=SHORT {
            let mut found = 0;
            for v in 0..VECTORS {
                let (norm, next) = Self::step::<S, PRODUCT, ABS>(factor, at[v], shift[v]);
                at[v] = next;
                scale[v] = (scale[v] * norm * square).max(least);
                let away = (next[0] - from[v][0]).abs() + (next[1] - from[v][1]).abs();
                let first =
                    period[v].simd_eq(zero) & away.simd_le(near) & scale[v].simd_lt(splat(0.99));
                period[v] = first.select(splat(step as f64), period[v]);
                gap[v] = first.select(away, gap[v]);
                found |= (period[v].simd_gt(zero).to_bitmask() as u32) << (4 * v);
            }
            longest = step;
            if lanes & !found == 0 {
                break;
            }
        }
        let slope = splat(self.map.slope() * (1. + 1e-9));
        let (rounding, edge) = (splat(ROUNDING), splat(self.map.bound.sqrt() - 1e-9));
        let mut start = [[zero; RADII.len()]; VECTORS];
        let mut safe = [[zero.simd_eq(zero); RADII.len()]; VECTORS];
        for v in 0..VECTORS {
            for k in 0..RADII.len() {
                start[v][k] = gap[v].max(splat(1e-9)) * RADII[k];
            }
        }
        let mut radius = start;
        at = from;
        for step in 0..longest {
            let mut room = [edge; VECTORS];
            for (trap, values) in self.traps.iter().zip(values.iter_mut()) {
                let free = trap.room(level, values, &at);
                for v in 0..VECTORS {
                    room[v] = room[v].min(free[v]);
                }
            }
            for v in 0..VECTORS {
                let active = period[v].simd_gt(splat(step as f64));
                let (norm, next) = Self::step::<S, PRODUCT, ABS>(factor, at[v], shift[v]);
                let size = norm.sqrt();
                for k in 0..RADII.len() {
                    let r = radius[v][k];
                    let reach = size + r;
                    safe[v][k] &= !active | (r.simd_lt(room[v]) & reach.simd_lt(edge));
                    radius[v][k] = active.select(slope * reach * r + rounding, r);
                }
                at[v] = next;
            }
        }
        let (mut sealed, mut tried) = (0, 0);
        for v in 0..VECTORS {
            let mut proved = zero.simd_gt(zero);
            for k in 0..RADII.len() {
                proved |= safe[v][k] & (radius[v][k] + gap[v]).simd_le(start[v][k]);
            }
            let found = period[v].simd_gt(zero);
            sealed |= ((proved & found).to_bitmask() as u32) << (4 * v);
            tried |= (found.to_bitmask() as u32) << (4 * v);
        }
        [sealed & lanes, tried]
    }

    /// Resuelve una órbita que vuelve cerca de su referencia tras `period`
    /// pasos, si se repite o si no puede escapar.
    #[cold]
    fn settle(
        &self,
        group: &mut Group,
        lane: usize,
        (steps, period): (usize, usize),
        phase: usize,
        tried: bool,
    ) -> Result<Option<Orbit>> {
        let times = self.phases.last().map_or(steps, |phase| phase.end);
        let orbit = group.orbit(lane, times);
        let anchor = [group.ax[lane], group.ay[lane]];
        let repeats = orbit.at.map(f64::to_bits) == anchor.map(f64::to_bits);
        if let Some(watch) = &self.watch
            && (repeats || group.near[lane] > 0.)
        {
            if !tried && watch.closed(orbit.at, orbit.shift, period) {
                return Ok(Some(Orbit {
                    closed: true,
                    ..orbit
                }));
            }
            // La órbita aún no está bastante cerca.
            let near = &mut group.near[lane];
            *near = if *near > 1e-13 { *near / 16. } else { 0. };
        }
        if repeats && self.counted {
            // Dará todos los pasos si después no hay otras condiciones.
            let known = &self.phases[phase].traps;
            let mut later = self.phases[phase + 1..].iter().flat_map(|p| &p.traps);
            let safe = later.all(|trap| known.iter().any(|known| known.same(trap)));
            return Ok(safe.then_some(Orbit {
                closed: true,
                ..orbit
            }));
        }
        if repeats {
            // Solo falta el resto de un periodo.
            let left = (times - steps) % period;
            let (at, _) = self.map.orbit(orbit.at, orbit.shift, left)?;
            return Ok(Some(Orbit { at, ..orbit }));
        }
        Ok(None)
    }
}
