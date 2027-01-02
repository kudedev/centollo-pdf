//! Texto: fuentes, codificaciones, métricas, selección y etiquetas.
use super::*;

#[test]
#[cfg(feature = "fonts")]
fn text_and_baseline_shift() {
    let doc = Document::from_bytes(
        include_bytes!("../../vendor/tests/pdfs/custom/text_with_rise.pdf").to_vec(),
    )
    .unwrap();
    assert_eq!(doc.text(1).unwrap().trim(), "NormalElevadoBajo");
    let page = doc.renderer().render(1, 792).unwrap();
    assert!(
        page.enumerate_pixels()
            .any(|(x, y, p)| x > 72 && y > 50 && y < 80 && p.0[0] < 180)
    );
}

#[cfg(feature = "fonts")]
#[test]
fn simple_text_document_from_consumer() {
    let doc = Document::from_bytes(
        include_bytes!("../../vendor/tests/pdfs/custom/text_with_rise.pdf").to_vec(),
    )
    .unwrap();
    let img = doc.renderer().render(1, 256).unwrap();
    assert_eq!(img.dimensions(), (198, 256));
    assert!(img.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    assert!(!doc.text(1).unwrap().trim().is_empty())
}
#[cfg(feature = "fonts")]
#[test]
fn cid_mapping_actual_text_and_selection() {
    let doc=resources("/Font << /F 5 0 R >>",b"BT /F 4 Tf 1 2 Td <0001> Tj /Span << /ActualText <FEFF00F1> >> BDC <0002> Tj EMC ET",&[
 b"<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
 b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /W [1 [500 700]] >>".to_vec(),
 stream("",b"1 beginbfrange <0001> <0002> <0041> endbfrange")]);
    let t = doc.text_page(1).unwrap();
    assert_eq!(t.content, "Añ\n");
    let query = t.find("ñ");
    assert_eq!(query[0], 1..3);
    let hit = t.selection(query[0].clone()).next().unwrap();
    assert_eq!(hit.quad[0][0], 3.);
    assert_eq!(doc.renderer().render(1, 16).unwrap().width(), 16);
}
#[test]
#[cfg(feature = "fonts")]
fn rotated_clipping_text_collects_multiple_runs_and_strokes() {
    let r = "/Font << /F 5 0 R >>";
    let font = [b"<</Type/Font /Subtype/Type1 /BaseFont/Helvetica>>".to_vec()];
    let doc=resources(r,b"BT /F 4 Tf 7 Tr 0 1 -1 0 5 1 Tm (M) Tj 0 1 -1 0 13 1 Tm [(M) 10] TJ ET 1 0 0 rg 0 0 16 8 re f",&font);
    let im = doc.renderer().render(1, 160).unwrap();
    assert_eq!(im[(0, 0)].0, [255; 3]);
    for x in [0..80, 80..160] {
        assert!(
            im.enumerate_pixels()
                .any(|(i, _, v)| x.contains(&i) && v.0 == [255, 0, 0])
        );
    }
    let doc = resources(r, b"0 0 1 RG 0.1 w BT /F 6 Tf 1 Tr 1 1 Td (M) Tj ET", &font);
    let im = doc.renderer().render(1, 160).unwrap();
    assert!(
        im.enumerate_pixels()
            .any(|(_, _, p)| p.0[2] == 255 && p.0[0] < 100)
    );
}
#[test]
#[cfg(feature = "fonts")]
fn differences_and_tounicode_use_separate_maps() {
    let doc=resources("/Font << /F 5 0 R >>",b"BT /F 6 Tf 1 1 Td (AB) Tj ET",&[
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding<</BaseEncoding/WinAnsiEncoding/Differences[65 /ntilde /C]>>/ToUnicode 6 0 R>>".to_vec(),
        stream("",b"1 beginbfchar <42> <0058> endbfchar")
    ]);
    let reference = resources(
        "/Font << /F 5 0 R >>",
        b"BT /F 6 Tf 1 1 Td <F143> Tj ET",
        &[b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_vec()],
    );
    assert_eq!(doc.text(1).unwrap(), "ñX\n");
    assert_eq!(
        doc.renderer().render(1, 320).unwrap(),
        reference.renderer().render(1, 320).unwrap()
    );
}
#[test]
#[cfg(feature = "fonts")]
fn type3_colored_and_stencil_glyphs_keep_state_across_tiles() {
    let doc=resources("/Font<</F 5 0 R>>",
      b"q 0 0 11 8 re W n 1 0 0 rg BT /F 8 Tf 1 0 Td [(A) -125 (B)] TJ ET Q",
      &[b"<</Type/Font/Subtype/Type3/FontBBox[0 0 500 1000]/FontMatrix[.001 0 0 .001 0 0]/FirstChar 65/LastChar 66/Widths[1000 500]/Encoding<</Differences[65/A/B]>>/CharProcs<</A 6 0 R/B 7 0 R>>/Resources<</XObject<</Box 8 0 R>>>>/ToUnicode 9 0 R>>".to_vec(),
      stream("",b"1000 0 d0 0 0 1 rg /Box Do"),
      stream("",b"500 0 0 0 500 1000 d1 0 0 500 1000 re f"),
      stream("/Subtype/Form/BBox[0 0 500 1000]",b"0 0 500 1000 re f"),
      stream("",b"1 beginbfchar <41> <00D1> endbfchar")]);
    let text = doc.text_page(1).unwrap();
    assert_eq!(text.content, "ÑB\n");
    assert_eq!(text.glyphs[1].quad[0][0], 10.);
    let mut r = doc.renderer();
    let img = r.render(1, 16).unwrap();
    assert_eq!(img[(2, 3)].0, [0, 0, 255]);
    assert_eq!(img[(6, 3)].0, [255; 3]);
    assert_eq!(img[(10, 3)].0, [255, 0, 0]);
    assert_eq!(img[(11, 3)].0, [255; 3]);
    let tile = r.render_region(1, 2., [19, 1, 6, 5]).unwrap();
    assert_eq!(tile[(1, 0)].0, [255, 0, 0]);
    assert_eq!(tile[(4, 0)].0, [255; 3]);
}
#[test]
fn type3_adjacent_colors_cover_the_glyph_across_tiles() {
    let doc = resources(
        "/Font << /F 5 0 R >>",
        b"BT /F 8 Tf (A) Tj ET",
        &[
            b"<</Type/Font/Subtype/Type3/FontBBox[0 0 8 8]/FontMatrix[.125 0 0 .125 0 0]/FirstChar 65/LastChar 65/Widths[8]/Encoding<</Differences[65/A]>>/CharProcs<</A 6 0 R>>>>".to_vec(),
            stream("", b"8 0 d0
                q 0 0 4.25 8 re W n 1 0 0 rg 1 1 m 7 1 l 6 7 l 2 7 l h f Q
                q 4.25 0 4 8 re W n 0 0 1 rg 1 1 m 7 1 l 6 7 l 2 7 l h f Q"),
        ],
    );
    let mut renderer = doc.renderer();
    let page = renderer.render(1, 16).unwrap();
    let tile = renderer.render_region(1, 1., [3, 2, 3, 3]).unwrap();
    for (x, expected) in [[255, 0, 0], [64, 0, 191], [0, 0, 255]]
        .into_iter()
        .enumerate()
    {
        assert_eq!(page[(3 + x as u32, 3)].0, expected);
        assert_eq!(tile[(x as u32, 1)].0, expected);
    }
}

#[test]
#[cfg(feature = "fonts")]
fn identity_v_uses_vertical_origins_and_tj_displacements() {
    let doc=resources("/Font << /F 5 0 R >>",b"BT /F 2 Tf 8 8 Td [<0001> 250 <0002>] TJ <00030004> Tj ET",&[
        b"<< /Subtype /Type0 /Encoding /Identity-V /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /DW 500 /DW2 [750 -750] /W2 [1 [-1000 500 800] 2 3 -500 250 800] >>".to_vec(),
        stream("",b"1 beginbfrange <0001> <0004> <0041> endbfrange")]);
    let t = doc.text_page(1).unwrap();
    assert_eq!(t.content, "ABCD\n");
    assert_eq!(doc.reading_page(1).unwrap().content, t.content);
    for (g, (x, y)) in t
        .glyphs
        .iter()
        .zip([(7., 0.), (7.5, 2.5), (7.5, 3.5), (7.5, 4.4)])
    {
        let [a, b] = g.quad[3];
        assert!((a - x).abs() < 1e-6 && (b - y).abs() < 1e-6, "{a},{b}");
    }
    let mut r = doc.renderer();
    let page = r.render(1, 320).unwrap();
    let tile = r.render_region(1, 20., [130, 0, 50, 160]).unwrap();
    assert!(tile.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    for (x, y, p) in tile.enumerate_pixels() {
        assert_eq!(*p, page[(x + 130, y)]);
    }
}
#[test]
#[cfg(feature = "fonts")]
fn unmapped_control_in_unembedded_font_is_replaced() {
    let doc = resources(
        "/Font <</F 5 0 R>>",
        b"BT /F 5 Tf 1 1 Td (A\\003B) Tj ET",
        &[b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_vec()],
    );
    assert_eq!(doc.text(1).unwrap(), "A�B\n");
    doc.renderer().render(1, 32).unwrap();
}

#[test]
#[cfg(feature = "fonts")]
fn state_fonts_do_not_share_a_resource_name() {
    let fonts = ["A", "B"].map(|letter| {
        format!("<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding<</BaseEncoding/WinAnsiEncoding/Differences[65 /{letter}]>>>>").into_bytes()
    });
    let draw = |ops: &str| {
        let doc = resources(
            "/Font <</F 5 0 R /M 6 0 R>> /ExtGState <</X <</Font [5 0 R 5]>> /Y <</Font [6 0 R 5]>>>>",
            format!("BT 1 1 Td {ops} ET").as_bytes(),
            &fonts,
        );
        (doc.renderer().render(1, 128).unwrap(), doc.text(1).unwrap())
    };
    let reference = draw("/F 5 Tf (A) Tj /M 5 Tf (A) Tj /F 5 Tf (A) Tj");
    assert_eq!(reference.1, "ABA\n");
    for ops in [
        "/X gs (A) Tj /Y gs (A) Tj /X gs (A) Tj",
        "/F 5 Tf (A) Tj /Y gs (A) Tj /F 5 Tf (A) Tj",
        "/X gs (A) Tj /Y gs (A) Tj /F 5 Tf (A) Tj",
    ] {
        let (image, text) = draw(ops);
        assert_eq!(text, reference.1, "{ops}");
        assert!(image == reference.0, "{ops}");
    }
}

#[test]
#[cfg(feature = "fonts")]
fn state_dictionaries_select_the_font_and_control_text_knockout() {
    let font = b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec();
    let page = |state: &str, body: &str| {
        let res = format!("/Font << /F 5 0 R >> /ExtGState << /G << {state} >> >>");
        resources(&res, body.as_bytes(), std::slice::from_ref(&font))
    };
    let draw = |state: &str, body: &str| {
        let doc = page(state, body);
        (doc.renderer().render(1, 64).unwrap(), doc.text(1).unwrap())
    };
    let expected = draw("", "BT /F 7 Tf 1 1 Td (Ag) Tj ET");
    assert_eq!(expected.1, "Ag\n");
    assert_eq!(
        draw("/Font [5 0 R 7]", "/G gs BT 1 1 Td (Ag) Tj ET"),
        expected
    );
    // Dos letras en el mismo sitio y a media opacidad.
    let twice = "BT /F 9 Tf -6.003 Tc 2 1 Td (HH) Tj ET";
    let once = draw("/ca 0.5", "/G gs BT /F 9 Tf 2 1 Td (H) Tj ET").0;
    let darkest = |image: &centollo_pdf::native::RgbImage| *image.as_raw().iter().min().unwrap();
    assert!(darkest(&once).abs_diff(127) <= 1);
    for state in ["/ca 0.5", "/ca 0.5 /TK true"] {
        let joined = draw(state, &format!("/G gs {twice}")).0;
        assert!(darkest(&joined).abs_diff(127) <= 1, "{state}");
    }
    let separate = draw("/ca 0.5 /TK false", &format!("/G gs {twice}")).0;
    assert!(darkest(&separate).abs_diff(63) <= 1);
    // Un cambio dentro de BT y ET no tiene efecto.
    let late = draw("/ca 0.5 /TK false", &twice.replace("(HH)", "/G gs (HH)")).0;
    assert!(darkest(&late).abs_diff(127) <= 1);
}

#[cfg(feature = "fonts")]
#[test]
fn logical_arabic_and_cjk_actual_text_keep_selection_ranges() {
    let d=resources("/Font << /F 5 0 R >>",b"BT /F 4 Tf 1 2 Td /Span << /ActualText <FEFF063306440627064500204E2D6587> >> BDC (A) Tj EMC ET",&[
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()
    ]);
    let text = d.reading_page(1).unwrap();
    assert_eq!(text.content.trim(), "سلام 中文");
    for word in ["سلام", "中文"] {
        let found = text.find(word);
        assert_eq!(found.len(), 1);
        assert_eq!(&text.content[found[0].clone()], word);
        assert!(text.selection(found[0].clone()).next().is_some());
    }
}

#[cfg(feature = "fonts")]
#[test]
fn tiny_labels_match_the_full_interpreter_when_the_style_changes() {
    let run = |id: &str| {
        let mut content = String::from("BT 70 Tz .12 Tc .13 Tw ET 0.1 0.4 0.2 rg ");
        for i in 0..300 {
            let code = if i == 200 { "Z" } else { "1 2" };
            content.push_str(&format!("BT /{id} .001 Tf {} 2 Td ({code}) Tj ET ", i % 14));
        }
        content.push_str(&format!(
            "BT /{id} .001 Tf 0 2200 -2200 0 7 3 Tm (1 2) Tj ET BT /{id} 2 Tf 2 3 Td (1 2) Tj ET "
        ));
        let doc = Document::from_bytes_with(
            pdf(&[
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 16 8]>>".to_vec(),
                b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 4 0 R>>>>/Contents 5 0 R>>"
                    .to_vec(),
                b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
                stream("", content.as_bytes()),
            ]),
            Options {
                cache_bytes: 0,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 121).unwrap();
        assert!(image.as_raw().iter().any(|&v| v != 255));
        (image, r.stats().operations)
    };
    assert_eq!(run("F"), run("#46"));
}

#[cfg(feature = "fonts")]
#[test]
fn label_runs_keep_text_state_and_escaped_content() {
    let source = |name: &str| {
        let mut text = format!("BT /{name} 2 Tf 2 0 Td (A) Tj ET\n");
        for _ in 0..3400 {
            text.push_str(&format!("BT /{name} 0.02 Tf 2 1 Td (ax) Tj ET BT/{name} 1 Tf .02 0 0 .02 0 1 Tm [(ab)]TJ ET\n"));
        }
        text.push_str(
            "BT /F 1 Tf 3 1 Td (a\\(b\\)) Tj ET BT /G 2 Tf 5 0 Td [(y)] TJ ET BT (z) Tj ET ",
        );
        let (a, b) = text.as_bytes().split_at(240_003);
        pdf(&[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 16 8]>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 4 0 R/G 5 0 R>>>>/Contents [6 0 R 7 0 R]>>".to_vec(),
            b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
            b"<</Type/Font/Subtype/Type1/BaseFont/Courier>>".to_vec(),
            stream("",a),stream("",b),
        ])
    };
    let render = |name, threads, operations| {
        let doc = Document::from_bytes_with(
            source(name),
            Options {
                threads,
                operations,
                cache_bytes: 0,
                ..Default::default()
            },
        )?;
        let mut r = doc.renderer();
        Ok::<_, Error>((r.render(1, 60)?, r.stats().operations))
    };
    // Los nombres con escape usan siempre el intérprete general.
    let ordinary = render("#46", 1, 100_000).unwrap();
    assert_eq!(ordinary, render("F", 8, 100_000).unwrap());
    assert_eq!(ordinary, render("F", 1, 100_000).unwrap());
    assert!(matches!(render("F", 8, 4500), Err(Error::Limit(_))));
}

#[test]
#[cfg(feature = "fonts")]
fn consecutive_pages_reuse_font_objects_not_resource_names() {
    // En la segunda página cambia la fuente llamada F. La fuente incrustada
    // de la primera página reaparece como G, con otro tamaño y otro color.
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 80 40]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R/C 10 0 R>>>>/Contents 5 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</G 7 0 R/F 13 0 R/C 10 0 R>>>>/Contents 6 0 R>>".to_vec(),
        stream("", b"BT /F 6 Tf 5 10 Td (Ada) Tj /C 8 Tf <0001> Tj ET"),
        stream("", b"1 0 0 rg BT /F 10 Tf 3 19 Td (Ada) Tj /G 9 Tf (Ada) Tj /C 12 Tf <00010002> Tj ET"),
        b"<</Type/Font/Subtype/Type1/BaseFont/Example/Encoding/WinAnsiEncoding/FontDescriptor 8 0 R>>".to_vec(),
        b"<</Type/FontDescriptor/FontName/Example/FontFile3 9 0 R>>".to_vec(),
        stream("/Subtype /Type1C", include_bytes!("../../assets/chromserif/ChromSerif.cff")),
        b"<</Subtype/Type0/Encoding/Identity-H/DescendantFonts[11 0 R]/ToUnicode 12 0 R>>".to_vec(),
        b"<</Subtype/CIDFontType2/BaseFont/Helvetica/W[1 [500 700]]>>".to_vec(),
        stream("", b"1 beginbfrange <0001> <0002> <0041> endbfrange"),
        b"<</Type/Font/Subtype/Type1/BaseFont/Courier>>".to_vec(),
    ]);
    let renderer = |cache_bytes| {
        Document::from_bytes_with(
            bytes.clone(),
            Options {
                cache_bytes,
                ..Default::default()
            },
        )
        .unwrap()
        .renderer()
    };
    let mut warm = renderer(Options::default().cache_bytes);
    let mut cold = renderer(0);
    let mut small = renderer(16 << 10);
    // Courier se conserva aunque no aparezca en la página intermedia.
    for (n, side, hits) in [(1, 320, 0), (2, 240, 2), (1, 8, 4), (2, 320, 7)] {
        let expected = cold.render(n, side).unwrap();
        assert!(warm.render(n, side).unwrap() == expected);
        assert_eq!(warm.stats().font_hits, hits);
        assert!(small.render(n, side).unwrap() == expected);
        assert!(
            small.cached_list_bytes() + small.cached_pixel_bytes() + small.cached_image_bytes()
                <= 16 << 10
        );
    }
    assert_eq!(cold.stats().font_hits, 0);
    assert_eq!(small.stats().font_hits, 0);
    assert_eq!(warm.stats().font_hits, 7);
    warm.trim_cache(0);
    assert_eq!(warm.cached_list_bytes(), 0);
    assert!(warm.render(1, 241).unwrap() == cold.render(1, 241).unwrap());
    assert_eq!(warm.stats().font_hits, 7);
    warm.clear();
    assert_eq!(warm.cached_list_bytes(), 0);
    warm.render(2, 242).unwrap();
    assert_eq!(warm.stats().font_hits, 7);
}

