#![cfg(feature = "fonts")]

#[allow(dead_code)]
mod support;
use centollo_pdf::native::{Document, SearchOptions, TextPage, TextSpan};
use support::{pdf, stream};

fn page(font: &str, body: &[u8], extra: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 80] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", body),
        font.as_bytes().to_vec(),
    ];
    objects.extend_from_slice(extra);
    Document::from_bytes(pdf(&objects)).unwrap()
}

#[test]
fn normalization_preserves_utf8_and_reuses_queries() {
    let page = TextPage {
        content: "Café cafe\u{301} CAFETERÍA café\n  COSTA ﬁcha Straße かな".into(),
        ..Default::default()
    };
    let literal = page.find("café");
    assert_eq!(literal.len(), 1);
    let default = page.search_index(Default::default()).unwrap();
    assert_eq!(default.find("CAFÉ").unwrap().len(), 3);
    assert_eq!(default.find("cafe").unwrap().len(), 1);
    assert!(default.find("").unwrap().is_empty());
    let index = page
        .search_index(SearchOptions {
            ignore_accents: true,
            whole_words: true,
            ..Default::default()
        })
        .unwrap();
    let matches = |s: &str| {
        index
            .find(s)
            .unwrap()
            .into_iter()
            .map(|r| &page.content[r])
            .collect::<Vec<_>>()
    };
    assert_eq!(matches("cafe"), ["Café", "cafe\u{301}", "café"]);
    assert_eq!(matches("cafe costa"), ["café\n  COSTA"]);
    assert_eq!(matches("ficha"), ["ﬁcha"]);
    assert_eq!(matches("strasse"), ["Straße"]);
    assert_eq!(matches("かな"), ["かな"]);
    assert!(matches("fi").is_empty());
    let hits = page.find_with_options("ﬁ", Default::default()).unwrap();
    assert_eq!(&page.content[hits[0].clone()], "ﬁ");
    let case = SearchOptions {
        case_sensitive: true,
        ..Default::default()
    };
    assert_eq!(page.find_with_options("Café", case).unwrap().len(), 1);
}

