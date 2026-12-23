//! Los dos extremos de un ejecutor que vive en otro proceso.
//!
//! `Remote` está junto al motor y se comporta como cualquier ejecutor. `Server`
//! está junto a la GPU y valida todo lo que recibe. Ninguno abre canales. Cada
//! uno recibe una función que envía mensajes enteros, y quien lee del canal les
//! pasa los que llegan. Así pueden compartir el canal con otro protocolo.
use crate::wire::Message;
use crate::{Batch, Executor, Failure, Info, Invalid, Policy, Reason, Reply, Rounds, Status};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Lotes sin responder que admite cada extremo.
const WAITING: usize = 8;
/// Mensajes sin escribir que admite `Server`. Un motor correcto no llega a la
/// mitad. Uno que pida sin leer las respuestas agotaría la memoria.
const BACKLOG: usize = 4 * WAITING;
/// Cada cuánto se consulta un ejecutor que está arrancando.
const WATCH: Duration = Duration::from_millis(1);
/// Cuánto vale sin noticias saber que está listo. El otro extremo puede haberlo
/// soltado para ahorrar energía, y entonces hay que pedirlo de nuevo.
const FRESH: Duration = Duration::from_secs(10);

type Sink = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;

/// Mensajes por enviar. Un hilo propio los escribe, de modo que un canal lento
/// no detiene al dibujo ni a la interfaz.
struct Outbox<S> {
    state: Mutex<Queue<S>>,
    wake: Condvar,
}
struct Queue<S> {
    messages: VecDeque<Message>,
    /// Bytes de otro protocolo que cierran el intercambio.
    farewell: Option<Vec<u8>>,
    writing: bool,
    closed: bool,
    inner: S,
}
enum Next {
    Message(Message),
    Farewell(Vec<u8>),
}
impl<S: Send + 'static> Outbox<S> {
    fn new(inner: S) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(Queue {
                messages: VecDeque::new(),
                farewell: None,
                writing: false,
                closed: false,
                inner,
            }),
            wake: Condvar::new(),
        })
    }
    fn lock(&self) -> MutexGuard<'_, Queue<S>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn push(&self, state: &mut Queue<S>, message: Message) {
        state.messages.push_back(message);
        self.wake.notify_all();
    }
    /// Espera a que termine el mensaje que se esté escribiendo, y la despedida
    /// si la hay.
    fn drain<'a>(&self, state: MutexGuard<'a, Queue<S>>) -> MutexGuard<'a, Queue<S>> {
        self.wake
            .wait_while(state, |s| s.writing || s.farewell.is_some() && !s.closed)
            .unwrap_or_else(|e| e.into_inner())
    }
    /// Escribe hasta que se cierre. `idle` se consulta mientras no hay mensajes
    /// y devuelve cuánto esperar hasta la próxima consulta.
    fn serve(&self, mut send: Sink, mut idle: impl FnMut(&mut Queue<S>) -> Option<Duration>) {
        let mut state = self.lock();
        loop {
            if state.closed {
                return;
            }
            let next = if let Some(message) = state.messages.pop_front() {
                Next::Message(message)
            } else if let Some(bytes) = state.farewell.take() {
                Next::Farewell(bytes)
            } else {
                let wait = idle(&mut state);
                if !state.messages.is_empty() {
                    continue;
                }
                state = match wait {
                    Some(time) => match self.wake.wait_timeout(state, time) {
                        Ok((state, _)) => state,
                        Err(e) => e.into_inner().0,
                    },
                    None => self.wake.wait(state).unwrap_or_else(|e| e.into_inner()),
                };
                continue;
            };
            state.writing = true;
            drop(state);
            let bytes = match next {
                Next::Message(message) => message.encode(),
                Next::Farewell(bytes) => bytes,
            };
            // Quien espera el final de este envío no debe quedarse esperando.
            let sent = catch_unwind(AssertUnwindSafe(|| send(&bytes)));
            state = self.lock();
            state.writing = false;
            state.closed |= !matches!(sent, Ok(Ok(())));
            self.wake.notify_all();
        }
    }
}

struct Waiting {
    rounds: Arc<Rounds>,
    count: usize,
    reply: Reply,
    cancel: Arc<AtomicBool>,
    told: bool,
    since: Instant,
    _lease: Option<Box<dyn Send>>,
}
struct Client {
    status: Status,
    /// Último mensaje recibido.
    heard: Instant,
    info: Option<Info>,
    /// Siguiente identificador de lote. No se repite en la vida del canal.
    next: u32,
    pending: BTreeMap<u32, Waiting>,
    /// Constantes que tendrá el otro extremo cuando lea lo que hay en la cola, y
    /// siguiente identificador para otras.
    rounds: Option<(u64, u32)>,
    sets: u32,
    /// Coste observado del canal por lote.
    transport: Duration,
}
impl Client {
    fn refresh(&mut self) {
        // Con lotes en curso, la respuesta está por llegar.
        let ready = matches!(self.status, Status::Ready(_));
        if ready && self.pending.is_empty() && self.heard.elapsed() > FRESH {
            self.status = Status::Idle;
        }
    }
}
/// Extremo del motor.
pub struct Remote {
    out: Arc<Outbox<Client>>,
}
impl Remote {
    /// `send` escribe un mensaje entero cada vez. Si falla, se da el ejecutor
    /// por perdido. Al volver, el hilo que lo llama ya está en marcha, de modo
    /// que el proceso puede renunciar después a crear otros.
    pub fn new(send: impl FnMut(&[u8]) -> io::Result<()> + Send + 'static) -> Self {
        let out = Outbox::new(Client {
            status: Status::Idle,
            heard: Instant::now(),
            info: None,
            next: 0,
            pending: BTreeMap::new(),
            rounds: None,
            sets: 0,
            transport: Duration::ZERO,
        });
        let thread = out.clone();
        let (ready, started) = sync_channel(0);
        let builder = std::thread::Builder::new().name("centollo-remoto".into());
        let spawned = builder.spawn(move || {
            let _ = ready.send(());
            thread.serve(Box::new(send), |_| None);
            abandon(&thread);
        });
        if spawned.is_err() || started.recv().is_err() {
            abandon(&out);
        }
        Self { out }
    }

