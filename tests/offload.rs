//! Reparto de los sombreados enteros entre la CPU y un ejecutor. Casi todo se
//! comprueba con ejecutores simulados, que no necesitan una GPU. El control es
//! siempre el dibujo solo con CPU, y la igualdad es exacta.
#![cfg(feature = "offload")]
use centollo_pdf::native::gpu::simulated::{Behaviour, Simulated};
use centollo_pdf::native::gpu::{
    Batch, Capacity, Executor, Failure, Policy, Reason, Reply, Status, Times,
};
use centollo_pdf::native::{
    Acceleration, Document, Error, Fallback, MemoryBudget, Options, Region, Renderer, Viewport,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[allow(dead_code)]
mod support;
use support::{pdf, stream};

const SOON: Duration = Duration::from_secs(20);

/// Función que alterna dos registros con un módulo común. Las rondas con factor
/// y las cuadráticas se mezclan como en los documentos reales.
fn rounds(modulus: u32, count: u32) -> String {
    let mut code = String::from("{ cvi exch cvi exch ");
    for i in 0..count {
        let factor = i.wrapping_mul(0x9e37_79b9) >> 30;
        if factor < 2 {
            code.push_str("dup dup mul ");
        } else {
            code.push_str(&format!("dup {} mul ", 97 * i % modulus));
        }
        let offset = 919 * i % modulus;
        code.push_str(&format!("{offset} add 3 2 roll add {modulus} mod "));
    }
    // El final depende de los dos registros, así que ninguno puede faltar.
    code.push_str(&format!(
        "{modulus} div exch {modulus} div exch 2 copy add 2 div }}"
    ));
    code
}
/// Página de 96 × 64 puntos con el sombreado y una transformación propia.
fn page(shading: &str, function: &str, content: &[u8]) -> Vec<u8> {
    pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 96 64] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Shading << /S 5 0 R >> >> >>"
            .to_vec(),
        stream("", content),
        format!("<< /ShadingType 1 /ColorSpace /DeviceRGB {shading} /Function 6 0 R >>")
            .into_bytes(),
        stream(
            "/FunctionType 4 /Domain [0 997 0 997] /Range [0 1 0 1 0 1]",
            function.as_bytes(),
        ),
    ])
}
const WHOLE: &str = "/Domain [0 997 0 997] /Matrix [.0963 0 0 .0642 0 0]";
/// El dominio girado deja fuera las esquinas de la página.
const TURNED: &str = "/Domain [120 900 30 640] /Matrix [.07 .03 -.05 .06 30 -4]";

fn source(shading: &str) -> Vec<u8> {
    page(
        shading,
        &rounds(997, 4200),
        b"1 1 0 rg 0 0 96 64 re f /S sh",
    )
}
fn open(bytes: &[u8], threads: usize) -> Document {
    let options = Options {
        threads,
        ..Options::default()
    };
    Document::from_bytes_with(bytes.to_vec(), options).unwrap()
}
fn with(document: &Document, executor: &Arc<Simulated>) -> Renderer {
    let mut renderer = document.renderer();
    renderer.set_acceleration(Acceleration::PreferGpu);
    renderer.set_executor(executor.clone());
    renderer
}
fn cpu(document: &Document) -> Renderer {
    let mut renderer = document.renderer();
    renderer.set_acceleration(Acceleration::Cpu);
    renderer
}
/// Velocidad parecida a la de la CPU, para que los dos tengan trabajo.
fn modest() -> Capacity {
    Capacity {
        rate: 2e10,
        peak: 2e10,
        overhead: Duration::ZERO,
        samples: 4096,
        validated: true,
    }
}

