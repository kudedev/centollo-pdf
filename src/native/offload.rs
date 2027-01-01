//! Uso opcional de una GPU para los sombreados que calculan enteros.
//!
//! El motor no conoce ningún dispositivo. Entrega lotes a un ejecutor y sigue
//! trabajando en la CPU, así que una página termina aunque este falte, falle o
//! no responda. El resultado es el mismo byte a byte.
use super::Renderer;
use crate::limits;
use centollo_gpu::{Executor, Failure, Info, Policy, Reason, Rounds, Status};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Uso de la GPU en un renderizador.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Acceleration {
    /// Solo dispositivos con una medición que justifica su uso, y solo si la
    /// página da trabajo suficiente.
    #[default]
    Auto,
    /// No consulta ningún ejecutor.
    Cpu,
    /// Cualquier GPU compatible, también para dibujos pequeños.
    PreferGpu,
}

/// Motivo por el que un sombreado se quedó en la CPU o volvió a ella.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fallback {
    /// El renderizador está en modo `Cpu`.
    Disabled,
    /// No hay ejecutor. Falta la característica `gpu` o llamar a `set_executor`.
    Missing,
    /// El trabajo no compensa el coste de usar la GPU.
    Small,
    /// La CPU terminó antes de que el dispositivo estuviera listo.
    Starting,
    /// El dispositivo no se puede usar.
    Unavailable(Reason),
    /// Un lote falló y la CPU repitió su parte.
    Failed(Failure),
    /// En varios dibujos seguidos no llegó ningún resultado a tiempo.
    Unproductive,
    /// El presupuesto de memoria no admite ni el lote más pequeño.
    Memory,
}

/// Trabajo de la GPU acumulado por un renderizador. Las muestras son píxeles.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct AccelerationStats {
    /// Sombreados que la GPU sabe calcular.
    pub candidates: u64,
    /// Lotes enviados.
    pub batches: u64,
    /// Muestras de la imagen calculadas por la GPU.
    pub used: u64,
    /// Muestras enviadas que acabó calculando la CPU.
    pub recovered: u64,
    /// Resultados correctos que llegaron cuando ya no hacían falta.
    pub discarded: u64,
    /// Muestras que solo calculó la CPU.
    pub cpu: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub failures: u64,
    /// Causa de la última vuelta a la CPU.
    pub fallback: Option<Fallback>,
    /// Dispositivo efectivo, cuando se conoce.
    pub device: Option<Info>,
}

/// Tiempo de CPU acumulado que justifica arrancar un dispositivo.
const COLD: Duration = Duration::from_millis(250);
/// Tiempo de CPU de un dibujo por debajo del cual no compensa ni uno ya listo.
const WARM: Duration = Duration::from_millis(8);
/// Con menos rondas, preparar y terminar una muestra cuesta casi lo mismo que
/// calcularla.
const ROUNDS: usize = 4096;
/// Dibujos seguidos sin ningún resultado aprovechado.
const STRIKES: u32 = 3;
/// Dibujos que se hacen después sin él, antes de volver a probar.
const PAUSE: u32 = 16;
/// Rondas por segundo de un hilo antes de medirlo.
const THREAD: f64 = if cfg!(feature = "simd") { 8e9 } else { 1e9 };

struct State {
    stats: AccelerationStats,
    demand: Duration,
    strikes: u32,
    /// Rondas por segundo de un hilo de CPU.
    rate: f64,
}
/// Lo que un renderizador recuerda de su ejecutor.
pub(super) struct Link {
    mode: Acceleration,
    /// Envía todo a la GPU, para medir el prefijo completo en ella.
    exclusive: bool,
    custom: Option<Arc<dyn Executor>>,
    #[cfg(feature = "gpu")]
    own: std::sync::OnceLock<Lease>,
    state: Mutex<State>,
}
impl Default for Link {
    fn default() -> Self {
        Self {
            mode: Acceleration::default(),
            exclusive: false,
            custom: None,
            #[cfg(feature = "gpu")]
            own: Default::default(),
            state: Mutex::new(State {
                stats: AccelerationStats::default(),
                demand: Duration::ZERO,
                strikes: 0,
                rate: THREAD,
            }),
        }
    }
}

