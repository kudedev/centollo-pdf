//! Ejecutores sin GPU para comprobar el reparto y la recuperación.
use crate::{Batch, Capacity, Executor, Failure, Policy, Reason, Reply, Status, Times};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Comportamiento de un ejecutor simulado.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Behaviour {
    /// Calcula bien y tarda al menos lo indicado por lote.
    Correct(Duration),
    /// No existe.
    Missing,
    /// Tarda en estar listo.
    Late(Duration),
    /// Acepta lotes y no responde hasta que se le suelta o se cancelan.
    Stuck,
    /// Como `Stuck`, pero tampoco atiende las cancelaciones.
    Frozen,
    /// Rechaza cada lote con este fallo.
    Failing(Failure),
    /// Calcula el primer lote y pierde el dispositivo con el segundo.
    Fragile,
    /// Devuelve registros fuera de rango.
    OutOfRange,
    /// Devuelve menos muestras de las pedidas.
    Short,
    /// Abandona el lote sin responder.
    Silent,
}

#[derive(Default)]
struct State {
    waiting: Vec<(Batch, Reply)>,
    ready_at: Option<Instant>,
}
/// Ejecutor que calcula en la CPU con el comportamiento elegido.
pub struct Simulated {
    behaviour: Behaviour,
    capacity: Capacity,
    state: Arc<(Mutex<State>, Condvar)>,
    prepared: AtomicUsize,
    batches: AtomicUsize,
    samples: Arc<AtomicUsize>,
}
impl Simulated {
    pub fn new(behaviour: Behaviour) -> Self {
        Self::with(
            behaviour,
            Capacity {
                rate: 1e12,
                peak: 1e12,
                overhead: Duration::from_micros(100),
                samples: crate::MAX_SAMPLES,
                validated: true,
            },
        )
    }
    pub fn with(behaviour: Behaviour, capacity: Capacity) -> Self {
        Self {
            behaviour,
            capacity,
            state: Default::default(),
            prepared: AtomicUsize::new(0),
            batches: AtomicUsize::new(0),
            samples: Arc::default(),
        }
    }
    /// Veces que se ha pedido su preparación.
    pub fn prepared(&self) -> usize {
        self.prepared.load(Ordering::SeqCst)
    }
    /// Lotes aceptados y muestras devueltas.
    pub fn batches(&self) -> usize {
        self.batches.load(Ordering::SeqCst)
    }
    pub fn samples(&self) -> usize {
        self.samples.load(Ordering::SeqCst)
    }
    /// Lotes retenidos por un ejecutor detenido.
    pub fn held(&self) -> usize {
        self.state.0.lock().unwrap().waiting.len()
    }
    /// Espera a que haya algún lote retenido.
    pub fn wait_held(&self, timeout: Duration) -> bool {
        let (lock, wake) = &*self.state;
        let state = lock.lock().unwrap();
        !wake
            .wait_timeout_while(state, timeout, |s| s.waiting.is_empty())
            .unwrap()
            .1
            .timed_out()
    }
    /// Completa los lotes retenidos, ya fuera de plazo.
    pub fn release(&self) {
        let waiting = std::mem::take(&mut self.state.0.lock().unwrap().waiting);
        for (batch, reply) in waiting {
            answer(&batch, reply, &self.samples, Duration::ZERO);
        }
    }
}
fn answer(batch: &Batch, reply: Reply, samples: &AtomicUsize, delay: Duration) {
    let start = Instant::now();
    if batch.cancelled() {
        return reply.send(Err(Failure::Cancelled));
    }
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let part = batch.states.len().div_ceil(workers).max(64);
    let mut states = vec![0; batch.states.len()];
    let rounds = &*batch.rounds;
    std::thread::scope(|scope| {
        for (output, input) in states.chunks_mut(part).zip(batch.states.chunks(part)) {
            scope.spawn(move || {
                for (state, &start) in output.iter_mut().zip(input) {
                    *state = rounds.evaluate(start);
                }
            });
        }
    });
    std::thread::sleep(delay.saturating_sub(start.elapsed()));
    samples.fetch_add(states.len(), Ordering::SeqCst);
    let run = start.elapsed();
    let times = Times {
        run,
        longest: run,
        ..Times::default()
    };
    reply.send(Ok((states, times)))
}
impl Executor for Simulated {
    fn prepare(&self, _: Policy) {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.0.lock().unwrap();
        state.ready_at.get_or_insert_with(|| match self.behaviour {
            Behaviour::Late(delay) => Instant::now() + delay,
            _ => Instant::now(),
        });
    }
    fn status(&self) -> Status {
        let state = self.state.0.lock().unwrap();
        match state.ready_at {
            None => Status::Idle,
            Some(_) if self.behaviour == Behaviour::Missing => Status::Off(Reason::Missing),
            Some(at) if Instant::now() < at => Status::Starting,
            Some(_) => Status::Ready(self.capacity),
        }
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        let turn = self.batches.fetch_add(1, Ordering::SeqCst);
        let delay = match self.behaviour {
            Behaviour::Correct(delay) => delay,
            Behaviour::Late(_) => Duration::ZERO,
            Behaviour::Stuck | Behaviour::Frozen => {
                self.state.0.lock().unwrap().waiting.push((batch, reply));
                self.state.1.notify_all();
                return;
            }
            Behaviour::Missing | Behaviour::Silent => return drop(reply),
            Behaviour::Failing(failure) => return reply.send(Err(failure)),
            Behaviour::Fragile if turn > 0 => return reply.send(Err(Failure::Lost)),
            Behaviour::Fragile => Duration::ZERO,
            Behaviour::OutOfRange => {
                let m = batch.rounds.modulus();
                let states = vec![crate::pack(m, 0); batch.states.len()];
                return reply.send(Ok((states, Times::default())));
            }
            Behaviour::Short => {
                let states = vec![0; batch.states.len() - 1];
                return reply.send(Ok((states, Times::default())));
            }
        };
        let samples = self.samples.clone();
        std::thread::spawn(move || answer(&batch, reply, &samples, delay));
    }
    fn discard(&self) {
        if self.behaviour == Behaviour::Frozen {
            return;
        }
        let mut state = self.state.0.lock().unwrap();
        let (stale, waiting) = std::mem::take(&mut state.waiting)
            .into_iter()
            .partition(|(batch, _)| batch.cancelled());
        state.waiting = waiting;
        drop(state);
        for (_, reply) in stale {
            reply.send(Err(Failure::Cancelled));
        }
    }
}