#[test]
fn every_executor_gives_the_same_pixels() {
    use Behaviour::*;
    let slow = Duration::from_millis(4);
    for shading in [WHOLE, TURNED] {
        let bytes = source(shading);
        let expected = cpu(&open(&bytes, 4)).render(1, 192).unwrap();
        for behaviour in [
            Correct(Duration::ZERO),
            Correct(slow),
            Missing,
            Late(slow),
            Late(SOON),
            Stuck,
            Frozen,
            Failing(Failure::Busy),
            Failing(Failure::Lost),
            Failing(Failure::Timeout),
            Fragile,
            OutOfRange,
            Short,
            Silent,
        ] {
            for threads in [1, 2, 7] {
                let executor = Arc::new(Simulated::with(behaviour, modest()));
                let document = open(&bytes, threads);
                let mut renderer = with(&document, &executor);
                let image = renderer.render(1, 192).unwrap();
                assert_eq!(image, expected, "{behaviour:?} con {threads} hilos");
                let stats = renderer.acceleration_stats();
                assert_eq!(stats.candidates, 1);
                let total = 192 * 128;
                assert_eq!(
                    stats.used + stats.recovered + stats.cpu,
                    total,
                    "{behaviour:?} {stats:?}"
                );
                match behaviour {
                    Missing => {
                        assert_eq!(stats.batches, 0);
                        let missing = Fallback::Unavailable(Reason::Missing);
                        assert_eq!(stats.fallback, Some(missing));
                    }
                    Late(SOON) => assert_eq!(stats.fallback, Some(Fallback::Starting)),
                    Failing(f) if stats.batches > 0 => {
                        assert_eq!(stats.fallback, Some(Fallback::Failed(f)));
                        assert_eq!(stats.used, 0);
                        // Que no quepa otro lote no es un fallo de la GPU.
                        assert_eq!(stats.failures == 0, f == Failure::Busy);
                    }
                    OutOfRange | Short if stats.failures > 0 => {
                        let wrong = Fallback::Failed(Failure::Wrong);
                        assert_eq!((stats.fallback, stats.used), (Some(wrong), 0));
                    }
                    _ => {}
                }
                executor.release();
            }
        }
    }
}

#[test]
fn all_the_work_can_come_from_the_executor() {
    for shading in [WHOLE, TURNED] {
        let bytes = source(shading);
        for threads in [1, 3] {
            let document = open(&bytes, threads);
            let expected = cpu(&document).render(1, 96).unwrap();
            let executor = Arc::new(Simulated::with(
                Behaviour::Late(Duration::from_millis(3)),
                modest(),
            ));
            // Otro documento, para no recibir la imagen de la caché común.
            let mut renderer = with(&open(&bytes, threads), &executor);
            renderer.set_exclusive_gpu(true);
            assert_eq!(renderer.render(1, 96).unwrap(), expected);
            let stats = renderer.acceleration_stats();
            assert_eq!((stats.used, stats.cpu, stats.recovered), (96 * 64, 0, 0));
            assert!(stats.batches >= 2, "{stats:?}");
            // Solo viajan las muestras que cubre el sombreado.
            assert_eq!(executor.samples() as u64 * 4, stats.bytes_received);
            assert_eq!(executor.samples() == 96 * 64, shading == WHOLE);
        }
    }
}

/// La prueba decisiva del reparto. El ejecutor retiene su parte y la suelta
/// cuando la CPU ya ha terminado.
#[test]
fn a_stuck_executor_delays_nothing_and_publishes_nothing() {
    let bytes = source(WHOLE);
    for threads in [1, 4] {
        let expected = cpu(&open(&bytes, threads)).render(1, 192).unwrap();
        let budget = MemoryBudget::new(1 << 32);
        let options = Options {
            threads,
            ..Options::default()
        };
        let document = budget.from_bytes(bytes.clone(), options).unwrap();
        let executor = Arc::new(Simulated::with(Behaviour::Frozen, modest()));
        let mut renderer = with(&document, &executor);
        let image = renderer.render(1, 192).unwrap();
        assert_eq!(image, expected);
        let stats = renderer.acceleration_stats();
        assert!(executor.held() > 0 && stats.used == 0 && stats.recovered > 0);
        // Lo que retiene el ejecutor sigue reservado hasta que lo suelta.
        let held = budget.reserved_bytes();
        executor.release();
        let lots = stats.batches * 8 * 256;
        assert!(held - budget.reserved_bytes() >= lots, "{held}");
        assert_eq!(renderer.render(1, 192).unwrap(), expected);
        assert_eq!(renderer.stats().draws, 1);
        // Tras varios dibujos sin provecho deja de intentarlo.
        for side in [100, 101, 102] {
            renderer.render(1, side).unwrap();
        }
        let before = executor.batches();
        renderer.render(1, 103).unwrap();
        assert_eq!(executor.batches(), before);
        let stats = renderer.acceleration_stats();
        assert_eq!(stats.fallback, Some(Fallback::Unproductive));
        executor.release();
    }
}

