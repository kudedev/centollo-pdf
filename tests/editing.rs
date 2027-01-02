#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::{
    Document, Error,
    write::{Image, ObjectKind, SaveMode, Style},
};
use support::{pdf, stream};
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];
const MODES: [SaveMode; 2] = [SaveMode::Incremental, SaveMode::Full];

fn shared() -> Document {
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 120] /Resources 5 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents [7 0 R 8 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents [7 0 R 8 0 R] >>".to_vec(),
        b"<< /XObject << /Mark 6 0 R /Alias 6 0 R >> >>".to_vec(),
        stream("/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 1 /Height 1 /BitsPerComponent 8",&RED),
        stream("",b"% /Mark Do Q\nq 40 0 0 20 10 90 cm /M#61rk"),
        stream("",b"Do Q q 40 0 0 20 90 90 cm /Alias Do Q\n0 0 0 rg 165 10 20 20 re f\n")
    ])).unwrap()
}
fn solid(rgb: [u8; 3]) -> Image {
    Image::rgb(1, 1, rgb.to_vec()).unwrap()
}

#[test]
fn selects_invocations_across_streams_and_moves_only_one() {
    let source = shared();
    let items = source.page_objects(1).unwrap();
    assert_eq!(items.len(), 2);
    assert!(matches!(
        items[0].kind(),
        ObjectKind::Image {
            width: 1,
            height: 1
        }
    ));
    assert!(items[0].shares_image_with(&items[1]));
    assert!(items[0].shares_image_with(&source.page_objects(2).unwrap()[0]));
    assert_eq!(items[0].bounds(), [10., 10., 50., 30.]);
    assert!(items[0].contains([20., 15.]) && !items[0].contains([155., 10.]));
    let mut edit = source.edit().unwrap();
    edit.transform_image(&items[0], [10., 55.], [2., 1.], 90.)
        .unwrap();
    edit.replace_image(&items[0], solid(BLUE)).unwrap();
    for mode in MODES {
        let copy = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        let image = copy.renderer().render(1, 200).unwrap();
        assert_eq!(image[(20, 20)].0, WHITE);
        assert_eq!(image[(40, 45)].0, BLUE);
        assert_eq!(image[(40, 105)].0, BLUE);
        assert_eq!(image[(100, 20)].0, RED);
        assert_eq!(image[(170, 95)].0, [0; 3]);
        assert!(
            copy.renderer().render(2, 200).unwrap() == source.renderer().render(2, 200).unwrap()
        );
        let target = copy.page_objects(1).unwrap();
        assert_eq!(target.len(), 2);
        for (x, y) in target[0].bounds().iter().zip([30., 35., 50., 115.]) {
            assert!((x - y).abs() < 0.00001);
        }
        assert!(!target[0].shares_image_with(&target[1]));
        assert!(edit.remove_object(&target[1]).is_err());
    }
}

#[test]
fn shared_replacement_and_local_override_have_independent_history() {
    let doc = shared();
    let objects = doc.page_objects(1).unwrap();
    let mut edit = doc.edit().unwrap();
    edit.replace_image_everywhere(
        &objects[1],
        Image::rgba(1, 1, vec![0, 255, 0, 128]).unwrap(),
    )
    .unwrap();
    edit.replace_image(&objects[0], solid(BLUE)).unwrap();
    edit.remove_object(&objects[1]).unwrap();
    assert!(edit.remove_object(&objects[1]).is_err());
    assert!(edit.replace_image(&objects[1], solid(WHITE)).is_err());
    for mode in MODES {
        let saved = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        assert_eq!(saved.page_objects(1).unwrap().len(), 1);
        let mut r = saved.renderer();
        let first = r.render(1, 200).unwrap();
        assert_eq!(first[(20, 20)].0, BLUE);
        assert_eq!(first[(100, 20)].0, WHITE);
        let other = r.render(2, 200).unwrap();
        for x in [20, 100] {
            assert_eq!(other[(x, 20)].0, [127, 255, 127]);
        }
    }
    assert!(edit.undo() && edit.undo() && edit.undo());
    assert!(
        edit.preview().unwrap().renderer().render(1, 200).unwrap()
            == doc.renderer().render(1, 200).unwrap()
    );
    assert!(edit.redo());
    assert_eq!(
        edit.preview().unwrap().renderer().render(1, 200).unwrap()[(20, 20)].0,
        [127, 255, 127]
    );
}

