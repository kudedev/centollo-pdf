#[allow(dead_code)]
mod support;
use centollo_pdf::{Document, Error, native::FieldKind};
use support::{pdf, stream};

fn form(mut fields: Vec<Vec<u8>>, count: usize) -> Document {
    let refs = (4..4 + count)
        .map(|id| format!("{id} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{refs}] >> >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Annots [{refs}] >>").into_bytes(),
    ];
    objects.append(&mut fields);
    Document::from_bytes(pdf(&objects)).unwrap()
}

fn ap(color: &str) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
        format!("{color} rg 0 0 10 10 re f").as_bytes(),
    )
}

#[test]
fn radio_widgets_inherit_value_without_as_and_keep_views_separate() {
    let doc=form(vec![
        b"<< /Subtype /Link /Rect [0 0 0 0] >>".to_vec(),
        b"<< /Subtype /Widget /Parent 7 0 R /Rect [0 0 20 20] /AP << /N << /Uno 8 0 R /Off 9 0 R >> >> >>".to_vec(),
        b"<< /Subtype /Widget /Parent 7 0 R /Rect [25 0 45 20] /AP << /N << /Dos 8 0 R /Off 9 0 R >> >> >>".to_vec(),
        b"<< /FT /Btn /Ff 49152 /T (plan) /V /Dos /Kids [5 0 R 6 0 R] >>".to_vec(),
        ap("0 1 0"),ap("1 0 0"),
    ],3);
    let fs = doc.form_fields(1).unwrap();
    assert_eq!(fs[0].annotation, 1);
    assert_eq!(fs[0].name, "plan");
    assert_eq!(fs[0].kind, FieldKind::Radio);
    assert_eq!(fs[0].bounds, [0., 40., 20., 60.]);
    assert!(!fs[0].checked && fs[1].checked);
    assert!(doc.with_button(1, 2, false).is_err());
    assert!(doc.with_button(1, 0, true).is_err());
    let original = doc.renderer().render(1, 160).unwrap();
    assert_eq!(original[(10, 50)].0, [255, 0, 0]);
    assert_eq!(original[(35, 50)].0, [0, 255, 0]);
    let changed = doc.with_button(1, 1, true).unwrap();
    let new = changed.form_fields(1).unwrap();
    assert!(new[0].checked && !new[1].checked);
    assert_eq!(new[1].values, ["Uno"]);
    let selected = changed.renderer().render(1, 160).unwrap();
    assert_eq!(selected[(10, 50)].0, [0, 255, 0]);
    assert_eq!(selected[(35, 50)].0, [255, 0, 0]);
    assert_eq!(doc.form_fields(1).unwrap(), fs);
    assert!(original == doc.renderer().render(1, 160).unwrap());
}

#[test]
fn controls_without_appearances_are_drawn_and_flags_enforced() {
    let doc = form(
        vec![
            b"<< /Subtype /Widget /Rect [5 5 35 35] /T (acepto) /FT /Btn /Ff 2 >>".to_vec(),
            b"<< /Subtype /Widget /Rect [40 5 70 35] /T (fijo) /FT /Btn /Ff 1 /V /Yes >>".to_vec(),
            b"<< /Subtype /Widget /Rect [80 5 110 35] /T (oculto) /FT /Btn /F 2 >>".to_vec(),
            b"<< /Subtype /Widget /Rect [115 5 145 35] /T (radio) /FT /Btn /Ff 32768 /V /Yes >>"
                .to_vec(),
        ],
        4,
    );
    let fields = doc.form_fields(1).unwrap();
    assert!(fields[0].required && fields[1].read_only && !fields[2].visible);
    assert!(doc.with_button(1, 1, false).is_err());
    assert!(doc.with_button(1, 8, false).is_err());
    let changed = doc.with_button(1, 0, true).unwrap();
    let initial = doc.renderer().render(1, 160).unwrap();
    let image = changed.renderer().render(1, 160).unwrap();
    assert!(initial != image);
    assert_eq!(image[(130, 40)].0, [0; 3]);
    assert_eq!(image[(80, 40)].0, [255; 3]);
    assert!(
        initial
            == changed
                .with_button(1, 0, false)
                .unwrap()
                .renderer()
                .render(1, 160)
                .unwrap()
    );
    let tile = changed
        .renderer()
        .render_region(1, 1., [10, 27, 19, 21])
        .unwrap();
    assert!(
        tile.enumerate_pixels()
            .all(|(x, y, p)| image[(10 + x, 27 + y)].0 == p.0)
    );
}