#[test]
fn giving_up_ignores_cancelled_drawings_and_ends_after_a_pause() {
    let document = open(&source(WHOLE), 1);
    let region = |side| Region {
        x: 0,
        y: 0,
        width: side,
        height: 100,
    };
    let slow = Behaviour::Correct(Duration::from_millis(1));
    let executor = Arc::new(Simulated::with(slow, modest()));
    let mut renderer = with(&document, &executor);
    // Un gesto de zoom descarta varias teselas seguidas.
    for side in 150..156 {
        let (watched, before) = (executor.clone(), executor.batches());
        let stop = move || watched.batches() > before;
        let result = renderer.region_with_cancel(1, 2., region(side), stop);
        assert!(matches!(result, Err(Error::Cancelled)));
    }
    let before = executor.batches();
    renderer.region(1, 2., region(160)).unwrap();
    assert!(executor.batches() > before, "sigue contando con él");
    // Uno que no responde se abandona, también si se alterna con la CPU.
    let frozen = Arc::new(Simulated::with(Behaviour::Frozen, modest()));
    renderer.set_executor(frozen.clone());
    let mut tried = vec![];
    for side in 60..92 {
        renderer.set_acceleration(Acceleration::Cpu);
        renderer.region(1, 2., region(side + 100)).unwrap();
        renderer.set_acceleration(Acceleration::PreferGpu);
        renderer.set_executor(frozen.clone());
        let before = frozen.batches();
        renderer.region(1, 2., region(side)).unwrap();
        tried.push(frozen.batches() > before);
        frozen.release();
    }
    let turns: Vec<_> = (0..32).filter(|&i| tried[i]).collect();
    assert_eq!(turns, [0, 1, 2, 18], "tres intentos, una pausa y otro más");
}

#[test]
fn a_cancelled_drawing_withdraws_its_batches_and_is_not_published() {
    let bytes = source(WHOLE);
    let region = Region {
        x: 5,
        y: 3,
        width: 177,
        height: 119,
    };
    for behaviour in [Behaviour::Stuck, Behaviour::Frozen] {
        for threads in [1, 4] {
            let document = open(&bytes, threads);
            let executor = Arc::new(Simulated::with(behaviour, modest()));
            let mut renderer = with(&document, &executor);
            let watched = executor.clone();
            // Se cancela en cuanto el ejecutor tiene trabajo.
            let stop = move || watched.held() > 0;
            let result = renderer.region_with_cancel(1, 2., region, stop);
            assert!(matches!(result, Err(Error::Cancelled)));
            assert_eq!(renderer.stats().draws, 0);
            assert_eq!(executor.held() > 0, behaviour == Behaviour::Frozen);
            executor.release();
            // La siguiente petición no recibe nada de la anterior.
            let good = Arc::new(Simulated::with(
                Behaviour::Correct(Duration::ZERO),
                modest(),
            ));
            renderer.set_executor(good);
            let image = renderer.region(1, 2., region).unwrap();
            let expected = cpu(&open(&bytes, threads)).region(1, 2., region).unwrap();
            assert_eq!(image, expected);
            assert_eq!(renderer.stats().draws, 1);
        }
    }
}

#[test]
fn the_mode_decides_who_is_asked() {
    let bytes = source(WHOLE);
    let document = open(&bytes, 2);
    let correct = Behaviour::Correct(Duration::ZERO);
    // En modo CPU nadie prepara el dispositivo.
    let executor = Arc::new(Simulated::with(correct, modest()));
    let mut renderer = with(&document, &executor);
    renderer.set_acceleration(Acceleration::Cpu);
    renderer.render(1, 96).unwrap();
    assert_eq!((executor.prepared(), executor.batches()), (0, 0));
    let stats = renderer.acceleration_stats();
    assert_eq!(stats.fallback, Some(Fallback::Disabled));
    // El modo automático no arranca nada para un dibujo pequeño.
    renderer.set_acceleration(Acceleration::Auto);
    renderer.render(1, 95).unwrap();
    assert_eq!(executor.prepared(), 0);
    let stats = renderer.acceleration_stats();
    assert_eq!(stats.fallback, Some(Fallback::Small));
    // Ni usa un dispositivo sin validar, aunque otro lo haya arrancado.
    let unvalidated = Capacity {
        validated: false,
        ..modest()
    };
    let executor = Arc::new(Simulated::with(correct, unvalidated));
    executor.prepare(Policy::Any);
    let mut renderer = open(&bytes, 1).renderer();
    renderer.set_executor(executor.clone());
    renderer.render(1, 1200).unwrap();
    assert_eq!(executor.batches(), 0);
    let stats = renderer.acceleration_stats();
    let reason = Fallback::Unavailable(Reason::Unvalidated);
    assert_eq!(stats.fallback, Some(reason));
    renderer.set_acceleration(Acceleration::PreferGpu);
    renderer.render(1, 1201).unwrap();
    assert!(executor.batches() > 0);
}

