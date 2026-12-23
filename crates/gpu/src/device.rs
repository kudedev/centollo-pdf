//! Ejecutor sobre wgpu. Un hilo propio crea el dispositivo y lo posee, de modo
//! que ni el dibujo ni la interfaz esperan al controlador.
use crate::{
    Batch, Capacity, Executor, Failure, Info, Kind, MAX_ROUNDS, MAX_SAMPLES, Outcome, Policy,
    Reason, Reply, Rounds, Startup, Status, Term, Times, pack,
};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wgpu::{Backend, Backends, BufferUsages as Usage};

/// Rondas que recorre cada vuelta del programa.
const STRIDE: usize = 16;
const GROUP: u32 = 64;
/// Plazo para cerrar el dispositivo al soltarlo.
const FAREWELL: Duration = Duration::from_secs(5);
/// Tiempo sin lotes tras el que se devuelven los búferes.
const REST: Duration = Duration::from_secs(2);
/// Lotes que esperan turno, de todos los dibujos a la vez.
const WAITING: usize = 8;
/// Reinicios que se intentan tras perder el dispositivo.
const RESTARTS: usize = 2;

/// Nombre del adaptador que acepta todo y no calcula. Solo existe si wgpu se
/// compila con él.
const NOOP: &str = "noop";

/// Combinaciones con una medición completa que cumple los criterios de
/// activación. El resto solo se usa cuando el anfitrión lo pide.
const VALIDATED: &[Validated] = &[
    Validated {
        // Medida en una RTX 4090. Mesa ofrece otro controlador para las mismas
        // tarjetas, que no está medido.
        system: "linux",
        backend: Backend::Vulkan,
        vendor: 0x10de,
        kind: Kind::Discrete,
        driver: "NVIDIA",
    },
    Validated {
        // Medida en la gráfica integrada de un i9-14900K.
        system: "linux",
        backend: Backend::Vulkan,
        vendor: 0x8086,
        kind: Kind::Integrated,
        driver: "Intel open-source Mesa driver",
    },
];
struct Validated {
    system: &'static str,
    backend: Backend,
    /// Identificador PCI del fabricante.
    vendor: u32,
    kind: Kind,
    /// Comienzo del nombre del controlador.
    driver: &'static str,
}

