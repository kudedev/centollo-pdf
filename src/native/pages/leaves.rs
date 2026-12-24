//! Hojas del árbol de páginas y objetos ya visitados.
//!
//! En un árbol con un millón de ramas encadenadas, copiar las hojas y comprobar
//! que ningún objeto se repite cuesta más que encontrarlas. Los tramos se apuntan
//! al recorrer el árbol y se resuelven juntos entre varios hilos.
use super::{Id, Run};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Hojas con las que compensa crear hilos.
const SHARED: usize = 1 << 15;
/// Franjas de números de objeto en las que se reparte la comprobación.
const PARTS: usize = 64;
/// Tramos que toma un hilo cada vez.
const LOT: usize = 16;

/// Ejecuta el mismo trabajo en varios hilos, incluido el actual. Sin los demás,
/// este lo hace todo.
pub(super) fn share(tasks: usize, work: &(dyn Fn() + Sync)) {
    std::thread::scope(|scope| {
        for _ in 1..tasks {
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
}

// Un bit por objeto de generación cero. Para otras generaciones se
// conserva la identidad completa, sin fiarse del número de página anunciado.
#[derive(Default)]
pub(super) struct Seen {
    bits: Vec<u64>,
    other: HashSet<Id>,
    pub count: usize,
}
/// Marca un objeto en su franja. Falso si ya lo estaba.
fn mark(bits: &mut [u64], i: usize) -> bool {
    let (word, flag) = (&mut bits[i / 64], 1u64 << (i % 64));
    let fresh = *word & flag == 0;
    *word |= flag;
    fresh
}
impl Seen {
    pub fn contains(&self, id: Id) -> bool {
        let i = id.0 as usize;
        (id.1 == 0
            && self
                .bits
                .get(i / 64)
                .is_some_and(|word| word & (1u64 << (i % 64)) != 0))
            || self.other.contains(&id)
    }
    pub fn insert(&mut self, id: Id, capacity: usize) -> bool {
        let fresh = self.mark(id, capacity);
        self.count += usize::from(fresh);
        fresh
    }
    fn mark(&mut self, id: Id, capacity: usize) -> bool {
        let i = id.0 as usize;
        if id.1 == 0 && i < capacity {
            if self.bits.is_empty() {
                self.bits.resize(capacity.div_ceil(64), 0);
            }
            mark(&mut self.bits, i)
        } else {
            self.other.insert(id)
        }
    }
}

/// Hojas en orden. Las de un tramo pendiente ya cuentan, pero no se pueden leer
/// hasta llamar a `settle`.
#[derive(Default)]
pub(super) struct Leaves {
    ids: Vec<[u32; 2]>,
    len: usize,
    /// Primera hoja de cada tramo y la rama en la que empieza.
    pending: Vec<(usize, u32)>,
}
impl Leaves {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn get(&self, i: usize) -> Id {
        let [id, generation] = self.ids[..self.len][i];
        Id(id, generation as u16)
    }
    pub fn position(&self, key: Id) -> Option<usize> {
        (0..self.len).find(|&i| self.get(i) == key)
    }
    pub fn push(&mut self, id: Id) {
        let id = [id.0, u32::from(id.1)];
        match self.ids.get_mut(self.len) {
            Some(slot) => *slot = id,
            None => self.ids.push(id),
        }
        self.len += 1;
    }
    /// Prepara sitio para `n` hojas, que no pasan del límite de páginas.
    pub fn reserve(&mut self, n: usize) {
        if n > self.ids.len() {
            // Las páginas de memoria a cero las estrena quien las escribe.
            let mut ids = vec![[0; 2]; n];
            ids[..self.len].copy_from_slice(&self.ids[..self.len]);
            self.ids = ids;
        }
    }
    /// Apunta las `count` hojas del tramo que empieza en una rama.
    pub fn queue(&mut self, start: u32, count: usize) {
        self.pending.push((self.len, start));
        self.len += count;
        if self.ids.len() < self.len {
            self.ids.resize(self.len.max(2 * self.ids.len()), [0; 2]);
        }
    }
    /// Si los tramos apuntados dan trabajo a varios hilos.
    pub fn many(&self) -> bool {
        self.pending.len() > 1 && self.len - self.pending[0].0 >= SHARED
    }
    /// Copia los tramos apuntados y marca sus objetos. Falso si alguno ya lo
    /// estaba o se repite.
    pub fn settle(
        &mut self,
        runs: &HashMap<u32, Run>,
        seen: &mut Seen,
        (capacity, tasks): (usize, usize),
    ) -> bool {
        let mut jobs = Vec::with_capacity(self.pending.len());
        let (mut rest, mut base, mut total) = (self.ids.as_mut_slice(), 0, 0);
        for (at, start) in self.pending.drain(..) {
            let steps = runs[&start].steps.as_slice();
            let (slots, tail) = rest.split_at_mut(at - base).1.split_at_mut(steps.len());
            jobs.push((slots, steps));
            (rest, base) = (tail, at + steps.len());
            total += steps.len();
        }
        if tasks < 2 || total < SHARED {
            let mut mark = |id| seen.mark(Id(id, 0), capacity);
            return jobs.into_iter().all(|(slots, steps)| {
                let mut pairs = slots.iter_mut().zip(steps);
                pairs.all(|(slot, &[node, leaf])| {
                    *slot = [leaf, 0];
                    mark(node) && mark(leaf)
                })
            });
        }
        seen.bits.resize(capacity.div_ceil(64), 0);
        // Cada franja tiene sus propias palabras del mapa de bits.
        let span = capacity.div_ceil(PARTS).next_power_of_two().max(64);
        let shift = span.trailing_zeros();
        let lots = Mutex::new(jobs.chunks_mut(LOT));
        let sorted = Mutex::new(Vec::new());
        let outside = AtomicBool::new(false);
        share(tasks, &|| {
            let room = 4 * total / tasks / PARTS;
            let mut parts: Vec<_> = (0..PARTS).map(|_| Vec::with_capacity(room)).collect();
            loop {
                let lot = lots.lock().ok().and_then(|mut lots| lots.next());
                let Some(lot) = lot else { break };
                for (slots, steps) in lot {
                    for (slot, &[node, leaf]) in slots.iter_mut().zip(*steps) {
                        *slot = [leaf, 0];
                        for id in [node, leaf] {
                            match parts.get_mut(id as usize >> shift) {
                                Some(part) if (id as usize) < capacity => part.push(id),
                                _ => outside.store(true, Ordering::Relaxed),
                            }
                        }
                    }
                }
            }
            if let Ok(mut sorted) = sorted.lock() {
                sorted.push(parts);
            }
        });
        let Ok(sorted) = sorted.into_inner() else {
            return false;
        };
        let repeated = AtomicBool::new(outside.into_inner());
        let words = Mutex::new(seen.bits.chunks_mut(span / 64).enumerate());
        share(tasks, &|| {
            loop {
                let next = words.lock().ok().and_then(|mut words| words.next());
                let Some((part, bits)) = next else { break };
                for id in sorted.iter().flat_map(|parts| &parts[part]) {
                    if !mark(bits, *id as usize % span) {
                        repeated.store(true, Ordering::Relaxed);
                        return;
                    }
                }
            }
        });
        !repeated.into_inner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tramos con números revueltos y sin repetir, y su orden.
    fn runs(count: usize, length: usize) -> (HashMap<u32, Run>, Vec<u32>, usize) {
        let total = count * length;
        let capacity = (2 * total + 1).next_power_of_two();
        // Un multiplicador impar permuta los números menores que la potencia.
        let number = |i: usize| ((i + 1) * 0x9e37_79b1 % capacity) as u32;
        let mut runs = HashMap::new();
        let mut order = vec![];
        for i in 0..count {
            let steps: Vec<_> = (i * length..(i + 1) * length)
                .map(|k| [number(2 * k), number(2 * k + 1)])
                .collect();
            order.push(steps[0][0]);
            runs.insert(steps[0][0], Run { steps, next: 0 });
        }
        (runs, order, capacity)
    }
    fn settle(
        runs: &HashMap<u32, Run>,
        order: &[u32],
        capacity: usize,
        tasks: usize,
    ) -> (bool, Vec<Id>, Seen) {
        let (mut leaves, mut seen) = (Leaves::default(), Seen::default());
        leaves.reserve(10);
        for (i, start) in order.iter().enumerate() {
            // Hojas sueltas entre los tramos.
            if i % 7 == 3 {
                leaves.push(Id(i as u32, 5));
            }
            leaves.queue(*start, runs[start].steps.len());
        }
        let valid = leaves.settle(runs, &mut seen, (capacity, tasks));
        let ids = (0..leaves.len()).map(|i| leaves.get(i)).collect();
        (valid, ids, seen)
    }

    #[test]
    fn shared_runs_match_the_serial_copy() {
        for (count, length) in [(50, 1000), (3, 20000), (5, 10)] {
            let (runs, order, capacity) = runs(count, length);
            let (valid, ids, seen) = settle(&runs, &order, capacity, 1);
            assert!(valid);
            // Una suelta delante del cuarto tramo y de cada séptimo desde él.
            let loose = count.saturating_sub(3).div_ceil(7);
            assert_eq!(ids.len(), count * length + loose);
            for tasks in [2, 5, 16] {
                let other = settle(&runs, &order, capacity, tasks);
                assert!(other.0 && other.1 == ids && other.2.bits == seen.bits);
            }
        }
    }

    #[test]
    fn a_repeated_object_is_found_in_any_run() {
        let (mut runs, order, capacity) = runs(50, 1000);
        for (from, to, axis) in [(3, 3, 0), (0, 49, 1), (20, 7, 1)] {
            let id = runs[&order[from]].steps[500][axis];
            let old = runs.get_mut(&order[to]).unwrap();
            let old = std::mem::replace(&mut old.steps[999][1], id);
            for tasks in [1, 4] {
                assert!(!settle(&runs, &order, capacity, tasks).0);
            }
            runs.get_mut(&order[to]).unwrap().steps[999][1] = old;
        }
        assert!(settle(&runs, &order, capacity, 4).0);
        // Un tramo entero dos veces.
        let twice = [&order[..], &order[..1]].concat();
        assert!(!settle(&runs, &twice, capacity, 4).0);
    }
}