#[test]
#[cfg(feature = "fonts")]
fn direct_fonts_do_not_share_state_across_pages() {
    let page = |name: &str| {
        format!("<</Type/Page/Parent 2 0 R/Resources<</Font<</F <</Subtype/Type1/BaseFont/{name}>>>>>>/Contents 5 0 R>>").into_bytes()
    };
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 80 40]>>".to_vec(),
        page("Helvetica"),
        page("Courier"),
        stream("", b"BT /F 12 Tf 3 15 Td (WWii) Tj ET"),
    ]);
    let mut reader = Document::from_bytes(bytes.clone()).unwrap().renderer();
    let first = reader.render(1, 320).unwrap();
    let second = reader.render(2, 320).unwrap();
    assert!(first != second);
    assert!(
        second
            == Document::from_bytes(bytes)
                .unwrap()
                .renderer()
                .render(2, 320)
                .unwrap()
    );
    assert_eq!(reader.stats().font_hits, 0);
}

#[test]
#[cfg(feature = "fonts")]
fn shared_glyphs_keep_their_own_matrix_and_font_between_pages() {
    let page = |id| format!("<< /Type /Page /Parent 2 0 R /Contents {id} 0 R >>").into_bytes();
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 8] /Resources << /Font << /F 7 0 R /G 8 0 R >> >> >>".to_vec(),
        page(5), page(6),
        stream("", b"BT /F 3 Tf 1 4 Td (Ada) Tj ET"),
        stream("", b"BT /F 5 Tf 1 1 Td (Ada) Tj /G 2 Tf (Ada) Tj ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_vec(),
    ])).unwrap();
    let mut render = doc.renderer();
    render.render(1, 64).unwrap();
    let reused = render.render(2, 257).unwrap();
    assert!(render.cached_list_bytes() > 0);
    render.trim_cache(0);
    assert_eq!(render.cached_list_bytes(), 0);
    assert_eq!(reused, render.render(2, 257).unwrap());
}

