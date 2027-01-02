//! La recuperación sirve para mostrar una copia de lectura. El original
//! y las comprobaciones necesarias para editarlo se mantienen intactos.
use centollo_pdf::native::{Document, Error, Options};
#[allow(dead_code)]
mod support;
use support::{pdf, scene, stream};

fn replace(data: &mut Vec<u8>, before: &[u8], after: &[u8]) {
    let pos = data
        .windows(before.len())
        .rposition(|w| w == before)
        .unwrap();
    data.splice(pos..pos + before.len(), after.iter().copied());
}

fn view(bytes: Vec<u8>) -> Result<Document, Error> {
    Document::from_bytes_for_rendering(bytes, Options::default())
}

/// Página de una vista que ha tenido que omitir algo para poder dibujarse.
fn partial(bytes: Vec<u8>, side: u32) -> centollo_pdf::native::RgbImage {
    let mut renderer = view(bytes).unwrap().renderer();
    let image = renderer.render(1, side).unwrap();
    assert!(renderer.stats().recovered > 0);
    image
}
/// La apertura estricta no admite lo mismo que la vista.
fn strict(bytes: &[u8]) -> bool {
    let doc = Document::from_bytes(bytes.to_vec());
    doc.and_then(|doc| doc.renderer().render(1, 16)).is_ok()
}

const RED: &[u8] = b"1 0 0 rg 0 0 16 8 re f";

#[test]
fn damaged_offsets_and_lengths_are_recovered_only_for_display() {
    let original = scene(&[RED], false);
    let expected = Document::from_bytes(original.clone())
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    for length in [b"01".as_slice(), b"99", b"00"] {
        let mut bytes = original.clone();
        let entry = format!("/Length {}", RED.len());
        replace(
            &mut bytes,
            entry.as_bytes(),
            &[b"/Length ", length].concat(),
        );
        let ordinary = Document::from_bytes(bytes.clone()).unwrap();
        assert!(ordinary.renderer().render(1, 16).is_err());
        let doc = view(bytes.clone()).unwrap();
        assert_eq!(doc.renderer().render(1, 16).unwrap(), expected);
        #[cfg(feature = "write")]
        assert!(doc.edit().is_err());

        // También se han desplazado los objetos y la tabla.
        bytes.splice(9..9, b"% comentario\n".iter().copied());
        assert!(Document::from_bytes(bytes.clone()).is_err());
        let doc = view(bytes).unwrap();
        assert_eq!(doc.renderer().render(1, 16).unwrap(), expected);
        #[cfg(feature = "write")]
        assert!(doc.edit().is_err());
    }
}

#[test]
fn rebuilding_takes_the_last_object_and_respects_limits() {
    let mut broken = scene(&[RED], false);
    replace(&mut broken, b"startxref\n", b"startxref\n99999");
    assert!(view(broken.clone()).is_ok());
    let with = |key: &str| {
        let mut bytes = broken.clone();
        replace(&mut bytes, b"/Root", format!("/{key} /Root").as_bytes());
        bytes
    };
    // Sin las claves de un cifrado no se sabe si lo demás es legible.
    assert!(view(with("Encrypt 3 0 R")).is_err());
    for key in ["Prev 11", "XRefStm 42"] {
        let bytes = with(key);
        assert!(!strict(&bytes), "{key}");
        let image = view(bytes).unwrap().renderer().render(1, 16).unwrap();
        assert_eq!(image[(7, 4)].0, [255, 0, 0]);
    }
    let mut duplicate = broken.clone();
    replace(
        &mut duplicate,
        b"\nxref\n",
        b"\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] >> endobj\nxref\n",
    );
    let duplicate = view(duplicate).unwrap();
    assert_eq!(duplicate.page_size(1).unwrap(), [8., 8.]);
    let small = Options {
        objects: 4,
        ..Default::default()
    };
    assert!(Document::from_bytes_for_rendering(broken, small).is_err());
    // Un operador que no existe se omite, con sus operandos.
    let image = partial(scene(&[b"/Unknown NewOperator", RED], true), 16);
    assert_eq!(image[(7, 4)].0, [255, 0, 0]);
}

