#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::{
    Document, Error,
    write::{Image, SaveMode, Style},
};
use std::fs;
use support::pdf;

fn style() -> Style {
    Style {
        color: [255, 0, 0],
        opacity: 1.,
        author: "Ana (España) 文".into(),
    }
}

#[test]
fn blank_two_revisions_and_full_copy() {
    let original = Document::blank(180., 120.)
        .unwrap()
        .to_pdf_bytes(SaveMode::Incremental)
        .unwrap();
    let mut edit = Document::from_bytes(original.clone())
        .unwrap()
        .edit()
        .unwrap();
    edit.highlight(1, [10., 18., 45., 12.], style()).unwrap();
    edit.note(1, [80., 20., 20., 18.], "Texto (prueba) 文 \\ %", style())
        .unwrap();
    edit.ink(1, &[[5., 60.], [50., 90.], [55., 70.]], 3., style())
        .unwrap();
    #[cfg(feature = "fonts")]
    edit.text(1, [100., 50., 65., 25.], "Áé ) Tj (", 11., style())
        .unwrap();
    let bytes = edit.to_bytes(SaveMode::Incremental).unwrap();
    assert!(bytes.starts_with(&original));
    let reopened = Document::from_bytes(bytes.clone()).unwrap();
    let notes = reopened.annotations(1).unwrap();
    assert_eq!(notes.len(), 3 + usize::from(cfg!(feature = "fonts")));
    assert_eq!(notes[0].kind, "Highlight");
    assert_eq!(notes[0].bounds, [10., 18., 55., 30.]);
    assert_eq!(notes[1].contents.as_deref(), Some("Texto (prueba) 文 \\ %"));
    assert_eq!(notes[2].author.as_deref(), Some("Ana (España) 文"));
    let image = reopened.renderer().render(1, 180).unwrap();
    assert_eq!(image[(20, 23)].0, [255, 0, 0]);
    assert_eq!(image[(0, 0)].0, [255; 3]);
    assert_eq!(image[(49, 89)].0, [255, 0, 0]);
    let mut edit = reopened.edit().unwrap();
    edit.rotate_page(1, 90).unwrap();
    let next = edit.to_bytes(SaveMode::Incremental).unwrap();
    assert!(next.starts_with(&bytes));
    let second = Document::from_bytes(next).unwrap();
    assert_eq!(second.page_size(1).unwrap(), [120., 180.]);
    let compact = second.to_pdf_bytes(SaveMode::Full).unwrap();
    assert_eq!(compact.windows(9).filter(|v| *v == b"startxref").count(), 1);
    let full = Document::from_bytes(compact).unwrap();
    assert_eq!(full.annotations(1).unwrap(), second.annotations(1).unwrap());
    assert!(full.renderer().render(1, 180).unwrap() == second.renderer().render(1, 180).unwrap());
}

