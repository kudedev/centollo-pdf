//! Archivo disperso con el contenido y las referencias cruzadas al final.
//! Permite probar offsets de más de 2 GiB sin guardar documentos en Git.
use centollo_pdf::Document;
use std::io::{self, Seek, SeekFrom, Write};
use std::time::Instant;

fn sample(length: u64) -> io::Result<tempfile::NamedTempFile> {
    let mut pdf = tempfile::NamedTempFile::new()?;
    writeln!(pdf, "%PDF-1.7")?;
    let paint = "0 0 1 rg 0 0 160 160 re f\n";
    let stream = format!("<< /Length {} >>\nstream\n{paint}endstream", paint.len());
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 160] /Resources << >> /Contents 4 0 R >>",
        &stream,
    ];
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        if i == 3 {
            pdf.seek(SeekFrom::Start(length - 512))?;
        }
        offsets.push(pdf.stream_position()?);
        writeln!(pdf, "{} 0 obj\n{body}\nendobj", i + 1)?;
    }
    let at = pdf.stream_position()?;
    writeln!(pdf, "xref\n0 5\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?;
    }
    writeln!(pdf, "trailer\n<< /Size 5 /Root 1 0 R >>")?;
    let footer = format!("startxref\n{at}\n%%EOF\n");
    let padding = length - pdf.stream_position()? - footer.len() as u64;
    pdf.write_all(&vec![b' '; padding as usize])?;
    pdf.write_all(footer.as_bytes())?;
    pdf.flush()?;
    assert_eq!(pdf.as_file().metadata()?.len(), length);
    Ok(pdf)
}

fn check(mib: u64) {
    let file = sample(mib * 1024 * 1024).unwrap();
    let start = Instant::now();
    let doc = Document::open(file.path()).unwrap();
    let open = start.elapsed();
    assert_eq!(doc.page_count(), 1);
    // El renderizador aún no ha leído el flujo de contenido.
    file.as_file().set_len(0).unwrap();
    file.close().unwrap();
    let start = Instant::now();
    let mut render = doc.renderer();
    let tile = render.render_region(1, 2., [0, 0, 320, 320]).unwrap();
    assert_eq!(tile[(160, 160)].0, [0, 0, 255]);
    assert_eq!(render.render(1, 160).unwrap()[(80, 80)].0, [0, 0, 255]);
    eprintln!(
        "{mib} MiB, apertura {open:?}, región y página {:?}",
        start.elapsed()
    );
}

#[test]
fn mapped_document_keeps_original_contents() {
    check(32);
}

#[cfg(target_pointer_width = "64")]
#[test]
#[ignore = "Prueba de capacidad a 2816 MiB. Puede consumir varios GiB sin clonación de archivos."]
fn at_maximum_size() {
    check(2816);
}
