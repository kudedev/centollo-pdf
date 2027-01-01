//! Lectura: orden, columnas y contenido de la página para un lector.
use super::*;
fn page(body: &[u8]) -> Document {
    resources(
        "/Font << /F 5 0 R >>",
        body,
        &[b"<</Type/Font /Subtype/Type1 /BaseFont/Helvetica>>".to_vec()],
    )
}

#[test]
fn text_keeps_stream_order_and_reading_connects_words_and_lines() {
    let doc=page(b"BT /F 1 Tf 0 1 Td (pie) Tj ET BT /F 1 Tf 0 7 Td [(Una) -320 (pala-)] TJ 0 -1.2 Td (bra) Tj ET");
    assert_eq!(doc.text(1).unwrap(), "pie\nUnapala-bra\n");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(text.content, "Una palabra\npie\n");
    let query = text.find("palabra");
    let boxes: Vec<_> = text.selection(query[0].clone()).collect();
    assert_eq!(boxes.len(), 7);
    assert!(boxes[0].quad[0][1] < boxes[6].quad[0][1]);
    assert_eq!(text.selection(3..4).count(), 0);
    for span in &text.glyphs {
        assert!(text.content.get(span.range.clone()).is_some());
    }
}

#[test]
fn skip_exact_overlays_but_not_repeated_words_or_distinct_positions() {
    let doc = page(
        b"BT /F 1 Tf 0 5 Td (EE) Tj ET BT /F 1 Tf 0 5 Td (EE) Tj ET BT /F 1 Tf 5 5 Td (EE) Tj ET",
    );
    assert_eq!(doc.text(1).unwrap(), "EE\nEE\nEE\n");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(text.content, "EE EE\n");
    assert_eq!(text.find("EE").len(), 2);
}

#[test]
fn nested_and_named_actual_text_share_all_positions() {
    let doc=resources("/Font << /F 5 0 R >> /Properties << /Alt 6 0 R >>",
          b"BT /F 1 Tf 0 5 Td /Span /Alt BDC (A) Tj /Span << /ActualText (inner) >> BDC (B) Tj EMC (C) Tj EMC (D) Tj ET",
          &[b"<</Type/Font /Subtype/Type1 /BaseFont/Helvetica>>".to_vec(),
            b"<< /ActualText 7 0 R >>".to_vec(),b"<FEFF00F1D83DDE80>".to_vec()]);
    for text in [doc.text_page(1).unwrap(), doc.reading_page(1).unwrap()] {
        assert_eq!(text.content, "ñ🚀D\n");
        assert_eq!(text.selection(2..6).count(), 3);
        assert_eq!(text.glyphs[3].range, 6..7);
        assert_eq!(text.selection(6..7).count(), 1);
    }
}

#[test]
fn invisible_utf16_labels_and_tabs_keep_unicode_and_selection() {
    let doc =
        page(b"BT /F 1 Tf 0 6 Td 3 Tr <FEFF00b100310025> Tj ET BT /F 1 Tf 0 3 Td (A\\tB) Tj ET");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(text.content, "±1%\nA\tB\n");
    assert_eq!(text.selection(0..2).count(), 8);
    let doc = page(b"BT /F 1 Tf <FEFF0041> Tj ET");
    assert_eq!(doc.text(1).unwrap(), "þÿ�A\n");
}

#[test]
fn two_columns_follow_the_heading_before_the_footer() {
    let doc=page(b"BT /F 0.6 Tf 0 7 Td (Title) Tj 0 -2 Td (FirstLine) Tj 8 0 Td (OtherSide) Tj -8 -1 Td (NextLine) Tj 8 0 Td (RightEnd) Tj -8 -3 Td (Footer) Tj ET");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(
        text.content,
        "Title\nFirstLine\nNextLine\nOtherSide\nRightEnd\nFooter\n"
    );
}

#[test]
fn tabular_keys_and_values_stay_in_the_same_row() {
    let doc =
        page(b"BT /F 0.6 Tf 0 7 Td (1) Tj 8 0 Td (One) Tj -8 -1 Td (2) Tj 8 0 Td (Two) Tj ET");
    assert_eq!(doc.reading_page(1).unwrap().content, "1 One\n2 Two\n");
}
#[test]
fn actual_text_and_explicit_widths_work_without_a_drawable_glyph() {
    let doc=resources("/Font << /F 5 0 R >>", b"BT /F 1 Tf 0 4 Td (AA) Tj ET", &[
            b"<</Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 65 /Widths [600] /Encoding << /Differences [65 /missing_name_xyz] >> /ToUnicode 6 0 R >>".to_vec(),
            stream("", b"1 beginbfchar <41> <00660069> endbfchar")]);
    let text = doc.reading_page(1).unwrap();
    assert_eq!(text.content, "fifi\n");
    assert_eq!(text.selection(1..3).count(), 2);
    // Sin glifo se dibuja .notdef (ISO 32000-2, 9.6.5.2).
    doc.renderer().render(1, 16).unwrap();
}
#[test]
fn labels_do_not_interrupt_a_paragraph_or_cross_its_footer() {
    let doc = page(b"BT /F 0.6 Tf 0 7 Td (This is line one.) Tj 0 -0.8 Td (This is line two.) Tj 0 -0.8 Td (This is line three.) Tj 0 -0.8 Td (This is line four.) Tj ET BT /F 0.4 Tf 11 6.6 Td (PIN) Tj 1 -1.6 Td (SIDE) Tj ET BT /F 0.6 Tf 0 1 Td (Footer) Tj ET");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(
        text.content,
        "This is line one.\nThis is line two.\nThis is line three.\nThis is line four.\nPIN\nSIDE\nFooter\n"
    );
    assert_eq!(text.selection(text.find("PIN")[0].clone()).count(), 3);
}