    /// Entrega un mensaje recibido. Con un error el canal ha perdido la
    /// sincronía y hay que cerrarlo.
    pub fn receive(&self, message: Message) -> Result<(), Invalid> {
        let mut state = self.out.lock();
        state.inner.heard = Instant::now();
        match message {
            Message::Status(status) if !state.closed => state.inner.status = status,
            Message::Status(_) => {}
            Message::Info(info) => state.inner.info = Some(info),
            Message::Done { id, .. } if id >= state.inner.next => return Err(Invalid("lote")),
            Message::Done { id, outcome } => {
                // Una respuesta repetida o de un dibujo anterior ya no tiene
                // destino.
                let Some(waiting) = state.inner.pending.remove(&id) else {
                    return Ok(());
                };
                let outcome = match outcome {
                    Ok((s, _)) if s.len() != waiting.count || !waiting.rounds.returns(&s) => {
                        Err(Failure::Wrong)
                    }
                    other => other,
                };
                if let Ok((_, times)) = &outcome {
                    let own = times.queue + times.run;
                    let cost = waiting.since.elapsed().saturating_sub(own);
                    let old = state.inner.transport;
                    state.inner.transport = if old.is_zero() {
                        cost
                    } else {
                        (old + cost) / 2
                    };
                }
                drop(state);
                waiting.reply.send(outcome);
            }
            _ => return Err(Invalid("sentido")),
        }
        Ok(())
    }

    /// Termina el intercambio de un dibujo. Al volver no queda ningún mensaje
    /// en curso ni se enviará otro hasta el próximo lote, así que el canal puede
    /// llevar la respuesta final. Si el otro extremo ha dejado de leer, espera a
    /// que el canal se cierre.
    pub fn finish(&self) {
        let mut state = self.out.lock();
        if state
            .messages
            .iter()
            .any(|m| matches!(m, Message::Rounds { .. }))
        {
            state.inner.rounds = None;
        }
        state.messages.clear();
        // El otro extremo tampoco avisará ya del arranque. Se pedirá de nuevo.
        if state.inner.status == Status::Starting {
            state.inner.status = Status::Idle;
        }
        let pending = std::mem::take(&mut state.inner.pending);
        let state = self.out.drain(state);
        drop(state);
        for (_, waiting) in pending {
            waiting.reply.send(Err(Failure::Cancelled));
        }
    }

    /// Olvida lo que se sabía del ejecutor, para que el próximo dibujo vuelva a
    /// preguntar. Sirve cuando el usuario cambia sus preferencias.
    pub fn retry(&self) {
        let mut state = self.out.lock();
        if !state.closed && state.inner.status != Status::Starting {
            state.inner.status = Status::Idle;
        }
    }

    /// El canal se ha cerrado.
    pub fn close(&self) {
        abandon(&self.out);
    }
}
/// Retira las constantes a las que ya no sigue ningún lote. Ocupan hasta 4 MiB
/// y quien pide y cancela sin parar llenaría la memoria.
fn prune(state: &mut Queue<Client>) {
    let mut needed = false;
    for i in (0..state.messages.len()).rev() {
        match state.messages[i] {
            Message::Batch { .. } => needed = true,
            Message::Rounds { id, .. } if !std::mem::take(&mut needed) => {
                state.messages.remove(i);
                if state.inner.rounds.is_some_and(|(_, last)| last == id) {
                    state.inner.rounds = None;
                }
            }
            _ => {}
        }
    }
}
/// Da el ejecutor por perdido y responde a lo pendiente.
fn abandon(out: &Outbox<Client>) {
    let mut state = out.lock();
    state.closed = true;
    state.messages.clear();
    state.inner.status = Status::Off(Reason::Lost);
    let pending = std::mem::take(&mut state.inner.pending);
    out.wake.notify_all();
    drop(state);
    // Cada respuesta avisa de la pérdida al soltarse.
    drop(pending);
}
impl Drop for Remote {
    fn drop(&mut self) {
        self.close();
    }
}
impl Executor for Remote {
    fn prepare(&self, policy: Policy) {
        let mut state = self.out.lock();
        state.inner.refresh();
        let ask = match state.inner.status {
            Status::Idle | Status::Off(Reason::Lost) => true,
            Status::Off(Reason::Unvalidated) => policy == Policy::Any,
            _ => false,
        };
        if ask && !state.closed {
            state.inner.status = Status::Starting;
            self.out.push(&mut state, Message::Prepare(policy));
        }
    }
    fn status(&self) -> Status {
        let mut state = self.out.lock();
        state.inner.refresh();
        match state.inner.status {
            Status::Ready(mut capacity) => {
                capacity.overhead += state.inner.transport;
                Status::Ready(capacity)
            }
            other => other,
        }
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        let mut state = self.out.lock();
        let refused = match state.inner.status {
            _ if state.closed => Some(Failure::Lost),
            Status::Ready(c) if batch.states.is_empty() || batch.states.len() > c.samples => {
                Some(Failure::Rejected)
            }
            Status::Ready(_) if state.inner.pending.len() >= WAITING => Some(Failure::Busy),
            Status::Ready(_) => None,
            _ => Some(Failure::Lost),
        };
        if let Some(failure) = refused {
            drop(state);
            return reply.send(Err(failure));
        }
        let id = state.inner.next;
        state.inner.next += 1;
        let rounds = match state.inner.rounds {
            Some((known, rounds)) if known == batch.rounds.id() => rounds,
            _ => {
                let id = state.inner.sets;
                state.inner.sets = id.wrapping_add(1);
                state.inner.rounds = Some((batch.rounds.id(), id));
                let rounds = batch.rounds.clone();
                self.out.push(&mut state, Message::Rounds { id, rounds });
                id
            }
        };
        let waiting = Waiting {
            rounds: batch.rounds,
            count: batch.states.len(),
            reply,
            cancel: batch.cancel,
            told: false,
            since: Instant::now(),
            _lease: batch.lease,
        };
        state.inner.pending.insert(id, waiting);
        let states = batch.states;
        self.out
            .push(&mut state, Message::Batch { id, rounds, states });
    }
    fn info(&self) -> Option<Info> {
        self.out.lock().inner.info.clone()
    }
    fn trim(&self) {
        let mut state = self.out.lock();
        let ready = matches!(state.inner.status, Status::Ready(_)) && !state.closed;
        if ready && !state.messages.iter().any(|m| matches!(m, Message::Trim)) {
            self.out.push(&mut state, Message::Trim);
        }
    }
    fn discard(&self) {
        let mut state = self.out.lock();
        let stale = |w: &Waiting| !w.told && w.cancel.load(Ordering::Relaxed);
        let pending = state.inner.pending.iter();
        let list: Vec<_> = pending
            .filter(|(_, w)| stale(w))
            .map(|(id, _)| *id)
            .collect();
        let mut unsent = Vec::new();
        for id in list {
            let same = |m: &Message| matches!(m, Message::Batch { id: other, .. } if *other == id);
            if let Some(i) = state.messages.iter().position(same) {
                state.messages.remove(i);
                unsent.extend(state.inner.pending.remove(&id));
            } else {
                if let Some(waiting) = state.inner.pending.get_mut(&id) {
                    waiting.told = true;
                }
                state.messages.push_front(Message::Cancel { id });
                self.out.wake.notify_all();
            }
        }
        if !unsent.is_empty() {
            prune(&mut state);
        }
        drop(state);
        for waiting in unsent {
            waiting.reply.send(Err(Failure::Cancelled));
        }
    }
}

