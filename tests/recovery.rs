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
fn recovery_cannot_merge_revisions_or_skip_limits() {
    let mut broken = scene(&[RED], false);
    replace(&mut broken, b"startxref\n", b"startxref\n99999");
    assert!(view(broken.clone()).is_ok());
    for key in ["Prev 11", "XRefStm 42", "Encrypt 3 0 R"] {
        let mut bytes = broken.clone();
        replace(&mut bytes, b"/Root", format!("/{key} /Root").as_bytes());
        assert!(view(bytes).is_err(), "{key}");
    }
    let mut duplicate = broken.clone();
    replace(
        &mut duplicate,
        b"\nxref\n",
        b"\n3 0 obj null endobj\nxref\n",
    );
    assert!(view(duplicate).is_err());
    let small = Options {
        objects: 4,
        ..Default::default()
    };
    assert!(Document::from_bytes_for_rendering(broken, small).is_err());
    assert!(matches!(
        view(scene(&[b"/Unknown NewOperator"], false))
            .unwrap()
            .renderer()
            .render(1, 16),
        Err(Error::Unsupported(_))
    ));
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
fn recover_a_joined_indirect_length_only_when_it_matches_the_stream() {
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
    assert!(view(broken).unwrap().renderer().render(1, 16).is_err());
}

#[test]
fn display_accepts_finite_exponents_but_never_infinite_coordinates() {
    let image = view(scene(&[b"1 0 0 rg 0 0 1.6e1 8E+0 re f"], false))
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(image[(15, 7)].0, [255, 0, 0]);
    assert!(
        view(scene(&[b"0 0 1e9999 8 re f"], false))
            .unwrap()
            .renderer()
            .render(1, 16)
            .is_err()
    );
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
    assert!(view(broken).is_err());

    let contents = b"1 0 0 rg % endstream\n0 0 16 8 re f";
    let mut broken = scene(&[contents], false);
    replace(
        &mut broken,
        format!("/Length {}", contents.len()).as_bytes(),
        b"/Length 99",
    );
    assert!(view(broken).unwrap().renderer().render(1, 16).is_err());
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