#[test]
fn invalid_annotation_does_not_hide_the_page_or_following_appearances() {
    let bytes = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [null << /Subtype /Text >> << /Rect [0 0 4 4] /AP << /N 5 0 R >> >>] >>".to_vec(),
        stream("",RED),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 4 4]", b"0 1 0 rg 0 0 4 4 re f"),
    ]);
    let image = view(bytes).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(2, 6)].0, [0, 255, 0]);
    assert_eq!(image[(12, 6)].0, [255, 0, 0]);
}

#[test]
fn view_keeps_the_graphics_state_after_an_extra_restore() {
    let source = scene(&[b"Q 1 0 0 rg q 0 0 1 rg Q Q 0 0 16 8 re f /P BMC"], false);
    assert!(
        Document::from_bytes(source.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    let image = view(source).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(7, 4)].0, [255, 0, 0]);
}

#[test]
fn a_joined_indirect_length_does_not_hide_the_stream() {
    let original = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
        [
            b"<< /Length 5 0 R >>\nstream\n".as_slice(),
            RED,
            b"endstream",
        ]
        .concat(),
        RED.len().to_string().into_bytes(),
    ]);
    let mut broken = original.clone();
    replace(
        &mut broken,
        format!("{}\nendobj", RED.len()).as_bytes(),
        format!("{}endobj ", RED.len()).as_bytes(),
    );
    assert_eq!(
        view(broken.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap(),
        Document::from_bytes(original)
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()
    );
    replace(
        &mut broken,
        format!("{}endobj ", RED.len()).as_bytes(),
        b"99endobj ",
    );
    assert!(!strict(&broken));
    let image = view(broken).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(7, 4)].0, [255, 0, 0]);
}

#[test]
fn display_accepts_finite_exponents_but_never_infinite_coordinates() {
    let image = view(scene(&[b"1 0 0 rg 0 0 1.6e1 8E+0 re f"], false))
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(image[(15, 7)].0, [255, 0, 0]);
    let image = partial(
        scene(&[b"0 0 1e9999 8 re f 1 0 0 rg 0 0 8 8 re f"], false),
        16,
    );
    assert_eq!(image[(4, 4)].0, [255, 0, 0]);
    assert_eq!(image[(12, 4)].0, [255; 3]);
}

#[test]
fn single_page_at_catalog_can_only_be_previewed() {
    let source = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Page /MediaBox [0 0 16 8] /Contents 3 0 R >>".to_vec(),
        stream("", RED),
    ]);
    assert!(Document::from_bytes(source.clone()).is_err());
    let doc = view(source).unwrap();
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(7, 4)].0, [255, 0, 0]);
    assert!(doc.renderer().render(2, 16).is_err());
}

#[test]
fn recovery_does_not_revive_a_free_object_or_guess_past_a_false_marker() {
    let mut broken = scene(&[RED], false);
    replace(&mut broken, b"startxref\n", b"startxref\n99999");
    replace(&mut broken, b"00000 n ", b"00000 f ");
    assert!(!strict(&broken));
    let image = view(broken).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(7, 4)].0, [255; 3]);

    let contents = b"1 0 0 rg % endstream\n0 0 16 8 re f";
    let mut broken = scene(&[contents], false);
    replace(
        &mut broken,
        format!("/Length {}", contents.len()).as_bytes(),
        b"/Length 99",
    );
    assert!(!strict(&broken));
    assert!(view(broken).unwrap().renderer().render(1, 16).is_ok());
}

#[test]
fn widget_with_a_normal_stream_needs_no_parent_lookup() {
    let bytes = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
        b"<< /Subtype /Widget /Rect [0 0 16 8] /Parent 4 0 R /AP << /N 5 0 R >> >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 16 8]", RED),
    ]);
    let doc = view(bytes).unwrap();
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(7, 4)].0, [255, 0, 0]);
    assert!(doc.form_fields(1).is_err());
}

