//! Sonda de identity.py para lo que centollo-arena y text_pages no recorren.
//!
//! `reader PDF SALIDA` lee todas las páginas en orden con un solo
//! `TextReader` y deja por página el tamaño, el texto y la posición de cada
//! carácter. `edits PDF SALIDA PÁGINAS…` consulta la estructura, serializa
//! con `ObjectWriter` y guarda un juego fijo de ediciones en una copia
//! incremental, en otra completa y en otra optimizada.
//!
//! Lo que falla en un documento se anota en la salida y no la interrumpe: el
//! mismo error en dos compilaciones también es un resultado que comparar.
use centollo_pdf::{
    Document,
    native::structure::{self, ObjectWriter},
    write::{Editor, Image, ObjectKind, SaveMode, Style},
};
use std::{error::Error, fmt::Write as _, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "identity_probe reader PDF SALIDA | edits PDF SALIDA PÁGINAS…";
/// Objetos que se serializan de cada documento, en el orden de sus números.
const OBJECTS: usize = 4096;
/// Un documento mayor se consulta, pero no se copia: cada copia ocupa lo que él.
const SAVED: u64 = 64 << 20;

/// Huella de las posiciones. Cada una entra con sus bits, sin redondear.
struct Positions(u64);
impl Positions {
    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn reader(doc: &Document, out: &Path) -> Result<()> {
    let mut reader = doc.text_reader();
    let mut failed = false;
    for n in 1..=doc.page_count() {
        match reader.page(n) {
            Ok((size, text)) => {
                let mut positions = Positions(0xcbf2_9ce4_8422_2325);
                for glyph in &text.glyphs {
                    positions.add(&(glyph.range.start as u64).to_le_bytes());
                    positions.add(&(glyph.range.end as u64).to_le_bytes());
                    for point in glyph.quad {
                        for value in point {
                            positions.add(&value.to_bits().to_le_bytes());
                        }
                    }
                }
                let head = format!(
                    "tamaño {size:?}\ncaracteres {}\nposiciones {:016x}\n",
                    text.glyphs.len(),
                    positions.0
                );
                fs::write(out.join(format!("{n}.txt")), head + &text.content)?
            }
            Err(e) => {
                eprintln!("Página {n} — {e}");
                failed = true
            }
        }
    }
    if failed {
        return Err("Extracción incompleta".into());
    }
    Ok(())
}

/// Geometría, objetos editables y archivos asociados de las páginas pedidas.
fn queries(doc: &Document, pages: &[usize]) -> String {
    let mut out = format!("páginas {}\n", doc.page_count());
    macro_rules! line {
        ($($part:tt)*) => { let _ = writeln!(out, $($part)*); };
    }
    for &n in pages {
        match doc.page_info(n) {
            Ok(p) => {
                line!(
                    "p{n} hoja {:?} unidad {:?} matriz {:?} tamaño {:?} giro {}",
                    p.id,
                    p.unit,
                    p.matrix,
                    p.size,
                    p.rotation
                );
            }
            Err(e) => {
                line!("p{n} hoja — {e}");
            }
        }
        match doc.page_selections(n) {
            Ok((objects, graphics)) => {
                line!("p{n} objetos {} gráficos {}", objects.len(), graphics.len());
                for item in &objects {
                    line!("  {:?} {:?}", item.kind(), item.corners());
                }
                for item in &graphics {
                    line!("  {:?} {:?}", item.kind(), item.corners());
                }
            }
            Err(e) => {
                line!("p{n} objetos — {e}");
            }
        }
        match doc.page_associated_files(n) {
            Ok(files) => {
                line!("p{n} asociados {files:?}");
            }
            Err(e) => {
                line!("p{n} asociados — {e}");
            }
        }
    }
    match doc.associated_files() {
        Ok(files) => {
            line!("asociados {files:?}");
        }
        Err(e) => {
            line!("asociados — {e}");
        }
    }
    out
}

/// Serializa los primeros objetos con `structure::encode` y los escribe con
/// `ObjectWriter`, entero y como revisión añadida.
fn writer(doc: &Document, source: &[u8], out: &Path, log: &mut String) -> Result<()> {
    let index = match doc.objects() {
        Ok(index) => index,
        Err(e) => {
            writeln!(log, "escritor — {e}")?;
            return Ok(());
        }
    };
    let trailer = index.trailer();
    let revision = index.revision();
    let (startxref, stream) = (revision.startxref, revision.stream);
    let next = u32::try_from(revision.size).unwrap_or(u32::MAX);
    let limit = source.len().saturating_mul(2).saturating_add(1 << 20);
    let mut encoded = Vec::new();
    let mut full = ObjectWriter::full("1.7", limit);
    let mut count = 0;
    for id in index.ids().take(OBJECTS) {
        let object = match index.get(id) {
            Ok(object) => object,
            Err(e) => {
                writeln!(log, "objeto {id:?} — {e}")?;
                continue;
            }
        };
        encoded.extend_from_slice(format!("{id:?} ").as_bytes());
        if let Err(e) = structure::encode(&mut encoded, &object.value) {
            writeln!(log, "codificar {id:?} — {e}")?;
        }
        encoded.push(b'\n');
        let data = object.stream.clone().and_then(|range| source.get(range));
        if let Ok(writer) = full.as_mut()
            && let Err(e) = writer.object(id, object.value, data)
        {
            writeln!(log, "escribir {id:?} — {e}")?;
        }
        count += 1;
    }
    structure::encode(&mut encoded, &structure::Value::Dict(trailer.clone()))?;
    fs::write(out.join("objetos.bin"), encoded)?;
    writeln!(log, "objetos {count}")?;
    match full.and_then(|writer| writer.finish(trailer.clone(), next)) {
        Ok(bytes) => {
            writeln!(log, "escritor completo {} bytes", bytes.len())?;
            fs::write(out.join("escritor-completo.bin"), bytes)?
        }
        Err(e) => writeln!(log, "escritor completo — {e}")?,
    }
    let root = trailer.get(b"Root".as_slice()).and_then(|v| v.id().ok());
    let added = ObjectWriter::increment(source, startxref, stream, limit).and_then(|mut writer| {
        if let Some(id) = root {
            writer.object(id, index.get(id)?.value, None)?;
        }
        writer.finish(trailer, next)
    });
    match added {
        Ok(bytes) => {
            writeln!(log, "escritor incremental {} bytes", bytes.len())?;
            fs::write(out.join("escritor-incremental.bin"), bytes)?
        }
        Err(e) => writeln!(log, "escritor incremental — {e}")?,
    }
    Ok(())
}

fn step(
    log: &mut String,
    name: &str,
    result: std::result::Result<(), centollo_pdf::Error>,
) -> bool {
    let _ = match &result {
        Ok(()) => writeln!(log, "{name}"),
        Err(e) => writeln!(log, "{name} — {e}"),
    };
    result.is_ok()
}

/// Marcas nuevas sobre la primera página, un giro de la última y un título.
fn marks(doc: &Document, editor: &mut Editor, log: &mut String) {
    let style = Style {
        author: "Centollo".into(),
        ..Style::default()
    };
    let black = Style {
        color: [0, 0, 0],
        ..Style::default()
    };
    let pixels = vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255];
    let results = [
        (
            "título",
            editor.set_metadata("Title", "Identidad de la edición"),
        ),
        (
            "resaltado",
            editor.highlight(1, [10., 8., 80., 12.], style.clone()),
        ),
        (
            "nota",
            editor.note(1, [70., 40., 18., 18.], "Revisión (1) 文", style.clone()),
        ),
        (
            "trazo",
            editor.ink(1, &[[10., 90.], [55., 90.], [65., 80.]], 4., style),
        ),
        (
            "texto",
            editor.text(1, [10., 110., 90., 22.], "Copia (PDF)", 11., black),
        ),
        (
            "imagen",
            Image::rgba(2, 2, pixels)
                .and_then(|image| editor.image(1, [10., 30., 40., 40.], image, 0.)),
        ),
        (
            "línea",
            editor.draw_line(1, [12., 140.], [96., 152.], 1.5, [0, 64, 160]),
        ),
        (
            "rectángulo",
            editor.draw_rect(
                1,
                [20., 160., 60., 24.],
                Some((0.75, [160, 0, 0])),
                Some([240, 240, 200]),
            ),
        ),
        (
            "enlace",
            editor.link_to_url(1, [20., 190., 60., 12.], "https://example.org/"),
        ),
        ("giro", editor.rotate_page(doc.page_count(), 90)),
    ];
    for (name, result) in results {
        step(log, name, result);
    }
}

/// Cambios en lo que ya hay en la primera página. Devuelve cuántos se aceptaron.
fn objects(doc: &Document, editor: &mut Editor, log: &mut String) -> usize {
    let (items, graphics) = match doc.page_selections(1) {
        Ok(found) => found,
        Err(e) => {
            let _ = writeln!(log, "selecciones — {e}");
            return 0;
        }
    };
    let mut done = 0;
    let image = items
        .iter()
        .position(|item| matches!(item.kind(), ObjectKind::Image { .. }));
    let text = items
        .iter()
        .position(|item| matches!(item.kind(), ObjectKind::Text { .. }));
    if let Some(i) = image {
        let result = editor.transform_image(&items[i], [3., -2.], [1.1, 0.9], 5.);
        done += usize::from(step(log, "mover imagen", result));
    }
    if let Some(i) = text {
        let result = editor.replace_text(&items[i], "Centollo");
        done += usize::from(step(log, "cambiar texto", result));
    }
    if let Some(last) = items.len().checked_sub(1)
        && Some(last) != image
        && Some(last) != text
    {
        let result = editor.remove_object(&items[last]);
        done += usize::from(step(log, "quitar objeto", result));
    }
    if let Some(first) = graphics.first() {
        let result = editor.transform_graphic(first, [2., 2.], [1., 1.], 0.);
        done += usize::from(step(log, "mover gráfico", result));
    }
    if doc.annotations(1).is_ok_and(|notes| !notes.is_empty()) {
        let result = editor.move_annotation(1, 0, [5., 5.]);
        done += usize::from(step(log, "mover anotación", result));
    }
    done
}

fn save(editor: &Editor, name: &str, out: &Path, log: &mut String) -> Result<()> {
    let modes = [
        (SaveMode::Incremental, "incremental"),
        (SaveMode::Full, "completo"),
        #[cfg(feature = "flate")]
        (SaveMode::Optimized, "optimizado"),
    ];
    for (mode, word) in modes {
        match editor.to_bytes(mode) {
            Ok(bytes) => {
                writeln!(log, "{name} {word} {} bytes", bytes.len())?;
                fs::write(out.join(format!("{name}-{word}.pdf")), bytes)?
            }
            Err(e) => writeln!(log, "{name} {word} — {e}")?,
        }
    }
    Ok(())
}

fn edits(doc: &Document, path: &Path, out: &Path, pages: &[usize]) -> Result<()> {
    fs::write(out.join("consultas.txt"), queries(doc, pages))?;
    let mut log = String::new();
    let size = fs::metadata(path)?.len();
    if size > SAVED {
        writeln!(log, "sin copias: {size} bytes")?;
    } else {
        let source = fs::read(path)?;
        writer(doc, &source, out, &mut log)?;
        drop(source);
        match doc.edit() {
            Ok(mut editor) => {
                marks(doc, &mut editor, &mut log);
                save(&editor, "marcas", out, &mut log)?
            }
            Err(e) => writeln!(log, "editar — {e}")?,
        }
        if let Ok(mut editor) = doc.edit()
            && objects(doc, &mut editor, &mut log) > 0
        {
            save(&editor, "objetos", out, &mut log)?
        }
    }
    fs::write(out.join("ediciones.txt"), log)?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next().ok_or(USAGE)?;
    let path = std::path::PathBuf::from(args.next().ok_or(USAGE)?);
    let out = std::path::PathBuf::from(args.next().ok_or(USAGE)?);
    let pages = args
        .map(|arg| arg.to_str().and_then(|text| text.parse().ok()).ok_or(USAGE))
        .collect::<std::result::Result<Vec<usize>, _>>()?;
    let doc = Document::open(&path)?;
    fs::create_dir(&out)?;
    match command.to_str() {
        Some("reader") if pages.is_empty() => reader(&doc, &out),
        Some("edits") => edits(&doc, &path, &out, &pages),
        _ => Err(USAGE.into()),
    }
}