/// Dispositivo que ya tiene abierto el anfitrión. Sus límites deben admitir un
/// búfer de 8 MiB. El anfitrión conserva sus avisos de error y su cierre.
#[derive(Clone, Debug)]
pub struct Host {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// Preferencias del anfitrión para elegir y usar el dispositivo.
#[derive(Clone, Debug)]
pub struct Choice {
    /// Parte del nombre del adaptador. Un adaptador por software solo se usa
    /// si se pide de este modo.
    pub name: Option<String>,
    /// Usa este dispositivo en lugar de abrir otro.
    pub host: Option<Host>,
    /// Duración que se busca en cada envío. Conviene reducirla a 4 ms si la
    /// misma GPU presenta una interfaz.
    pub slice: Duration,
    /// Sin respuesta durante este tiempo, se da la GPU por detenida.
    pub patience: Duration,
}
impl Default for Choice {
    fn default() -> Self {
        Self {
            name: None,
            host: None,
            slice: Duration::from_millis(8),
            patience: Duration::from_secs(5),
        }
    }
}

/// Situación del hilo que posee el dispositivo.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Absent,
    /// Puede estar dentro del controlador.
    Working,
    /// Espera lotes fuera del controlador.
    Waiting,
    /// Detenido fuera del controlador por orden del anfitrión.
    Parked,
    /// Ha soltado el dispositivo y termina.
    Ended,
}
/// Lo que el anfitrión pide al hilo.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Run,
    /// Nadie usa la GPU por ahora. Basta otra petición para seguir.
    Rest,
    /// El proceso va a terminar.
    Park,
    /// El anfitrión ya no quiere el dispositivo.
    Destroy,
}
impl Order {
    fn closing(self) -> bool {
        matches!(self, Self::Park | Self::Destroy)
    }
}
struct State {
    status: Status,
    wanted: Option<Policy>,
    info: Option<Info>,
    queue: VecDeque<(Batch, Reply, Instant)>,
    phase: Phase,
    order: Order,
    trim: bool,
    losses: usize,
    patience: Duration,
}
struct Shared {
    choice: Choice,
    state: Mutex<State>,
    wake: Condvar,
    /// Interrumpe el lote en curso entre dos envíos.
    halt: AtomicBool,
    /// Pierde el dispositivo en su próximo uso, para las pruebas.
    lose: AtomicBool,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn enter(&self, phase: Phase) {
        self.lock().phase = phase;
        self.wake.notify_all();
    }
    /// Descarta el dispositivo. Devuelve los lotes que esperaban turno, que
    /// avisan de la pérdida al soltarse.
    fn retire(&self, reason: Reason) -> VecDeque<(Batch, Reply, Instant)> {
        let mut state = self.lock();
        if state.order.closing() {
            return VecDeque::new();
        }
        state.losses += 1;
        state.status = Status::Off(reason);
        std::mem::take(&mut state.queue)
    }
    /// Punto entre dos llamadas al controlador en el que el proceso puede
    /// terminar. Salir con otro hilo dentro del controlador puede bloquear o
    /// abortar el proceso, así que este espera aquí hasta que lo vuelvan a
    /// necesitar. Con `Park` ya no sale nunca.
    fn checkpoint(&self) {
        let mut state = self.lock();
        while matches!(state.order, Order::Rest | Order::Park) {
            state.phase = Phase::Parked;
            self.wake.notify_all();
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.phase = Phase::Working;
    }
    /// Espera a que el hilo cumpla la condición. Falso si se agota el plazo.
    fn wait(&self, timeout: Duration, ready: impl Fn(&State) -> bool) -> bool {
        let (_state, result) = self
            .wake
            .wait_timeout_while(self.lock(), timeout, |s| !ready(s))
            .unwrap_or_else(|e| e.into_inner());
        !result.timed_out()
    }
}

/// GPU del equipo. Crearlo no toca el controlador. Solo se arranca al pedir su
/// preparación y sirve a todos los documentos del proceso.
pub struct Device {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}
static COMMON: OnceLock<Arc<Device>> = OnceLock::new();
impl Device {
    pub fn new(choice: Choice) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    status: Status::Idle,
                    wanted: None,
                    info: None,
                    queue: VecDeque::new(),
                    phase: Phase::Absent,
                    order: Order::Run,
                    trim: false,
                    losses: 0,
                    patience: choice.patience,
                }),
                choice,
                wake: Condvar::new(),
                halt: AtomicBool::new(false),
                lose: AtomicBool::new(false),
            }),
            thread: Mutex::new(None),
        }
    }

    /// Dispositivo común del proceso.
    pub fn shared() -> Arc<Self> {
        COMMON
            .get_or_init(|| Arc::new(Self::new(Choice::default())))
            .clone()
    }

    /// Detiene el dispositivo común, si llegó a usarse.
    pub fn stop_shared(timeout: Duration) -> bool {
        COMMON.get().is_none_or(|device| device.stop(timeout))
    }
    /// Deja en reposo el dispositivo común, si llegó a usarse.
    pub fn rest_shared(timeout: Duration) -> bool {
        COMMON.get().is_none_or(|device| device.rest(timeout))
    }

    /// Espera a que termine la preparación y se vacíe la cola. Devuelve falso
    /// si se agota el plazo.
    pub fn settle(&self, timeout: Duration) -> bool {
        self.shared.wait(timeout, |s| {
            s.phase != Phase::Working && s.queue.is_empty() && s.status != Status::Starting
        })
    }

    /// Devuelve la memoria y espera a que el hilo quede fuera del controlador,
    /// también si todavía estaba arrancando. Conviene llamarlo cuando ya no
    /// quedan documentos. El siguiente uso lo reanuda. Devuelve falso si se
    /// agota el plazo.
    pub fn rest(&self, timeout: Duration) -> bool {
        let mut state = self.shared.lock();
        if state.order == Order::Run {
            state.order = Order::Rest;
        }
        drop(state);
        self.shared.wake.notify_all();
        self.shared.wait(timeout, |s| {
            s.order == Order::Run || !matches!(s.phase, Phase::Working | Phase::Waiting)
        })
    }

    /// Detiene el hilo fuera del controlador, sin destruir el dispositivo. Hay
    /// que llamarlo antes de `std::process::exit` y al final de `main` si queda
    /// algún documento abierto. Devuelve falso si el controlador no responde.
    pub fn stop(&self, timeout: Duration) -> bool {
        self.finish(Order::Park, timeout)
    }

    /// Pierde el dispositivo en su próximo uso, para probar a quien depende de él.
    #[doc(hidden)]
    pub fn lose(&self) {
        self.shared.lose.store(true, Ordering::Release);
    }
    #[doc(hidden)]
    pub fn set_patience(&self, patience: Duration) {
        self.shared.lock().patience = patience;
    }

    fn finish(&self, order: Order, timeout: Duration) -> bool {
        let queue = {
            let mut state = self.shared.lock();
            if !state.order.closing() {
                state.order = order;
                state.status = Status::Off(Reason::Closed);
            }
            std::mem::take(&mut state.queue)
        };
        self.shared.halt.store(true, Ordering::Release);
        drop(queue);
        self.shared.wake.notify_all();
        // Uno en reposo todavía tiene que soltar el dispositivo. Solo el que se
        // detuvo para siempre se queda como está.
        let quiet = |s: &State| match s.phase {
            Phase::Absent | Phase::Ended => true,
            Phase::Parked => s.order == Order::Park,
            Phase::Working | Phase::Waiting => false,
        };
        if !self.shared.wait(timeout, quiet) {
            return false;
        }
        // Un hilo que termina todavía ejecuta los destructores del controlador.
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if self.shared.lock().phase == Phase::Ended
            && let Some(thread) = thread.take()
        {
            let _ = thread.join();
        }
        true
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        let thread = self.thread.get_mut().unwrap_or_else(|e| e.into_inner());
        // La respuesta de un lote puede llevar la última referencia. Entonces
        // este es el hilo del dispositivo, que no debe esperarse a sí mismo.
        let own = std::thread::current().id();
        let inside = thread.as_ref().is_some_and(|t| t.thread().id() == own);
        self.finish(
            Order::Destroy,
            if inside { Duration::ZERO } else { FAREWELL },
        );
    }
}
impl Executor for Device {
    fn prepare(&self, policy: Policy) {
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.shared.lock();
        if policy == Policy::Any || state.wanted.is_none() {
            state.wanted = Some(policy);
        }
        if state.order == Order::Rest {
            state.order = Order::Run;
            self.shared.wake.notify_all();
        }
        let retry = match state.status {
            Status::Idle => true,
            Status::Off(Reason::Unvalidated) => policy == Policy::Any,
            Status::Off(Reason::Lost) => state.losses <= RESTARTS,
            _ => false,
        };
        // Un hilo anterior puede estar soltando todavía el dispositivo.
        let free = matches!(state.phase, Phase::Absent | Phase::Ended);
        if !retry || !free || state.order.closing() {
            return;
        }
        let known = self.shared.choice.host.is_some() || plausible(VALIDATED, PCI.as_ref());
        if policy == Policy::Validated && !known {
            state.status = Status::Off(Reason::Unvalidated);
            return;
        }
        let (shared, previous) = (self.shared.clone(), thread.take());
        let builder = std::thread::Builder::new().name("centollo-gpu".into());
        let run = move || {
            // El hilo anterior todavía puede ejecutar destructores del controlador.
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            serve(&shared);
        };
        match builder.spawn(run) {
            Ok(handle) => {
                state.status = Status::Starting;
                state.phase = Phase::Working;
                *thread = Some(handle);
            }
            Err(_) => state.status = Status::Off(Reason::Startup),
        }
    }

