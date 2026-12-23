//! Grupo del renderizador, creado solo cuando se valida una partición.
//! Entre flujos conserva hasta tres hilos dormidos sin datos del documento.
//! El intérprete conserva el orden de pintura y procesa el primer fragmento.
use crate::trace::{Stage, stage};
use centollo_raster::Scratch;
use std::ops::Range;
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
    next: usize,
    scratch: Arc<Mutex<Vec<Scratch>>>,
    pub(super) patience: super::deferred::Patience,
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
    pub fn clear(&mut self) {
        self.trim(0);
    }
    pub fn trim(&mut self, keep: usize) {
        if keep == 0 {
            self.scratch = Arc::default();
        }
        let start = keep.min(self.lanes.len());
        for lane in self.lanes.drain(start..) {
            drop(lane.tx);
            let _ = lane.thread.join();
        }
    }

    fn grow(&mut self, n: usize) -> Option<()> {
        while self.lanes.len() < n {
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
    /// Espacio de los rellenos aplazados, como mucho uno por hilo.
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
        let job = move || {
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
    // Cada análisis recibe también el número de su fragmento.
    pub fn parse<T: Send + 'static>(
        &mut self,
        data: &Arc<Vec<u8>>,
        parts: Vec<Range<usize>>,
        parse: impl Fn(usize, &[u8]) -> Option<T> + Clone + Send + 'static,
    ) -> Option<Vec<T>> {
        let (first, rest) = parts.split_first()?;
        self.grow(rest.len())?;
        let (tx, rx) = mpsc::channel();
        for (i, (lane, range)) in self.lanes.iter().zip(rest).enumerate() {
            let tx = tx.clone();
            let input = data.clone();
            let parse = parse.clone();
            let range = range.clone();
            let job = move || {
                let value = {
                    let _stage = stage(Stage::Geometry);
                    parse(i + 1, &input[range])
                };
                drop(input);
                let _ = tx.send((i + 1, value));
            };
            if lane.tx.send(Box::new(job)).is_err() {
                self.clear();
                return None;
            }
        }
        drop(tx);
        let mut results: Vec<_> = (0..parts.len()).map(|_| None).collect();
        results[0] = {
            let _stage = stage(Stage::Geometry);
            parse(0, &data[first.clone()])
        };
        let _stage = stage(Stage::Wait);
        for (index, value) in rx {
            results[index] = value;
        }
        results.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_lanes_in_order_and_releases_input_on_failure() {
        let bytes = Arc::new(b"abc".to_vec());
        let mut pool = Pool::default();
        let parse = |_: usize, b: &[u8]| Some((thread::current().id(), b[0]));
        let parts = || vec![0..1, 1..2, 2..3];
        let first = pool.parse(&bytes, parts(), parse).unwrap();
        assert_eq!(first[0], (thread::current().id(), b'a'));
        assert_eq!(first[1].1, b'b');
        assert_eq!(first[2].1, b'c');
        assert_ne!(first[1].0, first[2].0);
        for bad in *b"abc" {
            let failed = pool.parse(&bytes, parts(), move |_, part| {
                (part[0] != bad).then_some(part[0])
            });
            assert!(failed.is_none());
            assert_eq!(Arc::strong_count(&bytes), 1);
            assert_eq!(pool.parse(&bytes, parts(), parse).unwrap(), first);
        }
        assert_eq!(pool.len(), 2);
        pool.trim(1);
        assert_eq!(pool.len(), 1);
        let again = pool.parse(&bytes, parts(), parse).unwrap();
        assert_eq!(again[..2], first[..2]);
        assert_ne!(again[2].0, first[2].0);
        pool.clear();
        assert_eq!(pool.len(), 0);
    }
}