#[test]
fn choice_names_private_fields_cycles_and_signatures() {
    let doc=form(vec![
        b"<< /Subtype /Widget /Rect [0 0 60 15] /Parent 7 0 R /T (color) /FT /Ch /V [(b)(g)] /Opt [[(b)(Azul)] [(g)(Verde)] (Rojo)] >>".to_vec(),
        b"<< /Subtype /Widget /Rect [0 20 60 35] /FT /Tx /Ff 8192 /V (privado) >>".to_vec(),
        b"<< /Subtype /Widget /Rect [0 40 60 55] /FT /Sig /V << /Type /Sig >> >>".to_vec(),
        b"<< /T <FEFF004100F1> /Kids [4 0 R] >>".to_vec()
    ],3);
    let fs = doc.form_fields(1).unwrap();
    assert_eq!(fs[0].name, "Añ.color");
    assert_eq!(fs[0].values, ["b", "g"]);
    assert_eq!(fs[0].choices[1].label, "Verde");
    assert_eq!(fs[0].choices[2].value, "Rojo");
    assert!(fs[1].password && fs[1].values.is_empty());
    assert_eq!(fs[2].kind, FieldKind::Signature);
    assert!(fs[2].values.is_empty());
    assert!(doc.renderer().render(1, 160).is_ok());
    let cyclic = form(
        vec![b"<< /Subtype /Widget /Rect [0 0 1 1] /Parent 4 0 R >>".to_vec()],
        1,
    );
    assert!(matches!(
        cyclic.form_fields(1),
        Err(Error::Pdf("ciclo de campos"))
    ));
}

#[cfg(feature = "fonts")]
#[test]
fn single_line_text_replaces_only_the_view_and_never_executes_its_value() {
    let doc = form(
        vec![
            b"<< /Subtype /Widget /Rect [0 0 140 24] /Parent 5 0 R /AP << /N 6 0 R >> >>".to_vec(),
            b"<< /FT /Tx /T (Nombre) /V (Ana) /MaxLen 16 /Kids [4 0 R] >>".to_vec(),
            ap("1 0 0"),
        ],
        1,
    );
    let view = doc.with_text_field(1, 0, "José ) Tj ( ").unwrap();
    assert_eq!(doc.form_fields(1).unwrap()[0].values, ["Ana"]);
    assert_eq!(view.form_fields(1).unwrap()[0].values, ["José ) Tj ( "]);
    let image = view.renderer().render(1, 160).unwrap();
    assert!(image.enumerate_pixels().any(|(x, y, p)| x > 5
        && x < 132
        && y > 40
        && y < 55
        && p.0 == [0; 3]));
    assert_eq!(
        doc.renderer().render(1, 160).unwrap()[(3, 45)].0,
        [255, 0, 0]
    );
    assert!(view.with_text_field(1, 0, "a\nb").is_err());
    assert!(matches!(
        view.with_text_field(1, 0, "12345678901234567"),
        Err(Error::Limit("MaxLen"))
    ));
}

#[test]
#[cfg(feature = "fonts")]
fn choice_uses_the_export_value_and_displays_its_label() {
    let doc=form(vec![
        b"<< /Subtype /Widget /Rect [0 0 140 24] /T (color) /FT /Ch /Ff 131072 /V (a) /Opt [[(a)(Azul)] [(b)(Verde)]] /AP << /N 5 0 R >> >>".to_vec(),
        ap("1 0 0")
    ],1);
    let view = doc.with_choice(1, 0, "b").unwrap();
    assert!(doc.with_choice(1, 0, "Verde").is_err());
    assert_eq!(doc.form_fields(1).unwrap()[0].values, ["a"]);
    assert_eq!(view.form_fields(1).unwrap()[0].values, ["b"]);
    let reference = form(
        vec![b"<< /Subtype /Widget /Rect [0 0 140 24] /FT /Tx /V (Verde) >>".to_vec()],
        1,
    );
    assert!(
        reference.renderer().render(1, 160).unwrap() == view.renderer().render(1, 160).unwrap()
    );
}

#[test]
#[cfg(all(feature = "fonts", feature = "write"))]
fn multiline_edits_preserve_blank_lines_and_both_appearances() {
    let doc=form(vec![b"<< /Subtype /Widget /Rect [2 2 145 58] /FT /Tx /Ff 4096 /T (Info) /V (Ana) /MaxLen 32 >>".to_vec()],1);
    let mut editor = doc.edit().unwrap();
    assert!(editor.set_text(1, 0, &"\n".repeat(64)).is_err());
    editor.set_text(1, 0, "Uno\r\n\r\nDos").unwrap();
    let preview = editor.preview().unwrap();
    let fields = preview.form_fields(1).unwrap();
    assert_eq!(fields[0].values, ["Uno\n\nDos"]);
    let img = preview.renderer().render(1, 160).unwrap();
    for y in [4..19, 42..56] {
        assert!(
            img.enumerate_pixels()
                .any(|(x, r, p)| x > 5 && x < 120 && y.contains(&r) && p.0[0] < 100)
        );
    }
    assert!(editor.undo());
    assert_eq!(
        editor.preview().unwrap().form_fields(1).unwrap()[0].values,
        ["Ana"]
    );
}