struct Host {
    /// El dibujo se ha interrumpido y no debe salir nada más hasta que termine.
    muted: bool,
    /// Se consulta hasta que el ejecutor termine de arrancar.
    watching: bool,
    told: Option<Status>,
    rounds: Option<(u32, Arc<Rounds>)>,
    /// Primer identificador que se puede aceptar.
    next: u32,
    pending: BTreeMap<u32, Arc<AtomicBool>>,
    /// Respuestas que están consultando al ejecutor en otro hilo.
    asking: usize,
}
/// Una de esas consultas.
struct Asking<'a>(&'a Outbox<Host>);
impl<'a> Asking<'a> {
    fn new(out: &'a Outbox<Host>, mut state: MutexGuard<'_, Queue<Host>>) -> Self {
        state.inner.asking += 1;
        Self(out)
    }
}
impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.lock().inner.asking -= 1;
        self.0.wake.notify_all();
    }
}
/// Extremo de la GPU. Atiende a un solo motor, del que no se fía.
///
/// Al soltarlo, ningún otro hilo conserva el ejecutor. Así, quien suelte después
/// la última referencia espera de verdad a que se cierre el dispositivo.
pub struct Server {
    out: Arc<Outbox<Host>>,
    executor: Arc<dyn Executor>,
    policy: Policy,
}
impl Server {
    /// `policy` limita lo que puede pedir el otro extremo.
    pub fn new(
        executor: Arc<dyn Executor>,
        policy: Policy,
        send: impl FnMut(&[u8]) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let out = Outbox::new(Host {
            muted: false,
            watching: false,
            told: None,
            rounds: None,
            next: 0,
            pending: BTreeMap::new(),
            asking: 0,
        });
        let (thread, source) = (out.clone(), Arc::downgrade(&executor));
        let builder = std::thread::Builder::new().name("centollo-anfitrion".into());
        builder.spawn(move || {
            thread.serve(Box::new(send), |state| {
                if !state.inner.watching {
                    return None;
                }
                // Con el cerrojo tomado, `Server` no ha terminado de soltarse y
                // esta no es la última referencia.
                let source = source.upgrade()?;
                let status = source.status();
                if state.inner.told != Some(status) {
                    state.inner.told = Some(status);
                    if matches!(status, Status::Ready(_)) {
                        state.messages.extend(source.info().map(Message::Info));
                    }
                    state.messages.push_back(Message::Status(status));
                }
                state.inner.watching = matches!(status, Status::Idle | Status::Starting);
                Some(WATCH)
            })
        })?;
        Ok(Self {
            out,
            executor,
            policy,
        })
    }

    /// Atiende un mensaje recibido. Con un error el canal ha perdido la
    /// sincronía, o el otro extremo no respeta el protocolo, y hay que cerrarlo.
    pub fn receive(&self, message: Message) -> Result<(), Invalid> {
        let mut state = self.out.lock();
        if state.messages.len() >= BACKLOG {
            return Err(Invalid("cupo"));
        }
        match message {
            Message::Prepare(asked) => {
                // Con el dibujo interrumpido solo se adelanta el arranque.
                state.inner.watching = !state.inner.muted;
                state.inner.told = None;
                drop(state);
                self.executor.prepare(match self.policy {
                    Policy::Any => asked,
                    Policy::Validated => Policy::Validated,
                });
                self.out.wake.notify_all();
            }
            Message::Trim => {
                drop(state);
                self.executor.trim();
            }
            Message::Rounds { id, rounds } => state.inner.rounds = Some((id, rounds)),
            Message::Batch { id, rounds, states } => {
                let known = match &state.inner.rounds {
                    Some((known, r)) if *known == rounds => r.clone(),
                    _ => return Err(Invalid("constantes")),
                };
                if id < state.inner.next || !known.accepts(&states) {
                    return Err(Invalid("lote"));
                }
                state.inner.next = id.checked_add(1).ok_or(Invalid("lote"))?;
                if state.inner.muted {
                    return Ok(());
                }
                if state.inner.pending.len() >= WAITING {
                    let outcome = Err(Failure::Busy);
                    self.out.push(&mut state, Message::Done { id, outcome });
                    return Ok(());
                }
                let cancel = Arc::new(AtomicBool::new(false));
                state.inner.pending.insert(id, cancel.clone());
                drop(state);
                let (out, executor) = (self.out.clone(), Arc::downgrade(&self.executor));
                let reply = Reply::new(move |outcome| {
                    // Ya no la espera nadie si el intercambio ha terminado.
                    let state = out.lock();
                    if !state.inner.pending.contains_key(&id) {
                        return;
                    }
                    // La velocidad medida viaja con cada resultado.
                    let asking = Asking::new(&out, state);
                    let status = executor.upgrade().map(|e| e.status());
                    drop(asking);
                    // Ha podido terminar entretanto. Desde aquí, `finish`
                    // encuentra el mensaje en la cola.
                    let mut state = out.lock();
                    if state.inner.pending.remove(&id).is_none() || state.closed {
                        return;
                    }
                    if status.is_some() && status != state.inner.told {
                        state.inner.told = status;
                        state.messages.extend(status.map(Message::Status));
                    }
                    out.push(&mut state, Message::Done { id, outcome });
                });
                let batch = Batch {
                    rounds: known,
                    states,
                    cancel,
                    lease: None,
                };
                self.executor.submit(batch, reply);
            }
            // El lote puede haber terminado antes de que llegue el aviso.
            Message::Cancel { id } if id < state.inner.next => {
                if let Some(cancel) = state.inner.pending.get(&id) {
                    cancel.store(true, Ordering::Relaxed);
                }
                drop(state);
                self.executor.discard();
            }
            Message::Cancel { .. } => return Err(Invalid("lote")),
            _ => return Err(Invalid("sentido")),
        }
        Ok(())
    }