#[test]
fn native_crop_moves_with_image_on_rotated_page_and_keeps_stacking() {
    let mut a = Document::blank(80., 160.).unwrap().edit().unwrap();
    a.rotate_page(1, 90).unwrap();
    let doc = a.preview().unwrap();
    let mut a = doc.edit().unwrap();
    let image = Image::rgb(2, 1, [BLUE, RED].concat())
        .unwrap()
        .cropped([1, 0, 1, 1])
        .unwrap();
    a.image(1, [10., 10., 20., 20.], image, 0.).unwrap();
    a.image(1, [88., 12., 16., 16.], solid(BLUE), 0.).unwrap();
    let base = a.preview().unwrap();
    let obj = base.page_objects(1).unwrap();
    assert_eq!(obj.len(), 2);
    let mut edit = base.edit().unwrap();
    edit.transform_image(&obj[0], [40., 0.], [1., 1.], 0.)
        .unwrap();
    edit.transform_image(&obj[0], [30., 0.], [1., 1.], 0.)
        .unwrap();
    edit.image(1, [125., 10., 10., 10.], solid(RED), 0.)
        .unwrap();
    let copy = edit.preview().unwrap();
    let image = copy.renderer().render(1, 160).unwrap();
    assert_eq!(image[(15, 15)].0, WHITE);
    assert_eq!(image[(70, 15)].0, WHITE);
    assert_eq!(image[(82, 15)].0, RED);
    assert_eq!(image[(94, 15)].0, BLUE);
    assert_eq!(image[(130, 15)].0, RED);
    assert_eq!(
        copy.page_objects(1).unwrap()[0].bounds(),
        [80., 10., 100., 30.]
    );
}

#[test]
fn annotation_indices_do_not_shift_on_delete_or_add() {
    let mut edit = Document::blank(100., 180.).unwrap().edit().unwrap();
    edit.rotate_page(1, 270).unwrap();
    let mut first = edit.preview().unwrap().edit().unwrap();
    first
        .note(1, [10., 10., 15., 12.], "Vieja", Style::default())
        .unwrap();
    first
        .highlight(1, [10., 45., 25., 10.], Style::default())
        .unwrap();
    first
        .ink(1, &[[5., 70.], [25., 70.]], 4., Style::default())
        .unwrap();
    let base = first.preview().unwrap();
    let mut e = base.edit().unwrap();
    e.remove_annotation(1, 1).unwrap();
    assert!(e.set_note(1, 1, "otra").is_err());
    e.set_note(1, 0, "Cambio (1) 文").unwrap();
    e.move_annotation(1, 0, [30., 10.]).unwrap();
    e.move_annotation(1, 2, [70., 0.]).unwrap();
    e.highlight(1, [140., 5., 20., 9.], Style::default())
        .unwrap();
    for mode in MODES {
        let saved = Document::from_bytes(e.to_bytes(mode).unwrap()).unwrap();
        let notes = saved.annotations(1).unwrap();
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[0].contents.as_deref(), Some("Cambio (1) 文"));
        assert_eq!(notes[0].bounds, [40., 20., 55., 32.]);
        assert_eq!(notes[1].kind, "Ink");
        let image = saved.renderer().render(1, 180).unwrap();
        assert_eq!(image[(15, 50)].0, WHITE);
        assert_eq!(image[(15, 70)].0, WHITE);
        assert_eq!(image[(85, 70)].0, [255, 190, 0]);
        assert_eq!(image[(145, 10)].0, [255, 190, 0]);
    }
    assert_eq!(
        base.annotations(1).unwrap()[0].contents.as_deref(),
        Some("Vieja")
    );
}

