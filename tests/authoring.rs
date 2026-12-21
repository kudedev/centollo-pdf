#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::{Document, write::SaveMode};
use support::{pdf, stream};

#[test]
fn binary_attachments_round_trip_and_history() {
    let doc = Document::blank(220., 120.).unwrap();
    let mut edit = doc.edit().unwrap();
    let bytes = b"\0\xff\x01\nendstream\nendobj\n%%EOF".to_vec();
    let key = "sesión-資料.bin";
    edit.add_attachment(
        key,
        bytes.clone(),
        Some("application/octet-stream"),
        Some("Pruebas ñ"),
    )
    .unwrap();
    edit.add_attachment("vacío.txt", vec![], Some("text/plain"), None)
        .unwrap();
    assert!(edit.add_attachment(key, vec![], None, None).is_err());
    assert!(edit.remove_attachment("ausente").is_err());
    for mode in [SaveMode::Full, SaveMode::Incremental] {
        let saved = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        let list = saved.attachments().unwrap();
        assert_eq!(list.len(), 2);
        let desc = list.iter().find(|f| f.key == key).unwrap();
        assert_eq!(desc.name, key);
        assert_eq!(desc.size, Some(bytes.len()));
        assert_eq!(desc.description.as_deref(), Some("Pruebas ñ"));
        assert_eq!(desc.media_type.as_deref(), Some("application/octet-stream"));
        assert_eq!(saved.attachment_bytes(key).unwrap(), bytes);
        assert!(saved.attachment_bytes("vacío.txt").unwrap().is_empty());
        let mut next = saved.edit().unwrap();
        next.replace_attachment(key, b"contenido nuevo".to_vec())
            .unwrap();
        assert_eq!(
            next.preview().unwrap().attachment_bytes(key).unwrap(),
            b"contenido nuevo"
        );
        next.remove_attachment(key).unwrap();
        let full = next.to_bytes(SaveMode::Full).unwrap();
        assert!(!full.windows(bytes.len()).any(|w| w == bytes));
        assert_eq!(
            Document::from_bytes(full)
                .unwrap()
                .attachments()
                .unwrap()
                .len(),
            1
        );
    }
    edit.remove_attachment(key).unwrap();
    assert!(edit.undo() && edit.redo() && edit.undo());
    edit.replace_attachment(key, vec![2, 3]).unwrap();
    assert!(!edit.redo());
    assert_eq!(
        edit.preview().unwrap().attachment_bytes(key).unwrap(),
        [2, 3]
    );
    assert!(doc.attachments().unwrap().is_empty());
}

#[test]
fn existing_name_tree_retains_other_entries_and_uses_actual_stream_size() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /Names 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 90 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
        b"<< /Dests << /Names [(seccion) [3 0 R /Fit]] >> /EmbeddedFiles << /Kids [5 0 R] >> >>"
            .to_vec(),
        b"<< /Limits [(clave) (clave)] /Names [(clave) 6 0 R] >>".to_vec(),
        b"<< /Type /Filespec /F (diferente.txt) /EF << /F 7 0 R >> >>".to_vec(),
        stream(
            "/Params << /Size 1000000000 >> /Filter /ASCIIHexDecode",
            b"616263>",
        ),
    ]))
    .unwrap();
    assert_eq!(doc.attachments().unwrap()[0].name, "diferente.txt");
    assert_eq!(doc.attachment_bytes("clave").unwrap(), b"abc");
    let mut e = doc.edit().unwrap();
    for invalid in [".", "..", "a/b", "x\\y", "d:doc", "a\0b", " "] {
        assert!(e.add_attachment(invalid, vec![], None, None).is_err());
    }
    assert!(
        e.add_attachment("nombre", vec![], Some("tipo"), None)
            .is_err()
    );
    e.replace_attachment("clave", b"nuevo".to_vec()).unwrap();
    let copy = e.preview().unwrap();
    let page = copy.extract_pages(&[1]).unwrap();
    assert_eq!(page.attachments().unwrap()[0].name, "diferente.txt");
    assert_eq!(page.attachment_bytes("clave").unwrap(), b"nuevo");
    let mut e = page.edit().unwrap();
    e.remove_attachment("clave").unwrap();
    let saved = e.preview().unwrap();
    assert!(saved.attachments().unwrap().is_empty());
    assert!(saved.named_destination("seccion").unwrap().is_some());
}

use centollo_pdf::{
    native::FieldKind,
    write::{Control, FieldOptions, Style},
};

fn checkbox() -> Control {
    Control::Checkbox {
        rect: [8., 5., 20., 20.],
        checked: true,
    }
}

