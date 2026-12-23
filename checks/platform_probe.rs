//! Genera fotogramas RGB reproducibles sin PDF ni fuentes del equipo.
//!
//! Con la característica `gpu`, `CENTOLLO_GPU=only` deja en ella todo lo que
//! admite y falla si no calcula nada. `CENTOLLO_GPU_ADAPTER` elige el adaptador.
#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;
use centollo_pdf::{Document, Renderer, native::Options, write::SaveMode};
use serde_json::json;
use std::{env, fs, path::PathBuf, sync::Arc, time::Instant};
use support::{pdf, stream};

fn page(resources: &str, content: &[u8], objects: &[Vec<u8>]) -> Vec<u8> {
    let mut body = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 256 128] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources << {resources} >> /Contents 4 0 R >>")
            .into_bytes(),
        stream("", content),
    ];
    body.extend_from_slice(objects);
    pdf(&body)
}

fn type4() -> Vec<u8> {
    let mut program = String::from("{ cvi exch cvi exch ");
    for i in 0..96 {
        program += &format!(
            "dup dup mul {} add 3 -1 roll add 257 mod ",
            (17 * i + 5) % 257
        );
    }
    program += "256 div exch 256 div exch 0 }";
    page(
        "/Shading << /S 5 0 R >>",
        b"/S sh",
        &[
            b"<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 256 0 128] /Function 6 0 R >>"
                .to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 256 0 128] /Range [0 1 0 1 0 1]",
                program.as_bytes(),
            ),
        ],
    )
}

fn photos() -> Vec<u8> {
    let image = "/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 4 /Height 3 /BitsPerComponent 8";
    page(
        "/XObject << /J 5 0 R /K 6 0 R >>",
        b"q 128 0 0 112 0 8 cm /J Do Q q 128 0 0 112 128 8 cm /K Do Q",
        &[
            stream(
                &format!("{image} /Filter /DCTDecode"),
                include_bytes!("../tests/data/rgb.jpg"),
            ),
            stream(
                &format!("{image} /Filter /JPXDecode"),
                include_bytes!("../tests/data/rgb.jp2"),
            ),
        ],
    )
}

fn text() -> Result<Vec<u8>, centollo_pdf::Error> {
    let src = Document::from_bytes(page(
        "/Font << /F 5 0 R >>",
        b"BT /F 16 Tf 12 104 Td (Text) Tj ET",
        &[b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()],
    ))?;
    let mut edit = src.edit()?;
    edit.reflow_text(
        &src.page_objects(1)?[0],
        "السَّلام 123\n東京中文漢字\nEdición",
        16.,
        210.,
        30.,
    )?;
    edit.to_bytes(SaveMode::Full)
}

fn layers() -> Vec<u8> {
    page("/XObject << /L 5 0 R >> /ExtGState << /G << /ca 0.6 >> >>",
        b"0.15 0.8 0 0.25 k 0 0 128 128 re f 0 .4 .8 0 k 128 0 128 128 re f /G gs /L Do",
        &[stream("/Type /XObject /Subtype /Form /BBox [0 0 256 128] /Group << /S /Transparency /I false /K true /CS /DeviceRGB >> /Resources << /ExtGState << /M << /BM /Multiply /ca 0.8 >> >> >>",
        b"/M gs 1 .6 0 rg 20 24 216 72 re f .1 .4 1 rg 20 30 m 60 196 160 -90 232 84 c 50 108 l f")])
}

#[cfg(feature = "gpu")]
static DEVICE: std::sync::OnceLock<Arc<centollo_pdf::native::gpu::Device>> =
    std::sync::OnceLock::new();