#[test]
fn transparent_image_crop_rotation_and_shared_page_resources() {
    for rotation in [0, 90, 180, 270] {
        let pages=vec![
          b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
          format!("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [-10 -10 120 120] /CropBox [10 15 110 115] /Rotate {rotation} /Resources 5 0 R >>").into_bytes(),
          b"<< /Type /Page /Parent 2 0 R /Annots 6 0 R /Contents 7 0 R >>".to_vec(),
          b"<< /Type /Page /Parent 2 0 R /Annots 6 0 R /Contents 7 0 R >>".to_vec(),
          b"<< /XObject << >> >>".to_vec(),b"[]".to_vec(),
          support::stream("",b"0.5 0 0 0.5 0 0 cm 0 0 2 2 re W n")
        ];
        let doc = Document::from_bytes(pdf(&pages)).unwrap();
        let image = Image::rgba(
            2,
            2,
            vec![255, 0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 128, 0, 0, 255, 255],
        )
        .unwrap();
        let mut edit = doc.edit().unwrap();
        edit.image(1, [15., 15., 40., 40.], image.clone(), 0.)
            .unwrap();
        edit.image(
            1,
            [60., 60., 30., 30.],
            image.cropped([1, 1, 1, 1]).unwrap(),
            90.,
        )
        .unwrap();
        edit.highlight(1, [55., 8., 12., 16.], style()).unwrap();
        let raw = edit.to_bytes(SaveMode::Incremental).unwrap();
        assert_eq!(raw.windows(6).filter(|v| *v == b"/SMask").count(), 1);
        let saved = Document::from_bytes(raw).unwrap();
        let out = saved.renderer().render(1, 100).unwrap();
        assert_eq!(out[(23, 23)].0, [255, 0, 0], "rotation {rotation}");
        assert_eq!(out[(46, 23)].0, [255; 3]);
        assert_eq!(out[(46, 46)].0, [0, 0, 255]);
        assert_eq!(out[(23, 46)].0, [127, 255, 127]);
        assert_eq!(out[(74, 74)].0, [0, 0, 255]);
        assert_eq!(out[(61, 12)].0, [255, 0, 0]);
        assert_eq!(saved.annotations(1).unwrap()[0].bounds, [55., 8., 67., 24.]);
        assert!(saved.annotations(2).unwrap().is_empty());
        assert!(saved.renderer().render(2, 100).unwrap() == doc.renderer().render(2, 100).unwrap());
    }
}

