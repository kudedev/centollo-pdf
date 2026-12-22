//! Grupo del renderizador, creado solo cuando se valida una partición.
//! Entre flujos conserva hasta tres hilos dormidos sin datos del documento.
//! El intérprete conserva el orden de pintura y procesa el primer fragmento.
use std::ops::Range;
use std::sync::{Arc, mpsc};
use std::thread;

type Job = Box<dyn FnOnce() + Send>;

struct Lane {
    tx: mpsc::Sender<Job>,
    thread: thread::JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Pool {
    lanes: Vec<Lane>,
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
        }
        Some(())
    }
    // La llamada no devuelve el bloque al decodificador hasta que todos
    // los trabajadores han soltado su referencia, incluso si hay un fallo.
    pub fn parse<T: Send + 'static>(
        &mut self,
        data: &Arc<Vec<u8>>,
        parts: Vec<Range<usize>>,
        parse: impl Fn(&[u8]) -> Option<T> + Clone + Send + 'static,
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
                let value = parse(&input[range]);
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
        results[0] = parse(&data[first.clone()]);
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
        let parse = |b: &[u8]| Some((thread::current().id(), b[0]));
        let parts = || vec![0..1, 1..2, 2..3];
        let first = pool.parse(&bytes, parts(), parse).unwrap();
        assert_eq!(first[0], (thread::current().id(), b'a'));
        assert_eq!(first[1].1, b'b');
        assert_eq!(first[2].1, b'c');
        assert_ne!(first[1].0, first[2].0);
        for bad in *b"abc" {
            let failed = pool.parse(&bytes, parts(), move |part| {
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