/// Anota el tamaño de cada lote.
struct Noted(Simulated, Mutex<Vec<usize>>);
impl Executor for Noted {
    fn prepare(&self, policy: Policy) {
        self.0.prepare(policy)
    }
    fn status(&self) -> Status {
        self.0.status()
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        self.1.lock().unwrap().push(batch.states.len());
        self.0.submit(batch, reply)
    }
}

#[test]
fn medium_drawings_add_up_before_a_device_is_started() {
    let bytes = page(WHOLE, &rounds(997, 4200), b"/S sh");
    let executor = Arc::new(Simulated::with(Behaviour::Late(SOON), modest()));
    let mut renderer = open(&bytes, 1).renderer();
    renderer.set_executor(executor.clone());
    // Cada uno son unos 100 ms de un hilo, y arrancar pide 250.
    let side = if cfg!(feature = "simd") { 530 } else { 187 };
    for (more, prepared) in [(0, 0), (1, 0), (2, 1)] {
        renderer.render(1, side + more).unwrap();
        assert_eq!(executor.prepared(), prepared, "dibujo {more}");
    }
}

/// No calcula nada. Al retirar los lotes, contesta en ese mismo momento.
#[derive(Default)]
struct Idle(Mutex<Vec<(Batch, Reply)>>);
impl Executor for Idle {
    fn prepare(&self, _: Policy) {}
    fn status(&self) -> Status {
        Status::Ready(modest())
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        self.0.lock().unwrap().push((batch, reply));
    }
    fn discard(&self) {
        let list = std::mem::take(&mut *self.0.lock().unwrap());
        for (batch, reply) in list {
            assert!(batch.cancelled());
            reply.send(Err(Failure::Cancelled));
        }
    }
}

#[test]
fn withdrawing_what_is_no_longer_needed_is_not_a_failure() {
    let bytes = source(WHOLE);
    let expected = cpu(&open(&bytes, 4)).render(1, 192).unwrap();
    let mut renderer = open(&bytes, 2).renderer();
    renderer.set_acceleration(Acceleration::PreferGpu);
    renderer.set_executor(Arc::new(Idle::default()));
    assert!(renderer.render(1, 192).unwrap() == expected);
    let stats = renderer.acceleration_stats();
    assert!(stats.batches > 0 && stats.recovered > 0, "{stats:?}");
    assert_eq!((stats.failures, stats.used), (0, 0));
}

/// Solo admite un lote a la vez.
struct Narrow(Simulated, Arc<AtomicBool>);
impl Executor for Narrow {
    fn prepare(&self, policy: Policy) {
        self.0.prepare(policy)
    }
    fn status(&self) -> Status {
        self.0.status()
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        if self.1.swap(true, Ordering::SeqCst) {
            return reply.send(Err(Failure::Busy));
        }
        let taken = self.1.clone();
        let reply = Reply::new(move |outcome| {
            taken.store(false, Ordering::SeqCst);
            reply.send(outcome)
        });
        self.0.submit(batch, reply)
    }
}

#[test]
fn a_full_executor_is_asked_for_less_and_not_abandoned() {
    let bytes = source(WHOLE);
    let expected = cpu(&open(&bytes, 4)).render(1, 192).unwrap();
    for (turn, threads) in [1, 2, 4, 8].into_iter().cycle().take(40).enumerate() {
        let exclusive = turn % 8 < 4;
        let correct = Behaviour::Correct(Duration::from_micros(50));
        let inner = Simulated::with(correct, modest());
        let mut renderer = open(&bytes, threads).renderer();
        renderer.set_acceleration(Acceleration::PreferGpu);
        renderer.set_executor(Arc::new(Narrow(inner, Arc::default())));
        renderer.set_exclusive_gpu(exclusive);
        let image = renderer.render(1, 192).unwrap();
        assert!(image == expected, "{threads} hilos, solo GPU: {exclusive}");
        let stats = renderer.acceleration_stats();
        assert_eq!(stats.failures, 0);
        // Con un hilo no se aparta nada más antes de saber que está lleno.
        if threads == 1 && exclusive {
            assert_eq!((stats.cpu, stats.recovered), (0, 0), "{stats:?}");
            assert_eq!(stats.fallback, None);
        }
    }
}

