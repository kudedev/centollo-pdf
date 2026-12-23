//! Adaptador de línea de órdenes para PDF Arena.
#![forbid(unsafe_code)]

use centollo_pdf::{Document, MAX_SIDE, Renderer, RgbImage, native::Options};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    process::ExitCode,
    time::Instant,
};

fn event(value: Value) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()
}

fn write_ppm(prefix: &OsStr, page: usize, pixels: &RgbImage) -> io::Result<()> {
    let mut name = prefix.to_owned();
    name.push(format!("_p{page}.ppm"));
    let mut out = File::create(name)?;
    let (w, h) = pixels.dimensions();
    write!(out, "P6\n{w} {h}\n255\n")?;
    out.write_all(pixels.as_raw().as_ref())
}

/// Añade una línea por página al archivo de CENTOLLO_REPORT. La salida que lee
/// PDF Arena no cambia. Los contadores son los acumulados del renderizador.
fn report(page: usize, seconds: f64, renderer: &Renderer) -> io::Result<()> {
    let Some(path) = env::var_os("CENTOLLO_REPORT") else {
        return Ok(());
    };
    let stats = renderer.stats();
    #[allow(unused_mut)]
    let mut line = json!({"page":page, "draw_s":seconds, "workers":stats.max_workers,
        "operations":stats.operations, "calculations":stats.calculations,
        "geometry_batches":stats.geometry_batches});
    // La primera página incluye la apertura.
    #[cfg(feature = "trace")]
    {
        let ms = |d: std::time::Duration| (d.as_secs_f64() * 1e6).round() / 1e3;
        line["stages"] = centollo_pdf::trace::take()
            .into_iter()
            .map(|e| {
                json!({"stage":format!("{:?}", e.stage).to_lowercase(), "calls":e.calls,
                    "threads":e.threads, "work_ms":ms(e.work), "elapsed_ms":ms(e.elapsed),
                    "shared_ms":ms(e.shared)})
            })
            .collect();
    }
    #[cfg(feature = "gpu")]
    {
        line["gpu"] = gpu::describe(&renderer.acceleration_stats());
    }
    let mut out = File::options().create(true).append(true).open(path)?;
    writeln!(out, "{line}")
}

/// Lee un ajuste de prueba. Un valor incorrecto detiene el ensayo para que no
/// se confunda con la configuración habitual.
fn setting<T: std::str::FromStr>(name: &str) -> Result<Option<T>, String> {
    env::var_os(name)
        .map(|v| {
            v.to_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("Valor incorrecto en {name}"))
        })
        .transpose()
}

/// CENTOLLO_CALCULATIONS cambia el límite de cálculo de sombreado para medir
/// por encima de la resolución que admiten los ajustes predeterminados.
fn options() -> Result<Options, String> {
    let mut options = Options::default();
    if let Some(limit) = setting("CENTOLLO_CALCULATIONS")? {
        options.calculations = limit;
    }
    Ok(options)
}

/// CENTOLLO_GPU elige quién calcula los sombreados enteros, y
/// CENTOLLO_GPU_ADAPTER el dispositivo, por una parte de su nombre.
///
/// | Valor | Efecto |
/// |---|---|
/// | `cpu` | No consulta la GPU |
/// | `auto` | La usa si está validada y compensa. Es el valor inicial |
/// | `gpu` | Usa cualquiera compatible |
/// | `require` | Como `gpu`, y falla si no calcula ninguna muestra |
/// | `only` | Como `require`, sin ayuda de la CPU |
#[cfg(feature = "gpu")]
mod gpu {
    use super::{Renderer, Value, env, json, setting};
    use centollo_pdf::native::gpu::{Choice, Device, Startup};
    use centollo_pdf::native::{Acceleration, AccelerationStats};
    use std::{str::FromStr, sync::Arc, time::Duration};