#[cfg(feature = "fonts")]
#[test]
fn malformed_spacing_is_recovered_only_between_strings_in_tj() {
    let page = |text: &[u8]| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("", &[b"BT /F 6 Tf 1 1 Td ".as_slice(), text, b" ET"].concat()),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ])
    };
    let limited = Document::from_bytes_for_rendering(
        page(b"[(A) 0 Tc (B)] TJ"),
        Options {
            operations: 5,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        limited.renderer().render(1, 128),
        Err(Error::Limit("operaciones"))
    ));
    let normal = Document::from_bytes(page(b"[(A) 0 (B)] TJ"))
        .unwrap()
        .renderer()
        .render(1, 128)
        .unwrap();
    for arr in [
        b"[(A)-(B)] TJ".as_slice(),
        b"[(A)+<42>] TJ",
        b"[(A) 0 Tc (B)] TJ",
    ] {
        let bytes = page(arr);
        assert!(
            Document::from_bytes(bytes.clone())
                .unwrap()
                .renderer()
                .render(1, 128)
                .is_err()
        );
        assert_eq!(
            view(bytes).unwrap().renderer().render(1, 128).unwrap(),
            normal
        );
    }
    for arr in [
        b"[(A) 1 Tc (B)] TJ".as_slice(),
        b"[(A)-(B)] Tj",
        b"[(A) q (B)] TJ",
        b"[(A)-] TJ",
    ] {
        assert!(!strict(&page(arr)));
        partial(page(arr), 128);
    }
}

#[test]
fn empty_form_and_missing_color_leave_the_surrounding_page_untouched() {
    let bytes = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", b"1 0 0 rg /F Do scn 0 0 16 8 re f"),
        b"<< /Type /XObject /Subtype /Form /BBox [0 0 16 8] >>".to_vec(),
    ]);
    assert!(
        Document::from_bytes(bytes.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    let image = view(bytes).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(8, 4)].0, [255, 0, 0]);
}

#[cfg(feature = "ccitt")]
#[test]
fn a_ccitt_mask_can_end_at_an_attached_ei_only_at_the_end_of_content() {
    let data=b"16 0 0 8 0 0 cm BI /IM true /W 8 /H 1 /BPC 1 /F /CCF /DP << /Columns 8 /Rows 1 /EndOfBlock false /K -1 /BlackIs1 true >> ID\n\x80";
    let make = |suffix: &[u8]| scene(&[&[data.as_slice(), suffix].concat()], false);
    let valid = Document::from_bytes(make(b" EI"))
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    assert!(
        Document::from_bytes(make(b"EI\n"))
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(make(b"EI\n"))
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap(),
        valid
    );
    partial(make(b"EI q Q"), 16);
}

#[test]
fn inconsistent_classic_tables_are_only_accepted_for_display() {
    let source = scene(&[RED], false);
    let expected = Document::from_bytes(source.clone())
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    for header in [b"xref\n1 6".as_slice(), b"0 6"] {
        let mut bytes = source.clone();
        replace(&mut bytes, b"xref\n0 6", header);
        assert!(Document::from_bytes(bytes.clone()).is_err());
        assert_eq!(
            view(bytes.clone())
                .unwrap()
                .renderer()
                .render(1, 16)
                .unwrap(),
            expected
        );
        if header.starts_with(b"xref") {
            replace(&mut bytes, b"4 0 obj", b"4 1 obj");
        } else {
            replace(&mut bytes, b"65535 f", b"00000 n");
        }
        assert!(!strict(&bytes));
        let doc = view(bytes).unwrap();
        assert_eq!(doc.renderer().render(1, 16).unwrap(), expected);
    }
}