#[test]
#[cfg(feature = "fonts")]
fn winansi_unassigned_zero_uses_space_metrics_only_without_explicit_widths() {
    let paint = |encoding: &str, metrics: &str, hex: &str| {
        let res = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding {encoding} {metrics} >> >>"
        );
        let body = format!("BT /F 4 Tf 1 2 Td <{hex}> Tj ET");
        resources(&res, body.as_bytes(), &[])
            .renderer()
            .render(1, 200)
            .unwrap()
    };
    let win = "/WinAnsiEncoding";
    let expected = paint(win, "", "20412042");
    assert_eq!(paint(win, "", "00410042"), expected);
    assert_ne!(
        paint(win, "/FirstChar 0 /LastChar 0 /Widths [700]", "00410042"),
        expected
    );
    let diff = "<< /BaseEncoding /WinAnsiEncoding /Differences [0 /A] >>";
    assert_eq!(paint(diff, "", "0042"), paint(win, "", "4142"));
}

#[test]
#[cfg(feature = "fonts")]
fn direct_font_resources_match_indirect_references() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
    let text = b"BT /My 5 Tf 1 2 Td (PDF) Tj ET";
    let direct = resources(&format!("/Font << /My {font} >>"), text, &[]);
    let indirect = resources("/Font << /My 5 0 R >>", text, &[font.as_bytes().to_vec()]);
    assert_eq!(direct.text(1).unwrap().trim(), "PDF");
    let out = direct.renderer().render(1, 64).unwrap();
    assert!(out.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    assert_eq!(out, indirect.renderer().render(1, 64).unwrap());
}