    #[derive(Clone, Copy, Default, PartialEq)]
    pub enum Mode {
        Cpu,
        #[default]
        Auto,
        Prefer,
        Require,
        Only,
    }
    impl FromStr for Mode {
        type Err = ();
        fn from_str(v: &str) -> Result<Self, ()> {
            Ok(match v {
                "cpu" => Self::Cpu,
                "auto" => Self::Auto,
                "gpu" => Self::Prefer,
                "require" => Self::Require,
                "only" => Self::Only,
                _ => return Err(()),
            })
        }
    }
    pub fn mode() -> Result<Mode, String> {
        Ok(setting("CENTOLLO_GPU")?.unwrap_or_default())
    }
    pub fn configure(renderer: &mut Renderer, mode: Mode) {
        renderer.set_acceleration(match mode {
            Mode::Cpu => Acceleration::Cpu,
            Mode::Auto => Acceleration::Auto,
            _ => Acceleration::PreferGpu,
        });
        renderer.set_exclusive_gpu(mode == Mode::Only);
        if let Some(name) = env::var_os("CENTOLLO_GPU_ADAPTER") {
            // Al soltarlo, el hilo de la GPU termina antes que el proceso.
            renderer.set_executor(Arc::new(Device::new(Choice {
                name: Some(name.to_string_lossy().into_owned()),
                ..Choice::default()
            })));
        }
    }
    /// Falso si se exigía la GPU y no ha calculado nada.
    pub fn satisfied(renderer: &Renderer, mode: Mode) -> bool {
        let stats = renderer.acceleration_stats();
        let required = matches!(mode, Mode::Require | Mode::Only);
        if required && stats.used == 0 {
            eprintln!(
                "La GPU no ha calculado ninguna muestra: {:?}",
                stats.fallback
            );
        }
        !required || stats.used > 0
    }
    pub fn describe(stats: &AccelerationStats) -> Value {
        let ms = |d: Duration| (d.as_secs_f64() * 1e6).round() / 1e3;
        let startup = |s: Startup| {
            json!({"instance":ms(s.instance), "adapter":ms(s.adapter), "device":ms(s.device),
                "program":ms(s.program), "check":ms(s.check)})
        };
        json!({"candidates":stats.candidates, "batches":stats.batches, "used":stats.used,
            "recovered":stats.recovered, "discarded":stats.discarded, "cpu":stats.cpu,
            "bytes_sent":stats.bytes_sent, "bytes_received":stats.bytes_received,
            "failures":stats.failures,
            "fallback":stats.fallback.map(|f| format!("{f:?}")),
            "device":stats.device.as_ref().map(|d| json!({"name":d.name, "backend":d.backend,
                "driver":d.driver, "kind":format!("{:?}", d.kind).to_lowercase(),
                "startup_ms":startup(d.startup)}))})
    }
}
/// Una compilación sin GPU rechaza los modos que la necesitan, para que no se
/// confundan con una medida.
#[cfg(not(feature = "gpu"))]
mod gpu {
    use super::{Renderer, setting};
    #[derive(Clone, Copy)]
    pub struct Mode;
    impl std::str::FromStr for Mode {
        type Err = ();
        fn from_str(v: &str) -> Result<Self, ()> {
            (v == "cpu").then_some(Self).ok_or(())
        }
    }
    pub fn mode() -> Result<Mode, String> {
        Ok(setting("CENTOLLO_GPU")?.unwrap_or(Mode))
    }
    pub fn configure(_: &mut Renderer, _: Mode) {}
    pub fn satisfied(_: &Renderer, _: Mode) -> bool {
        true
    }
}

fn run(
    path: &OsStr,
    side: u32,
    prefix: &OsStr,
    pages: &[usize],
    options: Options,
    mode: gpu::Mode,
) -> io::Result<ExitCode> {
    event(
        json!({"paso":"motor", "nombre":env!("CARGO_PKG_NAME"), "version":env!("CARGO_PKG_VERSION")}),
    )?;
    let start = Instant::now();
    #[cfg(feature = "trace")]
    centollo_pdf::trace::take();
    let document = match Document::open_for_rendering(path, options) {
        Ok(doc) => doc,
        Err(e) => {
            event(json!({"paso":"abrir", "error":e.to_string()}))?;
            return Ok(ExitCode::FAILURE);
        }
    };
    event(
        json!({"paso":"abrir", "s":start.elapsed().as_secs_f64(), "paginas":document.page_count()}),
    )?;
    let mut renderer = document.renderer();
    gpu::configure(&mut renderer, mode);
    let mut status = ExitCode::SUCCESS;
    for &n in pages {
        let start = Instant::now();
        let result = document.page_size(n).and_then(|pt| {
            let image = renderer.render(n, side)?;
            let seconds = start.elapsed().as_secs_f64();
            report(n, seconds, &renderer)?;
            write_ppm(prefix, n, &image)?;
            Ok(json!({"paso":"pagina","n":n,"s":seconds,"pt":pt,"px":image.dimensions()}))
        });
        match result {
            Ok(info) => event(info)?,
            Err(e) => {
                event(json!({"paso":"pagina","n":n,"error":e.to_string()}))?;
                status = ExitCode::FAILURE;
            }
        }
    }
    if !gpu::satisfied(&renderer, mode) {
        return Ok(ExitCode::from(3));
    }
    Ok(status)
}

fn main() -> io::Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [path, side, prefix, pages @ ..] = args.as_slice()
        && !pages.is_empty()
        && let Some(side) = side.to_str().and_then(|v| v.parse::<u32>().ok())
        && (1..=MAX_SIDE).contains(&side)
        && let Some(pages) = pages
            .iter()
            .map(|p| p.to_str()?.parse::<usize>().ok())
            .collect::<Option<Vec<_>>>()
    {
        return match options().and_then(|options| Ok((options, gpu::mode()?))) {
            Ok((options, mode)) => run(path, side, prefix, &pages, options, mode),
            Err(message) => {
                eprintln!("{message}");
                Ok(ExitCode::from(2))
            }
        };
    }
    eprintln!(
        "Uso: centollo-arena FICHERO.pdf LADO_PX (1..={MAX_SIDE}) PREFIJO PAGINA [PAGINA...]"
    );
    Ok(ExitCode::from(2))
}