#[test]
fn a_dictionary_can_end_at_the_xref_or_at_another_object() {
    let mut bytes = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources 5 0 R /Contents 4 0 R >>".to_vec(),
        stream("", RED),
        b"<< >>".to_vec(),
    ]);
    replace(&mut bytes, b"endobj\nxref", b"      \nxref");
    assert!(
        Document::from_bytes(bytes.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(bytes.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()[(8, 4)]
            .0,
        [255, 0, 0]
    );
    replace(&mut bytes, b"      \nxref", b"6 0 obj null endobj\nxref");
    let image = view(bytes).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(7, 4)].0, [255, 0, 0]);
}

#[test]
fn zero_page_box_uses_a_valid_crop_or_letter_only_for_display() {
    let page = |boxes: &str| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!("<< /Type /Page /Parent 2 0 R {boxes} >>").into_bytes(),
        ])
    };
    for (boxes, size) in [
        ("/CropBox [1 2 17 10]", [16., 8.]),
        ("/MediaBox [0 0 0 0]", [612., 792.]),
        ("/MediaBox [0 0 0 0] /CropBox [1 2 17 10]", [16., 8.]),
        ("/MediaBox [0 0 16 8] /CropBox [20 20 30 30]", [16., 8.]),
    ] {
        assert!(
            Document::from_bytes(page(boxes))
                .unwrap()
                .page_size(1)
                .is_err()
        );
        assert_eq!(view(page(boxes)).unwrap().page_size(1).unwrap(), size);
    }
    for (boxes, size) in [
        ("", [612., 792.]),
        ("/MediaBox [0 0 16 8] /UserUnit 0", [16., 8.]),
        ("/MediaBox [0 0 16 8] /Rotate 45", [16., 8.]),
    ] {
        assert!(!strict(&page(boxes)));
        assert_eq!(view(page(boxes)).unwrap().page_size(1).unwrap(), size);
    }
}

#[cfg(feature = "flate")]
#[test]
fn an_unfinished_flate_stream_keeps_what_it_gave_and_respects_the_budget() {
    let page = |compressed: &[u8]| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("/Filter /FlateDecode", compressed),
        ])
    };
    let incomplete = |data: &[u8]| {
        let mut bytes = support::stored(data);
        bytes.truncate(bytes.len() - 4);
        bytes[2] = 0;
        bytes
    };
    let mut valid = incomplete(RED);
    valid.extend([0, 0, 0, 255, 255]);
    assert!(
        Document::from_bytes(page(&valid))
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(page(&valid))
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()[(8, 4)]
            .0,
        [255, 0, 0]
    );
    let small = Options {
        decoded_bytes: RED.len() as u64 - 1,
        ..Default::default()
    };
    let limited = Document::from_bytes_for_rendering(page(&valid), small).unwrap();
    assert!(matches!(
        limited.renderer().render(1, 16),
        Err(Error::Limit(_))
    ));
    // La firma puede aparecer dentro del último bloque, incluso en un comentario.
    let fake = incomplete(&[RED, b" %\0\0\xff\xff"].concat());
    for bytes in [
        &fake[..],
        &valid[..valid.len() - 1],
        &valid[..valid.len() - 5],
    ] {
        assert!(!strict(&page(bytes)));
        assert_eq!(partial(page(bytes), 16)[(8, 4)].0, [255, 0, 0]);
    }
}

#[test]
fn unusable_image_and_zero_bit_mesh_do_not_hide_other_content() {
    for (resource, op, dict) in [
        (
            "XObject",
            "Do",
            "/Type /XObject /Subtype /Image /Width /Height",
        ),
        (
            "Shading",
            "sh",
            "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 0 /BitsPerComponent 0 /BitsPerFlag 0",
        ),
    ] {
        let bytes = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            format!("<< /Type /Page /Parent 2 0 R /Resources << /{resource} << /X 5 0 R >> >> /Contents 4 0 R >>").into_bytes(),
            stream("",&[format!("/X {op} ").as_bytes(),RED].concat()),
            stream(dict,&[0;8]),
        ]);
        assert!(
            Document::from_bytes(bytes.clone())
                .unwrap()
                .renderer()
                .render(1, 16)
                .is_err()
        );
        assert_eq!(
            view(bytes).unwrap().renderer().render(1, 16).unwrap()[(8, 4)].0,
            [255, 0, 0]
        );
    }
}

