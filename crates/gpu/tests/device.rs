//! Pruebas del ejecutor sobre un adaptador real o por software.
//!
//! Usan la primera GPU del equipo, y sin ninguna no comprueban nada. Con
//! `CENTOLLO_GPU_TEST=llvmpipe` exigen ese adaptador, como hace la integración
//! continua.
#![cfg(feature = "device")]
use centollo_gpu::{
    Batch, Choice, Device, Executor, Failure, Host, Kind, MAX_SAMPLES, Outcome, Policy, Reason,
    Reply, Rounds, Server, Status, Term, pack, wgpu,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::time::{Duration, Instant};

const LONG: Duration = Duration::from_secs(40);

fn choice() -> Choice {
    Choice {
        name: std::env::var("CENTOLLO_GPU_TEST").ok(),
        ..Choice::default()
    }
}
fn ready(choice: Choice) -> Option<Device> {
    let device = Device::new(choice);
    assert_eq!(device.status(), Status::Idle);
    device.prepare(Policy::Any);
    assert!(device.settle(LONG));
    match device.status() {
        Status::Ready(_) => Some(device),
        other if std::env::var_os("CENTOLLO_GPU_TEST").is_some() => panic!("sin GPU: {other:?}"),
        other => {
            eprintln!("prueba omitida, sin GPU: {other:?}");
            None
        }
    }
}
fn rounds(modulus: u32, length: u32) -> Arc<Rounds> {
    let term = |i: u32| Term {
        scale: match i.wrapping_mul(0x9e37_79b9) >> 29 {
            0..4 => None,
            4 => Some(0),
            5 => Some(modulus),
            _ => Some(i * 97 % modulus),
        },
        offset: if i.is_multiple_of(11) {
            modulus - 1
        } else {
            i * 919
        },
    };
    Arc::new(Rounds::new(modulus, (0..length).map(term)).unwrap())
}
fn states(modulus: u32, count: usize) -> Vec<u32> {
    let state = |i: u32| match i {
        0 => pack(modulus, modulus),
        1 => pack(0, modulus),
        2 => pack(modulus, 0),
        _ => pack(i * 7 % (modulus + 1), i / 5 * 11 % (modulus + 1)),
    };
    (0..count as u32).map(state).collect()
}
struct Pending {
    answer: mpsc::Receiver<Outcome>,
    cancel: Arc<AtomicBool>,
}
impl Pending {
    fn wait(&self) -> Outcome {
        self.answer.recv_timeout(LONG).expect("sin respuesta")
    }
}
fn send(device: &Device, rounds: &Arc<Rounds>, states: Vec<u32>) -> Pending {
    let (send, answer) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let batch = Batch {
        rounds: rounds.clone(),
        states,
        cancel: cancel.clone(),
        lease: None,
    };
    device.submit(batch, Reply::new(move |r| drop(send.send(r))));
    Pending { answer, cancel }
}
fn check(device: &Device, rounds: &Arc<Rounds>, count: usize) {
    let input = states(rounds.modulus(), count);
    let (out, times) = send(device, rounds, input.clone()).wait().unwrap();
    assert_eq!(out.len(), count);
    assert!(times.longest <= times.run);
    let step = 1 + count * rounds.len() / 40_000_000;
    for i in (0..count).step_by(step).chain([count - 1]) {
        let right = rounds.evaluate(input[i]);
        assert_eq!(
            out[i],
            right,
            "módulo {}, {} rondas, muestra {i} de {count}",
            rounds.modulus(),
            rounds.len()
        );
    }
}

#[test]
fn every_modulus_length_and_size_matches_the_reference() {
    let Some(device) = ready(choice()) else {
        return;
    };
    // Longitudes alrededor de la tanda del programa y tamaños alrededor del
    // grupo de trabajo. Los lotes cortos reutilizan búferes con restos de otros.
    for (modulus, length) in [
        (16, 2),
        (17, 14),
        (997, 16),
        (3187, 18),
        (3793, 1000),
        (4093, 4098),
        (4095, 30_002),
    ] {
        let rounds = rounds(modulus, length);
        for count in [1, 63, 961 * 27, 65, 64, 257] {
            check(&device, &rounds, count);
        }
    }
    let large = rounds(3793, 64);
    check(&device, &large, MAX_SAMPLES);
    let info = device.info().unwrap();
    assert!(!info.name.is_empty() && !info.backend.is_empty());
}

#[test]
fn cancelling_frees_the_queue_without_touching_other_batches() {
    let Some(device) = ready(choice()) else {
        return;
    };
    // El lote mayor. Una GPU dedicada tarda unos 300 ms y el resto, mucho más.
    let slow = rounds(3793, 1 << 20);
    let quick = rounds(1009, 128);
    let first = send(&device, &slow, states(3793, MAX_SAMPLES));
    let second = send(&device, &slow, states(3793, MAX_SAMPLES));
    let third = send(&device, &quick, states(1009, 500));
    std::thread::sleep(Duration::from_millis(30));
    first.cancel.store(true, Ordering::Relaxed);
    second.cancel.store(true, Ordering::Relaxed);
    for pending in [first, second] {
        assert_eq!(pending.wait().map(|_| ()), Err(Failure::Cancelled));
    }
    let out = third.wait().unwrap().0;
    let right = |(s, r): (&u32, &u32)| quick.evaluate(*s) == *r;
    assert!(states(1009, 500).iter().zip(&out).all(right));
}

#[test]
fn withdrawn_batches_leave_their_place_to_the_next_drawing() {
    let Some(device) = ready(choice()) else {
        return;
    };
    let (slow, quick) = (rounds(3793, 1 << 20), rounds(1009, 128));
    let mut inputs = vec![states(3793, MAX_SAMPLES)];
    inputs.extend((0..12).map(|_| states(3793, 64)));
    let old: Vec<_> = inputs
        .into_iter()
        .map(|input| send(&device, &slow, input))
        .collect();
    // El primero sigue ocupando la GPU cuando llegan los nuevos.
    for pending in &old[1..] {
        pending.cancel.store(true, Ordering::Relaxed);
    }
    let new: Vec<_> = (0..6)
        .map(|_| send(&device, &quick, states(1009, 500)))
        .collect();
    old[0].cancel.store(true, Ordering::Relaxed);
    for pending in new {
        assert_eq!(pending.wait().map(|(s, _)| s.len()), Ok(500));
    }
    assert!(old.iter().all(|p| p.wait().is_err()));
}

#[test]
fn the_queue_and_the_batches_are_bounded() {
    let Some(device) = ready(choice()) else {
        return;
    };
    let quick = rounds(1009, 128);
    let refused = |n| send(&device, &quick, vec![0; n]).wait().unwrap_err();
    assert_eq!(refused(0), Failure::Rejected);
    assert_eq!(refused(MAX_SAMPLES + 1), Failure::Rejected);
    // El lote mayor y las muestras ya preparadas, para que no termine casi
    // ninguno mientras se envían.
    let slow = rounds(3793, 1 << 20);
    let input = vec![states(3793, MAX_SAMPLES); 16];
    let list: Vec<_> = input
        .into_iter()
        .map(|states| send(&device, &slow, states))
        .collect();
    for p in &list {
        p.cancel.store(true, Ordering::Relaxed);
    }
    let outcomes: Vec<_> = list.iter().map(|p| p.wait().map(|_| ())).collect();
    let count = |f| outcomes.iter().filter(|o| **o == Err(f)).count();
    // Como mucho espera uno en curso, dos más si termina alguno y la cola.
    assert!(count(Failure::Busy) >= 5, "{outcomes:?}");
    assert_eq!(
        outcomes.iter().filter(|o| o.is_ok()).count()
            + count(Failure::Busy)
            + count(Failure::Cancelled),
        16
    );
    check(&device, &quick, 77);
}

#[test]
fn a_lost_device_answers_everything_and_can_restart() {
    let Some(device) = ready(choice()) else {
        return;
    };
    let r = rounds(3793, 2000);
    for round in 0..3 {
        device.lose();
        let list: Vec<_> = (0..3)
            .map(|_| send(&device, &r, states(3793, 5000)))
            .collect();
        for p in &list {
            assert_eq!(p.wait().unwrap_err(), Failure::Lost);
        }
        assert!(device.settle(LONG));
        assert_eq!(device.status(), Status::Off(Reason::Lost));
        assert_eq!(
            send(&device, &r, states(3793, 5)).wait().unwrap_err(),
            Failure::Lost
        );
        // El hilo anterior puede tardar un momento en soltar el dispositivo.
        let start = Instant::now();
        while device.status() == Status::Off(Reason::Lost)
            && start.elapsed() < Duration::from_secs(2)
        {
            device.prepare(Policy::Any);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(device.settle(LONG));
        if round < 2 {
            assert!(
                matches!(device.status(), Status::Ready(_)),
                "{:?}",
                device.status()
            );
            check(&device, &r, 5000);
        } else {
            // Un controlador que falla una y otra vez no se vuelve a intentar.
            assert_eq!(device.status(), Status::Off(Reason::Lost));
        }
    }
}

#[test]
fn a_device_lost_while_idle_is_noticed_and_restarted() {
    let Some(device) = ready(choice()) else {
        return;
    };
    let r = rounds(3793, 2000);
    let quiet: [&dyn Fn(); 2] = [&|| device.trim(), &|| assert!(device.rest(LONG))];
    for calm in quiet {
        check(&device, &r, 5000);
        device.lose();
        calm();
        let start = Instant::now();
        while matches!(device.status(), Status::Ready(_)) && start.elapsed() < LONG {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(device.status(), Status::Off(Reason::Lost));
        // Quien no consulte antes el estado también recibe una respuesta.
        let late = send(&device, &r, states(3793, 5)).wait();
        assert_eq!(late.unwrap_err(), Failure::Lost);
        while !matches!(device.status(), Status::Ready(_)) && start.elapsed() < LONG {
            device.prepare(Policy::Any);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    check(&device, &r, 5000);
}

#[test]
fn a_batch_past_its_deadline_is_abandoned() {
    let Some(device) = ready(choice()) else {
        return;
    };
    // Uno por software calcula dentro del propio envío y nunca llega tarde.
    if device.info().is_some_and(|i| i.kind == Kind::Software) {
        return;
    }
    // Muchos envíos, porque el primero puede terminar antes de consultarlo.
    let r = rounds(3793, 1 << 20);
    device.set_patience(Duration::ZERO);
    let first = send(&device, &r, states(3793, MAX_SAMPLES));
    let second = send(&device, &r, states(3793, 100));
    assert_eq!(first.wait().unwrap_err(), Failure::Timeout);
    assert_eq!(second.wait().unwrap_err(), Failure::Lost);
    assert_eq!(device.status(), Status::Off(Reason::Stuck));
    // Un dispositivo que se detuvo no se reinicia en la misma sesión.
    device.prepare(Policy::Any);
    assert_eq!(device.status(), Status::Off(Reason::Stuck));
}

#[test]
fn it_rests_and_stops_at_any_moment() {
    if ready(choice()).is_none() {
        return;
    }
    let r = rounds(1009, 256);
    for delay in [0, 1, 7, 20, 45, 70, 110, 160] {
        let device = Device::new(choice());
        assert!(device.rest(Duration::ZERO) && device.settle(Duration::ZERO));
        device.prepare(Policy::Any);
        std::thread::sleep(Duration::from_millis(delay));
        assert!(device.rest(LONG));
        // El reposo solo aplaza el arranque.
        device.prepare(Policy::Any);
        assert!(device.settle(LONG));
        check(&device, &r, 300);
        assert!(device.rest(LONG));
        check(&device, &r, 700);
        device.trim();
        check(&device, &r, 100);
        let pending = send(&device, &r, states(1009, 9));
        assert!(device.stop(LONG));
        assert!(matches!(
            pending.wait(),
            Ok(_) | Err(Failure::Lost | Failure::Cancelled)
        ));
        assert_eq!(device.status(), Status::Off(Reason::Closed));
        device.prepare(Policy::Any);
        assert_eq!(
            send(&device, &r, states(1009, 9)).wait().unwrap_err(),
            Failure::Lost
        );
        assert!(device.stop(Duration::ZERO));
    }
}

#[test]
fn dropping_it_answers_the_pending_batches() {
    let Some(device) = ready(choice()) else {
        return;
    };
    let r = rounds(3793, 1 << 14);
    let list: Vec<_> = (0..4)
        .map(|_| send(&device, &r, states(3793, MAX_SAMPLES)))
        .collect();
    drop(device);
    for p in &list {
        assert!(matches!(
            p.wait(),
            Ok(_) | Err(Failure::Lost | Failure::Cancelled)
        ));
    }
}

#[test]
fn the_answer_of_a_batch_may_hold_the_last_reference() {
    let Some(device) = ready(choice()) else {
        return;
    };
    let device = Arc::new(device);
    let last = device.clone();
    let (send, answer) = mpsc::channel();
    let batch = Batch {
        rounds: rounds(3793, 1 << 15),
        states: states(3793, 1 << 16),
        cancel: Arc::default(),
        lease: None,
    };
    let reply = Reply::new(move |outcome| {
        // La prueba ya ha soltado la suya.
        while Arc::strong_count(&last) > 1 {
            std::thread::yield_now();
        }
        let start = Instant::now();
        drop(last);
        let _ = send.send((outcome.is_ok(), start.elapsed()));
    });
    device.submit(batch, reply);
    drop(device);
    let (right, waited) = answer.recv_timeout(LONG).unwrap();
    assert!(right && waited < Duration::from_secs(1), "{waited:?}");
}

const LEAVE: &str = "CENTOLLO_GPU_LEAVE";
/// Lo que hace el proceso de la prueba siguiente. Termina nada más soltar el
/// dispositivo, sin dar tiempo a que otro hilo acabe con el controlador.
fn leave(mode: &str) -> ! {
    let device = Arc::new(ready(choice()).unwrap());
    check(&device, &rounds(3793, 4096), 1 << 16);
    match mode {
        "reposo" => assert!(device.rest(LONG)),
        "servidor" => drop(Server::new(device.clone(), Policy::Any, |_| Ok(())).unwrap()),
        _ => assert_eq!(mode, "nada"),
    }
    drop(device);
    std::process::exit(0)
}
#[test]
fn the_process_can_end_right_after_dropping_it() {
    if let Ok(mode) = std::env::var(LEAVE) {
        leave(&mode)
    }
    if ready(choice()).is_none() {
        return;
    }
    for mode in ["nada", "reposo", "servidor"] {
        for turn in 0..4 {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "the_process_can_end_right_after_dropping_it"])
                .env(LEAVE, mode)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "{mode}, vuelta {turn}: {status}");
        }
    }
}

#[test]
fn only_validated_devices_start_without_a_request() {
    let options = choice();
    let required = options.name.is_some();
    let device = Device::new(options);
    device.prepare(Policy::Validated);
    assert!(device.settle(LONG));
    let first = device.status();
    device.prepare(Policy::Any);
    assert!(device.settle(LONG));
    let second = device.status();
    match (first, second) {
        (Status::Ready(c), Status::Ready(_)) => {
            assert!(c.validated);
            assert_eq!(second, first);
        }
        (Status::Off(Reason::Unvalidated), Status::Ready(c)) => assert!(!c.validated),
        // El filtro previo puede descartar la plataforma sin cargar el controlador.
        // Solo al pedir cualquier GPU se comprueba si hay alguna disponible.
        (Status::Off(Reason::Unvalidated | Reason::Missing), Status::Off(Reason::Missing))
            if !required =>
        {
            assert!(device.info().is_none())
        }
        _ => panic!("GPU con Validated: {first:?}, con Any: {second:?}"),
    }
}

#[test]
fn several_devices_start_at_once() {
    // Escalonados, para que unos enumeren los adaptadores mientras otros crean
    // su dispositivo.
    let begin = Barrier::new(12);
    std::thread::scope(|scope| {
        for i in 0..12 {
            let begin = &begin;
            scope.spawn(move || {
                begin.wait();
                std::thread::sleep(Duration::from_millis(i * 5));
                if let Some(device) = ready(choice()) {
                    check(&device, &rounds(997 + i as u32, 64), 300);
                }
            });
        }
    });
}

#[test]
fn an_unknown_adapter_is_reported() {
    let device = Device::new(Choice {
        name: Some("adaptador que no existe".into()),
        ..Choice::default()
    });
    device.prepare(Policy::Validated);
    assert!(device.settle(LONG));
    assert!(matches!(
        device.status(),
        Status::Off(Reason::Unvalidated | Reason::Missing)
    ));
    device.prepare(Policy::Any);
    assert!(device.settle(LONG));
    assert_eq!(device.status(), Status::Off(Reason::Missing));
    assert_eq!(device.info(), None);
}

#[test]
fn a_device_of_the_host_is_shared_and_survives() {
    // El anfitrión crea su propia instancia fuera del cerrojo de arranque
    // del motor. Algunos controladores fallan al enumerar adaptadores en
    // dos instancias a la vez. Aislar solo esta prueba conserva todas las
    // llamadas concurrentes del anfitrión y del ejecutor sobre el dispositivo.
    const HOST: &str = "CENTOLLO_TEST_HOST_PROCESS";
    if std::env::var_os(HOST).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_device_of_the_host_is_shared_and_survives"])
            .env(HOST, "1")
            .status()
            .unwrap();
        assert!(status.success(), "proceso del anfitrión: {status}");
        return;
    }
    let mut options = wgpu::InstanceDescriptor::new_without_display_handle();
    options.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(options);
    let name = choice().name.map(|n| n.to_lowercase());
    let adapters = block(instance.enumerate_adapters(wgpu::Backends::all()));
    let Some(adapter) = adapters.into_iter().find(|a| {
        let info = a.get_info();
        name.as_ref()
            .map_or(info.device_type != wgpu::DeviceType::Cpu, |n| {
                info.name.to_lowercase().contains(n)
            })
    }) else {
        return assert!(name.is_none());
    };
    let (device, queue) = block(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::downlevel_defaults(),
        ..Default::default()
    }))
    .unwrap();
    let errors = Arc::new(AtomicBool::new(false));
    let mark = errors.clone();
    device.on_uncaptured_error(Arc::new(move |_| mark.store(true, Ordering::Release)));
    let host = Host {
        adapter,
        device: device.clone(),
        queue: queue.clone(),
    };
    let executor = ready(Choice {
        host: Some(host),
        ..Choice::default()
    })
    .unwrap();
    check(&executor, &rounds(3793, 1000), 5000);
    // Otro hilo del anfitrión puede recoger los avisos de los lotes.
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                queue.submit([]);
                let _ = device.poll(wgpu::PollType::Poll);
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        let r = rounds(3793, 64);
        let input = states(3793, 4096);
        let failed = (0..1500).find_map(|turn| {
            let outcome = send(&executor, &r, input.clone()).wait();
            outcome.err().map(|failure| (turn, failure))
        });
        done.store(true, Ordering::Relaxed);
        assert_eq!(failed, None);
    });
    drop(executor);
    // El anfitrión sigue usando su dispositivo.
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, &[7; 64]);
    queue.submit([]);
    let done = Arc::new(AtomicBool::new(false));
    let mark = done.clone();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        mark.store(r.is_ok(), Ordering::Release)
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(done.load(Ordering::Acquire) && !errors.load(Ordering::Acquire));
    assert_eq!(buffer.slice(..).get_mapped_range().unwrap()[..], [7; 64]);
}

/// El adaptador que no calcula sirve de dispositivo que se equivoca.
#[cfg(feature = "noop")]
#[test]
fn a_device_that_computes_wrong_is_discarded() {
    let device = Device::new(Choice {
        name: Some("noop".into()),
        ..Choice::default()
    });
    device.prepare(Policy::Any);
    assert!(device.settle(LONG));
    assert_eq!(device.status(), Status::Off(Reason::Wrong));
    let r = rounds(1009, 64);
    let refused = send(&device, &r, states(1009, 9)).wait();
    assert_eq!(refused.unwrap_err(), Failure::Lost);
}

fn block<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        std::thread::yield_now();
    }
}