#[test]
#[cfg(feature = "fonts")]
fn shared_truetype_program_keeps_each_encoding_and_width() {
    let bytes = include_bytes!("../../assets/liberation/LiberationSans-Regular.ttf");
    let draw = |second: u8| {
        let font = |file, width, encoding| {
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans
                /FontDescriptor << /Type /FontDescriptor /FontFile2 {file} 0 R >>
                /FirstChar 65 /LastChar 65 /Widths [{width}] /Encoding {encoding} >>"
            )
            .into_bytes()
        };
        let doc = resources(
            "/Font << /A 5 0 R /B 6 0 R >>",
            b"BT /A 4 Tf 0 2 Td (AA) Tj /B 4 Tf 8 0 Td (AA) Tj ET",
            &[
                font(7, 620, "/WinAnsiEncoding"),
                font(
                    second,
                    950,
                    "<< /BaseEncoding /WinAnsiEncoding /Differences [65 /W] >>",
                ),
                stream("", bytes),
                stream("", bytes),
            ],
        );
        let out = doc.renderer().render(1, 128).unwrap();
        let half = |offset: u32| {
            out.enumerate_pixels()
                .filter(|(x, _, p)| *x / 64 == offset && p.0 != [255; 3])
                .map(|(x, y, _)| (x % 64, y))
                .collect::<Vec<_>>()
        };
        assert!(!half(0).is_empty() && !half(1).is_empty());
        assert_ne!(half(0), half(1));
        out
    };
    assert_eq!(draw(7), draw(8));
}