#[cfg(feature = "fonts")]
#[test]
fn empty_type3_glyph_keeps_its_advance() {
    let page = |glyph: &[u8]| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("", b"BT /F 8 Tf ( !) Tj ET"),
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [.001 0 0 .001 0 0] /FirstChar 32 /LastChar 33 /Widths [1000 1000] /Encoding << /Differences [32 /space /exclam] >> /CharProcs << /space 6 0 R /exclam 7 0 R >> >>".to_vec(),
        stream("", glyph),
        stream("", b"1000 0 d0 0 0 1000 1000 re f"),
    ])
    };
    let bytes = page(b"1000 0 inf inf -inf -inf d1 f");
    assert!(
        Document::from_bytes(bytes.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    let img = view(bytes).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(img[(3, 4)].0, [255; 3]);
    assert_eq!(img[(12, 4)].0, [0; 3]);
    let invalid = page(b"1000 0 inf inf -inf -inf d1 0 0 200 200 re f");
    assert_eq!(partial(invalid, 16)[(12, 4)].0, [0; 3]);
    // El origen del glifo queda a 0,8 píxeles. Redondearlo al borde
    // exterior de la primera columna engrosaría el trazo una columna.
    let mask = page(
        b"1000 0 d0 500 0 0 500 100 200 cm BI /W 8 /H 8 /IM true /BPC 1 ID \0\0\0\0\0\0\0\0 EI",
    );
    let img = view(mask).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(img[(0, 4)].0, [255; 3]);
    assert_eq!(img[(1, 4)].0, [0; 3]);
}

#[cfg(feature = "fonts")]
#[test]
fn identity_h_substitution_uses_the_unicode_mapping() {
    let page = |map: &str| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("", b"BT /F 8 Tf <00010001> Tj ET"),
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /Helvetica /Encoding /Identity-H /DescendantFonts [null] {map} >>").into_bytes(),
        stream("",b"1 beginbfchar <0001> <0041> endbfchar"),
    ])
    };
    let bytes = page("/ToUnicode 6 0 R");
    assert!(
        Document::from_bytes(bytes.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    let img = view(bytes).unwrap().renderer().render(1, 160).unwrap();
    for x in [0, 80] {
        assert!((x..x + 80).any(|i| (0..80).any(|j| img[(i, j)].0 == [0; 3])));
    }
    // Sin ella no se sabe qué letras son.
    partial(page(""), 16);
}

#[test]
fn nested_form_can_reuse_a_missing_xobject_table_but_not_override_its_own() {
    let page = |resources: &str| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F 5 0 R /Paint 6 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("", b"/F Do"),
        stream(&format!("/Subtype /Form /BBox [0 0 16 8] /Resources << {resources} >>"),b"/Paint Do"),
        stream("/Subtype /Form /BBox [0 0 16 8]", RED),
    ])
    };
    assert!(
        Document::from_bytes(page(""))
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(page("")).unwrap().renderer().render(1, 16).unwrap()[(8, 4)].0,
        [255, 0, 0]
    );
    for own in ["/XObject << >>", "/XObject << /Paint 5 0 R >>"] {
        assert_eq!(partial(page(own), 16)[(8, 4)].0, [255; 3]);
    }
}