    /// Termina el intercambio de un dibujo. Cancela lo pendiente y, al volver,
    /// no queda ningún mensaje en curso ni se enviará otro hasta que llegue uno.
    /// Si el otro extremo ha dejado de leer, espera a que el canal se cierre.
    pub fn finish(&self) {
        let mut state = self.out.lock();
        withdraw(&mut state);
        let mut state = self.out.drain(state);
        state.inner.muted = false;
        drop(state);
        self.executor.discard();
    }

    /// Interrumpe un dibujo sin esperar, por ejemplo desde el hilo de una
    /// interfaz. Cancela lo pendiente, escribe `farewell` detrás del mensaje que
    /// esté en curso y no envía nada más hasta `finish`. Así una orden de otro
    /// protocolo nunca parte un mensaje ni espera a que el canal tenga sitio.
    pub fn interrupt(&self, farewell: &[u8]) {
        let mut state = self.out.lock();
        withdraw(&mut state);
        if !std::mem::replace(&mut state.inner.muted, true) {
            state.farewell = Some(farewell.to_vec());
            self.out.wake.notify_all();
        }
        drop(state);
        self.executor.discard();
    }

    /// Lotes que siguen en el ejecutor.
    pub fn pending(&self) -> usize {
        self.out.lock().inner.pending.len()
    }
}
/// Cancela los lotes y retira los mensajes que no se han empezado a escribir.
fn withdraw(state: &mut Queue<Host>) {
    for cancel in std::mem::take(&mut state.inner.pending).values() {
        cancel.store(true, Ordering::Relaxed);
    }
    state.inner.watching = false;
    // El estado no enviado se repetirá con la próxima preparación.
    if state
        .messages
        .iter()
        .any(|m| matches!(m, Message::Status(_)))
    {
        state.inner.told = None;
    }
    state.messages.clear();
}
impl Drop for Server {
    fn drop(&mut self) {
        let mut state = self.out.lock();
        withdraw(&mut state);
        state.closed = true;
        self.out.wake.notify_all();
        let state = self
            .out
            .wake
            .wait_while(state, |s| s.inner.asking > 0)
            .unwrap_or_else(|e| e.into_inner());
        drop(state);
        self.executor.discard();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rounds::tests::sample;
    use crate::simulated::{Behaviour, Simulated};
    use crate::{Times, pack, unpack};
    use std::sync::mpsc::{Receiver, channel};

    const SOON: Duration = Duration::from_secs(10);

    /// Los dos extremos unidos por canales en memoria.
    struct Pair {
        remote: Arc<Remote>,
        server: Arc<Server>,
        sent: Arc<Mutex<Vec<&'static str>>>,
    }
    fn name(m: &Message) -> &'static str {
        match m {
            Message::Prepare(_) => "preparar",
            Message::Trim => "liberar",
            Message::Rounds { .. } => "constantes",
            Message::Batch { .. } => "lote",
            Message::Cancel { .. } => "cancelar",
            Message::Status(_) => "estado",
            Message::Info(_) => "equipo",
            Message::Done { .. } => "resultado",
        }
    }
    fn pair(executor: &Arc<Simulated>) -> Pair {
        let (up, requests) = channel::<Vec<u8>>();
        let (down, answers) = channel::<Vec<u8>>();
        let broken = |_| io::Error::from(io::ErrorKind::BrokenPipe);
        let remote = Remote::new(move |m| up.send(m.to_vec()).map_err(broken));
        let send = move |m: &[u8]| down.send(m.to_vec()).map_err(broken);
        let pair = Pair {
            remote: Arc::new(remote),
            server: Arc::new(Server::new(executor.clone(), Policy::Any, send).unwrap()),
            sent: Arc::default(),
        };
        let read = |m: Vec<u8>| Message::read(&mut &m[..]).unwrap();
        let (server, sent) = (Arc::downgrade(&pair.server), pair.sent.clone());
        std::thread::spawn(move || {
            for message in requests.iter().map(read) {
                sent.lock().unwrap().push(name(&message));
                let Some(server) = server.upgrade() else {
                    return;
                };
                server.receive(message).unwrap();
            }
        });
        let (remote, sent) = (Arc::downgrade(&pair.remote), pair.sent.clone());
        std::thread::spawn(move || {
            for message in answers.iter().map(read) {
                sent.lock().unwrap().push(name(&message));
                let Some(remote) = remote.upgrade() else {
                    return;
                };
                remote.receive(message).unwrap();
            }
        });
        pair
    }
    impl Pair {
        fn ready(self) -> Self {
            self.remote.prepare(Policy::Any);
            self.until(|p| matches!(p.remote.status(), Status::Ready(_)));
            self
        }
        fn until(&self, done: impl Fn(&Self) -> bool) {
            let start = Instant::now();
            while !done(self) {
                assert!(start.elapsed() < SOON, "sin respuesta");
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        fn count(&self, what: &str) -> usize {
            self.sent
                .lock()
                .unwrap()
                .iter()
                .filter(|m| **m == what)
                .count()
        }
    }
    type Answer = Receiver<crate::Outcome>;
    fn submit(
        to: &dyn Executor,
        rounds: &Arc<Rounds>,
        states: Vec<u32>,
    ) -> (Answer, Arc<AtomicBool>) {
        let (send, answer) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let batch = Batch {
            rounds: rounds.clone(),
            states,
            cancel: cancel.clone(),
            lease: None,
        };
        to.submit(batch, Reply::new(move |r| drop(send.send(r))));
        (answer, cancel)
    }
    fn wait(answer: &Answer) -> crate::Outcome {
        answer.recv_timeout(SOON).unwrap()
    }
    fn states(modulus: u32, count: u32) -> Vec<u32> {
        (0..count)
            .map(|i| pack(i % (modulus + 1), i * 5 % (modulus + 1)))
            .collect()
    }

    #[test]
    fn batches_travel_with_their_constants_sent_once() {
        let executor = Arc::new(Simulated::new(Behaviour::Late(Duration::from_millis(20))));
        let pair = pair(&executor);
        assert_eq!(pair.remote.status(), Status::Idle);
        let sets = [997, 3793].map(|m| Arc::new(sample(m, 64)));
        let early = submit(&*pair.remote, &sets[0], states(997, 5)).0;
        assert_eq!(wait(&early).unwrap_err(), Failure::Lost);
        let pair = pair.ready();
        for (turn, count) in [(0, 1), (0, 4000), (1, 77), (1, 500), (0, 3)] {
            let (rounds, input) = (&sets[turn], states(sets[turn].modulus(), count));
            let (out, _) = wait(&submit(&*pair.remote, rounds, input.clone()).0).unwrap();
            let right: Vec<_> = input.iter().map(|s| rounds.evaluate(*s)).collect();
            assert_eq!(out, right);
        }
        assert_eq!((pair.count("constantes"), pair.count("lote")), (3, 5));
        assert_eq!(executor.batches(), 5);
        // La preparación repetida no molesta al otro extremo.
        pair.remote.prepare(Policy::Any);
        assert_eq!(pair.count("preparar"), 1);
        let Status::Ready(far) = pair.remote.status() else {
            panic!()
        };
        let Status::Ready(near) = executor.status() else {
            panic!()
        };
        assert!(far.overhead > near.overhead && far.rate == near.rate);
    }

    #[test]
    fn cancelling_crosses_the_channel() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let pair = pair(&executor).ready();
        let rounds = Arc::new(sample(997, 64));
        let (first, stop) = submit(&*pair.remote, &rounds, states(997, 9));
        let (second, _) = submit(&*pair.remote, &rounds, states(997, 8));
        pair.until(|_| executor.held() == 2);
        stop.store(true, Ordering::Relaxed);
        pair.remote.discard();
        pair.remote.discard();
        assert_eq!(wait(&first).unwrap_err(), Failure::Cancelled);
        assert_eq!((pair.count("cancelar"), executor.held()), (1, 1));
        executor.release();
        assert_eq!(wait(&second).unwrap().0.len(), 8);
        assert_eq!(pair.server.pending(), 0);
    }