fn buttons() -> Control {
    Control::Radio {
        buttons: vec![
            ([10., 40., 18., 18.], "A".into()),
            ([40., 40., 18., 18.], "B".into()),
        ],
        selected: Some(1),
    }
}

#[test]
fn create_refill_move_rename_and_remove_groups_in_both_save_modes() {
    let doc = Document::blank(250., 150.).unwrap();
    let mut e = doc.edit().unwrap();
    e.add_field(1, FieldOptions::new("Aviso"), checkbox())
        .unwrap();
    e.add_field(1, FieldOptions::new("Medio"), buttons())
        .unwrap();
    assert!(
        e.add_field(1, FieldOptions::new("Aviso"), checkbox())
            .is_err()
    );
    assert!(e.undo());
    assert_eq!(e.preview().unwrap().form_fields(1).unwrap().len(), 1);
    assert!(e.redo());
    for mode in [SaveMode::Incremental, SaveMode::Full] {
        let d = Document::from_bytes(e.to_bytes(mode).unwrap()).unwrap();
        let fields = d.form_fields(1).unwrap();
        assert_eq!(
            fields.iter().map(|f| f.checked).collect::<Vec<_>>(),
            [true, false, true]
        );
        assert_eq!(fields[1].kind, FieldKind::Radio);
        let mut next = d.edit().unwrap();
        next.set_button(1, 1, true).unwrap();
        next.set_button(1, 0, false).unwrap();
        let mut props = FieldOptions::new("Respuesta");
        props.required = true;
        props.tooltip = Some("Elige una opción".into());
        next.update_field(1, 2, props).unwrap();
        next.set_field_rect(1, 1, [60., 10., 20., 24.]).unwrap();
        assert!(
            next.update_field(1, 0, FieldOptions::new("Respuesta"))
                .is_err()
        );
        let d = Document::from_bytes(next.to_bytes(mode).unwrap()).unwrap();
        let fields = d.form_fields(1).unwrap();
        assert_eq!(
            fields.iter().map(|f| f.checked).collect::<Vec<_>>(),
            [false, true, false]
        );
        for f in &fields[1..] {
            assert_eq!(f.name, "Respuesta");
            assert!(f.required);
        }
        assert_eq!(fields[1].bounds, [60., 10., 80., 34.]);
        let mut remove = d.edit().unwrap();
        remove
            .note(1, [80., 80., 10., 10.], "Prueba", Style::default())
            .unwrap();
        remove.set_field_rect(1, 2, [10., 8., 12., 16.]).unwrap();
        remove.remove_field(1, 1).unwrap();
        assert!(remove.set_button(1, 2, true).is_err());
        assert!(remove.undo());
        assert_eq!(remove.preview().unwrap().form_fields(1).unwrap().len(), 3);
        assert!(remove.redo());
        let d = Document::from_bytes(remove.to_bytes(mode).unwrap()).unwrap();
        assert_eq!(d.form_fields(1).unwrap().len(), 1);
        assert_eq!(d.annotations(1).unwrap().len(), 2);
        let mut e = d.edit().unwrap();
        e.remove_field(1, 0).unwrap();
        e.add_field(1, FieldOptions::new("Aviso"), checkbox())
            .unwrap();
        assert_eq!(
            e.preview().unwrap().form_fields(1).unwrap()[0].annotation,
            1
        );
    }
    assert!(doc.form_fields(1).unwrap().is_empty());
}

#[test]
fn invalid_controls_are_atomic_and_locked_values_do_not_change() {
    let mut e = Document::blank(100., 100.).unwrap().edit().unwrap();
    for name in ["", "  ", "a.b", "uno\0dos"] {
        assert!(e.add_field(1, FieldOptions::new(name), checkbox()).is_err());
    }
    for bad in [
        [0., 0., 0., 2.],
        [0., 0., f64::NAN, 1.],
        [90., 0., 10.1, 10.],
    ] {
        assert!(
            e.add_field(
                1,
                FieldOptions::new("Campo"),
                Control::Checkbox {
                    rect: bad,
                    checked: true
                }
            )
            .is_err()
        );
    }
    assert!(
        e.add_field(
            1,
            FieldOptions::new("Grupo"),
            Control::Radio {
                buttons: vec![([0., 0., 10., 10.], "A".into()); 2],
                selected: None
            }
        )
        .is_err()
    );
    assert!(!e.undo());
    let mut options = FieldOptions::new("Privado");
    options.read_only = true;
    e.add_field(1, options, checkbox()).unwrap();
    let d = e.preview().unwrap();
    assert!(d.with_button(1, 0, false).is_err());
    assert!(d.form_fields(1).unwrap()[0].read_only);
}