/// Prepara el renderizador según el entorno. Verdadero si se exige la GPU.
#[cfg(feature = "gpu")]
fn accelerate(renderer: &mut Renderer) -> bool {
    use centollo_pdf::native::{Acceleration, gpu};
    let only = env::var("CENTOLLO_GPU").is_ok_and(|v| v == "only");
    renderer.set_acceleration(if only {
        Acceleration::PreferGpu
    } else {
        Acceleration::Cpu
    });
    renderer.set_exclusive_gpu(only);
    if only {
        let device = DEVICE.get_or_init(|| {
            Arc::new(gpu::Device::new(gpu::Choice {
                name: env::var("CENTOLLO_GPU_ADAPTER").ok(),
                ..Default::default()
            }))
        });
        renderer.set_executor(device.clone());
    }
    only
}
#[cfg(not(feature = "gpu"))]
fn accelerate(_: &mut Renderer) -> bool {
    false
}
/// Muestras calculadas por la GPU.
#[cfg(feature = "gpu")]
fn used(renderer: &Renderer) -> u64 {
    renderer.acceleration_stats().used
}
#[cfg(not(feature = "gpu"))]
fn used(_: &Renderer) -> u64 {
    0
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        env::args_os()
            .nth(1)
            .ok_or("falta un directorio para los resultados")?,
    );
    fs::create_dir_all(&dir)?;
    #[cfg(feature = "simd")]
    let level = format!("{:?}", fearless_simd::Level::new());
    #[cfg(not(feature = "simd"))]
    let level = "off";
    let mut cases = vec![];
    for (name, data) in [
        ("type4", type4()),
        ("layers", layers()),
        ("text", text()?),
        ("photos", photos()),
        (
            "flate",
            support::encoded_scene(&[support::PAINT], false, true),
        ),
    ] {
        let input: Arc<[u8]> = data.into();
        let mut times = Vec::new();
        let mut previous = Vec::new();
        // La primera pasada incluye la inicialización de perfiles y fuentes.
        // Las cinco siguientes abren una sesión nueva sin superficies previas.
        for n in 0..=5 {
            let start = Instant::now();
            let doc = Document::from_snapshot(
                input.clone(),
                Options {
                    threads: 1,
                    ..Default::default()
                },
            )?;
            let mut r = doc.renderer();
            let required = accelerate(&mut r);
            let image = r.render(1, 512)?;
            let elapsed = start.elapsed().as_micros() as u64;
            assert_eq!(image.dimensions(), (512, 256), "{name}");
            if required && name == "type4" {
                assert_eq!(used(&r), 512 * 256, "la GPU no ha calculado la imagen");
            }
            let rgb = image.as_raw();
            if n == 0 {
                assert!(
                    rgb.as_chunks::<3>().0.iter().any(|p| p != &rgb[..3]),
                    "imagen uniforme en {name}"
                );
                previous = rgb;
                fs::write(dir.join(format!("{name}.rgb")), &previous)?;
                let scale = if name == "flate" { 32. } else { 2. };
                let tile = r.render_region(1, scale, [95, 53, 233, 121])?;
                assert_eq!(tile.dimensions(), (233, 121));
                fs::write(dir.join(format!("{name}-tile.rgb")), tile.as_raw())?;
            } else {
                assert!(previous == rgb, "píxeles inestables en {name}");
                times.push(elapsed);
            }
        }
        times.sort_unstable();
        cases.push(json!({"name":name,"median_us":times[2],"samples_us":times}));
    }
    let peak = fs::read_to_string("/proc/self/status").ok().and_then(|s| {
        s.lines()
            .find(|line| line.starts_with("VmHWM:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    });
    let report = json!({"version":env!("CARGO_PKG_VERSION"),"arch":env::consts::ARCH,
        "os":env::consts::OS,"simd":level,"peak_kib":peak,"cases":cases});
    fs::write(dir.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
    println!("{report}");
    // El proceso no debe terminar con un hilo dentro del controlador.
    #[cfg(feature = "gpu")]
    if let Some(device) = DEVICE.get() {
        device.stop(std::time::Duration::from_secs(10));
    }
    Ok(())
}