#[test]
fn cancellation_existing_paths_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("á.pdf");
    let source = Document::blank(100., 100.).unwrap();
    let mut edit = source.edit().unwrap();
    edit.note(1, [5., 5., 8., 8.], "Nota", style()).unwrap();
    assert!(edit.undo() && !edit.undo());
    assert!(edit.preview().unwrap().annotations(1).unwrap().is_empty());
    assert!(edit.redo() && edit.undo());
    edit.rotate_page(1, 180).unwrap();
    assert!(!edit.redo());
    let ticks = std::cell::Cell::new(0);
    let result = edit.save_copy_with_cancel(&path, SaveMode::Incremental, || {
        ticks.set(ticks.get() + 1);
        ticks.get() == 5
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    edit.save_copy(&path, SaveMode::Full).unwrap();
    let original = fs::read(&path).unwrap();
    assert!(
        matches!(Document::open(&path).unwrap().save_copy(&path),Err(Error::Io(e)) if e.kind()==std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(
        edit.image(
            1,
            [0., 0., 1., 1.],
            Image::rgb(1, 1, vec![0; 3]).unwrap(),
            f64::NAN
        )
        .is_err()
    );
    assert!(Image::rgba(usize::MAX, usize::MAX, vec![]).is_err());
    assert!(edit.highlight(1, [0., 0., -1., 1.], style()).is_err());
    assert!(edit.rotate_page(1, 20).is_err());
    assert!(edit.rotate_page(2, 90).is_err());
}

#[test]
fn signed_encrypted_and_repaired_sources_cannot_be_rewritten() {
    for flags in ["/SigFlags 3", "/XFA (xml)", "/Fields [4 0 R]"] {
        let data = pdf(&[
            format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << {flags} >> >>").into_bytes(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 10 10] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
            b"<< /FT /Sig /V << /Type /Sig >> >>".to_vec(),
        ]);
        assert!(matches!(
            Document::from_bytes(data).unwrap().edit(),
            Err(Error::Unsupported(_))
        ));
    }
    #[cfg(feature = "passwords")]
    assert!(matches!(
        Document::from_bytes(include_bytes!("data/standard-r4.pdf").to_vec())
            .unwrap()
            .edit(),
        Err(Error::Unsupported(_))
    ));
    let bytes = Document::blank(44., 44.)
        .unwrap()
        .to_pdf_bytes(SaveMode::Full)
        .unwrap();
    let mut data = bytes;
    let pos = data.windows(5).position(|s| s == b"xref\n").unwrap();
    let start = data.windows(9).rposition(|s| s == b"startxref").unwrap();
    data.truncate(start);
    data.extend(format!("startxref\n{}\n%%EOF\n", pos + 1).bytes());
    let repaired = Document::from_misaligned_xref(data, Default::default()).unwrap();
    assert!(matches!(repaired.edit(), Err(Error::Unsupported(_))));
}

#[test]
fn acroform_views_persist_across_modes_and_undo() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R 6 0 R 7 0 R] /NeedAppearances true >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 220 160] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R 6 0 R 8 0 R 9 0 R] >>".to_vec(),
        b"<< /Subtype /Widget /Rect [10 10 30 30] /FT /Btn /T (Option) /V /Off >>".to_vec(),
        b"<< /Subtype /Widget /Rect [10 50 150 70] /FT /Tx /T (Nombre) /V (Ana) >>".to_vec(),
        b"<< /Subtype /Widget /Rect [10 80 150 100] /FT /Ch /T (Color) /Opt [[(g)(Verde)] [(b)(Azul)]] /V (g) /I [0] >>".to_vec(),
        b"<< /FT /Btn /T (Grupo) /Ff 32768 /Kids [8 0 R 9 0 R] /V /Uno >>".to_vec(),
        b"<< /Subtype /Widget /Rect [10 110 30 130] /Parent 7 0 R /AP << /N << /Uno 10 0 R /Off 11 0 R >> >> >>".to_vec(),
        b"<< /Subtype /Widget /Rect [40 110 60 130] /Parent 7 0 R /AP << /N << /Dos 10 0 R /Off 11 0 R >> >> >>".to_vec(),
        support::stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]",b"0 1 0 rg 0 0 1 1 re f"),
        support::stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]",b"1 0 0 rg 0 0 1 1 re f"),
    ])).unwrap();
    let staged = doc.with_button(1, 0, true).unwrap();
    let mut edit = staged.edit().unwrap();
    edit.set_button(1, 4, true).unwrap();
    assert!(edit.undo());
    assert!(edit.preview().unwrap().form_fields(1).unwrap()[3].checked);
    assert!(edit.redo());
    #[cfg(feature = "fonts")]
    {
        edit.set_text(1, 1, "José (pdf) \\").unwrap();
        edit.set_choice(1, 2, "b").unwrap();
    }
    for mode in [SaveMode::Incremental, SaveMode::Full] {
        let saved = Document::from_bytes(edit.to_bytes(mode).unwrap()).unwrap();
        let fields = saved.form_fields(1).unwrap();
        assert!(fields[0].checked);
        assert!(fields[4].checked && !fields[3].checked);
        assert_eq!(fields[3].values, ["Dos"]);
        let im = saved.renderer().render(1, 220).unwrap();
        assert_eq!(im[(15, 40)].0, [255, 0, 0]);
        assert_eq!(im[(45, 40)].0, [0, 255, 0]);
        #[cfg(feature = "fonts")]
        {
            assert_eq!(fields[1].values, ["José (pdf) \\"]);
            assert_eq!(fields[2].values, ["b"]);
            let expected = staged
                .with_button(1, 4, true)
                .unwrap()
                .with_text_field(1, 1, "José (pdf) \\")
                .unwrap()
                .with_choice(1, 2, "b")
                .unwrap();
            assert!(im == expected.renderer().render(1, 220).unwrap());
        }
    }
    assert!(!doc.form_fields(1).unwrap()[0].checked);
}

#[test]
fn shared_image_is_encoded_once_and_distinct_rotations_are_preserved() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 64 64] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Rotate 90 >>".to_vec(),
    ]))
    .unwrap();
    let image = Image::rgb(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap();
    let mut editor = doc.edit().unwrap();
    for n in 1..=2 {
        editor
            .image(n, [12., 12., 40., 40.], image.clone(), (n - 1) as f64 * 90.)
            .unwrap();
    }
    let data = editor.to_bytes(SaveMode::Full).unwrap();
    assert_eq!(data.windows(6).filter(|s| *s == b"/Image").count(), 1);
    let doc = Document::from_bytes(data).unwrap();
    let mut r = doc.renderer();
    let first = r.render(1, 64).unwrap();
    assert_eq!(first[(20, 32)].0, [255, 0, 0]);
    assert_eq!(first[(44, 32)].0, [0, 0, 255]);
    let second = r.render(2, 64).unwrap();
    assert_eq!(second[(32, 20)].0, [255, 0, 0]);
    assert_eq!(second[(32, 44)].0, [0, 0, 255]);
}