    fn status(&self) -> Status {
        self.shared.lock().status
    }

    fn submit(&self, batch: Batch, reply: Reply) {
        let mut state = self.shared.lock();
        // Los retirados dejan su sitio. Tras un cambio de vista, los del dibujo
        // anterior no deben cerrar el paso a los del nuevo.
        let mut stale = VecDeque::new();
        if state.queue.len() >= WAITING {
            let queue = std::mem::take(&mut state.queue);
            (stale, state.queue) = queue.into_iter().partition(|(b, ..)| b.cancelled());
        }
        let refused = match state.status {
            Status::Ready(_) if batch.states.is_empty() || batch.states.len() > MAX_SAMPLES => {
                Some((reply, Failure::Rejected))
            }
            Status::Ready(_) if state.queue.len() < WAITING => {
                state.queue.push_back((batch, reply, Instant::now()));
                state.order = Order::Run;
                self.shared.wake.notify_all();
                None
            }
            Status::Ready(_) => Some((reply, Failure::Busy)),
            _ => Some((reply, Failure::Lost)),
        };
        drop(state);
        for (_, reply, _) in stale {
            reply.send(Err(Failure::Cancelled));
        }
        if let Some((reply, failure)) = refused {
            reply.send(Err(failure));
        }
    }

    fn info(&self) -> Option<Info> {
        self.shared.lock().info.clone()
    }

    fn trim(&self) {
        self.shared.lock().trim = true;
        self.shared.wake.notify_all();
    }
}

