#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::{Document, Error, native::Destination};
use std::fs;
use support::{pdf, stream};

fn sample(color: &str) -> Document {
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R /Names << /Dests << /Names [(final) [4 0 R /Fit]] >> >> /Dests << /inicio [3 0 R /Fit] >> /OpenAction [4 0 R /Fit] /PageLabels << /Nums [0 << /P (Hoja-) /S /r /St 3 >>] >> >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [-10 -10 110 110] /CropBox [0 0 100 80] /Resources 5 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Annots [8 0 R 12 0 R 13 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 7 0 R /Annots [14 0 R] >>".to_vec(),
        b"<< /XObject << /Square 15 0 R >> >>".to_vec(),
        stream("",b"q 80 0 0 60 10 10 cm /Square Do Q"),
        stream("",b"0 1 0 rg 10 10 80 60 re f % MARCA_UNICA_2"),
        b"<< /Type /Annot /Subtype /Link /Rect [2 3 8 10] /Border [0 0 0] /Dest [4 0 R /XYZ 1 2 null] /P 3 0 R >>".to_vec(),
        b"<< /Type /Outlines /First 10 0 R /Last 10 0 R /Count 2 >>".to_vec(),
        b"<< /Title (Primera) /Parent 9 0 R /Dest [3 0 R /Fit] /First 11 0 R /Last 11 0 R /Count 1 >>".to_vec(),
        b"<< /Title (Ultima) /Parent 10 0 R /A << /S /GoTo /D (final) >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Link /Rect [2 11 8 16] /Border [0 0 0] /A << /S /GoTo /D (final) >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Link /Rect [2 18 8 24] /Border [0 0 0] /A << /S /URI /URI (https://example.org) >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Link /Rect [2 3 8 10] /Border [0 0 0] /Dest /inicio >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << >>",format!("{color} rg 0 0 1 1 re f").as_bytes()),
    ])).unwrap()
}
fn target(doc: &Document, dest: Option<Destination>) -> usize {
    let id = match dest.unwrap() {
        Destination::Page(id) => id,
        Destination::Named(s) => doc.named_destination(&s).unwrap().unwrap(),
        _ => panic!("destino no local"),
    };
    doc.page_number(id).unwrap()
}

#[test]
fn rearrange_keeps_labels_and_link_targets_and_extracts_only_reachable_pages() {
    let doc = sample("1 0 0");
    let mut edit = doc.organize().unwrap();
    edit.move_page(2, 1).unwrap();
    let copy = edit.preview().unwrap();
    assert_eq!(copy.page_label(1).unwrap(), "Hoja-iv");
    assert_eq!(copy.page_label(2).unwrap(), "Hoja-iii");
    assert_eq!(
        target(&copy, copy.annotations(1).unwrap()[0].destination.clone()),
        2
    );
    for a in &copy.annotations(2).unwrap()[..2] {
        assert_eq!(target(&copy, a.destination.clone()), 1);
    }
    let marks = copy.bookmarks().unwrap();
    assert_eq!(target(&copy, marks[0].destination.clone()), 2);
    assert_eq!(marks[1].depth, 1);
    assert_eq!(target(&copy, marks[1].destination.clone()), 1);
    edit.remove_page(1).unwrap();
    let bytes = edit.to_bytes().unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("MARCA_UNICA_2"));
    let one = Document::from_bytes(bytes).unwrap();
    assert_eq!(one.annotations(1).unwrap().len(), 1);
    assert!(matches!(
        one.annotations(1).unwrap()[0].destination,
        Some(Destination::Uri(_))
    ));
    assert_eq!(one.bookmarks().unwrap().len(), 1);
    assert_eq!(one.named_destination("final").unwrap(), None);
    assert!(edit.remove_page(1).is_err());
    assert!(edit.undo() && edit.undo());
    assert_eq!(edit.preview().unwrap().page_label(1).unwrap(), "Hoja-iii");
    assert!(edit.redo());
    edit.duplicate_page(2).unwrap();
    assert!(!edit.redo());
    assert_eq!(edit.preview().unwrap().annotations(3).unwrap().len(), 3);
    let last = doc.extract_pages(&[2]).unwrap();
    assert_eq!(last.bookmarks().unwrap()[0].title, "Ultima");
    assert_eq!(last.bookmarks().unwrap()[0].depth, 0);
    assert!(last.annotations(1).unwrap().is_empty());
}