#[test]
#[cfg(feature = "fonts")]
fn substitution_respects_family_subset_tags_and_styles() {
    let paint = |name: &str| {
        let res = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >> >>"
        );
        let doc = resources(&res, b"BT /F 5 Tf 0 2 Td (WiFi) Tj ET", &[]);
        assert_eq!(doc.text(1).unwrap().trim(), "WiFi");
        doc.renderer().render(1, 96).unwrap()
    };
    let sans = paint("Helvetica");
    let serif = paint("Times-Roman");
    let mono = paint("Courier");
    assert!(sans != serif && serif != mono && mono != sans);
    assert!(paint("ABCXYZ+ArialMT") == sans);
    assert!(paint("ABCXYZ+TimesNewRomanPSMT") == serif);
    #[cfg(feature = "font-styles")]
    {
        for family in ["Helvetica", "Courier", "Times"] {
            let faces = ["Regular", "Bold", "Italic", "BoldItalic"]
                .map(|style| paint(&format!("{family}-{style}")));
            for (i, face) in faces.iter().enumerate() {
                assert!(!faces[..i].contains(face));
            }
        }
        assert!(paint("Helvetica-BoldOblique") == paint("Arial-BoldItalicMT"));
    }
    #[cfg(not(feature = "font-styles"))]
    assert!(paint("Helvetica-BoldOblique") == sans);
}