    #[test]
    fn finishing_silences_both_ends_until_the_next_batch() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let pair = pair(&executor).ready();
        let rounds = Arc::new(sample(997, 64));
        let (answer, _) = submit(&*pair.remote, &rounds, states(997, 9));
        assert!(executor.wait_held(SOON));
        // La respuesta tardía llega cuando el dibujo ya no existe.
        pair.remote.finish();
        assert_eq!(wait(&answer).unwrap_err(), Failure::Cancelled);
        let before = pair.sent.lock().unwrap().len();
        executor.release();
        pair.server.finish();
        let late = pair.sent.lock().unwrap().len() - before;
        assert!(late <= 2, "resultado y estado como mucho");
        assert_eq!(pair.server.pending(), 0);
        // La siguiente petición funciona sin volver a prepararse.
        let (answer, _) = submit(&*pair.remote, &rounds, states(997, 7));
        assert!(executor.wait_held(SOON));
        executor.release();
        assert_eq!(wait(&answer).unwrap().0.len(), 7);
        assert_eq!(pair.count("constantes"), 1);
        // Terminar durante el arranque permite pedirlo otra vez.
        let slow = Arc::new(Simulated::new(Behaviour::Late(Duration::from_millis(50))));
        let pair = super::tests::pair(&slow);
        pair.remote.prepare(Policy::Any);
        pair.until(|_| slow.prepared() == 1);
        pair.remote.finish();
        pair.server.finish();
        assert_eq!(pair.ready().count("preparar"), 2);
    }

    /// Un canal cuyo otro extremo no lee hasta que se abre la compuerta.
    fn gate() -> (Arc<(Mutex<bool>, Condvar)>, impl Fn() + Send + 'static) {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let wait = gate.clone();
        (gate, move || {
            drop(wait.1.wait_while(wait.0.lock().unwrap(), |open| !*open));
        })
    }
    fn open(gate: &(Mutex<bool>, Condvar)) {
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
    }