/// Con el equipo saturado o la GPU compartida, cada lote espera un tiempo fijo.
/// Si por eso encogieran, la espera pesaría más en el siguiente.
#[test]
fn a_device_that_waits_its_turn_still_gets_large_batches() {
    let bytes = page(WHOLE, &rounds(997, 4200), b"/S sh");
    let expected = cpu(&open(&bytes, 1)).render(1, 1200).unwrap();
    // El segundo no llegó a medirse sin esas esperas.
    for (rate, peak, least) in [(2e9, 2e11, 50_000), (1e9, 1e9, 7_000)] {
        let delayed = Capacity {
            rate,
            peak,
            samples: 1 << 20,
            ..modest()
        };
        let inner = Simulated::with(Behaviour::Correct(Duration::ZERO), delayed);
        let executor = Arc::new(Noted(inner, Mutex::default()));
        let mut renderer = open(&bytes, 1).renderer();
        renderer.set_acceleration(Acceleration::PreferGpu);
        renderer.set_executor(executor.clone());
        assert_eq!(renderer.render(1, 1200).unwrap(), expected);
        let first = executor.1.lock().unwrap().first().copied();
        assert!(first > Some(least), "{first:?} con {rate:e} y {peak:e}");
    }
}

/// Entró en reposo mientras arrancaba, al cerrarse el último documento. Solo
/// sigue cuando se lo vuelven a pedir, y puede dormirse otra vez.
struct Dozing {
    inner: Simulated,
    naps: usize,
}
impl Executor for Dozing {
    fn prepare(&self, policy: Policy) {
        self.inner.prepare(policy);
    }
    fn status(&self) -> Status {
        if self.inner.prepared() < self.naps {
            return Status::Starting;
        }
        self.inner.status()
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        self.inner.submit(batch, reply);
    }
}

#[test]
fn a_device_that_rested_while_starting_is_asked_again() {
    let bytes = source(WHOLE);
    // El primer aviso llega antes de analizar la función, y el segundo después.
    for naps in [1, 2] {
        let correct = Behaviour::Correct(Duration::ZERO);
        let executor = Arc::new(Dozing {
            inner: Simulated::new(correct),
            naps,
        });
        let mut renderer = open(&bytes, 1).renderer();
        renderer.set_acceleration(Acceleration::PreferGpu);
        renderer.set_executor(executor.clone());
        renderer.render(1, 192).unwrap();
        assert!(renderer.acceleration_stats().batches > 0, "{naps}");
    }
}

#[test]
fn impossible_speeds_do_not_break_the_drawing() {
    let bytes = source(WHOLE);
    for threads in [1, 4] {
        let expected = cpu(&open(&bytes, threads)).render(1, 192).unwrap();
        for rate in [0., -1., 5e-324, 1e-300, 1e300, f64::INFINITY, f64::NAN] {
            for peak in [0., 1e12, f64::INFINITY, f64::NAN] {
                let capacity = Capacity {
                    rate,
                    peak,
                    samples: 1 << 20,
                    ..modest()
                };
                let correct = Behaviour::Correct(Duration::ZERO);
                let executor = Arc::new(Simulated::with(correct, capacity));
                // Otro documento, para no recibir la imagen de la caché común.
                let mut renderer = with(&open(&bytes, threads), &executor);
                let image = renderer.render(1, 192).unwrap();
                assert_eq!(image, expected, "{rate:e} y {peak:e}, {threads} hilos");
                assert_eq!(renderer.acceleration_stats().candidates, 1);
            }
        }
    }
}

#[test]
fn a_program_that_promises_work_starts_the_device_before_its_analysis() {
    let long = rounds(997, 4200);
    // Con otro resto no se reconoce, y con cocientes no promete nada.
    let unknown = long.replacen("997 mod dup", "991 mod dup", 1);
    let quotients = long.replace(" mod ", " idiv ");
    for (function, side, prepared) in [
        (&long, 1800, true),
        (&unknown, 1800, true),
        (&unknown, 90, false),
        (&quotients, 1800, false),
    ] {
        let bytes = page(WHOLE, function, b"/S sh");
        let executor = Arc::new(Simulated::with(Behaviour::Late(SOON), modest()));
        let mut renderer = open(&bytes, 1).renderer();
        renderer.set_executor(executor.clone());
        // Se cancela en cuanto se pide. Si no se debe pedir, deja tiempo para
        // analizar el programa.
        let limit = [Duration::from_millis(500), SOON][usize::from(prepared)];
        let (watched, start) = (executor.clone(), std::time::Instant::now());
        let stop = move || watched.prepared() > 0 || start.elapsed() > limit;
        let scale = side as f64 / 96.;
        let whole = Region {
            x: 0,
            y: 0,
            width: side,
            height: side * 2 / 3,
        };
        let result = renderer.region_with_cancel(1, scale, whole, stop);
        assert!(side == 90 || matches!(result, Err(Error::Cancelled)));
        assert_eq!(executor.prepared() > 0, prepared, "{side} px");
        assert_eq!(executor.batches(), 0);
    }
}

