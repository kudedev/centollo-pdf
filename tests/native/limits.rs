//! Límites, errores y reparación del archivo.
use super::*;
#[test]
fn limits_and_unsupported_are_not_blank_successes() {
    let doc = Document::from_bytes(scene(&[b"/Unknown NewOperator"], false)).unwrap();
    assert!(matches!(
        doc.renderer().render(1, 16),
        Err(Error::Unsupported(_))
    ));
    let doc = Document::from_bytes_with(
        scene(&[PAINT], false),
        Options {
            surface_bytes: 2048,
            ..Default::default()
        },
    )
    .unwrap();
    let mut r = doc.renderer();
    assert!(matches!(r.render(1, 512), Err(Error::Limit(_))));
    assert!(
        r.region(
            1,
            1.,
            Region {
                x: u64::MAX,
                y: 0,
                width: 1,
                height: 1
            }
        )
        .is_err()
    );
    assert!(r.render(1, 8).is_ok());
}

#[test]
fn the_first_error_is_the_same_with_any_number_of_threads() {
    // Con el presupuesto normal este zigzag ya se resuelve por franjas.
    let mut zigzag = String::from("0 0 m ");
    for i in 0..3000 {
        zigzag += &format!("{} {} l ", i % 16, if i % 2 == 0 { 8 } else { 0 });
    }
    let standard = format!("1 0 0 rg {zigzag} f");
    let image = page_with("", &standard, Options::default())
        .renderer()
        .render(1, 1200)
        .unwrap();
    assert!(image.as_raw().chunks_exact(3).any(|p| p[1] < 128));
    // Con 16 muestras se superan los 16 millones de cruces. Dejamos
    // espacio para los píxeles pero no para los contadores de vueltas.
    // Debe fallar el relleno antes que el operador siguiente.
    for (tail, cache_bytes) in [
        ("1 m", 0),
        ("1 m", 64 << 20),
        ("Q", 0),
        ("(a) w", 0),
        ("", 0),
    ] {
        let content = format!("1 0 0 rg {zigzag} f {tail}");
        for threads in [1, 4, 5, 12] {
            let options = Options {
                threads,
                cache_bytes,
                samples: 16,
                surface_bytes: 1200 * 600 * 16 * 3,
                ..Default::default()
            };
            let result = page_with("", &content, options).renderer().render(1, 1200);
            let error = result.err().map(|e| e.to_string());
            assert_eq!(
                error.as_deref(),
                Some("Presupuesto agotado (rasterizado)"),
                "{tail} {threads}"
            );
        }
    }
}