#[test]
fn staggered_columns_are_read_downwards_between_sections() {
    let doc=page(b"BT /F 0.6 Tf 0 7.5 Td (Heading) Tj 0 -2 Td (Left one line) Tj 0 -0.9 Td (Left two line) Tj 0 -0.9 Td (Left end line) Tj ET BT /F 0.6 Tf 9 5.1 Td (Right one line) Tj 0 -0.9 Td (Right two line) Tj 0 -0.9 Td (Right end line) Tj ET BT /F 0.6 Tf 0 1 Td (Footer) Tj ET");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(
        text.content,
        "Heading\nLeft one line\nLeft two line\nLeft end line\nRight one line\nRight two line\nRight end line\nFooter\n"
    );
}

#[test]
fn short_keys_in_tall_table_are_not_split_into_columns() {
    let mut body = String::new();
    let mut target = String::new();
    for row in 0..10 {
        let y = 72 - 7 * row;
        body += &format!(
            "BT /F 0.25 Tf 0 {} Td ({row}) Tj 12 0 Td (V{row}) Tj ET ",
            y as f64 / 10.
        );
        target += &format!("{row} V{row}\n");
    }
    assert_eq!(
        page(body.as_bytes()).reading_page(1).unwrap().content,
        target
    );
}

#[test]
fn diagram_groups_labels_by_empty_channels_at_any_scale() {
    for transform in ["1 0 0 1 0 0", "0 0.5 -0.5 0 12 0"] {
        let mut body = format!("q {transform} cm ");
        let mut expected = String::new();
        for c in 0..6 {
            for r in 0..3 {
                let x = 0.5 + 2.5 * c as f64;
                let y = 7. - 0.5 * r as f64;
                body += &format!("BT /F 0.3 Tf {x} {y} Td ({c}{r}) Tj ET ");
                expected += &format!("{c}{r}\n");
            }
        }
        body += "Q";
        let text = page(body.as_bytes()).reading_page(1).unwrap();
        assert_eq!(text.content, expected);
        assert_eq!(text.selection(text.find("42")[0].clone()).count(), 2);
    }
}

#[test]
fn diagram_keeps_multiword_labels_searchable_across_text_objects() {
    let mut body =
        String::from("BT /F 0.3 Tf 1 7 Td (Limit) Tj ET BT /F 0.3 Tf 2 7 Td (switch) Tj ET ");
    for i in 0..15 {
        let x = (i % 5) * 3 + 1;
        let y = 4 - i / 5;
        body += &format!("BT /F 0.3 Tf {x} {y} Td (C{i}) Tj ET ");
    }
    let text = page(body.as_bytes()).reading_page(1).unwrap();
    let hits = text.find("Limit switch");
    assert_eq!(hits.len(), 1);
    assert_eq!(text.selection(hits[0].clone()).count(), 11);
}

#[test]
fn adjacent_rotated_labels_keep_local_spaces_and_separate_origins() {
    let doc=page(b"BT /F 0.5 Tf 0 7 Td (Horizontal) Tj 0 1 -1 0 3 2 Tm [(A) -500 (B)] TJ 0 1 -1 0 12 2 Tm (C) Tj ET");
    let text = doc.reading_page(1).unwrap();
    assert_eq!(text.content, "Horizontal\nA B C\n");
    assert_eq!(doc.text(1).unwrap(), "HorizontalABC\n");
}

#[test]
fn rotation_and_superscript_use_the_local_baseline() {
    let doc = page(b"BT /F 1 Tf 0 1 -1 0 2 0 Tm [(A) -500 (B)] TJ 0 1 -1 0 4 0 Tm (C) Tj ET");
    assert_eq!(doc.reading_page(1).unwrap().content, "A B\nC\n");
    let doc = page(b"BT /F 1 Tf 0 3 Td (A) Tj 0.4 Ts /F 0.6 Tf (2) Tj 0 Ts /F 1 Tf (B) Tj ET");
    assert_eq!(doc.reading_page(1).unwrap().content, "A2B\n");
}

#[test]
fn extraction_counts_paint_operators_and_keeps_text_state_across_streams() {
    // Comprobar el presupuesto exacto, incluidos los trazados que no aportan
    // texto. Los operandos de la línea y el estado de texto cruzan flujos.
    let open = |operations, copies| {
        let path = b"1 0 l 1 1 l h f 0 0 m ".repeat(copies);
        let mut content = b"q 1 0 0 1 3 2 cm 0 0 m ".to_vec();
        content.extend_from_slice(&path);
        content.extend_from_slice(b"3 ");
        let bytes = pdf(&[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 64 64]>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R>>>>/Contents[4 0 R 5 0 R 6 0 R]>>".to_vec(),
            stream("", &content),
            stream("", b"4 l S BT /F 1 Tf 0 1 Td (A) Tj"),
            stream("", b"(B) Tj ET Q"),
            b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
        ]);
        Document::from_bytes_with(
            bytes,
            Options {
                operations,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let exact = 3 + 8192 * 5 + 6 + 3;
    let text = open(exact, 8192).text_page(1).unwrap();
    let expected = open(exact, 0).text_page(1).unwrap();
    assert_eq!(text.content, "AB\n");
    assert_eq!(text.content, expected.content);
    assert_eq!(text.glyphs.len(), 2);
    for (a, b) in text.glyphs.iter().zip(&expected.glyphs) {
        assert_eq!(a.quad, b.quad);
    }
    assert!(matches!(
        open(exact - 1, 8192).text(1),
        Err(Error::Limit("operaciones"))
    ));
}
