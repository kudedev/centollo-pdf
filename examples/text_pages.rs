//! Extrae una página por archivo para contrastar texto con un segundo lector.
#[cfg(feature = "fonts")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use centollo_pdf::native::Document;
    let mut args = std::env::args_os().skip(1);
    let doc = Document::open(args.next().expect("PDF"))?;
    let out = std::path::PathBuf::from(args.next().expect("carpeta de salida nueva"));
    let raw = match args.next() {
        Some(flag) if flag == "--raw" => true,
        None => false,
        _ => return Err("Uso: text_pages PDF salida [--raw]".into()),
    };
    std::fs::create_dir(&out)?;
    let mut failed = false;
    for page in 1..=doc.page_count() {
        let result = if raw {
            doc.text(page)
        } else {
            doc.reading_page(page).map(|p| p.content)
        };
        match result {
            Ok(text) => std::fs::write(out.join(format!("{page}.txt")), text)?,
            Err(e) => {
                eprintln!("Página {page} — {e}");
                failed = true
            }
        }
    }
    if failed {
        return Err("Extracción incompleta".into());
    }
    Ok(())
}
#[cfg(not(feature = "fonts"))]
fn main() {
    eprintln!("El ejemplo de extracción requiere la opción fonts");
    std::process::exit(2)
}