#[cfg(not(feature = "gpu"))]
#[test]
fn without_an_executor_everything_stays_on_the_cpu() {
    let mut renderer = open(&source(WHOLE), 2).renderer();
    renderer.set_acceleration(Acceleration::PreferGpu);
    renderer.render(1, 96).unwrap();
    let stats = renderer.acceleration_stats();
    assert_eq!(stats.fallback, Some(Fallback::Missing));
    assert_eq!((stats.candidates, stats.cpu), (1, 96 * 64));
}

#[test]
fn functions_outside_the_operation_are_not_offered() {
    let long = rounds(997, 4200);
    // Un resto distinto, un dominio negativo y un temporal que se observa.
    let other = long.replacen("997 mod dup", "991 mod dup", 1);
    let tail = long.replace("2 copy add 2 div }", "pop 2 copy add 3 1 roll }");
    for (function, candidates) in [(&long, 1), (&other, 0), (&tail, 1)] {
        let bytes = page(WHOLE, function, b"/S sh");
        let executor = Arc::new(Simulated::with(
            Behaviour::Correct(Duration::ZERO),
            modest(),
        ));
        let expected = cpu(&open(&bytes, 3))
            .render(1, 96)
            .map_err(|e| e.to_string());
        let mut renderer = with(&open(&bytes, 3), &executor);
        let image = renderer.render(1, 96).map_err(|e| e.to_string());
        assert_eq!(image, expected);
        assert_eq!(renderer.acceleration_stats().candidates, candidates);
    }
    let negative = String::from_utf8(page(WHOLE, &long, b"/S sh")).unwrap();
    let negative = negative.replace(
        "/Domain [0 997 0 997] /Range",
        "/Domain [-9 97 0 997] /Range",
    );
    let executor = Arc::new(Simulated::new(Behaviour::Correct(Duration::ZERO)));
    let mut renderer = with(&open(negative.as_bytes(), 2), &executor);
    renderer.render(1, 96).unwrap();
    assert_eq!(renderer.acceleration_stats().candidates, 0);
}

#[test]
fn a_small_budget_keeps_the_work_on_the_cpu() {
    let bytes = source(WHOLE);
    let expected = cpu(&open(&bytes, 2)).render(1, 192).unwrap();
    let options = || Options {
        threads: 2,
        ..Options::default()
    };
    // Lo justo para abrir y dibujar, sin sitio para un lote.
    let wide = MemoryBudget::new(1 << 32);
    let document = wide.from_bytes(bytes.clone(), options()).unwrap();
    let mut renderer = cpu(&document);
    renderer.render(1, 192).unwrap();
    let tight = MemoryBudget::new(wide.peak_bytes());
    let document = tight.from_bytes(bytes.clone(), options()).unwrap();
    let executor = Arc::new(Simulated::with(
        Behaviour::Correct(Duration::ZERO),
        modest(),
    ));
    let mut renderer = with(&document, &executor);
    assert_eq!(renderer.render(1, 192).unwrap(), expected);
    let stats = renderer.acceleration_stats();
    assert_eq!((stats.batches, stats.fallback), (0, Some(Fallback::Memory)));
}

/// Responde en el acto y apunta la memoria que consta en cada entrega.
struct Ledger(MemoryBudget, Mutex<Vec<[u64; 2]>>);
impl Executor for Ledger {
    fn prepare(&self, _: Policy) {}
    fn status(&self) -> Status {
        Status::Ready(modest())
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        let size = 4 * batch.states.len() as u64;
        let mut notes = self.1.lock().unwrap();
        notes.push([self.0.reserved_bytes(), size]);
        let result = |s: &u32| batch.rounds.evaluate(*s);
        let states = batch.states.iter().map(result).collect();
        drop((notes, batch));
        reply.send(Ok((states, Times::default())));
    }
}