#[test]
fn merge_distinct_documents_with_colliding_object_ids_and_names() {
    let a = sample("1 0 0");
    let b = sample("0 0 1");
    let mut edit = a.organize().unwrap();
    edit.insert_document(2, &b).unwrap();
    edit.insert_blank(3, 60., 80.).unwrap();
    let merged = edit.preview().unwrap();
    assert_eq!(merged.page_count(), 5);
    assert_eq!(merged.page_label(3).unwrap(), "3");
    assert_eq!(merged.page_size(3).unwrap(), [60., 80.]);
    let mut r = merged.renderer();
    for (n, color) in [[255, 0, 0], [0, 0, 255], [255; 3], [0, 255, 0], [0, 255, 0]]
        .into_iter()
        .enumerate()
    {
        assert_eq!(r.render(n + 1, 100).unwrap()[(42, 40)].0, color);
    }
    let marks = merged.bookmarks().unwrap();
    assert_eq!(marks.len(), 4);
    for (n, expected) in [1, 5, 2, 4].into_iter().enumerate() {
        assert_eq!(target(&merged, marks[n].destination.clone()), expected);
    }
    for (n, expected) in [(1, 5), (2, 4), (4, 2), (5, 1)] {
        assert_eq!(
            target(
                &merged,
                merged.annotations(n).unwrap()[0].destination.clone()
            ),
            expected
        );
    }
    assert_eq!(
        merged
            .page_number(merged.named_destination("final_2").unwrap().unwrap())
            .unwrap(),
        4
    );
    assert_eq!(a.page_count(), 2);
    assert_eq!(b.page_count(), 2);
}

#[test]
fn crop_respects_inherited_rotation_user_unit_and_display_origin() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [-15 -10 65 40] /CropBox [-10 -5 60 35] /Rotate 90 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /UserUnit 2 /Contents 4 0 R >>".to_vec(),
        stream("",b"1 0 0 rg -10 -5 18 10 re f"),
    ])).unwrap();
    let mut edit = doc.organize().unwrap();
    assert_eq!(edit.page_size(1).unwrap(), [80., 140.]);
    edit.crop_page(1, [0., 0., 20., 36.]).unwrap();
    edit.duplicate_page(1).unwrap();
    edit.reset_crop(2).unwrap();
    edit.rotate_page(2, -90).unwrap();
    edit.crop_page(2, [0., 60., 36., 20.]).unwrap();
    let copy = edit.preview().unwrap();
    assert_eq!(copy.page_size(1).unwrap(), [20., 36.]);
    assert_eq!(copy.page_size(2).unwrap(), [36., 20.]);
    for n in 1..=2 {
        let im = copy.renderer().render(n, 36).unwrap();
        assert_eq!(im[(5, 5)].0, [255, 0, 0]);
        assert_eq!(im[(17, 17)].0, [255, 0, 0]);
    }
    assert!(edit.crop_page(1, [0., 0., 21., 3.]).is_err());
    assert!(edit.crop_page(1, [0., 0., f64::NAN, 3.]).is_err());
    assert!(edit.rotate_page(2, 45).is_err());
}

fn form() -> Document {
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] /DR << /Font << /H 8 0 R >> >> /DA (/H 12 Tf) >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 80 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [6 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [7 0 R] >>".to_vec(),
        b"<< /FT /Btn /T (Acepto) /V /Off /Kids [6 0 R 7 0 R] >>".to_vec(),
        b"<< /Type /Annot /Subtype /Widget /Rect [0 0 15 15] /Parent 5 0 R /P 3 0 R >>".to_vec(),
        b"<< /Type /Annot /Subtype /Widget /Rect [0 0 15 15] /Parent 5 0 R /P 4 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ])).unwrap()
}
#[test]
fn form_controls_follow_selection_while_copies_are_independent() {
    let doc = form();
    let filled = doc.with_button(1, 0, true).unwrap();
    let mut editor = filled.organize().unwrap();
    editor.duplicate_page(1).unwrap();
    editor.insert_pages(3, &doc, &[2]).unwrap();
    let saved = editor.preview().unwrap();
    for (i, (name, checked)) in [
        ("Acepto", true),
        ("Acepto_2", true),
        ("Acepto_3", false),
        ("Acepto", true),
    ]
    .into_iter()
    .enumerate()
    {
        let fields = saved.form_fields(i + 1).unwrap();
        assert_eq!(fields[0].name, name);
        assert_eq!(fields[0].checked, checked);
    }
    let modified = saved.with_button(2, 0, false).unwrap();
    assert!(modified.form_fields(1).unwrap()[0].checked);
    assert!(!modified.form_fields(2).unwrap()[0].checked);
    assert!(modified.form_fields(4).unwrap()[0].checked);
    let single = modified.extract_pages(&[2]).unwrap();
    assert_eq!(single.page_count(), 1);
    assert!(!single.form_fields(1).unwrap()[0].checked);
}