#[test]
fn locked_widgets_and_linked_annotations_stay_intact() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R 6 0 R 7 0 R] >>".to_vec(),
        b"<< /Subtype /Text /Rect [1 1 4 4] >>".to_vec(),
        b"<< /Subtype /Text /Rect [5 5 8 8] /IRT 4 0 R >>".to_vec(),
        b"<< /Subtype /Text /Rect [9 9 12 12] /F 128 >>".to_vec(),
        b"<< /Subtype /Widget /Rect [1 1 4 4] /FT /Btn >>".to_vec(),
    ]))
    .unwrap();
    let mut e = doc.edit().unwrap();
    for index in 0..4 {
        assert!(matches!(
            e.remove_annotation(1, index),
            Err(Error::Unsupported(_))
        ));
        assert!(e.move_annotation(1, index, [1., 1.]).is_err());
    }
    assert!(!e.undo());
}

#[cfg(feature = "fonts")]
#[test]
fn simple_text_preserves_paint_font_and_next_block() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"1 0 0 rg BT /F 16 Tf 10 65 Td (Texto /Im Do) Tj ET\n0 0 1 rg BT /F 12 Tf 12 14 Td [(O) 30 (tro)] TJ ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec()
    ])).unwrap();
    let items = doc.page_objects(1).unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        matches!(items[0].kind(),ObjectKind::Text{font,value,size} if font=="Helvetica-Bold" && value=="Texto /Im Do" && *size==16.)
    );
    assert!(items[0].contains([20., 30.]));
    let mut edit = doc.edit().unwrap();
    assert!(edit.replace_text(&items[0], "文").is_err());
    assert!(edit.replace_image(&items[0], solid(BLUE)).is_err());
    edit.replace_text(&items[0], "José (1) €").unwrap();
    for mode in MODES {
        let copy = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        let text = copy.text(1).unwrap();
        assert!(
            text.contains("José (1) €") && text.contains("Otro") && !text.contains("Texto"),
            "{text}"
        );
        let a = doc.renderer().render(1, 200).unwrap();
        let b = copy.renderer().render(1, 200).unwrap();
        assert!((10..150).any(|x| (12..40).any(|y| b[(x, y)].0 == RED)));
        for y in 53..100 {
            for x in 0..200 {
                assert_eq!(a[(x, y)].0, b[(x, y)].0);
            }
        }
    }
    edit.remove_object(&items[1]).unwrap();
    assert!(!edit.preview().unwrap().text(1).unwrap().contains("Otro"));
}

#[test]
fn clipping_scope_inline_data_and_off_page_objects() {
    // Los datos binarios incluyen un EI aparente y operadores del contenido.
    let mut ops = b"q 0 0 16 8 re W n q 4 0 0 4 1 1 cm BI /W 4 /H 1 /BPC 8 /CS /RGB ID\n".to_vec();
    ops.extend_from_slice(b" EI /Im Do Q");
    ops.extend_from_slice(b"\nEI Q Q q 2 0 0 2 21 5 cm /Im Do Q");
    let doc = Document::from_bytes(support::scene(&[&ops], false)).unwrap();
    let items = doc.page_objects(1).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].bounds(), [1., 3., 5., 7.]);
    let mut edit = doc.edit().unwrap();
    assert!(
        edit.replace_image_everywhere(&items[0], solid(RED))
            .is_err()
    );
    edit.replace_image(&items[0], solid(RED)).unwrap();
    edit.transform_image(&items[0], [6., 0.], [1., 1.], 0.)
        .unwrap();
    let saved = edit.preview().unwrap();
    assert_eq!(
        saved.page_objects(1).unwrap()[0].bounds(),
        [7., 3., 11., 7.]
    );
    let result = saved.renderer().render(1, 160).unwrap();
    assert_eq!(result[(90, 50)].0, RED);
    assert_eq!(result[(30, 50)].0, WHITE);
}

#[cfg(feature = "fonts")]
#[test]
fn to_unicode_reuses_known_codes_and_rejects_unrepresentable_changes() {
    for wide in [false, true] {
        let (desc, body, cmap) = if wide {
            (
                "<< /Type /Font /Subtype /Type0 /BaseFont /Helvetica /Encoding /Identity-H /DescendantFonts [7 0 R] /ToUnicode 6 0 R >>",
                "<00410042>",
                "2 beginbfchar <0041> <0041> <0042> <0042> endbfchar",
            )
        } else {
            (
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>",
                "<4142>",
                "2 beginbfchar <41> <0041> <42> <0042> endbfchar",
            )
        };
        let doc=Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("",format!("BT /F 12 Tf 12 60 Td {body} Tj 0 -18 Td {body} Tj {body} Tj ET").as_bytes()),
            desc.as_bytes().to_vec(),stream("",cmap.as_bytes()),
            b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Helvetica /DW 600 >>".to_vec()
        ])).unwrap();
        let objects = doc.page_objects(1).unwrap();
        // La segunda línea depende del avance de la cadena anterior.
        assert_eq!(objects.len(), 1);
        let mut edit = doc.edit().unwrap();
        assert!(edit.replace_text(&objects[0], "ABC").is_err());
        edit.replace_text(&objects[0], "BA").unwrap();
        let copy = edit.preview().unwrap();
        assert!(copy.text(1).unwrap().starts_with("BAABAB"));
    }
}