/// Trabajo que se puede repartir con un ejecutor.
pub(super) struct Offer {
    pub executor: Arc<dyn Executor>,
    pub rounds: Arc<Rounds>,
    /// Acepta también dispositivos sin validar.
    pub any: bool,
    pub exclusive: bool,
    /// Rondas por segundo de un hilo de CPU, medidas en dibujos anteriores.
    pub rate: f64,
}
/// Resumen de un dibujo repartido.
#[derive(Default)]
pub(super) struct Outcome {
    pub batches: u64,
    pub used: u64,
    pub recovered: u64,
    pub discarded: u64,
    pub cpu: u64,
    pub sent: u64,
    pub received: u64,
    pub failures: u64,
    pub fallback: Option<Fallback>,
    pub rate: Option<f64>,
    /// El dibujo se canceló, así que no dice nada del ejecutor.
    pub cancelled: bool,
}

impl Link {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn executor(&self) -> Option<Arc<dyn Executor>> {
        if let Some(custom) = &self.custom {
            return Some(custom.clone());
        }
        #[cfg(feature = "gpu")]
        return Some(self.own.get_or_init(Lease::new).0.clone());
        #[cfg(not(feature = "gpu"))]
        None
    }
    fn forced(&self) -> bool {
        self.exclusive || self.mode == Acceleration::PreferGpu
    }
    fn policy(&self) -> Policy {
        if self.forced() {
            Policy::Any
        } else {
            Policy::Validated
        }
    }
    /// Arranca el dispositivo antes de analizar un programa que promete trabajo.
    /// Solo mira cuántos restos calcula al principio, así que puede equivocarse.
    /// Quien decide si se usa sigue siendo `offer`.
    pub(super) fn foresee(&self, program: &[u8], samples: usize, workers: usize) {
        if self.mode == Acceleration::Cpu {
            return;
        }
        let head = &program[..program.len().min(limits::PROMISE)];
        let found = head.windows(3).filter(|w| w == b"mod").count();
        let length = found as f64 * (program.len() as f64 / head.len().max(1) as f64);
        let state = self.state();
        let work = length * samples as f64;
        let estimate = Duration::from_secs_f64(work / (state.rate * workers as f64));
        let enough = length >= ROUNDS as f64 && estimate >= WARM && state.demand + estimate >= COLD;
        if found == 0 || !(enough || self.forced()) || state.strikes >= STRIKES {
            return;
        }
        if let Some(executor) = self.executor()
            && !matches!(executor.status(), Status::Ready(_))
        {
            executor.prepare(self.policy());
        }
    }
    /// Decide si conviene contar con el ejecutor y lo prepara. Las constantes
    /// solo se copian si alguien puede llegar a usarlas.
    pub(super) fn offer(
        &self,
        length: usize,
        samples: usize,
        workers: usize,
        rounds: impl FnOnce() -> Option<Rounds>,
    ) -> Option<Offer> {
        let mut state = self.state();
        state.stats.candidates += 1;
        let refuse = |state: &mut State, why| {
            state.stats.fallback = Some(why);
            state.stats.cpu += samples as u64;
            None
        };
        if self.mode == Acceleration::Cpu {
            return refuse(&mut state, Fallback::Disabled);
        }
        let forced = self.forced();
        let work = length as f64 * samples as f64;
        let estimate = Duration::from_secs_f64(work / (state.rate * workers as f64));
        // Los dibujos pequeños tampoco cuentan para arrancar, porque después
        // seguirían en la CPU.
        if (length < ROUNDS || estimate < WARM) && !forced {
            return refuse(&mut state, Fallback::Small);
        }
        if state.strikes >= STRIKES {
            state.strikes += 1;
            if state.strikes < STRIKES + PAUSE {
                return refuse(&mut state, Fallback::Unproductive);
            }
            // Otro dibujo sin provecho empieza una pausa nueva.
            state.strikes = STRIKES - 1;
        }
        let Some(executor) = self.executor() else {
            return refuse(&mut state, Fallback::Missing);
        };
        match executor.status() {
            Status::Ready(_) => {}
            // Puede haberse quedado en reposo a mitad del arranque.
            Status::Starting => executor.prepare(self.policy()),
            _ => {
                // Varios dibujos medianos también amortizan el arranque.
                state.demand += estimate;
                if state.demand < COLD && !forced {
                    return refuse(&mut state, Fallback::Small);
                }
                executor.prepare(self.policy());
                if let Status::Off(reason) = executor.status() {
                    return refuse(&mut state, Fallback::Unavailable(reason));
                }
            }
        }
        let rate = state.rate;
        drop(state);
        let Some(rounds) = rounds() else {
            return refuse(&mut self.state(), Fallback::Memory);
        };
        Some(Offer {
            executor,
            rounds: Arc::new(rounds),
            any: forced,
            exclusive: self.exclusive,
            rate,
        })
    }
    pub(super) fn record(&self, offer: &Offer, outcome: Outcome) {
        let mut state = self.state();
        if outcome.used > 0 {
            state.strikes = 0;
        } else if outcome.batches > 0 && !outcome.cancelled {
            state.strikes += 1;
        }
        if let Some(rate) = outcome.rate {
            state.rate = rate;
        }
        let stats = &mut state.stats;
        stats.batches += outcome.batches;
        stats.used += outcome.used;
        stats.recovered += outcome.recovered;
        stats.discarded += outcome.discarded;
        stats.cpu += outcome.cpu;
        stats.bytes_sent += outcome.sent;
        stats.bytes_received += outcome.received;
        stats.failures += outcome.failures;
        if outcome.fallback.is_some() {
            stats.fallback = outcome.fallback;
        }
        if let Some(info) = offer.executor.info() {
            stats.device = Some(info);
        }
    }
}

