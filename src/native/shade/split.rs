//! Reparto de una función entre la CPU y un ejecutor.
//!
//! La imagen se divide en unidades pequeñas. La CPU las toma desde el principio
//! y el ejecutor recibe lotes desde el final. Cada hilo recoge entre dos
//! unidades los resultados que hayan llegado, así que nadie espera al ejecutor.
//! Cuando no queda trabajo libre, la CPU repite lo que falta por llegar y lo
//! abandona en cuanto llega. Cada unidad tiene un solo dueño, que es el único
//! que puede escribirla.
use super::{Document, Error, Field, Result, everywhere};
use crate::native::offload::{Fallback, Link, Offer, Outcome};
use crate::trace::{Stage, stage};
use centollo_gpu::{Batch, Failure, Reply, Rounds, Status};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Lotes sin responder. Con menos, el ejecutor espera entre dos lotes.
const FLIGHTS: usize = 3;
/// Segundos de cada lote a la mejor velocidad del ejecutor. Uno más largo tarda
/// más en corregir un reparto mal calculado, y uno más corto gasta más en copias.
const SHORT: f64 = 0.004;
const LONG: f64 = 0.012;
/// Partes de lo que le queda al ejecutor. Un lote no baja de una de ellas, para
/// que una velocidad mal medida no lo deje en casi nada.
const PARTS: f64 = 8.;
/// Unidades que se terminan de una vez.
const SHARE: usize = 8;
/// Veces que un dibujo cede un núcleo a un dispositivo que está arrancando. Cada
/// una dura medio milisegundo. Uno que no termine de arrancar no debe frenarlo.
const COURTESY: usize = 500;

/// Un lote enviado. Lo comparten los hilos y la respuesta del ejecutor.
struct Flight {
    units: Range<usize>,
    rounds: Arc<Rounds>,
    /// Muestras válidas anteriores a cada unidad, y el total al final.
    starts: OnceLock<Vec<usize>>,
    states: OnceLock<Vec<u32>>,
    failure: OnceLock<Failure>,
}
impl Flight {
    fn answer(&self, outcome: centollo_gpu::Outcome) {
        let _ = match outcome {
            Ok((states, _)) if states.len() == self.sent() && self.rounds.returns(&states) => {
                self.states.set(states).map_err(drop)
            }
            Ok(_) => self.failure.set(Failure::Wrong).map_err(drop),
            Err(failure) => self.failure.set(failure).map_err(drop),
        };
    }
    fn flying(&self) -> bool {
        self.states.get().is_none() && self.failure.get().is_none()
    }
    /// Muestras que se entregaron al ejecutor. Un lote sin ninguna válida lo
    /// resuelve la CPU sin enviarlo.
    fn sent(&self) -> usize {
        let last = self.starts.get().and_then(|s| s.last());
        last.copied().unwrap_or(0)
    }
    /// Resultado de una unidad, si ha llegado.
    fn unit(&self, unit: usize) -> Option<&[u32]> {
        let (states, starts) = (self.states.get()?, self.starts.get()?);
        let i = unit - self.units.start;
        states.get(*starts.get(i)?..*starts.get(i + 1)?)
    }
}
struct Lot {
    flight: Arc<Flight>,
    /// Memoria del resultado, que se conserva hasta el final del dibujo.
    lease: Lease,
    refused: bool,
    /// Próxima unidad que se termina y próxima que se repite.
    finish: usize,
    repeat: usize,
}