#[test]
fn a_repeated_stream_has_distinct_invocations_and_obeys_limits() {
    use centollo_pdf::native::Options;
    let data = support::scene(
        &[
            b"q 2 0 0 2 0 0 cm /Im Do Q\n",
            b"q 2 0 0 2 8 0 cm /Im Do Q\n",
        ],
        true,
    );
    for options in [
        Options {
            operations: 1,
            ..Default::default()
        },
        Options {
            decoded_bytes: 5,
            ..Default::default()
        },
    ] {
        let doc = Document::from_bytes_with(data.clone(), options).unwrap();
        assert!(matches!(doc.page_objects(1), Err(Error::Limit(_))));
    }
    let doc = Document::from_bytes(data).unwrap();
    let items = doc.page_objects(1).unwrap();
    assert_eq!(items.len(), 2);
    let mut edit = doc.edit().unwrap();
    assert!(
        edit.transform_image(&items[0], [0., 0.], [0., 1.], 0.)
            .is_err()
    );
    assert!(
        edit.transform_image(&items[0], [0., 0.], [1., 1.], f64::NAN)
            .is_err()
    );
    edit.remove_object(&items[0]).unwrap();
    let result = edit.preview().unwrap();
    assert_eq!(
        result.page_objects(1).unwrap()[0].bounds(),
        items[1].bounds()
    );
}

#[cfg(feature = "flate")]
#[test]
fn compressed_content_and_independent_changes_across_streams() {
    let data = support::encoded_scene(
        &[b"q 3 0 0 3 1 1 cm /Im", b"Do Q q 2 0 0 2 9 2 cm /Im Do Q"],
        true,
        true,
    );
    let doc = Document::from_bytes(data).unwrap();
    let items = doc.page_objects(1).unwrap();
    let mut edit = doc.edit().unwrap();
    edit.remove_object(&items[1]).unwrap();
    edit.replace_image(&items[0], solid(RED)).unwrap();
    for mode in MODES {
        let saved = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        let image = saved.renderer().render(1, 160).unwrap();
        assert_eq!(image[(20, 50)].0, RED);
        assert_eq!(image[(95, 50)].0, WHITE);
    }
}

#[test]
fn cancel_during_selection_does_not_change_the_document() {
    let doc = shared();
    let calls = std::cell::Cell::new(0);
    let result = doc.page_objects_with_cancel(1, || {
        calls.set(calls.get() + 1);
        calls.get() == 3
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(doc.page_objects(1).unwrap().len(), 2);
}

#[cfg(feature = "fonts")]
#[test]
fn reflow_uses_an_existing_font_and_restores_the_original_for_following_lines() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R /New#20Face 6 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"BT /F 16 Tf 10 80 Td (Before) Tj 1 0 0 1 10 40 Tm (After) Tj 0 -18 Td (End) Tj ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>".to_vec()
    ])).unwrap();
    let items = doc.page_objects(1).unwrap();
    let mut edit = doc.edit().unwrap();
    for (i, s, font) in [
        (0, "x", "Missing"),
        (0, "東京", "New Face"),
        (1, "a\nb", "New Face"),
    ] {
        assert!(
            edit.replace_text_block(&items[i], s, font.as_bytes(), 10., 13.)
                .is_err()
        );
    }
    assert!(!edit.undo());
    edit.replace_text_block(&items[0], "Línea (1)\nDos", b"New Face", 10., 13.)
        .unwrap();
    let preview = edit.preview().unwrap();
    let changed = preview.page_objects(1).unwrap();
    assert_eq!(changed.len(), 4);
    for (i, s) in ["Línea (1)", "Dos", "After", "End"].into_iter().enumerate() {
        let ObjectKind::Text { font, size, value } = changed[i].kind() else {
            panic!()
        };
        assert_eq!(value, s);
        assert_eq!(
            (font.as_str(), *size),
            if i < 2 {
                ("Courier", 10.)
            } else {
                ("Helvetica", 16.)
            }
        );
    }
    assert_eq!(changed[2].corners(), items[1].corners());
    assert_eq!(changed[3].corners(), items[2].corners());
    assert!(edit.undo());
    assert_eq!(
        edit.preview().unwrap().text(1).unwrap(),
        doc.text(1).unwrap()
    );
}