#[cfg(all(feature = "write", feature = "fonts"))]
#[test]
fn multi_and_rich_fields_survive_both_save_modes() {
    use centollo_pdf::write::{RichRun, SaveMode};
    let d=form(vec![
        b"<< /Subtype /Widget /Rect [2 2 72 56] /T (lista) /FT /Ch /Ff 2097152 /Opt [(a) (b) (c)] >>".to_vec(),
        b"<< /Subtype /Widget /Rect [75 2 159 56] /T (texto) /FT /Tx /Ff 33554432 /MaxLen 20 >>".to_vec()
    ],2);
    let mut e = d.edit().unwrap();
    assert!(e.set_choices(1, 0, &["x"]).is_err());
    assert!(e.set_choices(1, 0, &["b", "b"]).is_err());
    e.set_choices(1, 0, &["c", "a"]).unwrap();
    let runs = [
        RichRun {
            text: "ABC & ".into(),
            bold: true,
            color: [255, 0, 0],
            ..Default::default()
        },
        RichRun {
            text: "<X>".into(),
            italic: true,
            color: [0, 0, 255],
            ..Default::default()
        },
    ];
    e.set_rich_text(1, 1, &runs).unwrap();
    for m in [SaveMode::Incremental, SaveMode::Full] {
        let b = e.to_bytes(m).unwrap();
        assert!(b.windows(3).any(|x| x == b"/RV"));
        for key in [b"/R1 ", b"/R2 "] {
            assert!(
                b.windows(5)
                    .any(|w| w.starts_with(key) && w[4].is_ascii_digit())
            );
        }
        let doc = Document::from_bytes(b).unwrap();
        let fs = doc.form_fields(1).unwrap();
        assert_eq!(fs[0].values, ["a", "c"]);
        assert_eq!(fs[1].values, ["ABC & <X>"]);
        let im = doc.renderer().render(1, 480).unwrap();
        assert!(
            im.enumerate_pixels()
                .any(|(_, _, p)| p.0[0] > 220 && p.0[1] < 40)
        );
        assert!(
            im.enumerate_pixels()
                .any(|(_, _, p)| p.0[2] > 220 && p.0[1] < 40)
        );
    }
    assert!(e.undo());
    assert!(
        e.preview().unwrap().form_fields(1).unwrap()[1]
            .values
            .is_empty()
    );
    assert!(e.redo());
    e.set_choices(1, 0, &[]).unwrap();
    assert!(
        e.preview().unwrap().form_fields(1).unwrap()[0]
            .values
            .is_empty()
    );
}

#[cfg(all(feature = "write", feature = "fonts"))]
#[test]
fn rich_text_lines_keep_styles_and_widget_flags() {
    use centollo_pdf::write::{RichRun, SaveMode};
    let doc = form(
        vec![
            b"<< /Subtype /Widget /Rect [2 2 150 66] /T (multi) /FT /Tx /Ff 33558528 >>".to_vec(),
            b"<< /Subtype /Widget /Rect [2 67 150 79] /T (single) /FT /Tx /Ff 33554432 >>".to_vec(),
        ],
        2,
    );
    let runs = [
        RichRun {
            text: "Arriba <&>\r".into(),
            bold: true,
            color: [255, 0, 0],
            ..Default::default()
        },
        RichRun {
            text: "\nAbajo".into(),
            italic: true,
            color: [0, 0, 255],
            ..Default::default()
        },
    ];
    let mut e = doc.edit().unwrap();
    let overflow = RichRun {
        text: "\n".repeat(64),
        ..Default::default()
    };
    assert!(e.set_rich_text(1, 0, &[overflow]).is_err());
    assert!(e.set_rich_text(1, 1, &runs).is_err());
    e.set_rich_text(1, 0, &runs).unwrap();
    for mode in [SaveMode::Full, SaveMode::Incremental] {
        let d = Document::from_bytes(e.to_bytes(mode).unwrap()).unwrap();
        assert_eq!(d.form_fields(1).unwrap()[0].values, ["Arriba <&>\nAbajo"]);
        let im = d.renderer().render(1, 480).unwrap();
        let red = im
            .enumerate_pixels()
            .filter(|(_, _, p)| p.0[0] > 210 && p.0[1] < 40)
            .map(|(_, y, _)| y)
            .max()
            .unwrap();
        let blue = im
            .enumerate_pixels()
            .filter(|(_, _, p)| p.0[2] > 210 && p.0[1] < 40)
            .map(|(_, y, _)| y)
            .min()
            .unwrap();
        assert!(red < blue);
    }
}

#[path = "forms/reading.rs"]
mod reading;
#[cfg(feature = "write")]
#[path = "forms/saving.rs"]
mod saving;
