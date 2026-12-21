//! Compara una tesela a partir de la vista previa con un lector sin caché.
use centollo_pdf::native::{Document, Error, Region};
use std::time::Instant;

fn main() -> Result<(), Error> {
    let doc = Document::open(
        std::env::args_os()
            .nth(1)
            .expect("PDF con imagen RGB Flate grande"),
    )?;
    let [w, h] = doc.geometry(1)?.size;
    let scale = 4000. / w.max(h);
    let tile = Region {
        x: (w * scale * 0.5) as u64,
        y: (h * scale * 0.65) as u64,
        width: 256,
        height: 256,
    };
    let mut warm = doc.renderer();
    let mut cold = doc.renderer();
    let start = Instant::now();
    warm.render(1, 1000)?;
    let preview = start.elapsed();
    let before = warm.stats().bytes_decoded;
    println!("request,ms,decoded_bytes,window_hits,image_cache");
    println!(
        "preview,{:.3},{before},0,{}",
        preview.as_secs_f64() * 1000.,
        warm.cached_image_bytes()
    );
    let run = |label: &str, r: &mut centollo_pdf::native::Renderer| -> Result<_, Error> {
        let before = r.stats().bytes_decoded;
        let start = Instant::now();
        let pixels = r.region(1, scale, tile)?;
        println!(
            "{label},{:.3},{},{},{}",
            start.elapsed().as_secs_f64() * 1000.,
            r.stats().bytes_decoded - before,
            r.stats().window_hits,
            r.cached_image_bytes()
        );
        Ok(pixels)
    };
    let part = run("resume", &mut warm)?;
    let reference = run("cold", &mut cold)?;
    assert!(
        part == reference,
        "el detalle no coincide con la ruta completa"
    );
    warm.trim_cache(0);
    assert_eq!(warm.cached_image_bytes(), 0);
    Ok(())
}