#[test]
fn the_results_are_part_of_the_budget_until_the_drawing_ends() {
    let budget = MemoryBudget::new(1 << 30);
    let options = Options {
        threads: 1,
        ..Options::default()
    };
    let document = budget.from_bytes(source(WHOLE), options).unwrap();
    let ledger = Arc::new(Ledger(budget.clone(), Mutex::default()));
    let mut renderer = document.renderer();
    renderer.set_acceleration(Acceleration::PreferGpu);
    renderer.set_executor(ledger.clone());
    renderer.render(1, 192).unwrap();
    let notes = ledger.1.lock().unwrap();
    // Cada lote cuenta su ida y su vuelta, además de las vueltas anteriores.
    let base = notes[0][0] - 2 * notes[0][1];
    let mut kept = 0;
    for [held, size] in notes.iter() {
        assert_eq!(held - 2 * size, base + kept);
        kept += size;
    }
    assert!(notes.len() > 1);
}

/// Una semilla fija hace repetible cada combinación.
struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

#[test]
fn regions_tiles_and_workers_can_mix_in_any_order() {
    let mut random = Random(20_261_222);
    for shading in [WHOLE, TURNED] {
        let bytes = source(shading);
        let scale = 2.375;
        let (width, height) = (228u64, 152u64);
        let mut control = cpu(&open(&bytes, 4));
        for turn in 0..60 {
            let (x, y) = (random.below(width - 1), random.below(height - 1));
            let region = Region {
                x,
                y,
                width: 1 + random.below(width - x) as u32,
                height: 1 + random.below(height - y) as u32,
            };
            let threads = 1 + random.below(9) as usize;
            let delay = Duration::from_micros(random.below(900));
            let capacity = Capacity {
                rate: 1e9 * (1 + random.below(200)) as f64,
                peak: 1e12,
                samples: 256 << random.below(6),
                ..modest()
            };
            let executor = Arc::new(Simulated::with(Behaviour::Correct(delay), capacity));
            let mut renderer = with(&open(&bytes, threads), &executor);
            renderer.set_exclusive_gpu(turn % 4 == 0);
            let image = renderer.region(1, scale, region).unwrap();
            let expected = control.region(1, scale, region).unwrap();
            assert_eq!(
                image, expected,
                "vuelta {turn}: {region:?}, {threads} hilos"
            );
        }
    }
}

/// Cualquier estado y cualquier respuesta, en cualquier momento y desde
/// cualquier hilo.
struct Chaos {
    random: Mutex<Random>,
    /// Siempre responde, para que pueda terminar un dibujo solo en la GPU.
    answers: bool,
    kept: Mutex<Vec<Reply>>,
}
impl Chaos {
    fn below(&self, limit: u64) -> u64 {
        self.random.lock().unwrap().below(limit)
    }
}
impl Executor for Chaos {
    fn prepare(&self, _: Policy) {}
    fn status(&self) -> Status {
        match self.below(300) {
            0 => Status::Off(Reason::Lost),
            1..8 => Status::Idle,
            8..16 => Status::Starting,
            _ => Status::Ready(Capacity {
                rate: 1e7 * (1 << self.below(24)) as f64,
                peak: 1e7 * (1 << self.below(24)) as f64,
                overhead: Duration::from_micros(self.below(300)),
                samples: 256 << self.below(10),
                validated: true,
            }),
        }
    }
    fn submit(&self, batch: Batch, reply: Reply) {
        let kind = self.below(48);
        let delay = Duration::from_micros([0, 20, 200, 2000][self.below(4) as usize]);
        match kind {
            0 | 1 => return reply.send(Err(Failure::Busy)),
            2 | 3 if !self.answers => {
                self.kept.lock().unwrap().push(reply);
                return;
            }
            _ => {}
        }
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let count = batch.states.len();
            let result = |s: &u32| batch.rounds.evaluate(*s);
            let answer = match kind {
                4..10 => Err(Failure::Busy),
                10 => Err(Failure::Lost),
                11 => Err(Failure::Timeout),
                12 => Err(Failure::Cancelled),
                13 => Ok((vec![], Times::default())),
                14 => Ok((vec![0; count + 1], Times::default())),
                15 => Ok((vec![u32::MAX; count], Times::default())),
                16 => return drop(reply),
                _ => Ok((batch.states.iter().map(result).collect(), Times::default())),
            };
            reply.send(answer)
        });
    }
}

