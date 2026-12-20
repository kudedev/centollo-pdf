//! Adaptador de línea de órdenes para PDF Arena.
#![forbid(unsafe_code)]

use centollo_pdf::{Document, MAX_SIDE, RgbImage};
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

fn run(path: &OsStr, side: u32, prefix: &OsStr, pages: &[usize]) -> io::Result<ExitCode> {
    event(
        json!({"paso":"motor", "nombre":env!("CARGO_PKG_NAME"), "version":env!("CARGO_PKG_VERSION")}),
    )?;
    let start = Instant::now();
    let document = match Document::open(path) {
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
    let mut status = ExitCode::SUCCESS;
    for &n in pages {
        let start = Instant::now();
        let result = document.page_size(n).and_then(|pt| {
            let image = renderer.render(n, side)?;
            let seconds = start.elapsed().as_secs_f64();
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
        return run(path, side, prefix, &pages);
    }
    eprintln!(
        "Uso: centollo-arena FICHERO.pdf LADO_PX (1..={MAX_SIDE}) PREFIJO PAGINA [PAGINA...]"
    );
    Ok(ExitCode::from(2))
}
