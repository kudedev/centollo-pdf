//! Ejemplo de copia optimizada, edición de propiedades y OCR. La biblioteca
//! no lanza procesos. Solo la opción --recognize de este ejemplo usa Tesseract.
use centollo_pdf::{Document, write::SaveMode};
use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "advanced ORIGEN DESTINO [--set CLAVE TEXTO] [--remove CLAVE] [--ocr PAGINA TSV] [--recognize PAGINA IDIOMA] [--full | --incremental | --only-smaller] [--verify]";

fn recognize(doc: &Document, page: usize, lang: &str) -> Result<String> {
    let image = doc.renderer().render(page, 2400)?;
    let mut child = Command::new(env::var_os("TESSERACT").unwrap_or_else(|| "tesseract".into()))
        .args([
            "stdin",
            "stdout",
            "-l",
            lang,
            "--dpi",
            "300",
            "-c",
            "tessedit_create_tsv=1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let sent = (|| -> Result<()> {
        let mut input = child.stdin.take().ok_or("entrada de Tesseract")?;
        write!(input, "P6\n{} {}\n255\n", image.width(), image.height())?;
        input.write_all(&image.as_raw())?;
        Ok(())
    })();
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err("Tesseract no pudo reconocer la página".into());
    }
    sent?;
    Ok(String::from_utf8(output.stdout)?)
}

fn demo(out: &Path) -> Result<()> {
    let mut e = Document::blank(440., 288.)?.edit()?;
    let dark = [17, 39, 62];
    let orange = [237, 92, 32];
    e.set_metadata("Title", "Escritura nativa de PDF")?;
    e.set_metadata("Author", "Centollo")?;
    e.draw_rect(1, [0., 0., 440., 84.], None, Some(dark))?;
    e.draw_text(
        1,
        [26., 29.],
        "CENTOLLO     /     DOCUMENTOS",
        10.,
        [255, 177, 112],
    )?;
    e.draw_text(1, [26., 61.], "Escritura nativa de PDF", 23., [255; 3])?;
    e.draw_line(1, [0., 85.], [440., 85.], 3., orange)?;
    e.draw_text(
        1,
        [26., 124.],
        "Texto seleccionable, formas y enlaces",
        16.,
        dark,
    )?;
    e.draw_text(
        1,
        [26., 153.],
        "Las líneas y el texto se guardan como contenido vectorial.",
        12.,
        dark,
    )?;
    e.draw_text(
        1,
        [26., 172.],
        "Puedes ampliar la página y buscar estas palabras.",
        12.,
        dark,
    )?;
    e.draw_rect(
        1,
        [26., 206., 185., 42.],
        Some((1., orange)),
        Some([255, 246, 238]),
    )?;
    e.draw_text(1, [40., 232.], "Volver al inicio de la página", 12., dark)?;
    e.link_to_page(1, [26., 206., 185., 42.], 1)?;
    e.save_copy(out, SaveMode::Optimized)?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let source = args.next().ok_or(USAGE)?;
    let out = args.next().ok_or(USAGE)?;
    if source == "--demo" {
        return demo(Path::new(&out));
    }
    let doc = Document::open(&source)?;
    let mut e = doc.edit()?;
    let mut mode = SaveMode::Optimized;
    let mut verify = false;
    let mut smaller = false;
    let as_text = |a: Option<std::ffi::OsString>| a.and_then(|s| s.into_string().ok()).ok_or(USAGE);
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--set") => e.set_metadata(&as_text(args.next())?, &as_text(args.next())?)?,
            Some("--remove") => e.remove_metadata(&as_text(args.next())?)?,
            Some("--full") => mode = SaveMode::Full,
            Some("--incremental") => mode = SaveMode::Incremental,
            Some("--verify") => verify = true,
            Some("--only-smaller") => smaller = true,
            Some("--ocr") | Some("--recognize") => {
                let n = as_text(args.next())?.parse()?;
                let data = if flag == "--ocr" {
                    fs::read_to_string(args.next().ok_or(USAGE)?)?
                } else {
                    recognize(&doc, n, &as_text(args.next())?)?
                };
                e.add_ocr_tsv(n, &data)?;
            }
            _ => return Err(USAGE.into()),
        }
    }
    if smaller {
        if mode != SaveMode::Optimized {
            return Err(USAGE.into());
        }
        if !e.save_if_smaller(&out)? {
            println!("Sin reducción de tamaño. No se creó el destino ni se guardaron cambios.");
            return Ok(());
        }
    } else {
        e.save_copy(&out, mode)?;
    }
    let size = fs::metadata(&out)?.len();
    println!(
        "{} páginas, {} a {} bytes ({:+.2} %)",
        doc.page_count(),
        doc.source_len(),
        size,
        100. * (size as f64 / doc.source_len() as f64 - 1.)
    );
    if verify {
        let result = Document::open(&out)?;
        let (mut original, mut saved) = (doc.renderer(), result.renderer());
        for page in 1..=doc.page_count() {
            if original.render(page, 1024)? != saved.render(page, 1024)? {
                return Err(format!("Diferencia visual en la página {page}").into());
            }
            if result.has_ocr_layer(page)? {
                println!(
                    "Página {page}, {} caracteres de texto",
                    result.text(page)?.chars().count()
                );
            }
        }
        println!("Dibujo idéntico a 1024 píxeles de lado mayor");
    }
    Ok(())
}