#[test]
fn any_answer_at_any_moment_gives_the_same_pixels() {
    let mut random = Random(20_261_223);
    let sources = [source(WHOLE), source(TURNED)];
    let mut controls = sources.each_ref().map(|b| cpu(&open(b, 4)));
    for turn in 0..400 {
        let which = turn % 2;
        let (x, y) = (random.below(227), random.below(151));
        let region = Region {
            x,
            y,
            width: 1 + random.below(228 - x) as u32,
            height: 1 + random.below(152 - y) as u32,
        };
        let threads = 1 + random.below(12) as usize;
        let exclusive = turn % 5 == 0;
        let mut renderer = open(&sources[which], threads).renderer();
        renderer.set_acceleration(Acceleration::PreferGpu);
        renderer.set_exclusive_gpu(exclusive);
        renderer.set_executor(Arc::new(Chaos {
            random: Mutex::new(Random(turn as u64)),
            answers: exclusive,
            kept: Mutex::default(),
        }));
        let image = renderer.region(1, 2.375, region).unwrap();
        let expected = controls[which].region(1, 2.375, region).unwrap();
        assert_eq!(
            image, expected,
            "vuelta {turn}: {region:?}, {threads} hilos"
        );
        let stats = renderer.acceleration_stats();
        let total = u64::from(region.width) * u64::from(region.height);
        assert_eq!(stats.used + stats.recovered + stats.cpu, total, "{stats:?}");
    }
}

#[test]
fn a_view_in_tiles_and_two_sessions_match_the_page() {
    let bytes = source(TURNED);
    let scale = 5.5;
    let whole = Region {
        x: 0,
        y: 0,
        width: 528,
        height: 352,
    };
    let document = open(&bytes, 4);
    let executor = Arc::new(Simulated::with(
        Behaviour::Correct(Duration::from_micros(300)),
        modest(),
    ));
    std::thread::scope(|scope| {
        for tile_side in [256, 512] {
            let (document, executor) = (&document, &executor);
            let mut control = cpu(&open(&bytes, 2));
            scope.spawn(move || {
                let session = document.session();
                let mut renderer = session.renderer();
                renderer.set_acceleration(Acceleration::PreferGpu);
                renderer.set_executor(executor.clone());
                let request = session
                    .request(Viewport {
                        page: 1,
                        scale,
                        visible: whole,
                        focus: [400, 20],
                        tile_side,
                    })
                    .unwrap();
                let mut covered = 0;
                renderer
                    .viewport(&request, |tile| {
                        if !tile.preview {
                            let expected = control.region(1, scale, tile.region).unwrap();
                            assert_eq!(tile.image, expected, "{:?}", tile.region);
                            covered += tile.region.width * tile.region.height;
                        }
                    })
                    .unwrap();
                assert_eq!(covered, 528 * 352);
            });
        }
    });
    assert!(executor.batches() > 0);
}

/// Con una GPU real, o por software si `CENTOLLO_GPU_TEST` la nombra.
#[cfg(feature = "gpu")]
#[test]
fn the_device_of_this_machine_matches_the_cpu() {
    use centollo_pdf::native::gpu::{Choice, Device};
    let name = std::env::var("CENTOLLO_GPU_TEST").ok();
    let device = Arc::new(Device::new(Choice {
        name: name.clone(),
        ..Choice::default()
    }));
    device.prepare(Policy::Any);
    assert!(device.settle(SOON));
    if !matches!(device.status(), Status::Ready(_)) {
        assert!(name.is_none(), "{:?}", device.status());
        eprintln!("prueba omitida, sin GPU: {:?}", device.status());
        return;
    }
    for modulus in [997u32, 4093] {
        let function = rounds(modulus, 4200);
        for shading in [WHOLE, TURNED] {
            let bytes = page(shading, &function, b"/S sh");
            let expected = cpu(&open(&bytes, 4)).render(1, 333).unwrap();
            for (threads, exclusive) in [(1, true), (4, true), (1, false), (4, false)] {
                let mut renderer = open(&bytes, threads).renderer();
                renderer.set_acceleration(Acceleration::PreferGpu);
                renderer.set_executor(device.clone());
                renderer.set_exclusive_gpu(exclusive);
                assert_eq!(renderer.render(1, 333).unwrap(), expected);
                let stats = renderer.acceleration_stats();
                assert_eq!(stats.failures, 0);
                if exclusive {
                    // Un lote sin ninguna muestra cubierta no viaja. Que aparezca
                    // depende de la velocidad del dispositivo.
                    let outside = stats.cpu;
                    assert!(outside == 0 || shading == TURNED, "{stats:?}");
                    assert_eq!((stats.used + outside, stats.recovered), (333 * 222, 0));
                    assert!(stats.used > 333 * 222 / 2, "{stats:?}");
                    assert_eq!(stats.device, device.info());
                }
            }
        }
    }
}