fn serve(shared: &Shared) {
    // La marca del final también se pone si algo entra en pánico, y entonces
    // nadie más respondería a los lotes.
    struct End<'a>(&'a Shared);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            let known = matches!(self.0.lock().status, Status::Off(_));
            if !known {
                drop(self.0.retire(Reason::Lost));
            }
            self.0.enter(Phase::Ended);
        }
    }
    let _end = End(shared);
    let mut engine = loop {
        let policy = shared.lock().wanted.unwrap_or(Policy::Validated);
        let started = catch_unwind(AssertUnwindSafe(|| Engine::start(shared, policy)))
            .unwrap_or(Err(Reason::Startup));
        shared.checkpoint();
        let mut state = shared.lock();
        match started {
            _ if state.order.closing() => return,
            Ok(engine) => {
                state.info = Some(engine.info.clone());
                state.status = Status::Ready(engine.capacity);
                break engine;
            }
            // Mientras tanto se ha pedido cualquier GPU.
            Err(Reason::Unvalidated) if state.wanted != Some(policy) => {}
            Err(reason) => {
                state.status = Status::Off(reason);
                return;
            }
        }
    };
    loop {
        shared.enter(Phase::Waiting);
        let mut state = shared.lock();
        let idle = |s: &mut State| s.queue.is_empty() && s.order == Order::Run && !s.trim;
        if idle(&mut state) {
            let (next, timeout) = shared
                .wake
                .wait_timeout_while(state, REST, idle)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
            state.trim |= timeout.timed_out() && engine.holds();
        }
        // Desde aquí hasta la próxima vuelta se usa el controlador.
        state.phase = Phase::Working;
        let resting = match state.order {
            Order::Destroy => return,
            Order::Park => {
                drop(state);
                shared.checkpoint();
                continue;
            }
            Order::Rest => state.queue.is_empty(),
            Order::Run => false,
        };
        if std::mem::take(&mut state.trim) || resting {
            drop(state);
            // El controlador puede avisar aquí de que ha perdido el dispositivo,
            // y wgpu lo convierte en un pánico.
            let kept = catch_unwind(AssertUnwindSafe(|| engine.release(shared)));
            let lost = !kept.unwrap_or(false);
            if lost {
                drop(shared.retire(Reason::Lost));
            }
            if lost || resting {
                shared.checkpoint();
            }
            if lost {
                return;
            }
            continue;
        }
        let Some((batch, reply, since)) = state.queue.pop_front() else {
            continue;
        };
        engine.patience = state.patience;
        drop(state);
        if batch.cancelled() {
            // Sin subirlo ni preparar nada en la GPU.
            reply.send(Err(Failure::Cancelled));
            continue;
        }
        let queue = since.elapsed();
        let outcome = catch_unwind(AssertUnwindSafe(|| engine.run(&batch, shared)))
            .unwrap_or(Err(Failure::Lost))
            .map(|(states, times)| (states, Times { queue, ..times }));
        let fatal = match outcome {
            Err(Failure::Lost) => Some(Reason::Lost),
            Err(Failure::Timeout) => Some(Reason::Stuck),
            _ => None,
        };
        let pending = fatal.map(|reason| shared.retire(reason));
        if fatal.is_none() {
            let mut state = shared.lock();
            if !state.order.closing() {
                state.status = Status::Ready(engine.capacity);
            }
        }
        reply.send(outcome);
        drop(pending);
        if fatal == Some(Reason::Stuck) {
            // El lote y los búferes de un envío sin confirmar siguen reservados
            // hasta que el controlador los suelte. Nadie espera a este hilo.
            engine.patience = Duration::from_millis(50);
            while !engine.failed() && engine.poll(None).is_err() {
                shared.checkpoint();
            }
        }
        if fatal.is_some() {
            shared.checkpoint();
            return;
        }
    }
}

/// Ejecuta unas llamadas sin que otro dispositivo del proceso esté arrancando.
/// El controlador 595 de NVIDIA cae si un hilo enumera los adaptadores mientras
/// otro crea un dispositivo. No debe contener ningún `checkpoint`.
fn alone<T>(calls: impl FnOnce() -> T) -> T {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    calls()
}

/// Los futuros de wgpu en sistemas nativos ya están resueltos al devolverse.
fn resolve<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        std::thread::yield_now();
    }
}

fn describe(adapter: &wgpu::Adapter) -> Info {
    let info = adapter.get_info();
    Info {
        backend: format!("{:?}", info.backend),
        driver: format!("{} {}", info.driver, info.driver_info)
            .trim()
            .into(),
        vendor: info.vendor,
        kind: match info.device_type {
            wgpu::DeviceType::DiscreteGpu => Kind::Discrete,
            wgpu::DeviceType::IntegratedGpu => Kind::Integrated,
            wgpu::DeviceType::VirtualGpu => Kind::Virtual,
            wgpu::DeviceType::Cpu => Kind::Software,
            wgpu::DeviceType::Other => Kind::Other,
        },
        name: info.name,
        startup: Startup::default(),
    }
}
/// Ejecuta unas llamadas y anota si alguna falla. Sirve también en un
/// dispositivo ajeno, porque solo recoge los errores de este hilo.
fn watch<T>(device: &wgpu::Device, fault: &AtomicBool, calls: impl FnOnce() -> T) -> T {
    use wgpu::ErrorFilter::{Internal, OutOfMemory, Validation};
    let scopes = [Validation, OutOfMemory, Internal].map(|f| device.push_error_scope(f));
    let value = calls();
    for scope in scopes.into_iter().rev() {
        if resolve(scope.pop()).is_some() {
            fault.store(true, Ordering::Release);
        }
    }
    value
}
/// Dispositivos PCI que publica Linux.
const PCI: &str = "/sys/bus/pci/devices";

