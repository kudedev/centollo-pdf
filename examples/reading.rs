//! Recorrido local reproducible. Una línea por petición completa.
//! Compilar con cargo build --release --example reading --no-default-features --features codecs.
use centollo_pdf::native::{Document, Error, Region, Renderer, Session, Viewport};
use std::time::Instant;

fn measure(
    session: &Session,
    r: &mut Renderer,
    page: usize,
    zoom: u32,
    tile_side: u32,
    kind: &str,
    start: Instant,
) -> Result<(), Error> {
    let x = 640 * u64::from(zoom - 1);
    let y = 450 * u64::from(zoom - 1);
    let req = session.request(Viewport {
        page,
        scale: zoom as f64,
        visible: Region {
            x,
            y,
            width: 1280,
            height: 900,
        },
        focus: [x + 640, y + 450],
        tile_side,
    })?;
    let old = r.stats();
    let mut preview = None;
    let mut area = 0;
    let mut first = None;
    r.viewport(&req, |t| {
        if t.preview {
            preview = Some(start.elapsed());
            return;
        }
        if first.is_none() {
            first = Some(start.elapsed())
        }
        let a = x.max(t.region.x);
        let b = y.max(t.region.y);
        let right = (x + 1280).min(t.region.x + t.region.width as u64);
        let bottom = (y + 900).min(t.region.y + t.region.height as u64);
        let pixel = t.image[((a - t.region.x) as u32, (b - t.region.y) as u32)].0;
        assert_eq!(pixel[0], (page % 251) as u8);
        area += (right - a) * (bottom - b);
    })?;
    let elapsed = start.elapsed();
    assert_eq!(area, 1280 * 900);
    let new = r.stats();
    println!(
        "{kind},{tile_side},{page},{zoom},{},{},{},{},{},{},{}",
        first.unwrap().as_micros(),
        preview.unwrap_or(elapsed).as_micros(),
        elapsed.as_micros(),
        new.cache_hits - old.cache_hits,
        new.image_hits - old.image_hits,
        r.cached_pixel_bytes(),
        r.cached_image_bytes()
    );
    Ok(())
}
fn main() -> Result<(), Error> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().expect("PDF generado con checks/reading.py");
    let mode = args.next().expect("open, round, sweep o pair");
    let tile = args
        .next()
        .and_then(|v| v.to_str()?.parse().ok())
        .unwrap_or(512);
    if mode == "pair" {
        footprint("before");
        let doc = Document::open(path)?;
        footprint("open");
        std::thread::scope(|s| {
            let a = s.spawn(|| paired(&doc, false, tile));
            let b = s.spawn(|| paired(&doc, true, tile));
            a.join().unwrap()?;
            b.join().unwrap()
        })?;
        footprint("joined");
        drop(doc);
        footprint("closed");
        return Ok(());
    }
    let start = Instant::now();
    let doc = Document::open(path)?;
    assert_eq!(doc.page_count(), 1000);
    let session = doc.session();
    let mut renderer = session.renderer();
    if mode == "open" {
        return measure(&session, &mut renderer, 1, 1, tile, "open", start);
    }
    if mode == "round" {
        for page in (1..=1000).chain((1..1000).rev()) {
            measure(
                &session,
                &mut renderer,
                page,
                1,
                tile,
                "adjacent",
                Instant::now(),
            )?
        }
        return Ok(());
    }
    assert_eq!(mode, "sweep");
    for page in 1..=100 {
        renderer.clear();
        let n = 1 + (page * 541) % 1000;
        measure(&session, &mut renderer, n, 1, tile, "jump", Instant::now())?;
        // Una vista completa de baja resolución para el cambio de escala.
        renderer.render(n, 640)?;
        for zoom in [2, 4, 8, 1] {
            measure(
                &session,
                &mut renderer,
                n,
                zoom,
                tile,
                "zoom",
                Instant::now(),
            )?
        }
    }
    Ok(())
}

fn footprint(phase: &str) {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|s| s.starts_with("VmRSS:") || s.starts_with("VmHWM:"))
        {
            eprintln!("{phase} {line}");
        }
    }
}

fn paired(doc: &Document, reverse: bool, side: u32) -> Result<(), Error> {
    let session = doc.session();
    let mut r = session.renderer();
    let number = |n: usize| if reverse { 1001 - n } else { n };
    for n in (1..=1000).chain((1..1000).rev()) {
        measure(
            &session,
            &mut r,
            number(n),
            1,
            side,
            "paired_adjacent",
            Instant::now(),
        )?;
    }
    for i in 1..=100 {
        r.clear();
        let n = number(1 + i * 541 % 1000);
        measure(&session, &mut r, n, 1, side, "paired_jump", Instant::now())?;
        r.render(n, 640)?;
        for zoom in [2, 4, 8, 1] {
            measure(
                &session,
                &mut r,
                n,
                zoom,
                side,
                "paired_zoom",
                Instant::now(),
            )?;
        }
        // El consumidor pide una escala nueva al ver la primera tesela.
        // La otra sesión del mismo documento sigue leyendo.
        let req = session.request(Viewport {
            page: n,
            scale: 3.,
            visible: Region {
                x: 1280,
                y: 900,
                width: 1280,
                height: 900,
            },
            focus: [1920, 1350],
            tile_side: side,
        })?;
        let mut stop = None;
        let result = r.viewport(&req, |tile| {
            assert!(stop.is_none(), "tesela tardía");
            if !tile.preview {
                stop = Some(Instant::now());
                session.cancel();
            }
        });
        let elapsed = stop.expect("sin primera tesela").elapsed().as_micros();
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(!req.is_current());
        println!(
            "cancel,{side},{n},3,0,{elapsed},{elapsed},0,0,{},{}",
            r.cached_pixel_bytes(),
            r.cached_image_bytes()
        );
        measure(&session, &mut r, n, 6, side, "replacement", Instant::now())?;
    }
    Ok(())
}
