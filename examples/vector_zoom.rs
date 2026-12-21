//! Mide una región fría y compara sus píxeles con cuatro teselas adyacentes.
use centollo_pdf::native::{Document, Region};
use std::io::Write;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let doc = Document::open(args.next().ok_or("PDF")?)?;
    let out = args.next().ok_or("archivo de salida")?;
    let mut number = || -> Result<u32, Box<dyn std::error::Error>> {
        Ok(args
            .next()
            .ok_or("página lado x y ancho alto")?
            .to_str()
            .ok_or("entero")?
            .parse()?)
    };
    let page = number()? as usize;
    let side = number()?;
    let (x, y) = (u64::from(number()?), u64::from(number()?));
    let (width, height) = (number()?, number()?);
    if width < 2 || height < 2 {
        return Err("La región necesita al menos dos píxeles por eje".into());
    }
    let [w, h] = doc.geometry(page)?.size;
    let scale = f64::from(side) / w.max(h);
    let mut renderer = doc.renderer();
    let start = Instant::now();
    let full = renderer.region(
        page,
        scale,
        Region {
            x,
            y,
            width,
            height,
        },
    )?;
    let cold = start.elapsed();
    let mut tiles = doc.renderer();
    let mut changed = 0u64;
    let mut max = 0;
    let split = |n| [(0, n / 2), (n / 2, n - n / 2)];
    let start = Instant::now();
    for (dy, rh) in split(height) {
        for (dx, rw) in split(width) {
            let piece = tiles.region(
                page,
                scale,
                Region {
                    x: x + u64::from(dx),
                    y: y + u64::from(dy),
                    width: rw,
                    height: rh,
                },
            )?;
            for (i, j, p) in piece.enumerate_pixels() {
                let v = full[(dx + i, dy + j)];
                if *p != v {
                    changed += 1;
                    for k in 0..3 {
                        max = max.max(v.0[k].abs_diff(p.0[k]));
                    }
                }
            }
        }
    }
    let elapsed = start.elapsed();
    let mut file = std::fs::File::create_new(out)?;
    writeln!(file, "P6\n{width} {height}\n255")?;
    file.write_all(&full.as_raw())?;
    println!(
        "{:.3},{:.3},{changed},{max}",
        cold.as_secs_f64() * 1000.,
        elapsed.as_secs_f64() * 1000.
    );
    Ok(())
}
