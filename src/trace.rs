//! Cronómetro por etapas, para localizar costes en cualquier sistema.
//!
//! Solo mide con la característica `trace`, que ningún perfil de distribución
//! activa. Sin ella, `stage` devuelve un testigo vacío que desaparece al compilar.
//! Cada hilo acumula el tiempo propio de sus etapas, sin contar las anidadas.
//! Los hilos coinciden, así que el informe separa el trabajo sumado, el reloj
//! durante el que la etapa estuvo activa y la parte compartida con otras.
//! Los hilos internos del rasterizador y del descompresor no se desglosan.

macro_rules! stages {
    ($($name:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[cfg_attr(not(feature = "trace"), allow(dead_code))]
        pub enum Stage { $($name),* }
        #[cfg(feature = "trace")]
        const STAGES: &[Stage] = &[$(Stage::$name),*];
    };
}
stages! {
    Open, Index, Objects, Page, Inflate, Wait, Interpret, Geometry, Clip, Fill,
    Stroke, Pattern, Text, Image, Shade, Mesh, Compose, Export,
}

#[cfg(not(feature = "trace"))]
pub(crate) struct Span;
#[cfg(not(feature = "trace"))]
impl Span {
    #[inline(always)]
    pub(crate) fn end(self) {}
}
#[cfg(not(feature = "trace"))]
#[inline(always)]
pub(crate) fn stage(_: Stage) -> Span {
    Span
}

#[cfg(feature = "trace")]
pub(crate) use clock::stage;
#[cfg(feature = "trace")]
pub use clock::{Entry, take};

#[cfg(feature = "trace")]
mod clock {
    use super::{STAGES, Stage};
    use std::cell::RefCell;
    use std::marker::PhantomData;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const COUNT: usize = STAGES.len();
    // Unir los tramos muy próximos de una etapa acota la memoria cuando hay
    // millones de llamadas. El trabajo sumado conserva la duración exacta.
    const JOIN: u64 = 20_000;

    /// Resumen de una etapa desde la consulta anterior.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Entry {
        pub stage: Stage,
        pub calls: u64,
        pub threads: usize,
        /// Tiempo propio sumado de todos los hilos.
        pub work: Duration,
        /// Reloj durante el que al menos un hilo estuvo en la etapa.
        pub elapsed: Duration,
        /// Parte de `elapsed` en la que también había otra etapa activa.
        pub shared: Duration,
    }

    #[derive(Default)]
    struct Records {
        // Etapa, comienzo y final en nanosegundos desde la primera medida.
        intervals: Vec<(usize, u64, u64)>,
        work: [u64; COUNT],
        calls: [u64; COUNT],
        threads: [usize; COUNT],
    }
    static RECORDS: Mutex<Option<Records>> = Mutex::new(None);

    #[derive(Default)]
    struct Local {
        open: Vec<(usize, u64)>,
        last: [Option<(u64, u64)>; COUNT],
        records: Records,
    }
    thread_local! {
        static LOCAL: RefCell<Local> = RefCell::default();
    }
    impl Local {
        fn segment(&mut self, stage: usize, start: u64, end: u64) {
            self.records.work[stage] += end - start;
            if let Some((_, last)) = &mut self.last[stage]
                && start - *last <= JOIN
            {
                *last = end;
            } else if let Some((a, b)) = self.last[stage].replace((start, end)) {
                self.records.intervals.push((stage, a, b));
            }
        }
        fn enter(&mut self, stage: usize, now: u64) {
            if let Some(&(parent, since)) = self.open.last() {
                self.segment(parent, since, now);
            }
            self.records.calls[stage] += 1;
            self.open.push((stage, now));
        }
        // Devuelve las medidas cuando el hilo sale de su etapa más externa.
        fn leave(&mut self, now: u64) -> Option<Records> {
            let (stage, since) = self.open.pop()?;
            self.segment(stage, since, now);
            if let Some((_, since)) = self.open.last_mut() {
                *since = now;
                return None;
            }
            for (stage, last) in self.last.iter_mut().enumerate() {
                if let Some((a, b)) = last.take() {
                    self.records.intervals.push((stage, a, b));
                    self.records.threads[stage] = 1;
                }
            }
            Some(std::mem::take(&mut self.records))
        }
    }

    // Un testigo pertenece al hilo que lo creó.
    pub(crate) struct Span(PhantomData<*const ()>);
    impl Span {
        pub(crate) fn end(self) {}
    }
    fn now() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }
    pub(crate) fn stage(stage: Stage) -> Span {
        LOCAL.with_borrow_mut(|local| local.enter(stage as usize, now()));
        Span(PhantomData)
    }
    impl Drop for Span {
        fn drop(&mut self) {
            if let Some(records) = LOCAL.with_borrow_mut(|local| local.leave(now())) {
                let mut all = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
                let all = all.get_or_insert_default();
                all.intervals.extend(records.intervals);
                for i in 0..COUNT {
                    all.work[i] += records.work[i];
                    all.calls[i] += records.calls[i];
                    all.threads[i] += records.threads[i];
                }
            }
        }
    }

    /// Devuelve las etapas medidas desde la última consulta y empieza de nuevo.
    pub fn take() -> Vec<Entry> {
        let records = RECORDS.lock().unwrap_or_else(|e| e.into_inner()).take();
        records.map_or_else(Vec::new, summarize)
    }
    fn summarize(records: Records) -> Vec<Entry> {
        let mut edges: Vec<_> = records
            .intervals
            .iter()
            .flat_map(|&(stage, a, b)| [(a, true, stage), (b, false, stage)])
            .collect();
        edges.sort_unstable();
        let mut active = [0usize; COUNT];
        let mut elapsed = [0; COUNT];
        let mut shared = [0; COUNT];
        let mut before = 0;
        for (time, start, stage) in edges {
            let busy = active.iter().filter(|n| **n > 0).count();
            for i in 0..COUNT {
                if active[i] > 0 {
                    elapsed[i] += time - before;
                    if busy > 1 {
                        shared[i] += time - before;
                    }
                }
            }
            if start {
                active[stage] += 1;
            } else {
                active[stage] -= 1;
            }
            before = time;
        }
        STAGES
            .iter()
            .enumerate()
            .filter(|(i, _)| records.calls[*i] > 0)
            .map(|(i, &stage)| Entry {
                stage,
                calls: records.calls[i],
                threads: records.threads[i],
                work: Duration::from_nanos(records.work[i]),
                elapsed: Duration::from_nanos(elapsed[i]),
                shared: Duration::from_nanos(shared[i]),
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        const MS: u64 = 1_000_000;

        fn entry(entries: &[Entry], stage: Stage) -> [u64; 4] {
            let e = entries.iter().find(|e| e.stage == stage).unwrap();
            let ms = |d: Duration| d.as_nanos() as u64 / MS;
            [e.calls, ms(e.work), ms(e.elapsed), ms(e.shared)]
        }

        #[test]
        fn nested_stages_are_not_counted_twice() {
            let mut local = Local::default();
            local.enter(Stage::Page as usize, 0);
            local.enter(Stage::Interpret as usize, 2 * MS);
            for start in [3, 6] {
                local.enter(Stage::Fill as usize, start * MS);
                assert!(local.leave((start + 1) * MS).is_none());
            }
            assert!(local.leave(9 * MS).is_none());
            let entries = summarize(local.leave(10 * MS).unwrap());
            assert_eq!(entry(&entries, Stage::Page), [1, 3, 3, 0]);
            assert_eq!(entry(&entries, Stage::Interpret), [1, 5, 5, 0]);
            assert_eq!(entry(&entries, Stage::Fill), [2, 2, 2, 0]);
            assert!(local.records.intervals.is_empty());
        }

        #[test]
        fn simultaneous_threads_report_shared_time() {
            let mut records = Records::default();
            for (stage, a, b) in [
                (Stage::Interpret, 0, 10),
                (Stage::Inflate, 4, 8),
                (Stage::Inflate, 6, 12),
            ] {
                records.intervals.push((stage as usize, a * MS, b * MS));
                records.work[stage as usize] += (b - a) * MS;
                records.calls[stage as usize] += 1;
            }
            let entries = summarize(records);
            assert_eq!(entry(&entries, Stage::Interpret), [1, 10, 10, 6]);
            assert_eq!(entry(&entries, Stage::Inflate), [2, 10, 8, 6]);
        }
    }
}