#[cfg(feature = "fonts")]
#[test]
fn text_and_choices_retain_values_and_labels_through_rotation_and_refill() {
    use centollo_pdf::native::Choice;
    for rotation in [0, 90, 180, 270] {
        let mut sheet = Document::blank(240., 200.).unwrap().organize().unwrap();
        sheet.rotate_page(1, rotation).unwrap();
        let d = sheet.preview().unwrap();
        let mut e = d.edit().unwrap();
        let input = |value: &str| Control::Text {
            rect: [10., 10., 150., 25.],
            value: value.into(),
            max_length: Some(12),
        };
        assert!(
            e.add_field(1, FieldOptions::new("Nombre"), input("0123456789ABC"))
                .is_err()
        );
        e.add_field(1, FieldOptions::new("Nombre"), input("Álvaro"))
            .unwrap();
        for (i, dropdown) in [true, false].into_iter().enumerate() {
            let choices = [("es", "España"), ("pt", "Portugal")]
                .into_iter()
                .map(|(v, l)| Choice {
                    value: v.into(),
                    label: l.into(),
                })
                .collect();
            e.add_field(
                1,
                FieldOptions::new(format!("Selector{i}")),
                Control::Choice {
                    rect: [10., 45. + i as f64 * 65., 150., 50.],
                    choices,
                    selected: 1,
                    dropdown,
                },
            )
            .unwrap();
        }
        let d = e.preview().unwrap();
        let fields = d.form_fields(1).unwrap();
        assert_eq!(fields[0].bounds, [10., 10., 160., 35.]);
        assert_eq!(fields[0].values, ["Álvaro"]);
        assert_eq!(fields[0].max_length, Some(12));
        assert_eq!(fields[1].kind, FieldKind::Combo);
        assert_eq!(fields[2].kind, FieldKind::List);
        assert_eq!(fields[1].values, ["pt"]);
        assert!(d.with_text_field(1, 0, "demasiado largo").is_err());
        let expected = d
            .with_text_field(1, 0, "María")
            .unwrap()
            .with_choice(1, 1, "es")
            .unwrap()
            .with_choice(1, 2, "es")
            .unwrap();
        let mut next = d.edit().unwrap();
        next.set_text(1, 0, "María").unwrap();
        next.set_choice(1, 1, "es").unwrap();
        next.set_choice(1, 2, "es").unwrap();
        next.add_attachment("datos.txt", b"hola".to_vec(), None, None)
            .unwrap();
        let d = Document::from_bytes(next.to_bytes(SaveMode::Full).unwrap()).unwrap();
        let f = d.form_fields(1).unwrap();
        assert_eq!(f[0].values, ["María"]);
        for field in &f[1..] {
            assert_eq!(field.values, ["es"]);
            assert_eq!(field.choices[0].label, "España");
        }
        assert_eq!(d.attachment_bytes("datos.txt").unwrap(), b"hola");
        let rgb = d.renderer().render(1, 240).unwrap();
        assert!(
            rgb == expected.renderer().render(1, 240).unwrap(),
            "giro {rotation}"
        );
        assert!(rgb.as_raw().iter().filter(|&&b| b < 100).count() > 60);
    }
}

#[test]
fn shared_widget_on_two_pages_cannot_be_removed_from_just_one() {
    let d = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 90 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [6 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [7 0 R] >>".to_vec(),
        b"<< /FT /Btn /Kids [6 0 R 7 0 R] /T (Compartido) >>".to_vec(),
        b"<< /Subtype /Widget /Parent 5 0 R /Rect [3 3 12 12] /P 3 0 R >>".to_vec(),
        b"<< /Subtype /Widget /Parent 5 0 R /Rect [3 3 12 12] /P 4 0 R >>".to_vec(),
    ]))
    .unwrap();
    let mut edit = d.edit().unwrap();
    assert!(edit.remove_field(1, 0).is_err());
    edit.update_field(2, 0, FieldOptions::new("Ambas")).unwrap();
    let saved = edit.preview().unwrap();
    for n in 1..=2 {
        assert_eq!(saved.form_fields(n).unwrap()[0].name, "Ambas");
    }
}