#[test]
#[cfg(feature = "fonts")]
fn inline_fonts_with_reused_local_names_stay_distinct() {
    let font = |family: &str| format!("<< /Type /Font /Subtype /Type1 /BaseFont /{family} >>");
    let res = format!(
        "/Font << /F {} >> /XObject << /X 5 0 R >>",
        font("Times-Roman")
    );
    let form = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Resources << /Font << /F {} >> >>",
        font("Courier")
    );
    let nested = resources(
        &res,
        b"BT /F 4 Tf 0 2 Td (Wi) Tj ET /X Do BT /F 3 Tf 4 5 Td (Wi) Tj ET",
        &[stream(&form, b"BT /F 4 Tf 8 2 Td (Wi) Tj ET")],
    );
    let flat = resources(
        &format!(
            "/Font << /A {} /B {} >>",
            font("Times-Roman"),
            font("Courier")
        ),
        b"BT /A 4 Tf 0 2 Td (Wi) Tj ET BT /B 4 Tf 8 2 Td (Wi) Tj ET BT /A 3 Tf 4 5 Td (Wi) Tj ET",
        &[],
    );
    assert_eq!(nested.text(1).unwrap(), flat.text(1).unwrap());
    assert!(nested.renderer().render(1, 96).unwrap() == flat.renderer().render(1, 96).unwrap());
}

#[test]
#[cfg(feature = "fonts")]
fn mac_roman_glyphs_follow_encoding_differences_and_to_unicode() {
    let paint = |encoding: &str, hex: &str, map: &str, text: &str| {
        let res = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding {encoding} {map} >> >>"
        );
        let body = format!("BT /F 5 Tf 1 2 Td <{hex}> Tj ET");
        let doc = resources(
            &res,
            body.as_bytes(),
            &[stream("", b"1 beginbfchar <80> <0058> endbfchar")],
        );
        assert_eq!(doc.text(1).unwrap().trim(), text);
        doc.renderer().render(1, 96).unwrap()
    };
    let expected = paint("/WinAnsiEncoding", "C4E9", "", "Äé");
    assert!(paint("/MacRomanEncoding", "808E", "", "Äé") == expected);
    assert!(paint("/MacRomanEncoding", "808E", "/ToUnicode 5 0 R", "Xé") == expected);
    assert!(
        paint(
            "<< /BaseEncoding /MacRomanEncoding /Differences [128 /A] >>",
            "808E",
            "",
            "Aé"
        ) == paint("/WinAnsiEncoding", "41E9", "", "Aé")
    );
}

#[test]
#[cfg(all(feature = "fonts", feature = "font-styles"))]
fn standard_helvetica_uses_thousandths_of_an_em_for_advances() {
    // Helvetica-Bold A=722 y B=722. La anchura explícita siempre prevalece.
    for (width, expected) in [("", 14.44), ("/FirstChar 65 /Widths [750 755]", 15.05)] {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 32 32] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"BT /F 10 Tf 0 12 Td (AB) Tj ET"),
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold {width} >>").into_bytes(),
        ])).unwrap();
        let data = doc.text_page(1).unwrap();
        assert!((data.glyphs[1].quad[1][0] - expected).abs() < 1e-6);
    }
}

