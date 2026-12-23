//! Mide el coste de tener la GPU en otro proceso.
//!
//! `gpu_remote [ADAPTADOR] [muestras=N] [rondas=N] [cadena]` abre la GPU y
//! lanza una copia de sí mismo como motor. Los lotes cruzan por la entrada y la
//! salida estándar del hijo. Este compara cada resultado con la CPU e informa
//! por la salida de errores. Con `cadena`, la GPU está en un tercer proceso y
//! cada lote cruza dos canales.
use centollo_gpu::wire::Message;
use centollo_gpu::{
    Batch, Choice, Device, Executor, Outcome, Policy, Remote, Reply, Rounds, Server, Status, Term,
    pack,
};
use std::io::{BufReader, Read, Write};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const MODULUS: u32 = 3793;

fn option(name: &str, value: u32) -> u32 {
    let given = std::env::args().find_map(|a| a.strip_prefix(name)?.parse().ok());
    given.unwrap_or(value)
}
fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}
fn run(to: &dyn Executor, rounds: &Arc<Rounds>, states: Vec<u32>) -> Outcome {
    let (send, answer) = mpsc::channel();
    let batch = Batch {
        rounds: rounds.clone(),
        states,
        cancel: Arc::new(AtomicBool::new(false)),
        lease: None,
    };
    to.submit(batch, Reply::new(move |r| drop(send.send(r))));
    answer.recv().expect("respuesta")
}
fn work() -> (Arc<Rounds>, Vec<u32>) {
    let term = |i: u32| Term {
        scale: (i % 2 == 1).then_some(i * 97 % MODULUS),
        offset: i * 919 % MODULUS,
    };
    let rounds = Rounds::new(MODULUS, (0..option("rondas=", 100_000)).map(term));
    let state = |i: u32| pack(i * 7 % (MODULUS + 1), i / 5 * 11 % (MODULUS + 1));
    let states = (0..option("muestras=", 1 << 16)).map(state).collect();
    (Arc::new(rounds.expect("rondas")), states)
}
/// Repite el mismo lote y devuelve el menor tiempo total y el del cálculo.
fn measure(to: &dyn Executor, rounds: &Arc<Rounds>, states: &[u32]) -> (Duration, Duration, bool) {
    let mut best = (Duration::MAX, Duration::MAX);
    let mut right = true;
    for _ in 0..40 {
        let input = states.to_vec();
        let start = Instant::now();
        let (out, times) = run(to, rounds, input).expect("lote");
        best = best.min((start.elapsed(), times.run));
        right &= rounds.returns(&out);
        for i in (0..states.len()).step_by(4001) {
            right &= rounds.evaluate(states[i]) == out[i];
        }
    }
    (best.0, best.1, right)
}

/// Escribe en la salida estándar.
fn publish(message: &[u8]) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(message)?;
    out.flush()
}
/// Ejecutor cuyas respuestas llegan por `input`.
fn connect(remote: Remote, mut input: impl Read + Send + 'static) -> Arc<Remote> {
    let remote = Arc::new(remote);
    let reader = remote.clone();
    std::thread::spawn(move || {
        while let Ok(message) = Message::read(&mut input) {
            if reader.receive(message).is_err() {
                break;
            }
        }
        reader.close();
    });
    remote
}
/// Otra copia de este programa con un papel distinto.
fn launch(role: &str) -> Child {
    Command::new(std::env::current_exe().expect("ejecutable"))
        .args(std::env::args().skip(1).filter(|a| a != "cadena"))
        .arg(role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("proceso hijo")
}

/// El proceso que solo tiene la GPU.
fn graphics(device: Arc<Device>) -> ExitCode {
    let server = Server::new(device.clone(), Policy::Any, publish).expect("hilo");
    let mut input = BufReader::new(std::io::stdin());
    while let Ok(message) = Message::read(&mut input) {
        if server.receive(message).is_err() {
            break;
        }
    }
    drop(server);
    ExitCode::from(u8::from(!device.stop(Duration::from_secs(5))))
}

/// El motor, que no abre ninguna GPU.
fn engine() -> ExitCode {
    let remote = connect(Remote::new(publish), BufReader::new(std::io::stdin()));
    let start = Instant::now();
    remote.prepare(Policy::Any);
    while matches!(remote.status(), Status::Starting) {
        std::thread::sleep(Duration::from_micros(100));
    }
    let Status::Ready(_) = remote.status() else {
        eprintln!("GPU no disponible: {:?}", remote.status());
        return ExitCode::from(2);
    };
    eprintln!(
        "lista desde el otro proceso en {:.1} ms",
        ms(start.elapsed())
    );
    let (rounds, states) = work();
    let (total, run, right) = measure(&*remote, &rounds, &states);
    eprintln!(
        "otro proceso · {} muestras · {:.2} ms en total · {:.2} ms de cálculo · {:.2} ms de canal · resultado {}",
        states.len(),
        ms(total),
        ms(run),
        ms(total.saturating_sub(run)),
        if right { "exacto" } else { "DISTINTO" }
    );
    ExitCode::from(u8::from(!right))
}

fn main() -> ExitCode {
    let role = |name: &str| std::env::args().any(|a| a == name);
    if role("motor") {
        return engine();
    }
    let is_name = |a: &String| !a.contains('=') && a != "cadena" && a != "grafico";
    let device = Arc::new(Device::new(Choice {
        name: std::env::args().skip(1).find(is_name),
        ..Choice::default()
    }));
    if role("grafico") {
        return graphics(device);
    }
    let mut third = role("cadena").then(|| launch("grafico"));
    let executor: Arc<dyn Executor> = match &mut third {
        Some(child) => {
            let mut input = child.stdin.take().expect("entrada");
            let send = move |message: &[u8]| input.write_all(message);
            let output = child.stdout.take().expect("salida");
            connect(Remote::new(send), BufReader::new(output))
        }
        None => device.clone(),
    };
    let mut child = launch("motor");
    let mut input = child.stdin.take().expect("entrada");
    let send = move |message: &[u8]| input.write_all(message);
    let server = Server::new(executor.clone(), Policy::Any, send).expect("hilo");
    let mut output = BufReader::new(child.stdout.take().expect("salida"));
    while let Ok(message) = Message::read(&mut output) {
        if let Err(e) = server.receive(message) {
            eprintln!("{e}");
            break;
        }
    }
    // Tras un error, lo que quede en el canal ya no se interpreta.
    let _ = output.read(&mut [0]);
    let status = child.wait().expect("hijo");
    let (rounds, states) = work();
    if matches!(executor.status(), Status::Ready(_)) {
        let (total, run, right) = measure(&*executor, &rounds, &states);
        eprintln!(
            "desde la interfaz · {} muestras · {:.2} ms en total · {:.2} ms de cálculo · resultado {}",
            states.len(),
            ms(total),
            ms(run),
            if right { "exacto" } else { "DISTINTO" }
        );
    }
    drop((server, executor));
    if let Some(mut third) = third {
        // Sin canal, el tercer proceso termina solo.
        let _ = third.kill();
        let _ = third.wait();
    }
    let stopped = device.stop(Duration::from_secs(5));
    ExitCode::from(u8::from(!status.success() || !stopped))
}