/// Falso si en este equipo no puede haber ningún dispositivo validado. Cargar
/// los controladores solo para descartarlos cuesta unos 100 ms y 100 MiB.
fn plausible(table: &[Validated], devices: &std::path::Path) -> bool {
    let mut known = table.iter().filter(|v| v.system == std::env::consts::OS);
    if !cfg!(target_os = "linux") {
        return known.next().is_some();
    }
    let vendors: Vec<_> = known.map(|v| v.vendor).collect();
    if vendors.is_empty() {
        return false;
    }
    let Ok(devices) = std::fs::read_dir(devices) else {
        // Sin acceso a la lista, decide el propio controlador.
        return true;
    };
    let field = |device: &std::path::Path, name| {
        let text = std::fs::read_to_string(device.join(name)).ok()?;
        u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
    };
    devices.flatten().any(|device| {
        let device = device.path();
        // Clase 3, controlador de pantalla o acelerador gráfico.
        field(&device, "class").is_some_and(|class| class >> 16 == 3)
            && field(&device, "vendor").is_some_and(|v| vendors.contains(&v))
    })
}
fn validated(info: &Info) -> bool {
    VALIDATED.iter().any(|v| {
        v.system == std::env::consts::OS
            && format!("{:?}", v.backend) == info.backend
            && v.vendor == info.vendor
            && v.kind == info.kind
            && info.driver.starts_with(v.driver)
    })
}

/// Velocidad después de completar `work` rondas desde que empezó el lote. Con
/// los núcleos ocupados, el hilo se entera tarde de que acabó un envío y el
/// siguiente parece instantáneo. Contado desde el principio, ese retraso solo
/// puede dar una velocidad menor que la real.
fn pace(old: f64, work: f64, took: Duration, slice: Duration) -> f64 {
    let took = took.as_secs_f64().max(1e-6);
    let rate = work / took;
    if rate > old {
        return rate;
    }
    // Un lote muy corto mide el controlador, no la GPU.
    old + (rate - old) * (took / slice.as_secs_f64()).min(1.)
}

/// Tiempo desde la llamada anterior.
fn lap(clock: &mut Instant) -> Duration {
    std::mem::replace(clock, Instant::now()).elapsed()
}

/// Elige el adaptador antes de crear nada en él.
fn choose(shared: &Shared, policy: Policy) -> Result<(wgpu::Adapter, Info), Reason> {
    let mut clock = Instant::now();
    // Cargar los controladores es lo más caro del arranque. La instancia se
    // conserva para los reinicios.
    static INSTANCE: OnceLock<wgpu::Instance> = OnceLock::new();
    let open = |backends| {
        let mut options = wgpu::InstanceDescriptor::new_without_display_handle();
        options.backends = backends;
        options.flags = wgpu::InstanceFlags::empty();
        // Solo puede elegirse en las pruebas, porque no calcula nada.
        options.backend_options.noop.enable = backends == Backends::NOOP;
        wgpu::Instance::new(options)
    };
    let idle;
    let instance = if shared.choice.name.as_deref() == Some(NOOP) {
        idle = open(Backends::NOOP);
        &idle
    } else {
        INSTANCE.get_or_init(|| open(Backends::VULKAN | Backends::METAL | Backends::DX12))
    };
    let loading = lap(&mut clock);
    shared.checkpoint();
    let adapters = alone(|| resolve(instance.enumerate_adapters(Backends::all())));
    let mut found: Vec<_> = adapters.into_iter().map(|a| (describe(&a), a)).collect();
    let name = shared.choice.name.as_ref().map(|n| n.to_lowercase());
    found.retain(|(info, _)| match &name {
        Some(name) => info.name.to_lowercase().contains(name),
        None => info.kind != Kind::Software,
    });
    if found.is_empty() {
        return Err(Reason::Missing);
    }
    if policy == Policy::Validated {
        found.retain(|(info, _)| validated(info));
    }
    // La estable conserva el orden del sistema entre dos del mismo tipo.
    found.sort_by_key(|(info, _)| match info.kind {
        Kind::Discrete => 0,
        Kind::Integrated => 1,
        Kind::Virtual => 2,
        Kind::Other => 3,
        Kind::Software => 4,
    });
    let (mut info, adapter) = found.into_iter().next().ok_or(Reason::Unvalidated)?;
    info.startup.instance = loading;
    info.startup.adapter = lap(&mut clock);
    Ok((adapter, info))
}