#[test]
fn malformed_gray_mask_is_distinct_from_an_explicit_stencil() {
    let page = |mask: &str| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"16 0 0 8 0 0 cm /Im Do"),
        stream("/Subtype /Image /ColorSpace /DeviceGray /Width 2 /Height 1 /BitsPerComponent 8 /Mask 6 0 R",&[0,0]),
        stream(&format!("/Subtype /Image /Width 2 /Height 1 /BitsPerComponent 1 {mask}"), &[0x40]),
    ])
    };
    for (mask, expected) in [
        ("/ColorSpace /DeviceGray", [255, 0]),
        ("/ImageMask true", [0, 255]),
    ] {
        let img = view(page(mask)).unwrap().renderer().render(1, 16).unwrap();
        assert_eq!([img[(4, 4)].0[0], img[(12, 4)].0[0]], expected);
    }
}

#[test]
fn negative_width_does_not_change_the_extent_of_the_stroke_in_preview() {
    let valid = Document::from_bytes(scene(&[b"2 w 0 4 m 16 4 l S"], false)).unwrap();
    let damaged = scene(&[b"-2 w . 4 m 16 4 l S"], false);
    assert!(
        Document::from_bytes(damaged.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(damaged).unwrap().renderer().render(1, 16).unwrap(),
        valid.renderer().render(1, 16).unwrap()
    );
}

#[test]
fn preview_can_skip_a_stray_word_without_consuming_arguments() {
    let bytes = scene(&[b"stray 1 0 0 rg 0 0 16 8 re f"], false);
    assert!(matches!(
        Document::from_bytes(bytes.clone())
            .unwrap()
            .renderer()
            .render(1, 16),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(
        view(bytes).unwrap().renderer().render(1, 16).unwrap()[(4, 4)].0,
        [255, 0, 0]
    );
    let image = partial(scene(&[b"1 0 0 stray 0 1 0 rg 0 0 16 8 re f"], false), 16);
    assert_eq!(image[(4, 4)].0, [0, 255, 0]);
}

/// Sin fuentes nadie usa un array de `TJ`: el operando ilegible y el operador
/// se omiten por separado, y no se repara como con ellas.
#[cfg(not(feature = "fonts"))]
#[test]
fn without_fonts_a_damaged_text_array_is_skipped_instead_of_repaired() {
    let bytes = scene(&[b"[(a) - (b)] TJ 1 0 0 rg 0 0 16 8 re f"], false);
    let mut renderer = view(bytes).unwrap().renderer();
    assert_eq!(renderer.render(1, 16).unwrap()[(4, 4)].0, [255, 0, 0]);
    assert_eq!(renderer.stats().recovered, 2);
}

#[cfg(feature = "fonts")]
#[test]
fn preview_keeps_the_selected_font_after_a_missing_name() {
    let make = |content| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >>".to_vec(),
        stream("",content)
    ])
    };
    let original = make(b"BT /F 6 Tf 2 1 Td (Hi) Tj ET");
    let broken = make(b"BT [25 -25] TJ /F 6 Tf stray 9 Tf 2 1 Td (Hi) Tj ET");
    let draw = |bytes| view(bytes).unwrap().renderer().render(1, 64).unwrap();
    assert_eq!(draw(broken), draw(original));
    let exponent = make(b"BT /F 6e2 Tf 2 1 Td (Hi) Tj ET");
    assert!(
        Document::from_bytes(exponent.clone())
            .unwrap()
            .renderer()
            .render(1, 64)
            .is_err()
    );
    assert_eq!(draw(exponent), draw(make(b"BT /F 6 Tf 2 1 Td (Hi) Tj ET")));
}

#[test]
fn long_decimal_in_resources_keeps_content_and_strict_limits() {
    let page = |constant: &str| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources 5 0 R /Contents 4 0 R >>".to_vec(),
            stream("", RED),
            format!("<< /Constant {constant} >>").into_bytes(),
        ])
    };
    let digits = "5".repeat(100_000);
    let data = page(&format!("3.{digits}"));
    assert!(
        Document::from_bytes(data.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(data).unwrap().renderer().render(1, 16).unwrap()[(6, 4)].0,
        [255, 0, 0]
    );
    for bad in [
        digits.clone(),
        format!("1.{digits}.1"),
        format!("3.{digits}e7"),
    ] {
        assert!(!strict(&page(&bad)));
        let image = view(page(&bad)).unwrap().renderer().render(1, 16).unwrap();
        assert_eq!(image[(7, 4)].0, [255, 0, 0]);
    }
}

