//! Grupo del renderizador, creado solo cuando se valida una partición.
//! Entre flujos conserva hasta tres hilos dormidos sin datos del documento.
//! El intérprete conserva el orden de pintura y procesa el primer fragmento.
use super::filters::Share;
use crate::trace::{Stage, stage};
use centollo_raster::Scratch;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

type Job = Box<dyn FnOnce() + Send>;

struct Lane {
    tx: mpsc::Sender<Job>,
    thread: thread::JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Pool {
    lanes: Vec<Lane>,
    /// Hilos apartados mientras un flujo largo cede sus puestos a otro trabajo.
    /// Duermen y no cuentan como ocupados.
    parked: Vec<Lane>,
    next: usize,
    scratch: Arc<Mutex<Vec<Scratch>>>,
    pub(super) patience: super::deferred::Patience,
    /// Reparto vigente con los que descomprimen, si los hilos deben pedir sitio.
    pub(super) share: Option<Arc<Share>>,
    /// Hilos creados y trabajos aplazados desde el principio.
    #[cfg(test)]
    pub(super) started: usize,
    #[cfg(test)]
    pub(super) submitted: usize,
}
/// Resultado pendiente de un trabajo aplazado.
pub(super) struct Ticket<T>(mpsc::Receiver<T>);
impl<T> Ticket<T> {
    pub fn wait(self) -> Option<T> {
        self.0.recv().ok()
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.clear()
    }
}
impl Pool {
    pub fn len(&self) -> usize {
        self.lanes.len()
    }
    /// Con descompresión compartida puede haber más hilos que puestos.
    /// Los que esperan turno no ocupan el puesto del intérprete.
    pub(super) fn reserved(&self, workers: usize) -> usize {
        if self.share.is_some() {
            self.len().min(workers.saturating_sub(1))
        } else {
            self.len()
        }
    }
    pub fn clear(&mut self) {
        self.trim(0);
    }
    pub fn trim(&mut self, keep: usize) {
        if keep == 0 {
            self.forget();
        }
        let start = keep.min(self.lanes.len());
        for lane in self.lanes.drain(start..).chain(self.parked.drain(..)) {
            drop(lane.tx);
            let _ = lane.thread.join();
        }
    }