struct Buffers {
    states: wgpu::Buffer,
    readback: wgpu::Buffer,
}
struct Engine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    params: wgpu::Buffer,
    /// Constantes residentes, con la identidad de sus rondas.
    terms: Option<(u64, wgpu::Buffer)>,
    spare: Vec<Buffers>,
    fault: Arc<AtomicBool>,
    slice: Duration,
    patience: Duration,
    info: Info,
    capacity: Capacity,
}
impl Engine {
    fn start(shared: &Shared, policy: Policy) -> Result<Self, Reason> {
        let mut limits = wgpu::Limits::downlevel_defaults();
        let bytes = (4 * MAX_SAMPLES).max(8 * MAX_ROUNDS) as u64;
        limits.max_buffer_size = bytes;
        limits.max_storage_buffer_binding_size = bytes;
        let fault = Arc::new(AtomicBool::new(false));
        let mut clock = Instant::now();
        let (device, queue, mut info) = if let Some(host) = &shared.choice.host {
            let info = describe(&host.adapter);
            if policy == Policy::Validated && !validated(&info) {
                return Err(Reason::Unvalidated);
            }
            if !limits.check_limits(&host.device.limits()) {
                return Err(Reason::Limits);
            }
            (host.device.clone(), host.queue.clone(), info)
        } else {
            let (adapter, info) = choose(shared, policy)?;
            if !limits.check_limits(&adapter.limits()) {
                return Err(Reason::Limits);
            }
            shared.checkpoint();
            clock = Instant::now();
            let wanted = wgpu::DeviceDescriptor {
                label: None,
                required_features: wgpu::Features::empty(),
                required_limits: limits,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            };
            let (device, queue) =
                alone(|| resolve(adapter.request_device(&wanted))).map_err(|_| Reason::Startup)?;
            let mark = fault.clone();
            device.on_uncaptured_error(Arc::new(move |_| mark.store(true, Ordering::Release)));
            let mark = fault.clone();
            device.set_device_lost_callback(move |_, _| mark.store(true, Ordering::Release));
            (device, queue, info)
        };
        info.startup.device = lap(&mut clock);
        shared.checkpoint();
        let (pipeline, params) = watch(&device, &fault, || {
            let module = device.create_shader_module(wgpu::include_wgsl!("rounds.wgsl"));
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 32,
                usage: Usage::UNIFORM | Usage::COPY_DST,
                mapped_at_creation: false,
            });
            (pipeline, params)
        });
        let mut engine = Self {
            device,
            queue,
            pipeline,
            params,
            terms: None,
            spare: Vec::new(),
            fault,
            slice: shared.choice.slice,
            patience: shared.choice.patience,
            capacity: Capacity {
                rate: 1e9,
                peak: 1e9,
                overhead: Duration::from_millis(1),
                samples: MAX_SAMPLES,
                validated: validated(&info),
            },
            info,
        };
        engine.info.startup.program = lap(&mut clock);
        shared.checkpoint();
        engine.verify(shared)?;
        engine.info.startup.check = lap(&mut clock);
        Ok(engine)
    }

    fn failed(&self) -> bool {
        self.fault.load(Ordering::Acquire)
    }

    /// Compara con la CPU los casos límite y mide la velocidad con lotes que
    /// crecen hasta durar lo suficiente.
    fn verify(&mut self, shared: &Shared) -> Result<(), Reason> {
        let term = |i: u32, m: u32| Term {
            scale: match i % 4 {
                0 | 3 => None,
                1 => Some(m),
                _ => Some(i * 97 % m),
            },
            offset: if i.is_multiple_of(5) { m - 1 } else { i * 919 },
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let mut batch = |rounds: &Arc<Rounds>, count: u32| {
            let m = rounds.modulus();
            // Incluye los extremos del dominio, que admiten el propio módulo.
            let state = |i: u32| match i {
                0 => pack(m, m),
                1 => pack(0, m),
                2 => pack(m, 0),
                _ => pack(i * 7 % (m + 1), i / 5 * 11 % (m + 1)),
            };
            let batch = Batch {
                rounds: rounds.clone(),
                states: (0..count).map(state).collect(),
                cancel: cancel.clone(),
                lease: None,
            };
            let result = self.run(&batch, shared).map_err(|_| Reason::Startup)?;
            // Los lotes largos solo comparan unas muestras para no demorarse.
            let some = (1 << 16) / rounds.len();
            let right = |(s, r): (&u32, &u32)| rounds.evaluate(*s) == *r;
            let wrong = !batch.states.iter().zip(&result.0).take(some).all(right);
            if wrong {
                Err(Reason::Wrong)
            } else {
                Ok(result.1)
            }
        };
        // Lotes mínimos, que solo miden el coste fijo.
        let mut overhead = Duration::from_millis(1);
        for m in [16, 1009, 4095] {
            let rounds =
                Rounds::new(m, (0..64).map(|i| term(i, m))).map_err(|_| Reason::Startup)?;
            overhead = overhead.min(batch(&Arc::new(rounds), 512)?.run);
        }
        for (count, length) in [
            (16 << 10, 1 << 10),
            (64 << 10, 4 << 10),
            (128 << 10, 32 << 10),
        ] {
            let rounds = Rounds::new(3793, (0..length).map(|i| term(i, 3793)));
            let times = batch(&Arc::new(rounds.map_err(|_| Reason::Startup)?), count)?;
            if times.run >= Duration::from_millis(3) {
                break;
            }
        }
        self.capacity.overhead = overhead;
        self.terms = None;
        Ok(())
    }

    /// Conserva búferes que se podrían devolver.
    fn holds(&self) -> bool {
        self.terms.is_some() || !self.spare.is_empty()
    }
    /// Devuelve la memoria. Falso si el dispositivo se ha perdido.
    fn release(&mut self, shared: &Shared) -> bool {
        self.spare.clear();
        self.terms = None;
        if shared.lose.swap(false, Ordering::AcqRel) {
            self.device.destroy();
        }
        self.device.poll(wgpu::PollType::Poll).is_ok() && !self.failed()
    }

    fn buffer(&self, size: u64, usage: Usage) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    fn buffers(&mut self, bytes: u64) -> Buffers {
        let fit = |b: &Buffers| b.states.size() >= bytes;
        if let Some(i) = self.spare.iter().position(fit) {
            return self.spare.swap_remove(i);
        }
        // Los que se han quedado pequeños no se vuelven a usar en el dibujo.
        self.spare.clear();
        let size = bytes.next_power_of_two().max(64 << 10);
        Buffers {
            states: self.buffer(size, Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC),
            readback: self.buffer(size, Usage::MAP_READ | Usage::COPY_DST),
        }
    }

    fn load(&mut self, rounds: &Rounds) -> wgpu::Buffer {
        if let Some((id, buffer)) = &self.terms
            && *id == rounds.id()
        {
            return buffer.clone();
        }
        let mut data = Vec::with_capacity(rounds.len().next_multiple_of(STRIDE) * 2);
        for &term in rounds.terms() {
            let scale = term >> 16;
            data.push(if scale == 0xffff { -1. } else { scale as f32 });
            data.push((term & 0xffff) as f32);
        }
        // Una ronda con factor y sumando nulos conserva el resto.
        data.resize(rounds.len().next_multiple_of(STRIDE) * 2, 0f32);
        let buffer = self.buffer(data.len() as u64 * 4, Usage::STORAGE | Usage::COPY_DST);
        self.queue
            .write_buffer(&buffer, 0, bytemuck::cast_slice(&data));
        self.terms = Some((rounds.id(), buffer.clone()));
        buffer
    }

    /// Espera a un envío, o al último de todos si no se indica ninguno.
    fn poll(&self, index: Option<wgpu::SubmissionIndex>) -> Result<(), Failure> {
        let done = self.device.poll(wgpu::PollType::Wait {
            submission_index: index,
            timeout: Some(self.patience),
        });
        match done {
            _ if self.failed() => Err(Failure::Lost),
            Ok(_) => Ok(()),
            Err(wgpu::PollError::Timeout) => Err(Failure::Timeout),
            Err(_) => Err(Failure::Lost),
        }
    }

    fn run(&mut self, batch: &Batch, shared: &Shared) -> Outcome {
        let (device, fault) = (self.device.clone(), self.fault.clone());
        let outcome = watch(&device, &fault, || self.compute(batch, shared));
        if self.failed() {
            return Err(Failure::Lost);
        }
        outcome
    }

    fn compute(&mut self, batch: &Batch, shared: &Shared) -> Outcome {
        let start = Instant::now();
        let count = batch.states.len();
        let bytes = count as u64 * 4;
        let terms = self.load(&batch.rounds);
        let buffers = self.buffers(bytes);
        self.queue
            .write_buffer(&buffers.states, 0, bytemuck::cast_slice(&batch.states));
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[&self.params, &terms, &buffers.states]
                .into_iter()
                .enumerate()
                .map(|(i, buffer)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect::<Vec<_>>(),
        });
        let total = batch.rounds.len().next_multiple_of(STRIDE);
        let modulus = batch.rounds.modulus() as f32;
        // Dos envíos en vuelo evitan que la GPU espere al siguiente. Más solo
        // retrasarían la cancelación.
        let mut flying = VecDeque::with_capacity(2);
        let (mut from, mut done) = (0, 0);
        // El último envío, que copia el resultado.
        let mut copied = None;
        let begun = Instant::now();
        let mut last = begun;
        let mut longest = Duration::ZERO;
        let mut cancelled = false;
        while from < total || !flying.is_empty() {
            while from < total && flying.len() < 2 {
                cancelled = batch.cancelled() || shared.halt.load(Ordering::Acquire);
                if cancelled {
                    from = total;
                    break;
                }
                if shared.lose.swap(false, Ordering::AcqRel) {
                    self.device.destroy();
                }
                let fit = self.capacity.rate * self.slice.as_secs_f64() / count as f64;
                let to = (from + (fit as usize / STRIDE).max(1) * STRIDE).min(total);
                let mut params = [0; 32];
                for (i, v) in [
                    from as u32 / 2,
                    to as u32 / 2,
                    count as u32,
                    modulus.to_bits(),
                    modulus.recip().to_bits(),
                ]
                .into_iter()
                .enumerate()
                {
                    params[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                self.queue.write_buffer(&self.params, 0, &params);
                let mut encoder = self.device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&self.pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.dispatch_workgroups((count as u32).div_ceil(GROUP), 1, 1);
                }
                if to == total {
                    encoder.copy_buffer_to_buffer(&buffers.states, 0, &buffers.readback, 0, bytes);
                }
                let index = self.queue.submit([encoder.finish()]);
                flying.push_back((index, to - from));
                from = to;
            }
            if let Some((index, rounds)) = flying.pop_front() {
                copied = Some(index.clone());
                self.poll(Some(index))?;
                done += rounds;
                longest = longest.max(lap(&mut last));
                let work = count as f64 * done as f64;
                let rate = pace(self.capacity.rate, work, begun.elapsed(), self.slice);
                self.capacity.rate = rate;
                self.capacity.peak = self.capacity.peak.max(rate);
            }
        }
        if cancelled {
            self.spare.push(buffers);
            return Err(Failure::Cancelled);
        }
        let slice = buffers.readback.slice(..bytes);
        let (mark, mapped) = sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = mark.send(r.is_ok());
        });
        // Sin esperar a lo que envíe después el anfitrión.
        self.poll(copied)?;
        // Si el dispositivo es del anfitrión, otro hilo suyo puede haber recogido
        // el aviso, y entonces lo entrega un momento después.
        match mapped.recv_timeout(self.patience) {
            Ok(true) => {}
            Ok(false) | Err(RecvTimeoutError::Disconnected) => return Err(Failure::Lost),
            Err(RecvTimeoutError::Timeout) => return Err(Failure::Timeout),
        }
        let states = {
            let view = slice.get_mapped_range().map_err(|_| Failure::Lost)?;
            let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            view.chunks_exact(4).map(word).collect()
        };
        buffers.readback.unmap();
        self.spare.push(buffers);
        let times = Times {
            queue: Duration::ZERO,
            run: start.elapsed(),
            longest,
        };
        Ok((states, times))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_late_notice_never_inflates_the_measured_speed() {
        // Cuatro envíos de 4 ms. El aviso del primero llega 3,9 ms tarde, casi
        // a la vez que el del segundo.
        let (slice, work) = (Duration::from_millis(4), 4e7);
        let mut rate = 1e9;
        for (done, micros) in [(1., 7_900), (2., 8_000), (3., 12_000), (4., 16_000)] {
            rate = pace(rate, done * work, Duration::from_micros(micros), slice);
            assert!(rate <= 1e10, "{rate:e}");
        }
        assert_eq!(rate, 1e10);
        // Si el dispositivo se frena, la estimación baja en un par de envíos.
        for done in 1..=2 {
            let took = Duration::from_millis(8 * done);
            rate = pace(rate, done as f64 * work, took, slice);
        }
        assert_eq!(rate, 5e9);
        // Un lote pequeño, casi todo coste fijo, apenas la cambia.
        assert!(pace(rate, 1e4, Duration::from_micros(40), slice) > 0.98 * rate);
    }

    #[test]
    fn devices_take_turns_to_start() {
        let inside = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..4 {
                        alone(|| {
                            assert_eq!(inside.fetch_add(1, Ordering::AcqRel), 0);
                            std::thread::sleep(Duration::from_micros(200));
                            inside.fetch_sub(1, Ordering::AcqRel);
                        });
                    }
                });
            }
        });
        // Un arranque que entra en pánico no cierra el paso a los siguientes.
        let broken = catch_unwind(|| alone(|| panic!("arranque roto")));
        assert!(broken.is_err());
        assert_eq!(alone(|| 7), 7);
    }

    #[test]
    fn the_drivers_are_only_loaded_if_a_validated_device_may_exist() {
        let on = |system| Validated {
            system,
            backend: Backend::Vulkan,
            vendor: 0x10de,
            kind: Kind::Discrete,
            driver: "NVIDIA",
        };
        let here = [on(std::env::consts::OS)];
        let elsewhere = [on("otro")];
        let root = std::env::temp_dir().join(format!("centollo-gpu-pci-{}", std::process::id()));
        let device = |name: &str, class: &str, vendor: &str| {
            let device = root.join(name);
            std::fs::create_dir_all(&device).unwrap();
            std::fs::write(device.join("class"), class).unwrap();
            std::fs::write(device.join("vendor"), vendor).unwrap();
        };
        // Sin la lista del sistema no se puede descartar nada.
        assert!(plausible(&here, &root));
        assert!(!plausible(&elsewhere, &root));
        assert!(!plausible(&[], &root));
        if cfg!(target_os = "linux") {
            // El sonido de una tarjeta gráfica tiene el mismo fabricante.
            device("0000:01:00.1", "0x040300\n", "0x10de\n");
            device("0000:00:02.0", "0x030000\n", "0x8086\n");
            assert!(!plausible(&here, &root));
            device("0000:01:00.0", "0x030200\n", "0x10de\n");
            assert!(plausible(&here, &root));
            assert!(!plausible(&elsewhere, &root));
            std::fs::remove_dir_all(&root).unwrap();
        }
    }
}