#[cfg(all(feature = "arabic", feature = "cjk"))]
#[test]
fn shaped_replacement_preserves_logical_text_metrics_and_next_position() {
    let source = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 320 160] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream(
            "",
            b"BT /F 14 Tf 70 Tz 10 130 Td (Old) Tj 0 -115 Td (Next) Tj ET",
        ),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ]))
    .unwrap();
    let items = source.page_objects(1).unwrap();
    let mut edit = source.edit().unwrap();
    for (s, w) in [
        ("bad", f64::NAN),
        ("界", 0.1),
        ("\u{10ffff}", 32.),
        ("a\tb", 42.),
        ("A\u{a0}B", 15.),
    ] {
        assert!(edit.reflow_text(&items[0], s, 14., w, 18.).is_err());
    }
    assert!(!edit.undo());
    let s = "السَّلام 123\n東京中文漢字日本語東京中文漢字\nTest";
    let lines = edit.reflow_text(&items[0], s, 14., 120., 20.).unwrap();
    assert_eq!(lines, 4);
    let next = source.text_page(1).unwrap().glyphs.last().unwrap().quad;
    for mode in MODES {
        let data = edit.to_bytes(mode).unwrap();
        let doc = Document::from_bytes(data).unwrap();
        let t = doc.text_page(1).unwrap();
        assert_eq!(t.content.replace('\n', ""), s.replace('\n', "") + "Next");
        assert_eq!(t.glyphs.last().unwrap().quad, next);
        let reading = doc.reading_page(1).unwrap();
        assert!(reading.content.contains("السَّلام"), "{}", reading.content);
        assert!(t.glyphs[0].quad[0][0] > t.glyphs[1].quad[0][0]);
        let im = doc.renderer().render(1, 320).unwrap();
        for top in [15, 35, 55, 75] {
            assert!(
                im.enumerate_pixels()
                    .any(|(x, y, p)| x > 10 && y >= top && y < top + 16 && p.0[0] < 180)
            );
        }
    }
    assert!(edit.undo());
    assert_eq!(
        edit.preview().unwrap().text(1).unwrap(),
        source.text(1).unwrap()
    );
    assert!(edit.redo());
}