#[test]
fn repair_only_accepts_small_unambiguous_table_displacements() {
    let original = scene(&[PAINT], false);
    let at = original
        .windows(9)
        .rposition(|w| w == b"startxref")
        .unwrap();
    let xref = original.windows(4).position(|w| w == b"xref").unwrap();
    let damaged = |delta: usize| {
        let mut bytes = original[..at].to_vec();
        bytes.extend(format!("startxref\n{}\n%%EOF\n", xref + delta).bytes());
        bytes
    };
    assert!(Document::from_bytes(damaged(3)).is_err());
    let corrected = Document::from_misaligned_xref(damaged(3), Options::default()).unwrap();
    assert_eq!(
        corrected.renderer().render(1, 16).unwrap(),
        Document::from_bytes(original.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()
    );
    assert!(Document::from_misaligned_xref(damaged(65), Options::default()).is_err());
    let mut extra = damaged(1);
    extra.extend_from_slice(b"startxref\n0\n%%EOF\n");
    assert!(Document::from_misaligned_xref(extra, Options::default()).is_err());
    assert!(Document::from_misaligned_xref(original, Options::default()).is_err());
}

#[test]
fn compressed_chain_checks_cycles_and_inherited_values() {
    use std::io::Write;
    fn chain(repeat: bool, width: usize) -> Vec<u8> {
        let pages = 4200;
        let mut header = String::new();
        let mut content = String::new();
        for i in 0..pages {
            let branch = 2 + 2 * i;
            let leaf = branch + 1;
            let next = if repeat && i == 4100 { 6 } else { branch + 2 };
            let kids = if i + 1 == pages {
                format!("{leaf} 0 R")
            } else {
                format!("{leaf} 0 R {next} 0 R")
            };
            let extra = match i {
                0 => "/MediaBox [0 0 30 80]",
                4040 => "/Rotate 90",
                4170 => "/Title (optional) /MediaBox [0 0 20 70]",
                _ => "",
            };
            header.push_str(&format!("{branch} {} ", content.len()));
            content.push_str(&format!(
                "<</Type/Pages/Count {}/Kids[{kids}]{extra}>>\n",
                pages - i
            ));
            header.push_str(&format!("{leaf} {} ", content.len()));
            content.push_str(&format!("<</Type/Page/Parent {branch} 0 R>>\n"));
        }
        let block = 2 + 2 * pages;
        let table = block + 1;
        let mut doc = b"%PDF-1.7\n".to_vec();
        let catalog = doc.len();
        writeln!(doc, "1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj").unwrap();
        let start = doc.len();
        writeln!(doc,"{block} 0 obj\n<</Type/ObjStm/N {}/First {}/Length {}>>\nstream\n{header}{content}\nendstream\nendobj",2*pages,header.len(),content.len()+header.len()).unwrap();
        let pos = doc.len();
        writeln!(
            doc,
            "{table} 0 obj\n<</Type/XRef/Size {}/Root 1 0 R/W [1 {width} 2]/Length {}>>\nstream",
            table + 1,
            (table + 1) * (width + 3)
        )
        .unwrap();
        let mut entry = |kind: u8, p: usize, g: u16| {
            doc.push(kind);
            doc.extend(&(p as u64).to_be_bytes()[8 - width..]);
            doc.extend(g.to_be_bytes());
        };
        entry(0, 0, 65535);
        entry(1, catalog, 0);
        for n in 0..2 * pages {
            entry(2, block, n as u16)
        }
        entry(1, start, 0);
        entry(1, pos, 0);
        writeln!(doc, "\nendstream\nendobj\nstartxref\n{pos}\n%%EOF").unwrap();
        doc
    }
    for width in [4, 5, 6] {
        let doc = Document::from_bytes(chain(false, width)).unwrap();
        assert_eq!(doc.page_size(4130).unwrap(), [80., 30.]);
        assert_eq!(doc.page_size(12).unwrap(), [30., 80.]);
        assert_eq!(doc.page_size(4200).unwrap(), [70., 20.]);
        let bad = Document::from_bytes(chain(true, width)).unwrap();
        assert!(bad.page_size(4200).is_err());
        assert!(bad.page_size(1).is_err());
    }
}

#[test]
fn explicit_read_only_recovery_only_ignores_a_repeated_tail() {
    let source = |last| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Count 1 /MediaBox [0 0 64 32] /Kids [3 0 R {last} 0 R] >>")
                .into_bytes(),
            b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
        ])
    };
    assert!(
        Document::from_bytes(source(3))
            .unwrap()
            .page_size(1)
            .is_err()
    );
    let reader = Document::from_read_only_snapshot(source(3), Options::default()).unwrap();
    assert_eq!(reader.page_size(1).unwrap(), [64., 32.]);
    #[cfg(feature = "write")]
    assert!(reader.edit().is_err());
    assert!(
        Document::from_read_only_snapshot(source(4), Options::default())
            .unwrap()
            .page_size(1)
            .is_err()
    );
}

#[cfg(feature = "brotli")]
#[test]
fn brotli_streams_are_read_and_limited() {
    // «1 0 0 rg 0 0 16 8 re f» comprimido con Brotli.
    let mut data = vec![139, 10, 128];
    data.extend(b"1 0 0 rg 0 0 16 8 re f");
    data.push(3);
    let page = |data: &[u8]| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("/Filter /BrotliDecode", data),
        ])
    };
    let doc = Document::from_bytes(page(&data)).unwrap();
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(7, 4)].0, [255, 0, 0]);
    let small = Options {
        decoded_bytes: 10,
        ..Default::default()
    };
    let doc = Document::from_bytes_with(page(&data), small).unwrap();
    assert!(matches!(doc.renderer().render(1, 16), Err(Error::Limit(_))));
    let doc = Document::from_bytes(page(&data[..12])).unwrap();
    assert!(doc.renderer().render(1, 16).is_err());
}