#[test]
fn partial_form_keeps_unedited_appearances_requested() {
    let source = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R] /NeedAppearances true >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
        b"<< /Subtype /Widget /Rect [10 10 30 30] /FT /Btn /T (A) /V /Off >>".to_vec(),
        b"<< /Subtype /Widget /Rect [40 10 60 30] /FT /Btn /T (B) /V /Off >>".to_vec()
    ])).unwrap();
    let mut edit = source.edit().unwrap();
    edit.set_button(1, 0, true).unwrap();
    let bytes = edit.to_bytes(SaveMode::Full).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/NeedAppearances true"));
    edit.set_button(1, 1, true).unwrap();
    let bytes = edit.to_bytes(SaveMode::Full).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/NeedAppearances false"));
}

#[test]
fn output_limits_leave_no_partial_copies() {
    use centollo_pdf::native::Options;
    let original = Document::blank(80., 40.)
        .unwrap()
        .to_pdf_bytes(SaveMode::Full)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("copy.pdf");
    for options in [
        Options {
            file_bytes: original.len() as u64 + 2,
            ..Options::default()
        },
        Options {
            surface_bytes: 512,
            ..Options::default()
        },
    ] {
        let source = Document::from_bytes_with(original.clone(), options).unwrap();
        let mut edit = source.edit().unwrap();
        for x in [0., 20.] {
            edit.image(
                1,
                [x, 1., 10., 10.],
                Image::rgb(10, 10, vec![255; 300]).unwrap(),
                0.,
            )
            .unwrap();
        }
        assert!(edit.save_copy(&output, SaveMode::Incremental).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[test]
fn nonzero_generations_and_versions_survive_serialization() {
    let data = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 7 R] /MediaBox [0 0 50 30] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Private /A#20B#23C >>".to_vec(),
    ]);
    let s = String::from_utf8(data)
        .unwrap()
        .replace("3 0 obj", "3 7 obj")
        .replace("00000 n \ntrailer", "00007 n \ntrailer");
    for version in ["1.3", "2.0"] {
        let data = s.replace("1.7", version).into_bytes();
        let doc = Document::from_bytes(data.clone()).unwrap();
        assert_eq!(doc.to_pdf_bytes(SaveMode::Incremental).unwrap(), data);
        let mut edit = doc.edit().unwrap();
        edit.highlight(1, [5., 5., 8., 8.], style()).unwrap();
        for mode in [SaveMode::Incremental, SaveMode::Full] {
            let bytes = edit.to_bytes(mode).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains("3 7 obj") && text.contains("/A#20B#23C"));
            if version == "2.0" {
                assert!(text.starts_with("%PDF-2.0"));
            } else {
                assert!(text.contains("/Version /1.4"));
            }
            assert_eq!(
                Document::from_bytes(bytes)
                    .unwrap()
                    .annotations(1)
                    .unwrap()
                    .len(),
                1
            );
        }
    }
}