#[test]
fn drag_across_rotated_glyphs_and_actual_text_uses_point_geometry() {
    let doc=page("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"BT /F 10 Tf 0 1 -1 0 20 20 Tm /Span << /ActualText (ligature) >> BDC (fi) Tj EMC (Z) Tj ET",&[]);
    let t = doc.reading_page(1).unwrap();
    let hit = t.find_with_options("LIGATURE", Default::default()).unwrap();
    assert_eq!(t.selection(hit[0].clone()).count(), 2);
    let middle = |g: &TextSpan| std::array::from_fn(|i| (g.quad[0][i] + g.quad[2][i]) * 0.5);
    let first = middle(&t.glyphs[0]);
    let last = middle(t.glyphs.last().unwrap());
    assert_eq!(t.hit_test(first, 0.).unwrap().range, hit[0]);
    assert!(t.hit_test([159., 79.], 1.).is_none());
    assert!(t.hit_test(first, -1.).is_none());
    assert!(t.hit_test([f64::NAN, 0.], 1.).is_none());
    let selected = t.selection_between(last, first, 0.).unwrap();
    assert_eq!(selected, t.selection_between(first, last, 0.).unwrap());
    assert_eq!(&t.content[selected], "ligatureZ");
}

#[test]
fn visual_hebrew_and_arabic_are_read_logically_without_reversing_digits() {
    let doc=page("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>",
        b"BT /F 8 Tf 5 60 Td (TXT ABCD 123) Tj 0 -12 Td (EFGH) Tj ET",
        &[stream("",b"8 beginbfchar <41> <05DD> <42> <05D5> <43> <05DC> <44> <05E9> <45> <0645> <46> <0627> <47> <0644> <48> <0633> endbfchar")]);
    let raw = doc.text(1).unwrap();
    assert!(raw.contains("םולש"));
    let t = doc.reading_page(1).unwrap();
    assert!(t.content.contains("שלום"), "{:?}", t.content);
    assert!(t.content.contains("123"));
    assert!(t.content.contains("سلام"));
    let hebrew = t.find("שלום");
    let letters = t.selection(hebrew[0].clone()).collect::<Vec<_>>();
    assert_eq!(letters.len(), 4);
    assert!(letters[0].quad[0][0] > letters[3].quad[0][0]);
    assert!(
        t.glyphs
            .iter()
            .all(|g| t.content.get(g.range.clone()).is_some())
    );
}

#[cfg(feature = "cjk")]
#[test]
fn cjk_horizontal_vertical_and_supplementary_characters() {
    for name in [
        "UniGB-UTF16-H",
        "UniGB-UTF16-V",
        "UniGB-UCS2-H",
        "UniGB-UCS2-V",
        "UniCNS-UTF16-H",
        "UniCNS-UTF16-V",
        "UniCNS-UCS2-H",
        "UniCNS-UCS2-V",
        "UniJIS-UTF16-H",
        "UniJIS-UTF16-V",
        "UniJIS-UCS2-H",
        "UniJIS-UCS2-V",
        "UniKS-UTF16-H",
        "UniKS-UTF16-V",
        "UniKS-UCS2-H",
        "UniKS-UCS2-V",
    ] {
        let doc = page(
            &format!("<< /Subtype /Type0 /Encoding /{name} /DescendantFonts [6 0 R] >>"),
            b"BT /F 16 Tf 30 55 Td <4E2D6587> Tj ET",
            &[b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec()],
        );
        let t = doc.reading_page(1).unwrap();
        assert_eq!(t.content.trim(), "中文");
        assert_eq!(t.selection(t.find("中文")[0].clone()).count(), 2);
        let a = t.glyphs[0].quad[0];
        let b = t.glyphs[1].quad[0];
        if name.ends_with("-V") {
            assert!(b[1] > a[1]);
        } else {
            assert!(b[0] > a[0]);
        }
        let image = doc.renderer().render(1, 320).unwrap();
        assert!(image.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    }
    let test = |text: &str| {
        page(
            "<< /Subtype /Type0 /Encoding /UniGB-UTF16-H /DescendantFonts [6 0 R] >>",
            format!("BT /F 10 Tf 5 20 Td <{text}> Tj ET").as_bytes(),
            &[b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec()],
        )
    };
    assert_eq!(test("D840DC004E2D").text(1).unwrap().trim(), "𠀀中");
    // Un par suplente mal formado es un código sin definir (9.7.6.3).
    assert_eq!(test("D84000414E2D").text(1).unwrap().trim(), "\u{fffd}中");
    assert!(test("D840").text_page(1).is_err());
}

// Todos los mapas de la tabla 116 de ISO 32000-2 que no son Unicode.
#[cfg(feature = "cjk")]
#[test]
fn every_legacy_encoding_reaches_its_characters() {
    let render = |ordering: &str, name: &str, text: &str, extra: &str| {
        page(
            &format!("<< /Subtype /Type0 /Encoding /{name} /DescendantFonts [6 0 R] {extra} >>"),
            format!("BT /F 16 Tf 30 60 Td <{text}> Tj ET").as_bytes(),
            &[format!(
                "<< /Subtype /CIDFontType0 /BaseFont /Sin-Incrustar /DW 1000 /CIDSystemInfo \
                 << /Registry (Adobe) /Ordering ({ordering}) /Supplement 2 >> >>"
            )
            .into_bytes()],
        )
    };
    for (ordering, names, text, expected) in [
        (
            "GB1",
            "GB-EUC GBpc-EUC GBK-EUC GBKp-EUC GBK2K",
            "41D6D0CEC4",
            "A中文",
        ),
        ("GB1", "GBK2K", "8139EE394181408130813020", "㐀A丂\u{fffd} "),
        (
            "CNS1",
            "B5pc HKscs-B5 ETen-B5 ETenms-B5",
            "41A4A4A4E5",
            "A中文",
        ),
        ("CNS1", "CNS-EUC", "41C4E3C5C68EA1C4E3", "A中文中"),
        (
            "Japan1",
            "83pv-RKSJ 90ms-RKSJ 90msp-RKSJ 90pv-RKSJ Add-RKSJ Ext-RKSJ",
            "41928695B6B1",
            "A中文ｱ",
        ),
        ("Japan1", "EUC", "41C3E6CAB88EB1", "A中文ｱ"),
        ("Japan1", "UniJIS-UCS2-HW", "00414E2D6587", "A中文"),
        (
            "Korea1",
            "KSC-EUC KSCms-UHC KSCms-UHC-HW KSCpc-EUC",
            "41C7D1F1E9",
            "A한中",
        ),
    ] {
        for name in names.split(' ') {
            for axis in ["H", "V"] {
                let name = format!("{name}-{axis}");
                if name == "83pv-RKSJ-V" {
                    continue; // No existe.
                }
                let doc = render(ordering, &name, text, "");
                let found = doc.text_page(1).unwrap();
                assert_eq!(found.content.trim_end_matches('\n'), expected, "{name}");
                let [a, b] = [0, 1].map(|i| found.glyphs[i].quad[0]);
                assert_eq!(axis == "V", b[1] > a[1], "{name}");
                let image = doc.renderer().render(1, 320).unwrap();
                assert!(
                    image.enumerate_pixels().any(|(_, _, p)| p.0 == [0; 3]),
                    "{name}"
                );
            }
        }
    }
    for name in ["H", "V"] {
        let doc = render("Japan1", name, "43664A38", "");
        assert_eq!(doc.text(1).unwrap().trim(), "中文");
    }
    // ToUnicode manda sobre la colección, también con códigos de dos bytes.
    let map = stream("", b"1 beginbfchar <D6D0> <005800590059> endbfchar");
    let doc = page(
        "<< /Subtype /Type0 /Encoding /GBK-EUC-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>",
        b"BT /F 16 Tf 30 60 Td <D6D0CEC4> Tj ET",
        &[
            b"<< /Subtype /CIDFontType0 /BaseFont /Sin /CIDSystemInfo \
              << /Registry (Adobe) /Ordering (GB1) /Supplement 2 >> >>"
                .to_vec(),
            map,
        ],
    );
    assert_eq!(doc.text(1).unwrap().trim(), "XYY文");
}

// Un CMap incrustado puede partir de uno predefinido y cambiar parte.
#[cfg(feature = "cjk")]
#[test]
fn embedded_maps_extend_predefined_ones() {
    let render = |dict: &str, program: &str, body: &str| {
        page(
            "<< /Subtype /Type0 /Encoding 7 0 R /DescendantFonts [6 0 R] >>",
            body.as_bytes(),
            &[
                b"<< /Subtype /CIDFontType0 /BaseFont /Sin /DW 1000 /CIDSystemInfo \
                  << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> >>"
                    .to_vec(),
                stream(dict, program.as_bytes()),
                stream(
                    "/UseCMap /90ms-RKSJ-H",
                    b"1 begincidchar <42> 34 endcidchar",
                ),
            ],
        )
    };
    let show = "BT /F 16 Tf 30 60 Td <41429286> Tj ET";
    // El CID 264 es la A de media anchura y el 34 la proporcional.
    let direct = render(
        "/UseCMap /90ms-RKSJ-H",
        "/90ms-RKSJ-H usecmap 1 begincidchar <41> 35 endcidchar",
        show,
    );
    assert_eq!(direct.text(1).unwrap().trim(), "BB中");
    // Por medio de otro mapa incrustado y sin repetir los espacios.
    let nested = render("/UseCMap 8 0 R", "1 begincidchar <41> 35 endcidchar", show);
    assert_eq!(nested.text(1).unwrap().trim(), "BA中");
    // Una cadena circular se rechaza sin agotar la pila.
    let endless = render("/UseCMap 7 0 R", "", show);
    assert!(endless.text(1).is_err());

    // El espacio entre palabras solo cuenta con el código 32 de un byte, y
    // también al escribir en vertical (9.3.3 y 9.4.4).
    let gap = |dict: &str, text: &str| {
        let body = format!("BT /F 10 Tf 7 Tw 30 60 Td <{text}> Tj ET");
        let page = render(dict, "", &body).text_page(1).unwrap();
        let [a, b] = [0, 1].map(|i| page.glyphs[i].quad[0]);
        [(b[0] - a[0]).round(), (b[1] - a[1]).round()]
    };
    assert_eq!(gap("/UseCMap /90ms-RKSJ-H", "2041"), [17., 0.]);
    assert_eq!(gap("/UseCMap /90ms-RKSJ-H", "4120"), [10., 0.]);
    assert_eq!(gap("/UseCMap /UniJIS-UCS2-H", "00200041"), [10., 0.]);
    assert_eq!(gap("/UseCMap /90ms-RKSJ-H /WMode 1", "2041"), [0., 3.]);
}

#[test]
fn rounded_overprints_do_not_duplicate_selections() {
    let doc = page(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"BT /F 8 Tf 1 0 0 1 30 55 Tm (LL11) Tj 1 0 0 1 29.998 55.001 Tm (LL11) Tj
          1 0 0 1 30 40 Tm (LL11) Tj 1 0 0 1 30 30 Tm (LL12) Tj ET",
        &[],
    );
    let literal = doc.text_page(1).unwrap();
    assert_eq!(literal.find("LL11").len(), 3);
    let reading = doc.reading_page(1).unwrap();
    assert_eq!(reading.find("LL11").len(), 2);
    assert_eq!(reading.find("LL12").len(), 1);
    assert_eq!(
        reading.selection(reading.find("LL11")[0].clone()).count(),
        4
    );
}

#[test]
fn overprinted_part_of_a_longer_label_keeps_the_rest() {
    let doc = page(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"BT /F 10 Tf 1 0 0 1 20 50 Tm (ABC) Tj 1 0 0 1 20 50 Tm (ABC123) Tj
          1 0 0 1 20 30 Tm (ABC) Tj 1 0 0 1 20.25 30 Tm (ABC) Tj ET",
        &[],
    );
    let reading = doc.reading_page(1).unwrap();
    assert_eq!(reading.find("ABC").len(), 3);
    assert_eq!(reading.find("ABC123").len(), 1);
}

#[test]
fn overprinted_labels_can_share_the_same_origin() {
    let doc = page(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"BT /F 10 Tf 1 0 0 1 20 50 Tm (SH1) Tj 1 0 0 1 20 50 Tm (SH2) Tj
          1 0 0 1 20 50 Tm (SH1) Tj 1 0 0 1 20 50 Tm (SH2) Tj ET",
        &[],
    );
    let reading = doc.reading_page(1).unwrap();
    assert_eq!(reading.find("SH1").len(), 1);
    assert_eq!(reading.find("SH2").len(), 1);
}

#[cfg(feature = "arabic")]
#[test]
fn missing_arabic_font_joins_letters_preserves_advances_and_tiles() {
    let cmap = stream(
        "",
        b"5 beginbfchar <41> <0645> <42> <0627> <43> <0644> <44> <0633> <45> <064E> endbfchar",
    );
    let make = |body: &str| {
        page(
            "<< /Type /Font /Subtype /TrueType /BaseFont /MissingArabic /FirstChar 65 /LastChar 69 /Widths [500 500 500 500 0] /ToUnicode 6 0 R >>",
            body.as_bytes(),
            std::slice::from_ref(&cmap),
        )
    };
    let doc = make("BT /F 26 Tf 35 36 Td (ABCD) Tj (X) Tj ET");
    let t = doc.text_page(1).unwrap();
    assert_eq!(t.glyphs[4].quad[0][0], 87.);
    assert!(doc.reading_page(1).unwrap().content.contains("سلام"));
    let mut r = doc.renderer();
    let joined = r.render(1, 320).unwrap();
    let split = make("BT /F 26 Tf 35 36 Td (A) Tj (B) Tj (C) Tj (D) Tj (X) Tj ET")
        .renderer()
        .render(1, 320)
        .unwrap();
    assert_ne!(joined.as_raw(), split.as_raw());
    let tile = r.render_region(1, 2., [60, 32, 115, 100]).unwrap();
    assert!(tile.enumerate_pixels().any(|(_, _, p)| p.0 == [0; 3]));
    for (x, y, p) in tile.enumerate_pixels() {
        assert_eq!(p.0, joined[(60 + x, 32 + y)].0);
    }
    let marked = make("BT /F 26 Tf 35 36 Td (ABCED) Tj ET");
    assert!(marked.renderer().render(1, 320).is_ok());
    let hidden = make("BT 3 Tr /F 26 Tf 35 36 Td (ABCD) Tj ET");
    assert!(
        hidden
            .renderer()
            .render(1, 320)
            .unwrap()
            .as_raw()
            .iter()
            .all(|&b| b == 255)
    );
}

#[test]
fn wide_legend_does_not_interleave_columns_of_a_drawing() {
    let mut body = String::from("BT /F 4 Tf 4 72 Td (MMMMMMMMMMMMMMMMMMMMM) Tj ET ");
    for col in 0..6 {
        for row in 0..3 {
            let x = 4 + 24 * col;
            let y = 52 - row * 5;
            body += &format!("BT /F 4 Tf {x} {y} Td ({col}{row}) Tj ET ");
        }
    }
    let doc = page(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        body.as_bytes(),
        &[],
    );
    let reading = doc.reading_page(1).unwrap();
    assert!(
        reading.content.contains("00\n01\n02\n10\n11\n12"),
        "{}",
        reading.content
    );
    assert_eq!(reading.selection(reading.find("10")[0].clone()).count(), 2);
}

#[test]
fn punctuation_does_not_create_columns_on_a_form() {
    let mut ops = String::new();
    for row in 0..10 {
        let y = 72 - 7 * row;
        let colon = 30 + row * 7;
        ops +=
            &format!("BT /F 3 Tf 2 {y} Td (Key{row}) Tj ET BT /F 3 Tf {colon} {y} Td (:) Tj ET ");
    }
    let doc = page(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        ops.as_bytes(),
        &[],
    );
    let reading = doc.reading_page(1).unwrap();
    assert!(
        reading
            .content
            .lines()
            .all(|line| line.starts_with("Key") && line.ends_with(':')),
        "{}",
        reading.content
    );
}

#[test]
fn standard_symbol_fonts_have_native_metrics_and_can_be_rearranged() {
    for (font, data, expected, first) in [
        ("Symbol", "<6162a5>", "αβ∞", 0.631),
        ("ZapfDingbats", "<333448>", "✓✔★", 0.755),
    ] {
        let doc = page(
            &format!("<< /Type /Font /Subtype /Type1 /BaseFont /{font} >>"),
            format!("BT /F 20 Tf 10 30 Td {data} Tj ET").as_bytes(),
            &[],
        );
        let t = doc.text_page(1).unwrap();
        assert_eq!(t.content.trim(), expected);
        let q = &t.glyphs[0].quad;
        assert!((q[1][0] - q[0][0] - first * 20.).abs() < 0.01);
        let im = doc.renderer().render(1, 320).unwrap();
        assert!(im.as_raw().iter().filter(|v| **v < 200).count() > 150);
        #[cfg(feature = "write")]
        {
            let item = &doc.page_objects(1).unwrap()[0];
            let mut editor = doc.edit().unwrap();
            let rev: String = expected.chars().rev().collect();
            editor.replace_text(item, &rev).unwrap();
            assert_eq!(editor.preview().unwrap().text(1).unwrap().trim(), rev);
            assert!(editor.replace_text(item, "other").is_err());
        }
    }
}

#[cfg(feature = "cjk")]
#[test]
fn vertical_columns_follow_visual_order_even_if_the_left_one_was_written_first() {
    let doc = page(
        "<< /Subtype /Type0 /Encoding /UniJIS-UTF16-V /DescendantFonts [6 0 R] >>",
        b"BT /F 14 Tf 40 70 Td <4E2D6587> Tj ET BT /F 14 Tf 75 70 Td <67714EAC> Tj ET",
        &[b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec()],
    );
    let raw = doc.text_page(1).unwrap();
    assert!(raw.content.starts_with("中文"));
    let t = doc.reading_page(1).unwrap();
    assert_eq!(t.content, "東京\n中文\n");
    assert_eq!(raw.glyphs[2].quad, t.glyphs[0].quad);
}

#[test]
fn arabic_search_tolerates_kashida_and_marks_without_losing_source_offsets() {
    let t = TextPage {
        content: "Test سَـلَام end".into(),
        glyphs: vec![],
    };
    let index = t
        .search_index(SearchOptions {
            ignore_accents: true,
            ..Default::default()
        })
        .unwrap();
    let hits = index.find("سلام").unwrap();
    assert_eq!(&t.content[hits[0].clone()], "سَـلَام");
    assert_eq!(&t.content[index.find("end").unwrap()[0].clone()], "end");
}

#[cfg(feature = "cjk")]
#[test]
fn horizontal_header_and_interleaved_vertical_labels_keep_source_quads() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 110] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /V 5 0 R /H 7 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"BT /V 14 Tf 40 70 Td <4E2D6587> Tj ET BT /H 10 Tf 12 95 Td (Plan) Tj ET BT /V 14 Tf 75 70 Td <67714EAC> Tj ET"),
        b"<< /Subtype /Type0 /Encoding /UniJIS-UTF16-V /DescendantFonts [6 0 R] >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec(),
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ])).unwrap();
    let raw = doc.text_page(1).unwrap();
    let t = doc.reading_page(1).unwrap();
    assert_eq!(t.content, "Plan\n東京\n中文\n");
    for (g, i) in t.glyphs.iter().zip([2, 3, 4, 5, 6, 7, 0, 1]) {
        assert_eq!(g.quad, raw.glyphs[i].quad);
        assert_eq!(
            &t.content[g.range.clone()],
            &raw.content[raw.glyphs[i].range.clone()]
        );
    }
}
#[test]
fn small_drawing_separates_rotated_dimensions_from_horizontal_labels() {
    let doc = page(
        "<< /Subtype /Type1 /BaseFont /Helvetica >>",
        b"BT /F 8 Tf 1 0 0 1 10 40 Tm (BASE) Tj 0 1 -1 0 120 40 Tm (SIDE) Tj ET",
        &[],
    );
    let t = doc.reading_page(1).unwrap();
    assert_eq!(t.content.lines().count(), 2);
    assert!(t.content.lines().any(|s| s == "BASE"));
    assert!(t.content.lines().any(|s| s == "SIDE"));
}