#[test]
fn recursive_form_stops_only_the_active_call_and_restores_state() {
    let data = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", b"/F Do 1 0 0 1 8 0 cm /F Do"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 6 8]",
            b"1 0 0 rg 0 0 8 8 re f /F Do",
        ),
    ]);
    assert!(matches!(
        Document::from_bytes(data.clone())
            .unwrap()
            .renderer()
            .render(1, 16),
        Err(Error::Limit(_))
    ));
    let image = view(data).unwrap().renderer().render(1, 16).unwrap();
    assert_eq!(image[(2, 4)].0, [255, 0, 0]);
    assert_eq!(image[(7, 4)].0, [255; 3]);
    assert_eq!(image[(10, 4)].0, [255, 0, 0]);
}

#[cfg(feature = "flate")]
#[test]
fn truncated_or_corrupt_content_draws_what_was_read() {
    let page = |src: &[u8]| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("/Filter /FlateDecode", src),
        ])
    };
    let bytes = support::stored(&[RED, b" 1 2 3 4 re f"].concat());
    let short = page(&bytes[..bytes.len() - 11]);
    assert!(
        Document::from_bytes(short.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
    assert_eq!(
        view(short.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()[(6, 4)]
            .0,
        [255, 0, 0]
    );
    let limited = Document::from_bytes_for_rendering(
        short,
        Options {
            decoded_bytes: RED.len() as u64,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        limited.renderer().render(1, 16),
        Err(Error::Limit(_))
    ));
    let mut broken = support::stored(&[RED, b" 1 2 3"].concat());
    *broken.last_mut().unwrap() ^= 1;
    assert!(!strict(&page(&broken)));
    assert_eq!(partial(page(&broken), 16)[(6, 4)].0, [255, 0, 0]);
}

#[test]
fn a_file_without_any_table_is_read_from_its_objects() {
    let mut bytes = scene(&[RED], false);
    let table = bytes.windows(5).rposition(|w| w == b"xref\n").unwrap();
    let table = bytes[..table]
        .windows(6)
        .rposition(|w| w == b"\nxref\n")
        .unwrap_or(table);
    bytes.truncate(table);
    assert!(!strict(&bytes));
    let doc = view(bytes).unwrap();
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(7, 4)].0, [255, 0, 0]);
    #[cfg(feature = "write")]
    assert!(doc.edit().is_err());
}

#[test]
fn an_unreadable_part_does_not_hide_what_surrounds_it() {
    // Un texto sin cerrar, un recurso ausente y una imagen que no se entiende.
    for bad in [
        "1 0 0 rg >> 0 0 16 8 re f",
        "1 0 0 rg /Nada Do 0 0 16 8 re f",
        "1 0 0 rg /Nada gs 0 0 16 8 re f",
        "1 0 0 rg BI /W x ID \u{1} EI 0 0 16 8 re f",
        "1 0 0 rg 0 0 (16) 8 re 0 0 16 8 re f",
    ] {
        let bytes = scene(&[bad.as_bytes()], false);
        assert!(!strict(&bytes), "{bad}");
        assert_eq!(partial(bytes, 16)[(7, 4)].0, [255, 0, 0], "{bad}");
    }
    let page = |filter: &str, data: &[u8]| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream(&format!("/Filter /{filter}"), data),
        ])
    };
    let hex: String = RED.iter().map(|b| format!("{b:02x}")).collect();
    let bytes = page("ASCIIHexDecode", format!("{hex} 20 !! zz").as_bytes());
    assert!(!strict(&bytes));
    assert_eq!(partial(bytes, 16)[(7, 4)].0, [255, 0, 0]);
}