#[cfg(all(feature = "arabic", feature = "cjk"))]
#[test]
fn vertical_reflow_keeps_columns_selectable_from_right_to_left() {
    let source = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 160 160] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", b"BT /F 14 Tf 130 145 Td (Original) Tj ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ]))
    .unwrap();
    let obj = &source.page_objects(1).unwrap()[0];
    let mut edit = source.edit().unwrap();
    assert!(
        edit.reflow_vertical_text(obj, "東京ع", 16., 60., 24.)
            .is_err()
    );
    let mut punctuation = source.edit().unwrap();
    punctuation
        .reflow_vertical_text(obj, "東京日本。", 16., 64., 24.)
        .unwrap();
    let wrapped = Document::from_bytes(punctuation.to_bytes(SaveMode::Full).unwrap()).unwrap();
    assert_eq!(
        wrapped
            .page_objects(1)
            .unwrap()
            .iter()
            .filter_map(|obj| match obj.kind() {
                centollo_pdf::write::ObjectKind::Text { value, .. } => Some(value.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        ["東京日", "本。"]
    );
    let text = "東京日本語\n漢字";
    let n = edit.reflow_vertical_text(obj, text, 16., 58., 24.).unwrap();
    assert_eq!(n, 3);
    for mode in MODES {
        let data = edit.to_bytes(mode).unwrap();
        assert!(data.windows(10).any(|s| s == b"Identity-V"));
        assert!(data.len() < 100_000, "{}", data.len());
        let doc = Document::from_bytes(data).unwrap();
        let t = doc.text_page(1).unwrap();
        assert_eq!(t.content.replace('\n', ""), "東京日本語漢字");
        for pair in t.glyphs[..3].windows(2) {
            assert!((pair[1].quad[0][1] - pair[0].quad[0][1] - 16.).abs() < 0.01);
        }
        assert!(t.glyphs[0].quad[0][0] > t.glyphs[5].quad[0][0] + 40.);
        let items = doc.page_objects(1).unwrap();
        assert_eq!(items.len(), 3);
        assert!(items[0].vertical_text());
        let mut edit = doc.edit().unwrap();
        edit.reflow_vertical_text(&items[0], "漢1", 16., 58., 24.)
            .unwrap();
        let revised = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        assert_eq!(revised.text(1).unwrap().replace('\n', ""), "漢1本語漢字");
        let ordered = doc.reading_page(1).unwrap();
        assert_eq!(
            ordered.content.split_whitespace().collect::<String>(),
            "東京日本語漢字"
        );
        let page = doc.renderer().render(1, 160).unwrap();
        for x in [130, 106, 82] {
            assert!(
                page.enumerate_pixels()
                    .any(|(i, j, p)| i.abs_diff(x) < 10 && j < 50 && p.0[0] < 150)
            );
        }
    }
}

#[cfg(feature = "cjk")]
#[test]
fn named_cmap_uses_original_codes_and_orientation_for_replacement() {
    for family in ["UniGB", "UniCNS", "UniJIS", "UniKS"] {
        for charset in ["UTF16", "UCS2"] {
            for suffix in ["H", "V"] {
                let d=Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 160 110] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /V 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("",b"BT /V 12 Tf 60 80 Td <67714EAC> Tj ET"),
            format!("<< /BaseFont /SimSun /Subtype /Type0 /Encoding /{family}-{charset}-{suffix} /DescendantFonts [6 0 R] >>").into_bytes(),
            b"<< /Subtype /CIDFontType2 /BaseFont /SimSun /DW 1000 >>".to_vec(),
        ])).unwrap();
                let objects = d.page_objects(1).unwrap();
                let obj = &objects[0];
                assert_eq!(obj.vertical_text(), suffix == "V");
                let mut edit = d.edit().unwrap();
                assert!(edit.replace_text(obj, "漢").is_err());
                edit.replace_text(obj, "京東").unwrap();
                for mode in MODES {
                    let copy = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
                    assert_eq!(copy.text(1).unwrap().trim(), "京東");
                    assert_eq!(
                        copy.page_objects(1).unwrap()[0].vertical_text(),
                        suffix == "V"
                    );
                }
            }
        }
    }
}

#[cfg(all(feature = "arabic", feature = "cjk"))]
#[test]
fn rotated_recomposition_restores_the_original_baseline() {
    let source = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", b"BT /F 10 Tf 100 100 Td (Old) Tj 0 -80 Td (Next) Tj ET"),
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ]))
    .unwrap();
    let obj = &source.page_objects(1).unwrap()[0];
    let last = source.text_page(1).unwrap().glyphs.last().unwrap().quad;
    let mut e = source.edit().unwrap();
    assert!(
        e.reflow_text_rotated(obj, "ABC", 14., 120., 20., f64::NAN)
            .is_err()
    );
    e.reflow_text_rotated(obj, "A東京", 14., 120., 20., 90.)
        .unwrap();
    let p = e.preview().unwrap().text_page(1).unwrap();
    assert!(p.glyphs[0].quad[0][1] > p.glyphs[1].quad[0][1]);
    assert_eq!(last, p.glyphs.last().unwrap().quad);
    let mut e = source.edit().unwrap();
    assert_eq!(
        e.reflow_text_rotated(obj, "مَرْحَبًا ١٢٣\r\n東京", 11., 140., 18., -30.)
            .unwrap(),
        2
    );
    let copy = e.preview().unwrap();
    assert_eq!(last, copy.text_page(1).unwrap().glyphs.last().unwrap().quad);
    assert!(
        e.reflow_text(obj, "123456789012345", 11., 25., 16.)
            .unwrap()
            > 1
    );
}