#[cfg(feature = "cjk")]
#[test]
fn shared_replacements_survive_mixed_vertical_and_horizontal_sorting() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 140] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /V 5 0 R /H 7 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"BT /H 9 Tf 10 12 Td (End) Tj ET BT /V 14 Tf 40 95 Td /Span << /ActualText (China) >> BDC <4E2D6587> Tj EMC ET BT /H 10 Tf 12 123 Td /Span << /ActualText (Title) >> BDC (AB) Tj EMC ET BT /V 14 Tf 75 95 Td <67714EAC> Tj ET"),
        b"<< /Subtype /Type0 /Encoding /UniJIS-UTF16-V /DescendantFonts [6 0 R] >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec(),
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ])).unwrap();
    let t = doc.reading_page(1).unwrap();
    assert_eq!(t.content, "Title\n東京\nChina\nEnd\n");
    for word in ["China", "Title"] {
        assert_eq!(t.selection(t.find(word)[0].clone()).count(), 2);
    }
}
#[test]
fn asymmetric_staggered_columns_between_spanning_headings() {
    let mut body = String::from("BT /F 5 Tf 4 73 Td (MMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMM) Tj ET ");
    for i in 0..3 {
        body += &format!(
            "BT /F 5 Tf 4 {} Td (L{i}MMMMMMM) Tj ET BT /F 5 Tf 51 {} Td (R{i}MMMMMMMMMMMMMMMMMMMMM) Tj ET ",
            64 - i * 10,
            59 - i * 10
        );
    }
    let d = page(
        "<< /Subtype /Type1 /BaseFont /Helvetica >>",
        body.as_bytes(),
        &[],
    );
    let s = d.reading_page(1).unwrap().content;
    assert!(s.find("L2").unwrap() < s.find("R0").unwrap(), "{s}");
}

#[cfg(feature = "cjk")]
#[test]
fn horizontal_divider_splits_interleaved_vertical_columns() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 240] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /V 5 0 R /H 7 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"BT /V 14 Tf 40 77 Td <67714EAC> Tj ET BT /V 14 Tf 40 195 Td <4E2D6587> Tj ET BT /H 10 Tf 12 135 Td (Second) Tj ET BT /V 14 Tf 75 195 Td <67714EAC> Tj ET BT /V 14 Tf 75 77 Td <4E2D6587> Tj ET BT /H 10 Tf 12 222 Td (First) Tj ET"),
        b"<< /Subtype /Type0 /Encoding /UniJIS-UTF16-V /DescendantFonts [6 0 R] >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec(),
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ])).unwrap();
    let raw = doc.text_page(1).unwrap();
    let t = doc.reading_page(1).unwrap();
    assert_eq!(t.content, "First\n東京\n中文\nSecond\n中文\n東京\n");
    assert_eq!(raw.glyphs.len(), t.glyphs.len());
    for g in &t.glyphs {
        assert!(raw.glyphs.iter().any(
            |r| r.quad == g.quad && raw.content[r.range.clone()] == t.content[g.range.clone()]
        ));
    }
}