#[test]
fn a_normal_file_recovers_nothing() {
    let mut renderer = view(scene(&[RED], false)).unwrap().renderer();
    renderer.render(1, 16).unwrap();
    assert_eq!(renderer.stats().recovered, 0);
}

#[test]
fn an_image_keeps_the_rows_it_brings() {
    let page = |data: &[u8]| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /I 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"16 0 0 16 0 0 cm /I Do"),
            stream(
                "/Subtype /Image /Width 1 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
                data,
            ),
        ])
    };
    let whole = [255, 0, 0, 0, 0, 255];
    for data in [&whole[..3], &whole[..], &[whole, [9; 6]].concat()[..]] {
        let image = view(page(data)).unwrap().renderer().render(1, 16).unwrap();
        assert_eq!(image[(8, 3)].0, [255, 0, 0], "{}", data.len());
        // Lo que falta queda en blanco.
        let below = if data.len() < 6 {
            [255; 3]
        } else {
            [0, 0, 255]
        };
        assert_eq!(image[(8, 12)].0, below, "{}", data.len());
    }
}

// Un cifrado que solo protege los adjuntos deja ver las páginas sin contraseña.
#[cfg(feature = "passwords")]
#[test]
fn encryption_limited_to_attachments_does_not_ask_for_a_password() {
    let make = |streams: &str| {
        let mut bytes = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("", RED),
            format!(
                "<< /Filter /Standard /V 4 /R 4 /Length 128 /P -4 /O <{0}> /U <{0}> /CF << /StdCF << /AuthEvent /EFOpen /CFM /AESV2 /Length 16 >> >> /StmF /{streams} /StrF /{streams} /EFF /StdCF >>",
                "5a".repeat(32)
            )
            .into_bytes(),
        ]);
        replace(
            &mut bytes,
            b"/Root",
            b"/Encrypt 5 0 R /ID [<00> <00>] /Root",
        );
        bytes
    };
    assert!(matches!(
        Document::from_bytes(make("Identity")),
        Err(Error::Password)
    ));
    let doc = view(make("Identity")).unwrap();
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(7, 4)].0, [255, 0, 0]);
    assert!(matches!(view(make("StdCF")), Err(Error::Password)));
}

// Cada resto sin cerrar llega al final del archivo. Leerlos todos enteros
// costaría el cuadrado de su tamaño: esta prueba no terminaría.
#[test]
fn unclosed_parts_are_not_read_again_without_limit() {
    let good = scene(&[RED], false);
    let table = good.windows(6).rposition(|w| w == b"\nxref\n").unwrap();
    for word in [
        "trailer(", "xref", "xref %", "xref 0 1", "9 0 obj(", "stream (",
    ] {
        let mut bytes = good[..=table].to_vec();
        bytes.extend(word.repeat(2_000_000 / word.len()).as_bytes());
        // Puede no quedar nada legible, pero hay que decirlo pronto.
        if let Ok(doc) = view(bytes) {
            let _ = doc.renderer().render(1, 16);
        }
    }
    let mut bytes = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [".to_vec();
    let count = 30_000;
    for i in 0..count {
        bytes.extend(format!("{} 0 R ", i + 3).as_bytes());
    }
    bytes.extend(b"] >>\nendobj\n");
    for i in 0..count {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 16 8] /X (";
        bytes.extend(format!("{} 0 obj\n{page}\nendobj\n", i + 3).as_bytes());
    }
    assert_eq!(view(bytes).unwrap().page_count(), count);
    for word in ["(\nEMC\n", "BI 0 0 9 9 re f ", "[(\n", "<</A(\n"] {
        let content = word.repeat(1_500_000 / word.len());
        let doc = view(scene(&[content.as_bytes()], false)).unwrap();
        assert!(!matches!(
            doc.renderer().render(1, 16),
            Err(Error::Unsupported(_))
        ));
    }
}
