#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::{Document, write::SaveMode};
use support::{pdf, stream};

fn source(xmp: &[u8]) -> Document {
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 180 120] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
        stream("/Type /Metadata /Subtype /XML", xmp),
    ]))
    .unwrap()
}

#[test]
fn metadata_keeps_other_languages_extensions_and_custom_info() {
    let packet=br#"<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><r:Description xmlns:d="http://purl.org/dc/elements/1.1/" xmlns:t="http://ns.adobe.com/pdf/1.3/" t:Keywords="old" xmlns:extra="urn:test" extra:prop="custom"><d:title><r:Alt><r:li xml:lang="x-default">Original</r:li><r:li xml:lang="it">Foglio</r:li></r:Alt></d:title></r:Description></r:RDF></x:xmpmeta><?xpacket end="w"?>"#;
    let d = source(packet);
    let mut e = d.edit().unwrap();
    e.set_metadata("Title", "Práctica <A> & 東京").unwrap();
    e.set_metadata("Author", "María").unwrap();
    e.set_metadata("Keywords", "PDF").unwrap();
    e.set_metadata("Proyecto", "Fase 3").unwrap();
    e.set_metadata("CreationDate", "D:20240229153000+01'00'")
        .unwrap();
    assert!(e.set_metadata("ModDate", "D:20230229000000Z").is_err());
    assert!(e.set_metadata("Title", "a\0b").is_err());
    assert!(e.undo());
    assert!(
        !e.preview()
            .unwrap()
            .metadata()
            .unwrap()
            .contains_key("CreationDate")
    );
    assert!(e.redo());
    for mode in [SaveMode::Incremental, SaveMode::Full] {
        let d = Document::from_bytes(e.to_bytes(mode).unwrap()).unwrap();
        assert_eq!(d.metadata().unwrap()["Title"], "Práctica <A> & 東京");
        let text = String::from_utf8(d.xmp_metadata().unwrap().unwrap()).unwrap();
        for part in [
            "Foglio",
            "extra:prop=\"custom\"",
            "Práctica &lt;A&gt; &amp; 東京",
            "2024-02-29T15:30:00+01:00",
            "María",
            "xpacket end",
        ] {
            assert!(text.contains(part), "{part}");
        }
        assert!(!text.contains("Original") && !text.contains("old"));
        let mut second = d.edit().unwrap();
        second.remove_metadata("Title").unwrap();
        second.remove_metadata("Keywords").unwrap();
        let copy = second.preview().unwrap();
        let props = copy.metadata().unwrap();
        assert_eq!(props["Proyecto"], "Fase 3");
        assert!(!props.contains_key("Title"));
        let xml = String::from_utf8(copy.xmp_metadata().unwrap().unwrap()).unwrap();
        assert!(xml.contains("Foglio") && !xml.contains("Práctica"));
    }
    assert_eq!(d.xmp_metadata().unwrap().unwrap(), packet);
}