    #[test]
    fn interrupting_never_waits_nor_splits_a_message() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let (gate, pass) = gate();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let server = Server::new(executor.clone(), Policy::Any, move |bytes| {
            // El mensaje queda a medias mientras el canal está lleno.
            log.lock().unwrap().push(bytes[..1].to_vec());
            pass();
            log.lock().unwrap().push(bytes[1..].to_vec());
            Ok(())
        })
        .unwrap();
        let until = |done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < SOON, "sin respuesta");
                std::thread::sleep(Duration::from_micros(200));
            }
        };
        let batch = |id| Message::Batch {
            id,
            rounds: 0,
            states: vec![1; 2],
        };
        let rounds = Arc::new(sample(997, 64));
        server.receive(Message::Rounds { id: 0, rounds }).unwrap();
        for id in 0..3 {
            server.receive(batch(id)).unwrap();
        }
        executor.release();
        until(&|| server.pending() == 0 && !sent.lock().unwrap().is_empty());
        server.receive(batch(3)).unwrap();
        // El canal sigue lleno y aun así nadie espera.
        server.interrupt(&[1]);
        server.interrupt(&[2]);
        assert_eq!((server.pending(), executor.held()), (0, 0));
        // Lo que siga llegando se acepta y no se responde.
        server.receive(batch(4)).unwrap();
        server.receive(Message::Prepare(Policy::Any)).unwrap();
        assert_eq!((server.pending(), executor.held()), (0, 0));
        assert_eq!(server.receive(batch(4)).unwrap_err().0, "lote");
        assert_eq!(sent.lock().unwrap().len(), 1);
        open(&gate);
        server.finish();
        let bytes = sent.lock().unwrap().concat();
        let mut rest = &bytes[..];
        Message::read(&mut rest).expect("un mensaje entero");
        assert_eq!(rest, [1], "tras la despedida no sale nada más");
        // El siguiente dibujo vuelve a tener respuesta.
        server.receive(batch(5)).unwrap();
        assert_eq!(executor.held(), 1);
        executor.release();
        until(&|| sent.lock().unwrap().concat().len() > bytes.len());
        server.finish();
        // Sin nada en curso, la despedida sale igual.
        let before = sent.lock().unwrap().concat().len();
        server.interrupt(&[7]);
        server.finish();
        assert_eq!(sent.lock().unwrap().concat()[before..], [7]);
    }

    #[test]
    fn an_engine_that_never_reads_is_cut_off() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let (gate, pass) = gate();
        let server = Server::new(executor.clone(), Policy::Any, move |_| {
            pass();
            Ok(())
        })
        .unwrap();
        let rounds = Arc::new(sample(997, 64));
        server.receive(Message::Rounds { id: 0, rounds }).unwrap();
        let accepted = (0..1000)
            .take_while(|&id| {
                let states = vec![1; 2];
                let batch = Message::Batch {
                    id,
                    rounds: 0,
                    states,
                };
                server.receive(batch).is_ok()
            })
            .count();
        assert!((BACKLOG..=BACKLOG + WAITING + 1).contains(&accepted));
        assert_eq!(server.receive(Message::Trim).unwrap_err().0, "cupo");
        open(&gate);
    }

    #[test]
    fn an_old_readiness_is_confirmed_before_its_next_use() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let pair = pair(&executor).ready();
        let ready = |p: &Pair| matches!(p.remote.status(), Status::Ready(_));
        let rounds = Arc::new(sample(997, 64));
        let age = |p: &Pair| {
            let old = Instant::now().checked_sub(2 * FRESH).unwrap();
            p.remote.out.lock().inner.heard = old;
        };
        // Un lote en curso demuestra que el ejecutor sigue ahí.
        let (answer, _) = submit(&*pair.remote, &rounds, states(997, 9));
        assert!(executor.wait_held(SOON));
        age(&pair);
        assert!(ready(&pair));
        executor.release();
        assert!(wait(&answer).is_ok());
        assert!(ready(&pair));
        age(&pair);
        assert_eq!(pair.remote.status(), Status::Idle);
        assert_eq!(pair.count("preparar"), 1);
        pair.remote.prepare(Policy::Any);
        pair.until(ready);
        assert_eq!(pair.count("preparar"), 2);
        // Las constantes siguen al otro lado.
        let (answer, _) = submit(&*pair.remote, &rounds, states(997, 5));
        assert!(executor.wait_held(SOON));
        executor.release();
        assert!(wait(&answer).is_ok());
        assert_eq!(pair.count("constantes"), 1);
    }

    #[test]
    fn asking_again_needs_a_change_of_preferences() {
        let executor = Arc::new(Simulated::new(Behaviour::Missing));
        let pair = pair(&executor);
        pair.remote.prepare(Policy::Any);
        let off = Status::Off(Reason::Missing);
        pair.until(|p| p.remote.status() == off);
        pair.remote.prepare(Policy::Any);
        assert_eq!((pair.remote.status(), pair.count("preparar")), (off, 1));
        pair.remote.retry();
        assert_eq!(pair.remote.status(), Status::Idle);
        pair.remote.prepare(Policy::Any);
        pair.until(|p| p.count("preparar") == 2 && p.remote.status() == off);
        // Un canal cerrado no se recupera.
        pair.remote.close();
        pair.remote.retry();
        assert_eq!(pair.remote.status(), Status::Off(Reason::Lost));
    }

    #[test]
    fn a_closed_channel_does_not_retain_the_farewell() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let broken = |_: &[u8]| Err(io::ErrorKind::BrokenPipe.into());
        let server = Server::new(executor, Policy::Any, broken).unwrap();
        for _ in 0..3 {
            server.interrupt(&[1]);
            server.finish();
        }
    }

    #[test]
    fn a_slow_channel_never_blocks_the_caller() {
        let (gate, pass) = gate();
        let remote = Remote::new(move |_| {
            pass();
            Ok(())
        });
        let capacity = crate::Capacity {
            rate: 1e12,
            peak: 1e12,
            overhead: Duration::ZERO,
            samples: 100,
            validated: true,
        };
        remote
            .receive(Message::Status(Status::Ready(capacity)))
            .unwrap();
        let rounds = Arc::new(sample(997, 64));
        let list: Vec<_> = (0..WAITING + 2)
            .map(|_| submit(&remote, &rounds, states(997, 100)))
            .collect();
        for (answer, _) in &list[WAITING..] {
            assert_eq!(super::tests::wait(answer).unwrap_err(), Failure::Busy);
        }
        let (large, _) = submit(&remote, &rounds, states(997, 101));
        assert_eq!(super::tests::wait(&large).unwrap_err(), Failure::Rejected);
        // Lo que no ha salido se retira sin escribirlo.
        for (_, cancel) in &list {
            cancel.store(true, Ordering::Relaxed);
        }
        remote.discard();
        let done = list[..WAITING].iter().filter(|(a, _)| a.try_recv().is_ok());
        assert_eq!(done.count(), WAITING);
        open(&gate);
        remote.finish();
    }

    /// Quien pide y cancela sin parar no debe llenar la memoria de quien reenvía
    /// sus mensajes por un canal más lento.
    #[test]
    fn what_was_cancelled_leaves_nothing_in_the_queue() {
        let (gate, pass) = gate();
        let written = Arc::new(Mutex::new(Vec::new()));
        let sink = written.clone();
        let remote = Remote::new(move |m| {
            pass();
            sink.lock().unwrap().extend(m);
            Ok(())
        });
        let capacity = crate::Capacity {
            rate: 1e12,
            peak: 1e12,
            overhead: Duration::ZERO,
            samples: 100,
            validated: true,
        };
        let ready = Message::Status(Status::Ready(capacity));
        remote.receive(ready).unwrap();
        // Un lote que se conserva, con sus propias constantes.
        let sets: Vec<_> = (0..4).map(|_| Arc::new(sample(997, 64))).collect();
        let kept = submit(&remote, &sets[0], states(997, 3)).0;
        for turn in 0..100 {
            let list = [1, 1, 2, 3].map(|i| submit(&remote, &sets[i], states(997, 5)));
            let rest = if turn % 2 == 0 { &list[..] } else { &list[2..] };
            for (_, cancel) in rest {
                cancel.store(true, Ordering::Relaxed);
            }
            remote.discard();
            remote.trim();
            for (_, cancel) in &list {
                cancel.store(true, Ordering::Relaxed);
            }
            remote.discard();
            for (answer, _) in list {
                assert_eq!(super::tests::wait(&answer).unwrap_err(), Failure::Cancelled);
            }
            assert!(remote.out.lock().messages.len() <= 3);
        }
        // El último usa unas constantes que se retiraron, y hay que repetirlas.
        let last = submit(&remote, &sets[3], states(997, 7)).0;
        open(&gate);
        let mut names = Vec::new();
        let start = Instant::now();
        while names.last() != Some(&(1, "lote", 7)) {
            assert!(start.elapsed() < SOON, "sin respuesta: {names:?}");
            std::thread::sleep(Duration::from_micros(200));
            names.clear();
            let (mut set, bytes) = (None, written.lock().unwrap().clone());
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                let message = Message::read(&mut rest).unwrap();
                let name = name(&message);
                let (right, count) = match message {
                    Message::Rounds { id, rounds } => {
                        set = Some(id);
                        (1, rounds.len())
                    }
                    Message::Batch { rounds, states, .. } => {
                        (usize::from(set == Some(rounds)), states.len())
                    }
                    _ => (1, 0),
                };
                names.push((right, name, count));
            }
        }
        let (constants, first) = ((1, "constantes", 64), (1, "lote", 3));
        let trim = (1, "liberar", 0);
        assert_eq!(names, [constants, first, trim, constants, (1, "lote", 7)]);
        drop((kept, last));
    }

    /// Un extremo de la GPU con lotes detenidos y lo que ha escrito.
    fn held(executor: &Arc<dyn Executor>, count: u32) -> (Server, Arc<Mutex<Vec<u8>>>) {
        let written = Arc::new(Mutex::new(Vec::new()));
        let sink = written.clone();
        let send = move |m: &[u8]| {
            sink.lock().unwrap().extend(m);
            Ok(())
        };
        let server = Server::new(executor.clone(), Policy::Any, send).unwrap();
        let rounds = Arc::new(sample(997, 64));
        server.receive(Message::Rounds { id: 0, rounds }).unwrap();
        for id in 0..count {
            let states = states(997, 9);
            let batch = Message::Batch {
                id,
                rounds: 0,
                states,
            };
            server.receive(batch).unwrap();
        }
        assert_eq!(server.pending(), count as usize);
        (server, written)
    }

    /// Responde desde `discard` con su cerrojo tomado, que es lo que un
    /// ejecutor no debe hacer. Apunta si alguien lo consulta entonces.
    struct Jealous {
        inner: Arc<Simulated>,
        busy: Mutex<()>,
        entered: AtomicBool,
    }
    impl Executor for Jealous {
        fn prepare(&self, policy: Policy) {
            self.inner.prepare(policy);
        }
        fn status(&self) -> Status {
            if self.busy.try_lock().is_err() {
                self.entered.store(true, Ordering::Relaxed);
            }
            self.inner.status()
        }
        fn submit(&self, batch: Batch, reply: Reply) {
            self.inner.submit(batch, reply);
        }
        fn discard(&self) {
            let _guard = self.busy.lock().unwrap();
            self.inner.discard();
        }
    }

    #[test]
    fn an_exchange_that_ends_does_not_consult_the_executor() {
        for ending in 0..3 {
            let inner = Arc::new(Simulated::new(Behaviour::Stuck));
            let jealous = Arc::new(Jealous {
                inner: inner.clone(),
                busy: Mutex::new(()),
                entered: AtomicBool::new(false),
            });
            let executor: Arc<dyn Executor> = jealous.clone();
            let (server, written) = held(&executor, 3);
            assert_eq!(inner.held(), 3);
            match ending {
                0 => server.interrupt(&[1]),
                1 => server.finish(),
                _ => {}
            }
            drop(server);
            assert_eq!(inner.held(), 0);
            assert!(!jealous.entered.load(Ordering::Relaxed));
            assert!(written.lock().unwrap().len() <= 1);
        }
    }

    /// Detiene a quien consulta el estado hasta que se le deja seguir.
    struct Paused {
        inner: Arc<Simulated>,
        asked: std::sync::mpsc::Sender<()>,
        go: Mutex<Receiver<()>>,
    }
    impl Executor for Paused {
        fn prepare(&self, policy: Policy) {
            self.inner.prepare(policy);
        }
        fn status(&self) -> Status {
            self.asked.send(()).unwrap();
            self.go.lock().unwrap().recv_timeout(SOON).unwrap();
            self.inner.status()
        }
        fn submit(&self, batch: Batch, reply: Reply) {
            self.inner.submit(batch, reply);
        }
    }

    #[test]
    fn a_result_that_arrives_while_finishing_is_not_written() {
        for finished in [true, false] {
            let inner = Arc::new(Simulated::new(Behaviour::Stuck));
            let ((asked, question), (go, wait)) = (channel(), channel());
            let paused: Arc<dyn Executor> = Arc::new(Paused {
                inner: inner.clone(),
                asked,
                go: Mutex::new(wait),
            });
            let (server, written) = held(&paused, 1);
            std::thread::scope(|scope| {
                scope.spawn(|| inner.release());
                question.recv_timeout(SOON).unwrap();
                if finished {
                    server.finish();
                }
                go.send(()).unwrap();
            });
            // El hilo que escribe tarda microsegundos.
            let start = Instant::now();
            while written.lock().unwrap().is_empty() && start.elapsed() < SOON / 100 {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(written.lock().unwrap().is_empty(), finished);
        }
    }

    #[test]
    fn nobody_keeps_the_executor_once_the_server_is_gone() {
        let inner = Arc::new(Simulated::new(Behaviour::Stuck));
        let ((asked, question), (go, wait)) = (channel(), channel());
        let paused: Arc<dyn Executor> = Arc::new(Paused {
            inner: inner.clone(),
            asked,
            go: Mutex::new(wait),
        });
        let (server, _) = held(&paused, 1);
        std::thread::scope(|scope| {
            scope.spawn(|| inner.release());
            question.recv_timeout(SOON).unwrap();
            // La respuesta del lote está consultando al ejecutor.
            let gone = scope.spawn(move || drop(server));
            std::thread::sleep(Duration::from_millis(5));
            assert!(!gone.is_finished());
            go.send(()).unwrap();
            gone.join().unwrap();
            assert_eq!(Arc::strong_count(&paused), 1);
        });
    }

    #[test]
    fn a_send_that_panics_closes_the_channel() {
        let broken = |_: &[u8]| -> io::Result<()> { panic!("envío roto, parte de la prueba") };
        let (done, finished) = channel();
        std::thread::spawn(move || {
            let remote = Remote::new(broken);
            remote.prepare(Policy::Any);
            while remote.status() != Status::Off(Reason::Lost) {
                std::thread::yield_now();
            }
            remote.finish();
            let executor = Arc::new(Simulated::new(Behaviour::Stuck));
            let server = Server::new(executor, Policy::Any, broken).unwrap();
            server.interrupt(&[1]);
            server.finish();
            let _ = done.send(());
        });
        assert!(finished.recv_timeout(SOON).is_ok(), "espera sin fin");
    }

    #[test]
    fn answers_are_checked_before_they_are_used() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let remote = Remote::new(move |m| {
            log.lock().unwrap().push(m.to_vec());
            Ok(())
        });
        let capacity = crate::Capacity {
            rate: 1e12,
            peak: 1e12,
            overhead: Duration::ZERO,
            samples: 100,
            validated: true,
        };
        let done = |id, states| Message::Done {
            id,
            outcome: Ok((states, Times::default())),
        };
        remote
            .receive(Message::Status(Status::Ready(capacity)))
            .unwrap();
        let rounds = Arc::new(sample(997, 64));
        let list: Vec<_> = (0..4)
            .map(|_| submit(&remote, &rounds, states(997, 3)).0)
            .collect();
        remote.receive(done(1, vec![1; 3])).unwrap();
        remote.receive(done(1, vec![2; 3])).unwrap();
        assert_eq!(wait(&list[1]).unwrap().0, [1; 3]);
        assert!(list[1].try_recv().is_err(), "respondió dos veces");
        remote.receive(done(0, vec![1; 2])).unwrap();
        assert_eq!(wait(&list[0]).unwrap_err(), Failure::Wrong);
        remote.receive(done(2, vec![pack(997, 0); 3])).unwrap();
        assert_eq!(wait(&list[2]).unwrap_err(), Failure::Wrong);
        assert!(remote.receive(done(4, vec![1; 3])).is_err());
        assert!(remote.receive(Message::Trim).is_err());
        remote.close();
        assert_eq!(wait(&list[3]).unwrap_err(), Failure::Lost);
        assert_eq!(remote.status(), Status::Off(Reason::Lost));
        remote
            .receive(Message::Status(Status::Ready(capacity)))
            .unwrap();
        assert_eq!(remote.status(), Status::Off(Reason::Lost));
        remote.finish();
    }

    #[test]
    fn the_server_trusts_nothing() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let server = Server::new(executor.clone(), Policy::Validated, |_| Ok(())).unwrap();
        let rounds = Arc::new(sample(997, 64));
        let batch = |id, rounds, state| Message::Batch {
            id,
            rounds,
            states: vec![state; 2],
        };
        let refused = |m| server.receive(m).unwrap_err().0;
        assert_eq!(refused(batch(0, 0, 1)), "constantes");
        server.receive(Message::Rounds { id: 5, rounds }).unwrap();
        assert_eq!(refused(batch(0, 4, 1)), "constantes");
        assert_eq!(refused(batch(0, 5, 998)), "lote");
        server.receive(batch(3, 5, 997)).unwrap();
        for id in [0, 3, u32::MAX] {
            assert_eq!(refused(batch(id, 5, 1)), "lote");
        }
        assert_eq!(refused(Message::Cancel { id: 4 }), "lote");
        server.receive(Message::Cancel { id: 1 }).unwrap();
        assert_eq!(refused(Message::Status(Status::Idle)), "sentido");
        // El cupo rechaza lo que sobra sin cerrar el canal.
        for id in 4..30 {
            server.receive(batch(id, 5, 1)).unwrap();
        }
        assert_eq!(executor.held(), WAITING);
        drop(server);
        assert_eq!(executor.held(), 0);
        assert_eq!(unpack(pack(3, 4)), [3, 4]);
    }

    #[test]
    fn a_broken_channel_loses_the_pending_batches() {
        let executor = Arc::new(Simulated::new(Behaviour::Stuck));
        let pair = pair(&executor).ready();
        let rounds = Arc::new(sample(997, 64));
        let (answer, _) = submit(&*pair.remote, &rounds, states(997, 9));
        assert!(executor.wait_held(SOON));
        let Pair { remote, server, .. } = pair;
        drop(server);
        // El primer envío que falla avisa a todos.
        remote.trim();
        std::thread::sleep(Duration::from_millis(5));
        remote.trim();
        assert_eq!(wait(&answer).unwrap_err(), Failure::Lost);
        assert_eq!(remote.status(), Status::Off(Reason::Lost));
        let (answer, _) = submit(&*remote, &rounds, states(997, 9));
        assert_eq!(wait(&answer).unwrap_err(), Failure::Lost);
    }
}