    /// Deja `keep` hilos disponibles y aparta los demás. Un flujo largo cambia
    /// de reparto en cada bloque, y volver a crearlos cuesta más que leerlo.
    pub fn park(&mut self, keep: usize) {
        let start = keep.min(self.lanes.len());
        self.parked.extend(self.lanes.drain(start..));
    }
    fn grow(&mut self, n: usize) -> Option<()> {
        while self.lanes.len() < n {
            if let Some(lane) = self.parked.pop() {
                self.lanes.push(lane);
                continue;
            }
            let (tx, rx) = mpsc::channel::<Job>();
            let thread = thread::Builder::new()
                .spawn(move || {
                    for job in rx {
                        job();
                    }
                })
                .ok()?;
            self.lanes.push(Lane { tx, thread });
            #[cfg(test)]
            {
                self.started += 1;
            }
        }
        Some(())
    }
    /// Suelta la memoria de los lotes. Los hilos siguen preparados.
    pub(super) fn forget(&mut self) {
        self.scratch = Arc::default();
    }
    /// Espacio de los rellenos aplazados, como mucho uno por hilo, y de los
    /// lotes de geometría, uno por fragmento.
    pub(super) fn scratch(&self) -> Arc<Mutex<Vec<Scratch>>> {
        self.scratch.clone()
    }
    /// Prepara hasta `n` hilos. Basta con uno para aplazar trabajo.
    pub(super) fn ready(&mut self, n: usize) -> bool {
        self.grow(n).is_some() || !self.lanes.is_empty()
    }
    /// Reparte trabajos por turno entre los hilos preparados sin esperar.
    pub(super) fn submit<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Option<Ticket<T>> {
        let (tx, rx) = mpsc::channel();
        self.next = (self.next + 1) % self.lanes.len();
        let share = self.share.clone();
        let job = move || {
            let _seat = share.as_ref().map(|share| share.join(|| true));
            let _ = tx.send(job());
        };
        self.lanes[self.next].tx.send(Box::new(job)).ok()?;
        #[cfg(test)]
        {
            self.submitted += 1;
        }
        Some(Ticket(rx))
    }
    // La llamada no devuelve el bloque al decodificador hasta que todos
    // los trabajadores han soltado su referencia, incluso si hay un fallo.
    pub fn parse<T: Send + 'static>(
        &mut self,
        data: &Arc<Vec<u8>>,
        parts: Vec<Range<usize>>,
        threads: usize,
        parse: impl Fn(usize, &[u8]) -> Option<T> + Clone + Send + 'static,
    ) -> Option<Vec<T>> {
        self.start(data, parts, threads, parse)?.finish()
    }
    /// Reparte los fragmentos sin esperar. Cada análisis recibe también el
    /// número del suyo. Los hilos toman el siguiente al terminar, porque no
    /// todos los núcleos van igual.
    pub(super) fn start<T: Send + 'static>(
        &mut self,
        data: &Arc<Vec<u8>>,
        parts: Vec<Range<usize>>,
        threads: usize,
        parse: impl Fn(usize, &[u8]) -> Option<T> + Clone + Send + 'static,
    ) -> Option<Work<T>> {
        self.start_at(data, parts, threads, 0, parse)
    }
    /// Como `start`, para un trabajo retenido con `Share::hold`.
    pub(super) fn start_at<T: Send + 'static>(
        &mut self,
        data: &Arc<Vec<u8>>,
        parts: Vec<Range<usize>>,
        threads: usize,
        turn: usize,
        parse: impl Fn(usize, &[u8]) -> Option<T> + Clone + Send + 'static,
    ) -> Option<Work<T>> {
        let count = parts.len();
        let lanes = threads.min(count).checked_sub(1)?;
        self.grow(lanes)?;
        let (tx, found) = mpsc::channel();
        let queue = Arc::new((AtomicUsize::new(0), parts));
        let share = self.share.clone();
        let work = move |input: Arc<Vec<u8>>, tx: mpsc::Sender<_>, share: Option<Arc<Share>>| {
            let left = || queue.0.load(Ordering::Relaxed) < count;
            if let Some(share) = &share {
                share.wait_turn(turn);
            }
            let _seat = match &share {
                Some(share) => match share.join(left) {
                    None => return,
                    seat => seat,
                },
                None => None,
            };
            let _stage = stage(Stage::Geometry);
            loop {
                let i = queue.0.fetch_add(1, Ordering::Relaxed);
                let Some(range) = queue.1.get(i) else { break };
                if tx.send((i, parse(i, &input[range.clone()]))).is_err() {
                    break;
                }
            }
            // El canal se cierra cuando ya no queda ninguna referencia.
            drop(input);
        };
        for lane in &self.lanes[..lanes] {
            let (work, input, tx) = (work.clone(), data.clone(), tx.clone());
            let share = share.clone();
            if lane
                .tx
                .send(Box::new(move || work(input, tx, share)))
                .is_err()
            {
                self.clear();
                return None;
            }
        }
        let input = data.clone();
        Some(Work {
            // El intérprete ya ocupa su propio sitio.
            help: Box::new(move || work(input, tx, None)),
            share,
            found,
            count,
        })
    }
}
/// Fragmentos repartidos entre los hilos.
pub(super) struct Work<T> {
    help: Job,
    share: Option<Arc<Share>>,
    found: mpsc::Receiver<(usize, Option<T>)>,
    count: usize,
}
impl<T> Work<T> {
    /// Ayuda con los que falten y espera a los demás.
    pub fn finish(self) -> Option<Vec<T>> {
        (self.help)();
        let mut results: Vec<_> = (0..self.count).map(|_| None).collect();
        let _stage = stage(Stage::Wait);
        let wait = || {
            for (index, value) in self.found {
                results[index] = value;
            }
        };
        match &self.share {
            // Quien aún esperase sitio ya no tiene nada que hacer.
            Some(share) => {
                share.recheck();
                share.idle(wait);
            }
            None => wait(),
        }
        results.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_and_pool_leave_the_interpreter_one_worker() {
        let mut pool = Pool::default();
        pool.grow(3).unwrap();
        pool.share = Some(Arc::new(Share::new(2, 4)));
        assert_eq!(pool.reserved(2), 1);
        assert_eq!(pool.reserved(4), 3);
        assert_eq!(pool.len(), 3);
    }

    #[test]
    fn results_keep_their_order_and_input_is_released_on_failure() {
        let bytes = Arc::new(b"abcdefgh".to_vec());
        let mut pool = Pool::default();
        let parts = || (0..8).map(|i| i..i + 1).collect::<Vec<_>>();
        let parse = |i: usize, b: &[u8]| Some((i, b[0]));
        let expected: Vec<_> = (0..8).map(|i| (i, bytes[i])).collect();
        for threads in 1..=4 {
            let found = pool.parse(&bytes, parts(), threads, parse).unwrap();
            assert_eq!(found, expected);
            assert_eq!(pool.len(), threads - 1);
            assert_eq!(Arc::strong_count(&bytes), 1);
        }
        for bad in *b"adh" {
            let failed = pool.parse(&bytes, parts(), 3, move |_, part| {
                (part[0] != bad).then_some(part[0])
            });
            assert!(failed.is_none());
            assert_eq!(Arc::strong_count(&bytes), 1);
            assert_eq!(pool.parse(&bytes, parts(), 3, parse).unwrap(), expected);
        }
        // Los hilos que ya existen no se vuelven a crear.
        assert_eq!((pool.len(), pool.started), (3, 3));
        pool.trim(1);
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.parse(&bytes, parts(), 3, parse).unwrap(), expected);
        assert_eq!(pool.started, 4);
        assert!(pool.parse(&bytes, Vec::new(), 3, parse).is_none());
        pool.clear();
        assert_eq!(pool.len(), 0);
    }
}