#[test]
fn metadata_starts_from_blank_and_rejects_malformed_xml() {
    let blank = Document::blank(50., 50.).unwrap();
    let mut e = blank.edit().unwrap();
    e.set_metadata("Title", "Título").unwrap();
    let copy = e.preview().unwrap();
    assert_eq!(copy.metadata().unwrap()["Title"], "Título");
    let mut e = copy.edit().unwrap();
    e.remove_metadata("Title").unwrap();
    assert!(e.preview().unwrap().metadata().unwrap().is_empty());
    let mut e = source(b"<broken>").edit().unwrap();
    e.set_metadata("Author", "Mar").unwrap();
    assert!(e.to_bytes(SaveMode::Full).is_err());
    let mut e = source(br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/>"#)
        .edit()
        .unwrap();
    e.set_metadata("Author", "Mar").unwrap();
    assert!(e.preview().is_ok());
}

#[cfg(feature = "flate")]
#[test]
fn lossless_rewrite_shares_equal_images_and_masks_but_never_different_colors() {
    use centollo_pdf::write::Image;
    let mut e = Document::blank(300., 100.).unwrap().edit().unwrap();
    for (i, c) in [[210, 20, 10, 160], [210, 20, 10, 160], [0, 20, 210, 160]]
        .iter()
        .enumerate()
    {
        e.image(
            1,
            [i as f64 * 100., 0., 100., 100.],
            Image::rgba(256, 256, c.repeat(65536)).unwrap(),
            0.,
        )
        .unwrap();
    }
    e.add_attachment(
        "datos.bin",
        vec![42; 50000],
        Some("application/octet-stream"),
        None,
    )
    .unwrap();
    let full = e.to_bytes(SaveMode::Full).unwrap();
    let reduced = e.to_bytes(SaveMode::Optimized).unwrap();
    assert!(reduced.len() * 40 < full.len());
    assert_eq!(
        String::from_utf8_lossy(&reduced)
            .matches("/Subtype /Image")
            .count(),
        3
    );
    let a = Document::from_bytes(full).unwrap();
    let b = Document::from_bytes(reduced).unwrap();
    assert_eq!(b.attachment_bytes("datos.bin").unwrap(), vec![42; 50000]);
    assert!(a.renderer().render(1, 300).unwrap() == b.renderer().render(1, 300).unwrap());
    let again = Document::from_bytes(b.to_pdf_bytes(SaveMode::Optimized).unwrap()).unwrap();
    assert!(a.renderer().render(1, 300).unwrap() == again.renderer().render(1, 300).unwrap());
}

#[cfg(feature = "flate")]
#[test]
fn predictor_retains_rgb_and_cancellation_does_not_publish() {
    let mut e = Document::blank(500., 500.).unwrap().edit().unwrap();
    let mut pixels = vec![];
    for y in 0..500 {
        for x in 0..500 {
            pixels.extend([x as u8, y as u8, ((x + y) / 2) as u8]);
        }
    }
    e.image(
        1,
        [0., 0., 500., 500.],
        centollo_pdf::write::Image::rgb(500, 500, pixels).unwrap(),
        0.,
    )
    .unwrap();
    let bytes = e.to_bytes(SaveMode::Optimized).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/Predictor 2"));
    let copy = Document::from_bytes(bytes).unwrap();
    assert!(
        e.preview().unwrap().renderer().render(1, 500).unwrap()
            == copy.renderer().render(1, 500).unwrap()
    );
    let dir = tempfile::tempdir().unwrap();
    let count = std::cell::Cell::new(0);
    assert!(matches!(
        copy.edit().unwrap().save_copy_with_cancel(
            dir.path().join("cancel.pdf"),
            SaveMode::Optimized,
            || {
                count.set(count.get() + 1);
                count.get() > 10
            }
        ),
        Err(centollo_pdf::Error::Cancelled)
    ));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
#[cfg(feature = "fonts")]
fn searchable_ocr_keeps_pixels_and_coordinates_after_rotation() {
    let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t400\t200\t-1\t\n5\t1\t1\t1\t1\t1\t20\t36\t80\t20\t96\tEspaña\n5\t1\t1\t1\t1\t2\t120\t36\t40\t20\t95\t東京\n5\t1\t1\t1\t2\t1\t20\t82\t80\t22\t94\tPágina\n";
    for rot in [0, 90, 180, 270] {
        let mut pages = Document::blank(200., 100.).unwrap().organize().unwrap();
        pages.rotate_page(1, rot).unwrap();
        let d = pages.preview().unwrap();
        let mut e = d.edit().unwrap();
        assert!(e.add_ocr_tsv(1, "bad").is_err());
        assert!(e.add_ocr_tsv(1, &format!("{tsv}{tsv}")).is_err());
        e.add_ocr_tsv(1, tsv).unwrap();
        assert!(e.add_ocr_tsv(1, tsv).is_err());
        assert!(e.undo());
        assert!(!e.preview().unwrap().has_ocr_layer(1).unwrap());
        assert!(e.redo());
        let copy = e.preview().unwrap();
        assert!(copy.has_ocr_layer(1).unwrap());
        assert!(copy.edit().unwrap().add_ocr_tsv(1, tsv).is_err());
        let text = copy.text_page(1).unwrap();
        assert_eq!(text.content.trim(), "España 東京\nPágina");
        assert_eq!(text.find("España").len(), 1);
        let [w, h] = copy.page_size(1).unwrap().map(f64::from);
        let glyph = text.glyphs.first().unwrap();
        assert!(
            (glyph.quad[3][0] - 0.05 * w).abs() < 0.0001
                && (glyph.quad[3][1] - 0.18 * h).abs() < 0.0001,
            "{:?}",
            glyph.quad
        );
        assert!(d.renderer().render(1, 300).unwrap() == copy.renderer().render(1, 300).unwrap());
    }
}

#[test]
#[cfg(feature = "fonts")]
fn ocr_crosses_font_boundaries_and_retains_supplementary_characters() {
    let text = (0x4e00..0x4f00)
        .filter_map(char::from_u32)
        .chain(['🦀', 'ñ'])
        .collect::<String>();
    let mut e = Document::blank(600., 80.).unwrap().edit().unwrap();
    e.add_ocr_layer(
        1,
        vec![centollo_pdf::write::OcrWord {
            line: 0,
            text: text.clone(),
            rect: [12., 10., 540., 12.],
        }],
    )
    .unwrap();
    assert_eq!(e.preview().unwrap().text(1).unwrap().trim(), text);
}

#[test]
fn vector_content_and_links_round_trip_and_follow_reordering() {
    use centollo_pdf::native::Destination;
    let mut pages = Document::blank(150., 100.).unwrap().organize().unwrap();
    pages.insert_blank(2, 80., 80.).unwrap();
    let mut e = pages.preview().unwrap().edit().unwrap();
    e.draw_rect(
        1,
        [10., 10., 50., 40.],
        Some((1., [0; 3])),
        Some([255, 0, 0]),
    )
    .unwrap();
    e.draw_line(1, [10., 40.], [60., 40.], 4., [0, 0, 255])
        .unwrap();
    e.link_to_page(1, [10., 10., 30., 20.], 2).unwrap();
    e.link_to_url(1, [70., 20., 20., 20.], "https://example.org/a?b=1")
        .unwrap();
    assert!(e.link_to_page(1, [0., 0., 1., 1.], 3).is_err());
    assert!(e.link_to_url(1, [0., 0., 1., 1.], "file:///a").is_err());
    assert!(e.draw_rect(1, [10., 10., 1., 1.], None, None).is_err());
    #[cfg(feature = "fonts")]
    e.draw_text(1, [10., 80.], "Texto (Nº 1) \\", 12., [0; 3])
        .unwrap();
    let copy = e.preview().unwrap();
    let image = copy.renderer().render(1, 150).unwrap();
    assert_eq!(image[(20, 20)].0, [255, 0, 0]);
    assert_eq!(image[(30, 40)].0, [0, 0, 255]);
    #[cfg(feature = "fonts")]
    assert_eq!(copy.text(1).unwrap().trim(), "Texto (Nº 1) \\");
    let swapped = copy.extract_pages(&[2, 1]).unwrap();
    let notes = swapped.annotations(2).unwrap();
    assert_eq!(notes.len(), 2);
    let Some(Destination::Page(id)) = notes[0].destination else {
        panic!()
    };
    assert_eq!(swapped.page_number(id).unwrap(), 1);
    assert_eq!(
        notes[1].destination,
        Some(Destination::Uri("https://example.org/a?b=1".into()))
    );
    assert_eq!(
        copy.extract_pages(&[1])
            .unwrap()
            .annotations(1)
            .unwrap()
            .len(),
        1
    );
}

#[test]
#[cfg(feature = "flate")]
fn compact_tables_round_trip_through_incremental_edits_and_multiple_blocks() {
    let mut pages = Document::blank(80., 120.).unwrap().organize().unwrap();
    pages.select_pages(&[1; 600]).unwrap();
    pages.rotate_page(502, 90).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let dest = folder.path().join("compacto.pdf");
    pages.save_optimized(&dest).unwrap();
    let raw = std::fs::read(&dest).unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(text.matches("/Type /ObjStm").count() >= 4 && text.contains("/Type /XRef"));
    assert!(raw.len() * 3 < pages.to_bytes().unwrap().len());
    let saved = Document::open(&dest).unwrap();
    assert_eq!(saved.page_size(502).unwrap(), [120., 80.]);
    let mut edit = saved.edit().unwrap();
    edit.rotate_page(502, 90).unwrap();
    edit.set_metadata("Title", "Nueva revisión").unwrap();
    let incremental = edit.to_bytes(SaveMode::Incremental).unwrap();
    assert!(incremental.starts_with(&raw));
    let mut doc = Document::from_bytes(incremental).unwrap();
    for _ in 0..3 {
        doc = Document::from_bytes(doc.to_pdf_bytes(SaveMode::Optimized).unwrap()).unwrap();
        assert_eq!(doc.page_count(), 600);
        assert_eq!(doc.page_size(502).unwrap(), [80., 120.]);
        assert_eq!(doc.metadata().unwrap()["Title"], "Nueva revisión");
    }
}

#[test]
#[cfg(feature = "flate")]
fn smaller_only_never_overwrites_or_publishes_a_larger_copy() {
    let folder = tempfile::tempdir().unwrap();
    let dest = folder.path().join("pequeno.pdf");
    let mut edit = Document::blank(80., 120.).unwrap().edit().unwrap();
    edit.set_metadata("Title", "Un título para la copia")
        .unwrap();
    assert!(!edit.save_if_smaller(&dest).unwrap());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    edit.add_attachment("prueba.txt", vec![65; 100000], None, None)
        .unwrap();
    let doc = edit.preview().unwrap();
    let edit = doc.edit().unwrap();
    assert!(edit.save_if_smaller(&dest).unwrap());
    let saved = std::fs::read(&dest).unwrap();
    assert!(edit.save_if_smaller(&dest).is_err());
    assert_eq!(saved, std::fs::read(&dest).unwrap());
    assert_eq!(
        Document::from_bytes(saved)
            .unwrap()
            .attachment_bytes("prueba.txt")
            .unwrap(),
        vec![65; 100000]
    );
}
