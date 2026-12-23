//! Comprueba y mide la GPU sin abrir ningún PDF.
//!
//! `gpu_probe [ADAPTADOR] [tramo=US] [repetir=N] [salir=MS]` arranca el dispositivo,
//! calcula lotes de varios tamaños y compara cada muestra con la CPU. Termina
//! con error si algo difiere. `tramo` es la duración de cada envío. `repetir` mide el mismo lote varias veces, para
//! ver cuánto tarda la GPU en alcanzar su frecuencia. `salir` detiene la GPU a
//! los milisegundos indicados y termina, como un programa que ya no la necesita.
use centollo_gpu::{
    Batch, Choice, Device, Executor, Outcome, Policy, Reason, Reply, Rounds, Status, Term, pack,
};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const MODULUS: u32 = 3793;

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}
fn option(name: &str) -> Option<u64> {
    std::env::args().find_map(|a| a.strip_prefix(name)?.parse().ok())
}
fn rounds(length: u32) -> Arc<Rounds> {
    let term = |i: u32| Term {
        scale: (i % 2 == 1).then_some(i * 97 % MODULUS),
        offset: i * 919 % MODULUS,
    };
    Arc::new(Rounds::new(MODULUS, (0..length).map(term)).expect("rondas"))
}
fn states(count: u32) -> Vec<u32> {
    let state = |i: u32| pack(i * 7 % (MODULUS + 1), i / 5 * 11 % (MODULUS + 1));
    (0..count).map(state).collect()
}
fn run(device: &Device, rounds: &Arc<Rounds>, states: Vec<u32>) -> Outcome {
    let (send, answer) = mpsc::channel();
    let batch = Batch {
        rounds: rounds.clone(),
        states,
        cancel: Arc::new(AtomicBool::new(false)),
        lease: None,
    };
    device.submit(batch, Reply::new(move |r| drop(send.send(r))));
    answer.recv().expect("respuesta")
}
fn stop(device: &Device) -> bool {
    let start = Instant::now();
    let stopped = device.stop(Duration::from_secs(5));
    let state = if stopped { "detenida" } else { "sin detener" };
    println!("{state} en {:.1} ms", ms(start.elapsed()));
    stopped
}

fn main() -> ExitCode {
    let device = Arc::new(Device::new(Choice {
        name: std::env::args().skip(1).find(|a| !a.contains('=')),
        slice: Duration::from_micros(option("tramo=").unwrap_or(8000)),
        ..Default::default()
    }));
    if let Some(delay) = option("salir=") {
        let device = device.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay));
            std::process::exit(i32::from(!stop(&device)))
        });
    }
    let start = Instant::now();
    device.prepare(Policy::Any);
    device.settle(Duration::from_secs(30));
    let elapsed = start.elapsed();
    if device.status() == Status::Off(Reason::Closed) {
        // Quien la ha detenido termina el proceso.
        loop {
            std::thread::park();
        }
    }
    let (Status::Ready(capacity), Some(info)) = (device.status(), device.info()) else {
        println!("GPU no disponible: {:?}", device.status());
        return ExitCode::from(2);
    };
    println!(
        "{} · {} · {} · {:?}",
        info.name, info.backend, info.driver, info.kind
    );
    println!(
        "arranque {:.1} ms · {:.2e} rondas·muestra/s · validada {}",
        ms(elapsed),
        capacity.rate,
        capacity.validated
    );
    let s = info.startup;
    println!(
        "controladores {:.1} · adaptador {:.1} · dispositivo {:.1} · programa {:.1} · comprobación {:.1} ms",
        ms(s.instance),
        ms(s.adapter),
        ms(s.device),
        ms(s.program),
        ms(s.check)
    );
    let mut wrong = 0;
    for (count, length) in [(4 << 10, 1024), (64 << 10, 16 << 10), (961 * 257, 100_000)] {
        let (rounds, states) = (rounds(length), states(count));
        match run(&device, &rounds, states.clone()) {
            Ok((out, times)) => {
                let step = if length > 20_000 { 211 } else { 1 };
                let bad = |i: &usize| rounds.evaluate(states[*i]) != out[*i];
                let bad = (0..states.len()).step_by(step).filter(bad).count();
                wrong += bad + usize::from(!rounds.returns(&out));
                println!(
                    "{count:>7} muestras × {length:>6} rondas · {:>7.2} ms · envío máximo {:.2} ms · distintas {bad} de {}",
                    ms(times.run),
                    ms(times.longest),
                    states.len().div_ceil(step)
                );
            }
            Err(e) => {
                println!("{count:>7} muestras × {length:>6} rondas · {e:?}");
                wrong += 1;
            }
        }
    }
    if let Some(times) = option("repetir=") {
        let (rounds, states) = (rounds(100_000), states(961 * 257));
        let first = Instant::now();
        let list = (0..times).map(|_| match run(&device, &rounds, states.clone()) {
            Ok((_, times)) => format!("{:.1}@{:.0}", ms(times.run), ms(first.elapsed())),
            Err(e) => format!("{e:?}"),
        });
        println!("ms@instante: {}", list.collect::<Vec<_>>().join(" "));
    }
    ExitCode::from(u8::from(wrong > 0 || !stop(&device)))
}