#[test]
#[cfg(feature = "fonts")]
fn sequential_text_reader_keeps_font_ids_and_graphics_state_local() {
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 160 80]/Count 3/Kids[3 0 R 4 0 R 5 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 6 0 R>>>>/Contents 8 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R>>>>/Contents 8 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R>>>>/Contents 9 0 R>>".to_vec(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Courier>>".to_vec(),
        stream("", b"BT /F 10 Tf 2 12 Td (WWii) Tj ET"),
        stream("", b"BT /F 6 Tf 30 23 Td (xy) Tj ET"),
    ]))
    .unwrap();
    let mut reader = doc.text_reader();
    for n in [1, 2, 3, 1, 1, 3] {
        let (size, text) = reader.page(n).unwrap();
        let other = doc.text_page(n).unwrap();
        assert_eq!(text.content, other.content);
        assert_eq!(size, doc.page_size(n).unwrap());
        assert_eq!(text.glyphs.len(), other.glyphs.len());
        for (a, b) in text.glyphs.iter().zip(other.glyphs) {
            assert_eq!(a.quad, b.quad)
        }
    }
}

#[cfg(feature = "fonts")]
#[test]
fn pattern_is_clipped_to_glyphs_and_text_advance_is_preserved() {
    let doc = resources(
        "/Font << /F 5 0 R >> /Pattern << /P 6 0 R >>",
        b"/Pattern cs /P scn BT /F 8 Tf 0 1 Td (H) Tj (H) Tj ET 0 0 1 rg 15 0 1 8 re f",
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_vec(),
            stream(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2 /Resources << >>",
                b"1 0 0 rg 0 0 2 2 re f",
            ),
        ],
    );
    let image = doc.renderer().render(1, 64).unwrap();
    for lo in [0, 24] {
        assert!((lo..lo + 22).any(|x| (4..28).any(|y| image[(x, y)].0 == [255, 0, 0])));
    }
    assert_eq!(image[(62, 16)].0, [0, 0, 255]);
    assert_eq!(image[(56, 16)].0, [255; 3]);
    assert_eq!(doc.text_page(1).unwrap().content, "HH\n");
}

#[test]
fn mixed_cmap_preserves_leading_zeroes_in_unicode_keys() {
    // Mismo valor numérico, cuatro códigos válidos y cuatro CID distintos.
    let encoding = stream(
        "",
        b"4 begincodespacerange
        <01> <FF> <0001> <00FF> <000001> <0000FF> <00000001> <000000FF>
        endcodespacerange 4 begincidchar <01> 1 <0001> 2 <000001> 3 <00000001> 4 endcidchar",
    );
    for entries in [
        "2 beginbfchar <01> <0041> <0001> <0042> endbfchar",
        "2 beginbfchar <0001> <0042> <01> <0041> endbfchar",
    ] {
        let doc = resources("/Font << /F 5 0 R >>", b"BT /F 4 Tf 0 2 Td <01000100000100000001> Tj ET", &[
            b"<< /Subtype /Type0 /Encoding 8 0 R /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
            b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /DW 500 >>".to_vec(),
            stream("/UseCMap 9 0 R",entries.as_bytes()),
            encoding.clone(),
            stream("",b"2 beginbfrange <000001> <000002> <0043> <00000001> <00000002> [<0044> <0045>] endbfrange"),
        ]);
        assert_eq!(doc.text(1).unwrap(), "ABCD\n");
        assert_eq!(doc.reading_page(1).unwrap().content, "ABCD\n");
    }
}

#[cfg(feature = "fonts")]
#[test]
fn mixed_custom_cmap_respects_boundaries_and_rejects_truncation() {
    let make = |body: &[u8]| {
        resources("/Font << /F 5 0 R >>",body,&[
        b"<< /Subtype /Type0 /Encoding 8 0 R /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /W [1 [500 700]] >>".to_vec(),
        stream("",b"2 beginbfchar <41> <0041> <8142> <0042> endbfchar"),
        stream("",b"2 begincodespacerange <00> <7F> <8000> <FFFF> endcodespacerange 2 begincidchar <41> 1 <8142> 2 endcidchar")
    ])
    };
    let page = make(b"BT /F 4 Tf 0 2 Td <41814241> Tj ET")
        .text_page(1)
        .unwrap();
    assert_eq!(page.content, "ABA\n");
    assert_eq!(page.glyphs.len(), 3);
    assert!(make(b"BT /F 4 Tf <4181> Tj ET").text_page(1).is_err());
}