#[test]
fn invalid_selection_is_atomic_and_large_order_is_rebuilt_in_levels() {
    let mut e = Document::blank(18., 24.).unwrap().organize().unwrap();
    for list in [&[][..], &[0], &[2]] {
        assert!(e.select_pages(list).is_err());
    }
    assert!(e.reorder_pages(&[1, 1]).is_err());
    assert!(!e.undo());
    e.select_pages(&vec![1; 4200]).unwrap();
    let doc = e.preview().unwrap();
    assert_eq!(doc.page_count(), 4200);
    assert_eq!(doc.page_size(4199).unwrap(), [18., 24.]);
    assert!(e.undo());
    assert_eq!(e.page_count(), 1);
    assert!(e.redo());
    assert!(!e.redo());
}

#[test]
fn cancel_or_collision_leaves_original_and_destination_intact() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("salida.pdf");
    let mut edit = sample("0 0 1").organize().unwrap();
    edit.reorder_pages(&[2, 1]).unwrap();
    let ticks = std::cell::Cell::new(0);
    let result = edit.save_copy_with_cancel(&dest, || {
        ticks.set(ticks.get() + 1);
        ticks.get() > 5
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    edit.save_copy(&dest).unwrap();
    let bytes = fs::read(&dest).unwrap();
    assert!(edit.save_copy(&dest).is_err());
    assert_eq!(fs::read(&dest).unwrap(), bytes);
}

#[test]
fn label_tree_preserves_numbering_rules_across_leaf_boundaries() {
    let source = sample("0 0 1");
    let mut edit = source.organize().unwrap();
    edit.select_pages(&[1; 130]).unwrap();
    let bytes = edit.to_bytes().unwrap();
    let contents = String::from_utf8_lossy(&bytes);
    assert!(
        contents.contains("/Limits") && contents.contains("/S /r") && contents.contains("/St 3")
    );
    let copy = Document::from_bytes(bytes).unwrap();
    for n in [1, 64, 65, 128, 129, 130] {
        assert_eq!(copy.page_label(n).unwrap(), "Hoja-iii");
    }
    let subset = copy.extract_pages(&[130, 1]).unwrap();
    assert_eq!(subset.page_label(1).unwrap(), "Hoja-iii");
}

#[test]
fn preserve_real_structure_by_refusing_but_ignore_orphan_indices() {
    let doc = |extra: &str| {
        Document::from_bytes(pdf(&[
        format!("<< /Type /Catalog /Pages 2 0 R {extra} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 90 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /StructParents 0 /Annots [<< /Subtype /Text /StructParent 1 /Rect [0 0 5 5] >>] >>".to_vec(),
        b"<< /Type /StructTreeRoot /K [] >>".to_vec(),
    ])).unwrap()
    };
    assert!(doc("/StructTreeRoot 4 0 R").extract_pages(&[1]).is_err());
    let bytes = doc("").organize().unwrap().to_bytes().unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/StructParent"));
    assert_eq!(
        Document::from_bytes(bytes)
            .unwrap()
            .annotations(1)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn new_insert_after_undo_uses_only_active_sources_and_resolves_indirect_field_names() {
    let form = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 80 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
        b"<< /Type /Annot /Subtype /Widget /FT /Btn /T 5 0 R /Rect [0 0 15 15] /P 3 0 R >>"
            .to_vec(),
        b"(MiCampo)".to_vec(),
    ]))
    .unwrap();
    let mut edit = Document::blank(90., 50.).unwrap().organize().unwrap();
    edit.append_document(&form).unwrap();
    edit.insert_blank(1, 100., 100.).unwrap();
    edit.append_document(&sample("1 0 0")).unwrap();
    assert!(edit.undo() && edit.undo());
    assert!(edit.insert_pages(1, &form, &[2]).is_err());
    assert!(edit.redo() && edit.redo() && edit.undo());
    edit.append_document(&form).unwrap();
    assert!(!edit.redo());
    let saved = edit.preview().unwrap();
    assert_eq!(saved.page_count(), 4);
    assert_eq!(saved.form_fields(3).unwrap()[0].name, "MiCampo");
    assert_eq!(saved.form_fields(4).unwrap()[0].name, "MiCampo_2");
}

#[test]
fn utf16_destination_names_retain_encoding_and_target_when_merged() {
    let source = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R /Names << /Dests << /Names [<FEFF00D1> << /D [3 0 R /Fit] >>] >> >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 90 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [<< /Subtype /Link /Rect [1 2 4 5] /Dest <FEFF00D1> >>] >>".to_vec(),
    ])).unwrap();
    let mut edit = source.organize().unwrap();
    edit.append_document(&source).unwrap();
    let copy = edit.preview().unwrap();
    for (n, title) in [(1, "Ñ"), (2, "Ñ_2")] {
        assert_eq!(
            copy.page_number(copy.named_destination(title).unwrap().unwrap())
                .unwrap(),
            n
        );
        assert_eq!(
            target(&copy, copy.annotations(n).unwrap()[0].destination.clone()),
            n
        );
    }
}