impl Renderer {
    /// Elige cuándo se usa la GPU. No cambia los píxeles, solo quién los calcula.
    /// Se puede cambiar entre dos dibujos sin perder lo medido.
    pub fn set_acceleration(&mut self, mode: Acceleration) {
        self.memory.link.mode = mode;
    }
    /// Usa este ejecutor en lugar del dispositivo común del proceso. Permite
    /// tener la GPU en otro proceso o compartir la que ya usa el programa.
    pub fn set_executor(&mut self, executor: Arc<dyn Executor>) {
        let same = |old: &Arc<dyn Executor>| Arc::ptr_eq(old, &executor);
        if !self.memory.link.custom.as_ref().is_some_and(same) {
            self.memory.link.custom = Some(executor);
            self.memory.link.state().strikes = 0;
        }
    }
    pub fn acceleration_stats(&self) -> AccelerationStats {
        self.memory.link.state().stats.clone()
    }
    /// Deja en la GPU todo lo que admite. Solo sirve para medirla, porque
    /// mientras tanto la CPU espera.
    #[doc(hidden)]
    pub fn set_exclusive_gpu(&mut self, exclusive: bool) {
        self.memory.link.exclusive = exclusive;
    }
}

/// Uso del dispositivo común. Al soltar el último, el hilo de la GPU sale del
/// controlador, de modo que el proceso puede terminar en cualquier momento.
#[cfg(feature = "gpu")]
struct Lease(Arc<centollo_gpu::Device>);
#[cfg(feature = "gpu")]
static LEASES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "gpu")]
impl Lease {
    fn new() -> Self {
        LEASES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self(centollo_gpu::Device::shared())
    }
}
#[cfg(feature = "gpu")]
impl Drop for Lease {
    fn drop(&mut self) {
        if LEASES.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
            self.0.rest(Duration::from_secs(2));
        }
    }
}