#[test]
fn graphic_edits_preserve_sibling_invocations_clips_and_following_state() {
    use centollo_pdf::write::GraphicKind;
    let input=pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 120] /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"q 1 0 0 1 10 0 cm /F Do Q q 1 0 0 1 90 0 cm /F Do Q 0 0 1 rg 20 30 m 40 30 l 40 50 l 20 50 l h f 110 30 20 20 re f q 0 0 10 10 re W n 0 0 100 100 re f /F Do Q /Artifact BMC 160 30 20 20 re f EMC 0 1 0 rg 60 60 m 70 60 80 70 90 80 c S"),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Matrix [2 0 0 1 0 90] /Resources << >>",b"1 0 0 rg 0 0 20 20 re f")
    ]);
    let doc = Document::from_bytes(input.clone()).unwrap();
    assert!(matches!(
        doc.page_graphics_with_cancel(1, || true),
        Err(Error::Cancelled)
    ));
    let g = doc.page_graphics(1).unwrap();
    assert_eq!(g.len(), 5);
    assert_eq!(g[0].kind(), &GraphicKind::Form);
    assert_eq!(g[0].bounds(), [10., 10., 50., 30.]);
    assert_eq!(g[2].kind(), &GraphicKind::Path);
    assert_eq!(g[2].bounds(), [20., 70., 40., 90.]);
    let mut edit = doc.edit().unwrap();
    let other = Document::from_bytes(input)
        .unwrap()
        .page_graphics(1)
        .unwrap();
    assert!(edit.remove_object(&other[0]).is_err());
    edit.transform_graphic(&g[0], [40., 20.], [1., 1.], 90.)
        .unwrap();
    edit.transform_graphic(&g[2], [30., 0.], [1., 1.], 0.)
        .unwrap();
    edit.remove_object(&g[3]).unwrap();
    assert!(edit.transform_graphic(&g[3], [0.; 2], [1.; 2], 0.).is_err());
    assert!(edit.undo() && edit.redo());
    for mode in MODES {
        let copy = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        let im = copy.renderer().render(1, 200).unwrap();
        for (x, y, color) in [
            (20, 20, WHITE),
            (70, 55, RED),
            (105, 20, RED),
            (25, 80, WHITE),
            (55, 80, BLUE),
            (115, 80, WHITE),
            (165, 80, BLUE),
            (5, 115, BLUE),
        ] {
            assert_eq!(im[(x, y)].0, color, "({x},{y})");
        }
        assert_eq!(copy.page_graphics(1).unwrap().len(), 4);
    }
}

#[cfg(feature = "fonts")]
#[test]
fn embedded_encoding_keeps_source_codes_separate_from_cids() {
    for wide in [false, true] {
        for vertical in [false, true] {
            let (lo, hi, a, b, c) = if wide {
                ("0000", "FFFF", "1234", "1235", "1236")
            } else {
                ("00", "FF", "20", "21", "22")
            };
            let mode = usize::from(vertical);
            let d = Document::from_bytes(pdf(&[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 300 300] >>".to_vec(),
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
                stream("", format!("BT /F 20 Tf 100 180 Td <{a}{b}{c}> Tj ET").as_bytes()),
                b"<< /Subtype /Type0 /BaseFont /Helvetica /Encoding 7 0 R /DescendantFonts [6 0 R] /ToUnicode 8 0 R >>".to_vec(),
                b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /DW 1000 /W [70 [600 700] 80 [800]] >>".to_vec(),
                stream("/Type /CMap",format!("begincmap /WMode {mode} def 1 begincodespacerange <{lo}> <{hi}> endcodespacerange 1 begincidrange <{a}> <{b}> 70 endcidrange 1 begincidchar <{c}> 80 endcidchar endcmap").as_bytes()),
                stream("",format!("1 beginbfrange <{a}> <{c}> <0041> endbfrange").as_bytes()),
            ])).unwrap();
            assert_eq!(d.text(1).unwrap().trim(), "ABC");
            let before = d.renderer().render(1, 300).unwrap();
            let obj = &d.page_objects(1).unwrap()[0];
            assert_eq!(obj.vertical_text(), vertical);
            if !vertical {
                let mut font = d.page_font(1, b"F").unwrap();
                assert_eq!(
                    font.metrics(u16::from_str_radix(a, 16).unwrap()).unwrap(),
                    ("A".into(), 0.6)
                );
            }
            let mut editor = d.edit().unwrap();
            assert!(editor.replace_text(obj, "Z").is_err());
            editor.replace_text(obj, "CBA").unwrap();
            for mode in MODES {
                let copy = Document::from_bytes(editor.to_bytes(mode).unwrap()).unwrap();
                assert_eq!(copy.text(1).unwrap().trim(), "CBA");
                assert_eq!(copy.page_objects(1).unwrap()[0].vertical_text(), vertical);
                assert!(before != copy.renderer().render(1, 300).unwrap());
            }
        }
    }
}