type Pixels<'a> = &'a mut [[u8; 4]];
struct Queue<'a> {
    cells: Vec<Option<Pixels<'a>>>,
    front: usize,
    back: usize,
    lots: Vec<Lot>,
    /// Lotes en vuelo que se permiten. Baja si el ejecutor está lleno.
    flights: usize,
    refused: u64,
    sending: bool,
    failed: bool,
    /// Un hilo está cediendo su núcleo, y veces que se ha hecho.
    ceded: bool,
    courtesy: usize,
    fallback: Option<Fallback>,
    /// Píxeles que ha resuelto la CPU, muestras válidas entre ellos y tiempo
    /// sumado de sus hilos.
    computed: usize,
    evaluated: usize,
    busy: Duration,
}
enum Task<'a> {
    Send(Arc<Flight>, Lease),
    Finish(Arc<Flight>, Vec<(usize, Pixels<'a>)>),
    /// Con lote, la unidad se repite mientras no llegue su resultado.
    Compute(usize, Pixels<'a>, Option<Arc<Flight>>),
    /// Solo cuando se mide el prefijo completo en la GPU.
    Wait,
    /// Deja libre un núcleo durante un momento.
    Cede,
}
type Lease = Option<crate::native::budget::Reservation>;

struct Split<'a> {
    field: &'a Field<'a>,
    doc: &'a Document,
    offer: &'a Offer,
    unit: usize,
    total: usize,
    workers: usize,
    /// Los hilos ocupan todos los núcleos.
    crowded: bool,
    stop: &'a (dyn Fn() -> bool + Sync),
    cancel: Arc<AtomicBool>,
    queue: Mutex<Queue<'a>>,
    used: AtomicU64,
    recovered: AtomicU64,
}

/// Dibuja con la ayuda del ejecutor. Falso si el trabajo no se reparte.
pub(super) fn raster(
    field: &Field,
    unit: usize,
    workers: usize,
    output: &mut [[u8; 4]],
    (doc, link): (&Document, &Link),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<bool> {
    let Some(length) = field.batch.length() else {
        return Ok(false);
    };
    let total = output.len();
    let mut constants = None;
    let rounds = || {
        constants = doc.reserve(4 * length).ok()?;
        field.batch.rounds()
    };
    let Some(offer) = link.offer(length, total, workers, rounds) else {
        return Ok(false);
    };
    let cells: Vec<_> = output.chunks_mut(unit).map(Some).collect();
    let split = Split {
        field,
        doc,
        offer: &offer,
        unit,
        total,
        workers,
        crowded: workers > 1 && workers >= crate::workers::maximum().min(32),
        stop,
        cancel: Arc::default(),
        queue: Mutex::new(Queue {
            front: 0,
            back: cells.len(),
            cells,
            lots: vec![],
            flights: FLIGHTS,
            refused: 0,
            sending: true,
            failed: false,
            ceded: false,
            courtesy: 0,
            fallback: None,
            computed: 0,
            evaluated: 0,
            busy: Duration::ZERO,
        }),
        used: AtomicU64::new(0),
        recovered: AtomicU64::new(0),
    };
    let result = everywhere(workers, &|| split.work());
    let cancelled = matches!(result, Err(Error::Cancelled));
    link.record(&offer, split.close(cancelled));
    drop(constants);
    result.map(|()| true)
}

impl<'a> Split<'a> {
    fn queue(&self) -> MutexGuard<'_, Queue<'a>> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn work(&self) -> Result<()> {
        let _stage = stage(Stage::Shade);
        let result = self.serve();
        if result.is_err() {
            self.queue().failed = true;
        }
        result
    }
    fn serve(&self) -> Result<()> {
        while let Some(task) = self.next() {
            if (self.stop)() {
                return Err(Error::Cancelled);
            }
            match task {
                Task::Send(flight, lease) => self.send(&flight, lease),
                Task::Finish(flight, list) => {
                    for (unit, pixels) in list {
                        self.finish(&flight, unit, pixels)?
                    }
                }
                Task::Compute(unit, pixels, None) => {
                    let start = Instant::now();
                    let valid = self.field.compute(unit * self.unit, pixels, self.stop)?;
                    let mut queue = self.queue();
                    queue.computed += pixels.len();
                    queue.evaluated += valid;
                    queue.busy += start.elapsed();
                }
                Task::Compute(unit, pixels, Some(flight)) => {
                    let arrived = || flight.states.get().is_some();
                    let stop = || (self.stop)() || arrived();
                    match self.field.compute(unit * self.unit, pixels, &stop) {
                        Err(Error::Cancelled) if !(self.stop)() && arrived() => {
                            self.finish(&flight, unit, pixels)?
                        }
                        Ok(_) => {
                            let count = pixels.len() as u64;
                            self.recovered.fetch_add(count, Ordering::Relaxed);
                        }
                        Err(e) => return Err(e),
                    }
                }
                // Un proceso aislado puede no admitir la llamada de `sleep`.
                Task::Wait => std::thread::park_timeout(Duration::from_micros(50)),
                Task::Cede => {
                    std::thread::park_timeout(Duration::from_micros(500));
                    self.queue().ceded = false;
                }
            }
        }
        Ok(())
    }

    /// Siguiente tarea útil. Sin ninguna, el hilo ha terminado, aunque queden
    /// unidades en manos de otros.
    fn next(&self) -> Option<Task<'a>> {
        let mut guard = self.queue();
        let queue = &mut *guard;
        if queue.failed {
            return None;
        }
        self.reclaim(queue);
        for lot in &mut queue.lots {
            if lot.refused {
                continue;
            }
            if let Some(&failure) = lot.flight.failure.get() {
                // Sus unidades quedan para la CPU, sin otro intento.
                queue.sending = false;
                queue.fallback = Some(Fallback::Failed(failure));
            } else if lot.flight.states.get().is_some() {
                let mut list = vec![];
                while lot.finish < lot.flight.units.end && list.len() < SHARE {
                    list.extend(queue.cells[lot.finish].take().map(|p| (lot.finish, p)));
                    lot.finish += 1;
                }
                if !list.is_empty() {
                    return Some(Task::Finish(lot.flight.clone(), list));
                }
            }
        }
        if queue.sending
            && let Some((flight, lease)) = self.claim(queue)
        {
            return Some(Task::Send(flight, lease));
        }
        // Con todos los núcleos ocupados, el controlador tarda hasta el triple en
        // arrancar. Un hilo le deja el suyo mientras quede trabajo.
        if self.crowded
            && !queue.ceded
            && queue.courtesy < COURTESY
            && queue.sending
            && queue.front < queue.back
            && self.offer.executor.status() == Status::Starting
        {
            queue.ceded = true;
            queue.courtesy += 1;
            return Some(Task::Cede);
        }
        // Al terminar todo lo enviado, la CPU calcula lo que no se admitió.
        if queue.sending
            && self.offer.exclusive
            && (queue.front < queue.back || queue.lots.iter().any(|l| l.flight.flying()))
        {
            return Some(Task::Wait);
        }
        while queue.front < queue.back {
            queue.front += 1;
            if let Some(pixels) = queue.cells[queue.front - 1].take() {
                return Some(Task::Compute(queue.front - 1, pixels, None));
            }
        }
        // Lo último que se envió es lo que más tardará en llegar.
        for lot in queue.lots.iter_mut().rev() {
            while lot.repeat < lot.flight.units.end {
                lot.repeat += 1;
                if let Some(pixels) = queue.cells[lot.repeat - 1].take() {
                    let flight = Some(lot.flight.clone());
                    return Some(Task::Compute(lot.repeat - 1, pixels, flight));
                }
            }
        }
        None
    }

    /// Recupera los lotes que no cabían en el ejecutor, lleno con los de otros
    /// dibujos. No es un fallo, pero conviene pedirle menos a la vez.
    fn reclaim(&self, queue: &mut Queue<'a>) {
        let full = |l: &Lot| !l.refused && l.flight.failure.get() == Some(&Failure::Busy);
        while let Some(i) = queue.lots.iter().position(full) {
            queue.refused += 1;
            // Entre dos vueltas puede enviarse uno más de los que se admiten.
            queue.flights = queue.flights.saturating_sub(1);
            if queue.flights == 0 {
                queue.sending = false;
                queue.fallback = Some(Fallback::Failed(Failure::Busy));
            }
            let units = queue.lots[i].flight.units.clone();
            if units.start == queue.back {
                queue.back = units.end;
                queue.lots.remove(i);
            } else {
                // Después se apartó otro. Estas quedan para la CPU.
                queue.lots[i].refused = true;
                queue.lots[i].lease = None;
            }
        }
    }

    /// Aparta unidades del final si el ejecutor puede devolverlas antes de que
    /// la CPU llegue a ellas.
    fn claim(&self, queue: &mut Queue<'a>) -> Option<(Arc<Flight>, Lease)> {
        if queue.front >= queue.back {
            return None;
        }
        let flying = queue.lots.iter().filter(|l| l.flight.flying());
        let (count, units) = flying.fold((0, 0), |(n, u), l| (n + 1, u + l.flight.units.len()));
        if count >= queue.flights {
            return None;
        }
        let capacity = match self.offer.executor.status() {
            Status::Ready(c) if c.samples < self.unit => {
                return self.give_up(queue, centollo_gpu::Reason::Limits);
            }
            Status::Ready(c) if c.validated || self.offer.any => c,
            Status::Idle | Status::Starting => return None,
            Status::Ready(_) => return self.give_up(queue, centollo_gpu::Reason::Unvalidated),
            Status::Off(reason) => return self.give_up(queue, reason),
        };
        // Un ejecutor ajeno puede anunciar cualquier velocidad.
        let length = self.offer.rounds.len() as f64;
        let device = capacity.rate.max(1.) / length;
        let thread = if queue.busy.is_zero() {
            self.offer.rate / length
        } else {
            queue.computed as f64 / queue.busy.as_secs_f64()
        };
        let cpu = thread * self.workers as f64;
        let samples = |units: usize| (units * self.unit) as f64;
        let free = samples(queue.back - queue.front);
        let most = if self.offer.exclusive {
            free
        } else {
            // La parte con la que los dos terminarían a la vez.
            let ahead = capacity.overhead.as_secs_f64() + samples(units) / device;
            (free / cpu - ahead) / (device.recip() + cpu.recip())
        };
        // El tamaño sale de la mejor velocidad. Con la actual, un retraso fijo por
        // lote lo encogería, pesaría más en el siguiente y acabaría dejando la
        // GPU sin trabajo. Con la mitad de lo que queda, un lote se prepara
        // mientras se calcula otro.
        let peak = capacity.peak / length;
        let lot = (most / 2.).max(peak * SHORT).min(peak * LONG);
        let lot = lot.max(most / PARTS);
        let most = most.min(lot.max(self.unit as f64));
        let units = (most.min(capacity.samples as f64) / self.unit as f64) as usize;
        let mut units = units.min(queue.back - queue.front);
        while units > 0 {
            // Un estado de ida, que se suelta con el lote, y otro de vuelta por
            // muestra.
            let reserve = || self.doc.reserve(units * self.unit * 4);
            if let (Ok(lease), Ok(result)) = (reserve(), reserve()) {
                let units = queue.back - units..queue.back;
                queue.back = units.start;
                let flight = Arc::new(Flight {
                    units: units.clone(),
                    rounds: self.offer.rounds.clone(),
                    starts: OnceLock::new(),
                    states: OnceLock::new(),
                    failure: OnceLock::new(),
                });
                queue.lots.push(Lot {
                    flight: flight.clone(),
                    lease: result,
                    refused: false,
                    finish: units.start,
                    repeat: units.start,
                });
                return Some((flight, lease));
            }
            units /= 2;
            if units == 0 {
                queue.sending = false;
                queue.fallback = Some(Fallback::Memory);
            }
        }
        None
    }
    fn give_up<T>(&self, queue: &mut Queue<'a>, reason: centollo_gpu::Reason) -> Option<T> {
        queue.sending = false;
        queue.fallback = Some(Fallback::Unavailable(reason));
        None
    }

    fn send(&self, flight: &Arc<Flight>, lease: Lease) {
        let range = |unit: usize| unit * self.unit..((unit + 1) * self.unit).min(self.total);
        let mut states = Vec::with_capacity(flight.units.len() * self.unit);
        let mut starts = Vec::with_capacity(flight.units.len() + 1);
        for unit in flight.units.clone() {
            starts.push(states.len());
            let range = range(unit);
            let Field { function, grid, .. } = self.field;
            let points = function.points(grid, range.start).take(range.len());
            states.extend(points.flatten().map(|p| self.field.batch.pack(p)));
        }
        starts.push(states.len());
        let _ = flight.starts.set(starts);
        if states.is_empty() {
            // El sombreado no cubre estas filas.
            let _ = flight.states.set(states);
            return;
        }
        let reply = flight.clone();
        let batch = Batch {
            rounds: self.offer.rounds.clone(),
            states,
            cancel: self.cancel.clone(),
            lease: lease.map(|l| Box::new(l) as Box<dyn Send>),
        };
        let reply = Reply::new(move |outcome| reply.answer(outcome));
        self.offer.executor.submit(batch, reply);
    }
    fn finish(&self, flight: &Flight, unit: usize, pixels: Pixels<'a>) -> Result<()> {
        let states = flight.unit(unit).ok_or(Error::Render)?;
        let count = pixels.len() as u64;
        self.field.complete(unit * self.unit, pixels, states)?;
        if flight.sent() > 0 {
            self.used.fetch_add(count, Ordering::Relaxed);
        } else {
            self.queue().computed += pixels.len();
        }
        Ok(())
    }

    /// Retira lo que siga en el ejecutor y resume el dibujo.
    fn close(self, cancelled: bool) -> Outcome {
        self.cancel.store(true, Ordering::Relaxed);
        let queue = self.queue.into_inner().unwrap_or_else(|e| e.into_inner());
        let used = self.used.into_inner();
        let flights = || {
            queue
                .lots
                .iter()
                .filter(|l| !l.refused)
                .map(|l| &l.flight)
                .filter(|f| f.sent() > 0)
        };
        if flights().any(|f| f.flying()) {
            self.offer.executor.discard();
        }
        // Retirar un lote, o que no quepa, no es un fallo de la GPU.
        let broken = |f: &&Arc<Flight>| {
            let harmless = [Failure::Cancelled, Failure::Busy];
            f.failure.get().is_some_and(|f| !harmless.contains(f))
        };
        let batches = flights().count();
        let arrived = flights().filter(|f| f.states.get().is_some());
        let size = |f: &Arc<Flight>| {
            let end = (f.units.end * self.unit).min(self.total);
            (end - f.units.start * self.unit) as u64
        };
        let constants = if batches > 0 {
            self.offer.rounds.len()
        } else {
            0
        };
        let starting = matches!(
            self.offer.executor.status(),
            Status::Idle | Status::Starting
        );
        Outcome {
            cancelled,
            batches: batches as u64 + queue.refused,
            used,
            recovered: self.recovered.into_inner(),
            discarded: arrived.clone().map(size).sum::<u64>() - used,
            cpu: queue.computed as u64,
            sent: 4 * (flights().map(|f| f.sent()).sum::<usize>() + constants) as u64,
            received: 4 * arrived
                .map(|f| f.states.get().map_or(0, Vec::len) as u64)
                .sum::<u64>(),
            failures: flights().filter(broken).count() as u64,
            fallback: queue.fallback.or(match batches {
                0 if queue.refused > 0 => Some(Fallback::Failed(Failure::Busy)),
                0 if starting => Some(Fallback::Starting),
                0 => Some(Fallback::Small),
                _ => None,
            }),
            rate: (queue.evaluated > 0 && !queue.busy.is_zero()).then(|| {
                let thread = queue.evaluated as f64 / queue.busy.as_secs_f64();
                thread * self.offer.rounds.len() as f64
            }),
        }
    }
}