#[test]
fn hybrid_references_and_three_saves_keep_the_page_and_image() {
    use std::io::Write;
    // La tabla clásica marca el catálogo como libre. Su referencia está en el
    // flujo suplementario y el diccionario se encuentra en el ObjStm.
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut positions = Vec::new();
    let packed = b"1 0 << /Type /Catalog /Pages 2 0 R >>";
    for (i, body) in [
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 90 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << >> >>".to_vec(),
        support::stream("/Type /ObjStm /N 1 /First 4", packed),
        support::stream(
            "/Type /XRef /Size 6 /Root 1 0 R /Index [1 1] /W [1 4 1]",
            &[2, 0, 0, 0, 4, 0],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        positions.push(bytes.len());
        writeln!(bytes, "{} 0 obj", i + 2).unwrap();
        bytes.extend(body);
        writeln!(bytes, "\nendobj").unwrap();
    }
    let table = bytes.len();
    writeln!(bytes, "xref\n0 6\n0000000000 65535 f \n0000000000 00000 f ").unwrap();
    for pos in &positions {
        writeln!(bytes, "{pos:010} 00000 n ").unwrap();
    }
    writeln!(
        bytes,
        "trailer\n<< /Size 6 /Root 1 0 R /XRefStm {} >>\nstartxref\n{table}\n%%EOF",
        positions[3]
    )
    .unwrap();
    let mut doc = Document::from_bytes(bytes).unwrap();

    for (i, mode) in [SaveMode::Incremental, SaveMode::Incremental, SaveMode::Full]
        .into_iter()
        .enumerate()
    {
        let mut edit = doc.edit().unwrap();
        if i == 0 {
            edit.image(
                1,
                [10., 10., 20., 20.],
                Image::rgba(1, 1, vec![255, 0, 0, 128]).unwrap(),
                0.,
            )
            .unwrap();
            edit.note(1, [50., 15., 12., 12.], "Firma gráfica", style())
                .unwrap();
            edit.rotate_page(1, 90).unwrap();
        } else {
            edit.note(1, [48., 75., 5., 5.], "Nota adicional", style())
                .unwrap();
        }
        let bytes = edit.to_bytes(mode).unwrap();
        if mode == SaveMode::Full {
            let text = String::from_utf8_lossy(&bytes);
            for label in ["/XRefStm", "/Prev", "/ObjStm"] {
                assert!(!text.contains(label));
            }
        }
        doc = Document::from_bytes(bytes).unwrap();
        assert_eq!(doc.page_size(1).unwrap(), [60., 90.]);
        let notes = doc.annotations(1).unwrap();
        assert_eq!(notes[0].contents.as_deref(), Some("Firma gráfica"));
        assert_eq!(notes.len(), i + 1);
        let image = doc.renderer().render(1, 90).unwrap();
        assert_eq!(image[(40, 20)].0, [255, 127, 127]);
    }
}

#[test]
fn stale_input_and_destination_race_cannot_replace_user_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.pdf");
    Document::blank(28., 36.).unwrap().save_copy(&path).unwrap();
    let source = Document::open(&path).unwrap();
    let new_contents = b"another version";
    fs::write(&path, new_contents).unwrap();
    let copy = dir.path().join("copy.pdf");
    source.save_copy(&copy).unwrap();
    assert_eq!(
        Document::open(&copy).unwrap().page_size(1).unwrap(),
        [28., 36.]
    );
    assert_eq!(fs::read(path).unwrap(), new_contents);
    let race = dir.path().join("race.pdf");
    let edit = source.edit().unwrap();
    let result = edit.save_copy_with_cancel(&race, SaveMode::Full, || {
        if !race.exists() && fs::read_dir(dir.path()).unwrap().count() == 3 {
            fs::write(&race, new_contents).unwrap();
        }
        false
    });
    assert!(matches!(result, Err(Error::Io(_))));
    assert_eq!(fs::read(race).unwrap(), new_contents);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn recover_only_a_missing_eof_and_block_all_writes() {
    let src = Document::blank(80., 160.)
        .unwrap()
        .to_pdf_bytes(SaveMode::Full)
        .unwrap();
    let recover = |x: Vec<u8>| Document::from_missing_eof(x, Default::default());
    assert!(recover(src.clone()).is_err());
    let clipped = src.trim_ascii_end().strip_suffix(b"%%EOF").unwrap();
    let incomplete = Document::from_bytes(clipped.to_vec()).unwrap();
    assert!(incomplete.is_repaired() && incomplete.edit().is_err());
    let doc = recover(clipped.to_vec()).unwrap();
    assert_eq!(doc.page_size(1).unwrap(), [80., 160.]);
    assert!(doc.edit().is_err());
    assert!(recover([clipped, b"junk"].concat()).is_err());
    assert!(recover([clipped, b"\nstartxref\n0"].concat()).is_err());
}

#[test]
fn editor_object_output_preserves_references_and_both_revision_formats() {
    use centollo_pdf::native::structure::{Id, ObjectWriter, Value};
    let bytes = support::scene(&[b"0 g 0 0 1 1 re f"], false);
    let doc = Document::from_bytes(bytes.clone()).unwrap();
    let index = doc.objects().unwrap();
    let rev = index.revision();
    let max = rev.size as u32;
    let mut full = ObjectWriter::full("1.7", 1 << 20).unwrap();
    for id in index.ids() {
        let obj = index.get(id).unwrap();
        full.object(id, obj.value, obj.stream.map(|r| &bytes[r]))
            .unwrap();
    }
    let base = full.finish(index.trailer(), max).unwrap();
    let original = Document::from_bytes(base.clone()).unwrap();
    let first = original.objects().unwrap();
    let offset = first.revision().startxref;
    for stream in [false, true] {
        let mut suffix = ObjectWriter::increment(&base, offset, stream, 1 << 20).unwrap();
        suffix
            .object(
                Id(5, 0),
                Value::Dict(Default::default()),
                Some(b"1 0 0 rg 0 0 16 8 re f"),
            )
            .unwrap();
        let delta = suffix.finish(first.trailer(), max).unwrap();
        let fresh = Document::from_bytes([base.as_slice(), &delta].concat()).unwrap();
        assert_eq!(fresh.objects().unwrap().revision().depth, 2);
        assert_eq!(fresh.objects().unwrap().revision().stream, stream);
        assert_eq!(
            fresh.renderer().render(1, 16).unwrap()[(3, 4)].0,
            [255, 0, 0]
        );
    }
    assert!(ObjectWriter::full("1.7\ntrailer", 1024).is_err());
    assert!(ObjectWriter::full("1.7", 4).is_err());
    let mut invalid = ObjectWriter::full("1.7", 4096).unwrap();
    invalid.object(Id(1, 0), Value::Null, None).unwrap();
    assert!(invalid.object(Id(1, 1), Value::Null, None).is_err());
}

#[test]
fn displaced_single_table_stays_read_only_even_when_far_from_startxref() {
    let mut source = support::scene(&[b"0 g 0 0 1 1 re f"], false);
    let pos = source.windows(9).rposition(|w| w == b"startxref").unwrap();
    source.truncate(pos);
    source.extend(b"startxref\n17\n%%EOF\n");
    let clean = Document::from_unique_xref(source.clone(), Default::default()).unwrap();
    assert!(clean.is_repaired() && clean.objects().is_err() && clean.edit().is_err());
    source.splice(pos..pos, b"\nxref\n".iter().copied());
    assert!(Document::from_unique_xref(source, Default::default()).is_err());
}

#[test]
#[cfg(feature = "flate")]
fn missing_eof_after_a_single_xref_stream_requires_the_exact_offset() {
    let source = Document::from_bytes(support::scene(&[b"0 g ", b"0 0 ", b"1 1 ", b"re f"], true))
        .unwrap()
        .to_pdf_bytes(SaveMode::Optimized)
        .unwrap();
    let clipped = source.trim_ascii_end().strip_suffix(b"%%EOF").unwrap();
    assert!(clipped.windows(5).any(|s| s == b"/XRef"));
    let recovered = Document::from_missing_eof(clipped.to_vec(), Default::default()).unwrap();
    assert_eq!(recovered.page_size(1).unwrap(), [16., 8.]);
    assert!(recovered.is_repaired() && recovered.edit().is_err());
    let marker = clipped.windows(9).rposition(|v| v == b"startxref").unwrap();
    for suffix in [b"startxref\n1".as_slice(), b"startxref\n0\nstartxref\n1"] {
        assert!(
            Document::from_missing_eof([&clipped[..marker], suffix].concat(), Default::default())
                .is_err()
        );
    }
}

#[path = "writing/history.rs"]
mod history;