#[cfg(feature = "fonts")]
fn mixed_selection() -> Document {
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> /XObject << /Im 6 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("", b"1 0 0 rg 10 5 30 20 re f BT /F 14 Tf 50 110 Td (Before) Tj ET q 30 0 0 30 75 55 cm /Im Do Q"),
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        stream("/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 1 /Height 1 /BitsPerComponent 8", &[0,255,0]),
    ])).unwrap()
}

#[cfg(feature = "fonts")]
#[test]
fn single_scan_returns_the_same_visible_selections() {
    let d = mixed_selection();
    assert!(matches!(
        d.page_selections_with_cancel(1, || true),
        Err(Error::Cancelled)
    ));
    let (content, graphics) = d.page_selections(1).unwrap();
    assert_eq!((content.len(), graphics.len()), (2, 1));
    let separate = d.page_objects(1).unwrap();
    assert_eq!(separate.len(), content.len());
    for (a, b) in separate.iter().zip(content.iter()) {
        assert_eq!(a.kind(), b.kind());
        assert_eq!(a.corners(), b.corners());
    }
    assert_eq!(
        graphics[0].corners(),
        d.page_graphics(1).unwrap()[0].corners()
    );
}

#[cfg(all(feature = "fonts", feature = "passwords"))]
#[test]
fn protected_selection_edits_are_authorized_and_revision_bound() {
    let owner = "owner-testing";
    let reader = "reader-testing";
    let source = mixed_selection();
    let input = source.protected_copy(owner, reader, true, false).unwrap();
    let user = Document::from_bytes_with_password(input.clone(), reader).unwrap();
    assert!(matches!(
        user.page_selections(1),
        Err(Error::CopyRestricted)
    ));
    let doc = Document::from_bytes_with_password(input.clone(), owner).unwrap();
    let (content, graphics) = doc.page_selections(1).unwrap();
    let mut edit = doc.edit_protected().unwrap();
    assert!(
        edit.remove_object(&source.page_objects(1).unwrap()[0])
            .is_err()
    );
    edit.replace_text(&content[0], "Revised").unwrap();
    edit.replace_image(&content[1], solid(BLUE)).unwrap();
    edit.transform_image(&content[1], [10., 0.], [1., 1.], 0.)
        .unwrap();
    edit.transform_graphic(&graphics[0], [5., 0.], [1., 1.], 0.)
        .unwrap();
    edit.remove_object(&graphics[0]).unwrap();
    assert!(edit.undo());
    assert!(edit.to_bytes(reader).is_err());
    let saved = edit.to_bytes(owner).unwrap();
    assert!(saved.starts_with(&input));
    assert!(!saved.windows(7).any(|s| s == b"Revised"));
    let copy = Document::from_bytes_with_password(saved.clone(), reader).unwrap();
    assert_eq!(copy.access(), user.access());
    assert!(copy.page_objects(1).is_err() && copy.page_graphics(1).is_err());
    let verified = Document::from_bytes_with_password(saved, owner).unwrap();
    assert_eq!(verified.text(1).unwrap().trim(), "Revised");
    let (after, g) = verified.page_selections(1).unwrap();
    assert_eq!(g[0].bounds()[0], graphics[0].bounds()[0] + 5.);
    assert_eq!(after[1].bounds()[0], content[1].bounds()[0] + 10.);
    assert_eq!(doc.text(1).unwrap().trim(), "Before");
}

#[path = "editing/repository.rs"]
mod repository;