#[test]
#[cfg(feature = "fonts")]
fn extend_external_form_preserving_indirect_fields_existing_font_and_da() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 250 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [5 0 R] >>".to_vec(),
        b"<< /Fields 6 0 R /DR 7 0 R /NeedAppearances true /DA (/CenF0 9 Tf 0 g) >>".to_vec(),
        b"<< /Subtype /Widget /Rect [20 10 140 30] /T (Anterior) /FT /Tx /V (Ana) >>".to_vec(),
        b"[5 0 R]".to_vec(),
        b"<< /Font 8 0 R >>".to_vec(),
        b"<< /CenF0 9 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_vec(),
    ]))
    .unwrap();
    let mut edit = doc.edit().unwrap();
    edit.set_text(1, 0, "Luisa").unwrap();
    edit.add_field(
        1,
        FieldOptions::new("Segundo"),
        Control::Text {
            rect: [10., 10., 140., 20.],
            value: "Mar".into(),
            max_length: None,
        },
    )
    .unwrap();
    let bytes = edit.to_bytes(SaveMode::Full).unwrap();
    let structure = String::from_utf8_lossy(&bytes);
    assert!(
        structure.contains("/CenF0 9 0 R")
            && structure.contains("/CenF1 ")
            && structure.contains("/NeedAppearances false")
    );
    let saved = Document::from_bytes(bytes).unwrap();
    let fields = saved.form_fields(1).unwrap();
    assert_eq!(fields[0].values, ["Luisa"]);
    assert_eq!(fields[1].values, ["Mar"]);
    let mut pages = saved.organize().unwrap();
    pages.duplicate_page(1).unwrap();
    let d = pages
        .preview()
        .unwrap()
        .with_text_field(2, 1, "Otra")
        .unwrap();
    assert_eq!(d.form_fields(1).unwrap()[1].values, ["Mar"]);
    assert_eq!(d.form_fields(2).unwrap()[1].values, ["Otra"]);
}

#[test]
fn attachment_budget_and_cancelled_design_leave_no_output() {
    use centollo_pdf::native::Options;
    let bytes = Document::blank(150., 100.)
        .unwrap()
        .to_pdf_bytes(SaveMode::Full)
        .unwrap();
    let d = Document::from_bytes_with(
        bytes,
        Options {
            surface_bytes: 32768,
            ..Options::default()
        },
    )
    .unwrap();
    let mut e = d.edit().unwrap();
    e.add_attachment("a.dat", vec![1; 16384], None, None)
        .unwrap();
    assert!(
        e.add_attachment("b.dat", vec![1; 16385], None, None)
            .is_err()
    );
    e.add_field(1, FieldOptions::new("Activo"), checkbox())
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("cancelado.pdf");
    let cells = std::cell::Cell::new(0);
    assert!(matches!(
        e.save_copy_with_cancel(&path, SaveMode::Full, || {
            cells.set(cells.get() + 1);
            cells.get() > 3
        }),
        Err(centollo_pdf::Error::Cancelled)
    ));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    assert_eq!(e.preview().unwrap().attachments().unwrap().len(), 1);
}

#[test]
fn radio_groups_obey_the_same_field_tree_limit_as_the_reader() {
    let mut edit = Document::blank(80., 60.).unwrap().edit().unwrap();
    let buttons = (0..256)
        .map(|i| ([1., 1., 10., 10.], format!("opt{i}")))
        .collect::<Vec<_>>();
    for n in 0..255 {
        edit.add_field(
            1,
            FieldOptions::new(format!("Grupo{n}")),
            Control::Radio {
                buttons: buttons.clone(),
                selected: None,
            },
        )
        .unwrap();
    }
    assert!(matches!(
        edit.add_field(
            1,
            FieldOptions::new("Otro"),
            Control::Radio {
                buttons,
                selected: None
            }
        ),
        Err(centollo_pdf::Error::Limit(_))
    ));
    edit.add_field(1, FieldOptions::new("Último"), checkbox())
        .unwrap();
    assert!(
        edit.add_field(1, FieldOptions::new("Fuera"), checkbox())
            .is_err()
    );
    assert!(edit.undo());
    edit.add_field(1, FieldOptions::new("Reemplazo"), checkbox())
        .unwrap();
}

#[test]
#[cfg(feature = "flate")]
fn optimized_output_retains_decoded_embedded_file_bytes() {
    let source = Document::blank(72., 72.).unwrap();
    let mut editor = source.edit().unwrap();
    let data = b"abc123".repeat(4096);
    editor
        .add_attachment("data.txt", data.clone(), None, None)
        .unwrap();
    let bytes = editor.to_bytes(SaveMode::Optimized).unwrap();
    assert!(bytes.len() < data.len());
    let copy = Document::from_bytes(bytes).unwrap();
    assert_eq!(copy.attachment_bytes("data.txt").unwrap(), data);
}