#[cfg(feature = "fonts")]
#[test]
fn base_times_roman_keeps_the_metrics_of_the_embedded_equivalent() {
    let resource = "/XObject << >> /Font << /F 5 0 R >>";
    let content = b"BT /F 6 Tf 1 1 Td (Rise) Tj ET";
    let fallback = resources(
        resource,
        content,
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        ],
    );
    let embedded=resources(resource,content,&[
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Example /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /Example /FontFile3 7 0 R >>".to_vec(),
        stream("/Subtype /Type1C",include_bytes!("../../assets/chromserif/ChromSerif.cff"))]);
    let expected = embedded.renderer().render(1, 256).unwrap();
    assert!(expected.enumerate_pixels().any(|(_, _, p)| p.0 == [0; 3]));
    assert_eq!(fallback.renderer().render(1, 256).unwrap(), expected);
}

#[test]
fn type1_flex_retains_the_accent_origin() {
    // Letra mínima con la misma marca dibujada con dos curvas o con flex.
    // El segmento recto que sigue a las curvas sigue en el espacio del acento.
    fn face(flex: bool) -> Vec<u8> {
        let mut private =
            b"0000dup /Private 8 dict dup begin /lenIV -1 def /Subrs 3 array\n".to_vec();
        let mut entry = |name: &str, data: &[u8], end: &str| {
            private.extend(format!("{name} {} RD ", data.len()).bytes());
            private.extend(data);
            private.extend(format!(" {end}\n").bytes());
        };
        entry(
            "dup 0",
            &[142, 139, 12, 16, 12, 17, 12, 17, 12, 33, 11],
            "NP",
        );
        entry("dup 1", &[139, 140, 12, 16, 11], "NP");
        entry("dup 2", &[139, 141, 12, 16, 11], "NP");
        entry(
            "ND /CharStrings 4 dict dup begin /.notdef",
            &[139, 239, 13, 14],
            "ND",
        );
        entry(
            "/A",
            &[139, 239, 13, 139, 139, 21, 239, 139, 5, 39, 239, 5, 9, 14],
            "ND",
        );
        // asb = 0, desplazamiento = (200, 400), base = A, acento = acute.
        entry(
            "/Aacute",
            &[139, 239, 13, 139, 247, 92, 248, 36, 204, 247, 86, 12, 6],
            "ND",
        );
        let mut accent = vec![139, 239, 13, 149, 149, 21];
        let vectors = [(10, 40), (20, 10), (20, 0), (20, 0), (20, -10), (10, -40)];
        if flex {
            accent.extend([140, 10]);
            for (dx, dy) in [(50, 0), (-40, 40)]
                .into_iter()
                .chain(vectors[1..].iter().copied())
            {
                accent.extend([(139 + dx) as u8, (139 + dy) as u8, 21, 141, 10]);
            }
            accent.extend([189, 247, 2, 149, 139, 10]);
        } else {
            for cubic in vectors.chunks_exact(3) {
                for (dx, dy) in cubic {
                    accent.extend([(139 + dx) as u8, (139 + dy) as u8]);
                }
                accent.push(8);
            }
        }
        accent.extend([139, 119, 5, 39, 139, 5, 9, 14]);
        entry("/acute", &accent, "ND");
        private.extend(b"end end readonly put noaccess put mark currentfile closefile\n");
        let header = b"%!PS-AdobeFont-1.0: Test 1.0\n/FontName /Test def /FontType 1 def /FontMatrix [0.001 0 0 0.001 0 0] def /Encoding StandardEncoding def\ncurrentfile eexec\n";
        let mut data = header.to_vec();
        // Codificación eexec del diccionario privado de la fuente de prueba.
        let mut r = 55665u16;
        for b in &private {
            let byte = *b ^ (r >> 8) as u8;
            data.push(byte);
            r = r
                .wrapping_add(u16::from(byte))
                .wrapping_mul(52845)
                .wrapping_add(22719);
        }
        stream(
            &format!(
                "/Length1 {} /Length2 {} /Length3 0",
                header.len(),
                private.len()
            ),
            &data,
        )
    }
    let render = |flex| {
        let doc = resources("/Font << /F 5 0 R >>", b"BT /F 12 Tf 1 1 Td (A) Tj ET", &[
            b"<</Type/Font/Subtype/Type1/BaseFont/Test/Encoding<</Differences [65 /Aacute]>>/FontDescriptor 6 0 R>>".to_vec(),
            b"<</Type/FontDescriptor/FontName/Test/FontFile 7 0 R>>".to_vec(), face(flex)
        ]);
        doc.renderer().render(1, 512).unwrap()
    };
    let expected = render(false);
    assert!(
        expected
            .enumerate_pixels()
            .any(|(x, y, p)| x > 100 && y < 80 && p.0 == [0; 3])
    );
    assert!(render(true) == expected);
}
