//! Páginas: cajas, giro, anotaciones, marcadores, etiquetas y destinos.
use super::*;

#[test]
fn outlines_links_and_widget_appearances() {
    use centollo_pdf::native::Destination;
    let doc=Document::from_bytes(pdf(&[
 b"<< /Type/Catalog /Pages 2 0 R /Outlines << /First 6 0 R >> >>".to_vec(),
 b"<< /Type/Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
 b"<< /Type/Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
 b"<< /Subtype /Link /Rect [2 1 4 3] /Border [0 0 0] /A << /S /URI /URI (https://example.org/) >> >>".to_vec(),
 b"<< /Subtype /Widget /Rect [0 4 8 8] /AP << /N << /Yes 7 0 R >> >> /AS /Yes >>".to_vec(),
 b"<< /Title <FEFF004100F1> /Dest [3 0 R /Fit] >>".to_vec(),
 stream("/Type /XObject /Subtype /Form /BBox [10 10 30 30] /Resources << >>",b"1 0 0 rg 10 10 20 20 re f")
 ])).unwrap();
    let marks = doc.bookmarks().unwrap();
    assert_eq!(marks[0].title, "Añ");
    let Some(Destination::Page(id)) = marks[0].destination else {
        panic!()
    };
    assert_eq!(doc.page_number(id).unwrap(), 1);
    let ann = doc.annotations(1).unwrap();
    assert_eq!(ann[0].bounds, [2., 5., 4., 7.]);
    assert!(ann[1].has_appearance);
    assert_eq!(
        ann[0].destination,
        Some(Destination::Uri("https://example.org/".to_owned()))
    );
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(4, 2)].0, [255, 0, 0]);
    assert_eq!(image[(3, 6)].0, [255; 3]);
}
#[test]
fn origins_rotation_and_user_unit_round_trip() {
    for (angle, origin) in [
        (0, [10., 60.]),
        (90, [10., 20.]),
        (180, [100., 20.]),
        (270, [100., 60.]),
    ] {
        let doc=Document::from_bytes(pdf(&[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            format!("<</Type/Pages/MediaBox[-50 -30 200 300]/Rotate {angle}/CropBox[10 20 100 60]/Count 1/Kids[3 0 R]>>").into_bytes(),
            b"<</Type/Page/Parent 2 0 R/UserUnit 2>>".to_vec()
        ])).unwrap();
        let loc = doc.geometry(1).unwrap();
        assert_eq!(
            loc.size,
            if angle % 180 == 0 {
                [180., 80.]
            } else {
                [80., 180.]
            }
        );
        assert_eq!(loc.to_view(origin), [0., 0.]);
        let p = [47.25, 36.75];
        assert_eq!(loc.to_pdf(loc.to_view(p)).unwrap(), p);
    }
}
#[test]
fn label_ranges_and_named_destinations_without_drawing() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type/Catalog /Pages 2 0 R /PageLabels 7 0 R /Names <</Dests 10 0 R>> /Dests <</legacy [5 0 R/Fit]>>>>".to_vec(),
        b"<</Type/Pages/Count 4/Kids[3 0 R 4 0 R 5 0 R 6 0 R]/MediaBox[0 0 1 1]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Kids[8 0 R 9 0 R]>>".to_vec(),
        b"<</Limits[0 0]/Nums[0 <</S/r/St 4/P(Anexo )>>]>>".to_vec(),
        b"<</Limits[2 3]/Nums[2 <</S/A/St 28>> 3 <</P<FEFF00DA>>>]>>".to_vec(),
        b"<</Kids[11 0 R]>>".to_vec(),
        b"<</Limits[(fn)(fn)]/Names[(fn)<</D[6 0 R/XYZ null null 2]>>]>>".to_vec(),
    ])).unwrap();
    assert_eq!(
        [1, 2, 3, 4].map(|n| doc.page_label(n).unwrap()),
        ["Anexo iv", "Anexo v", "BB", "Ú"]
    );
    for (name, page) in [("legacy", 3), ("fn", 4)] {
        let id = doc.named_destination(name).unwrap().unwrap();
        assert_eq!(doc.page_number(id).unwrap(), page);
    }
    assert!(doc.named_destination("missing").unwrap().is_none());
    assert!(matches!(doc.page_label(0), Err(Error::Page(0))));
    let bytes = scene(&[PAINT], false);
    let doc = Document::from_bytes(bytes.clone()).unwrap();
    assert_eq!(doc.page_label(1).unwrap(), "1");
    assert_eq!(doc.source_len(), bytes.len() as u64);
    let mut result = [0; 5];
    doc.read_at(0, &mut result).unwrap();
    assert_eq!(&result, b"%PDF-");
    assert!(doc.read_at(doc.source_len(), &mut result).is_err());
}

#[test]
fn intermediate_jump_in_large_tree_visits_only_the_required_prefix() {
    let n = 34000;
    let ids = (4..(n + 4))
        .map(|i| format!("{i} 0 R "))
        .collect::<String>();
    let mut body = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        format!("<</Type/Pages/Count {n}/Kids[3 0 R]/MediaBox[0 0 40 20]>>").into_bytes(),
        format!("<</Type/Pages/Count {n}/Kids[{ids}]/Rotate 90>>").into_bytes(),
    ];
    body.extend((0..n).map(|_| b"<</Type/Page/Parent 3 0 R>>".to_vec()));
    let doc = Document::from_bytes(pdf(&body)).unwrap();
    for p in [4128, 1, 4230, n, 4000] {
        assert_eq!(doc.page_size(p).unwrap(), [20., 40.]);
    }
}

#[test]
fn empty_annotation_appearance_preserves_page_and_link() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] /Contents 6 0 R >>".to_vec(),
        b"<< /Subtype /Link /Rect [2 1 4 3] /AP << /N 5 0 R >> /Dest [3 0 R /Fit] >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 0 0]", b"q Q"),
        stream("", b"0 1 0 rg 0 0 16 8 re f"),
    ]))
    .unwrap();
    let ann = doc.annotations(1).unwrap();
    assert_eq!(ann.len(), 1);
    assert!(ann[0].destination.is_some());
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(3, 6)].0, [0, 255, 0]);
}

#[test]
fn empty_link_border_preserves_destination_without_drawing() {
    for border in ["[]", "5 0 R", "[0]", "[0 0]"] {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
            format!("<< /Subtype /Link /Rect [2 1 4 3] /Border {border} /Dest [3 0 R /Fit] >>")
                .into_bytes(),
            b"[]".to_vec(),
        ]))
        .unwrap();
        assert!(doc.annotations(1).unwrap()[0].destination.is_some());
        let image = doc.renderer().render(1, 16);
        if matches!(border, "[]" | "5 0 R") {
            assert!(image.unwrap().as_raw().iter().all(|&b| b == 255));
        } else {
            assert!(matches!(image, Err(centollo_pdf::Error::Pdf("Border"))));
        }
    }
}

#[test]
fn text_note_without_appearance_only_draws_the_icon() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 32 32] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
        b"<< /Subtype /Text /Rect [2 2 18 18] /C [1 0 0] /Contents (private) >>".to_vec(),
        b"<< /Subtype /Text /Rect [19 2 30 18] /F 2 >>".to_vec(),
    ]))
    .unwrap();
    let mut r = doc.renderer();
    let image = r.render(1, 32).unwrap();
    assert_eq!(image[(3, 15)].0, [255, 0, 0]);
    assert_eq!(image[(20, 15)].0, [255; 3]);
    assert_eq!(
        r.render_region(1, 1., [3, 15, 4, 4]).unwrap()[(0, 0)].0,
        [255, 0, 0]
    );
}

#[test]
#[cfg(all(feature = "fonts", feature = "write"))]
fn editor_resolves_page_information_fonts_and_original_objects() {
    use centollo_pdf::native::structure::{Id, Keys};
    let d = layers(b"BT /F 6 Tf 1 2 Td (ABC) Tj ET");
    let info = d.page_info(1).unwrap();
    assert_eq!(info.id, Id(3, 0));
    assert_eq!(info.size, [16., 8.]);
    let mut f = d.page_font(1, b"F").unwrap();
    let (a, w) = f.metrics(65).unwrap();
    assert_eq!(a, "A");
    assert!((0.5..0.9).contains(&w));
    assert!(f.metrics(257).is_err());
    assert!(!d.is_scan(1).unwrap());
    let objects = d.objects().unwrap();
    assert!(objects.ids().any(|id| id == info.id));
    assert_eq!(
        objects
            .get(info.id)
            .unwrap()
            .value
            .dict()
            .unwrap()
            .req("Type")
            .unwrap()
            .name()
            .unwrap(),
        b"Page"
    );
}

#[test]
#[cfg(feature = "write")]
fn layout_inherits_boxes_and_defers_unrelated_streams() {
    use centollo_pdf::native::structure::Id;
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox 5 0 R/CropBox[10 10 90 60]/Rotate 90/Count 2/Kids[3 0 R 4 0 R]>>"
            .to_vec(),
        // Una referencia indefinida equivale a null en 7.3.10. Para comprobar
        // la validación diferida, apuntamos a un objeto real que no es un flujo.
        b"<</Type/Page/Parent 2 0 R/UserUnit 2/Contents 6 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Rotate 0/CropBox[0 0 42 21]>>".to_vec(),
        b"[0 0 100 80]".to_vec(),
        b"<</Length 0>>".to_vec(),
    ]))
    .unwrap();
    let first = doc.page_info(1).unwrap();
    assert_eq!(first.id, Id(3, 0));
    assert_eq!(first.size, [100., 160.]);
    assert_eq!(first.rotation, 90);
    let next = doc.page_info(2).unwrap();
    assert_eq!(next.size, [42., 21.]);
    assert_eq!(next.rotation, 0);
    assert_eq!(doc.page_info(1).unwrap().matrix, first.matrix);
    assert!(doc.renderer().render(1, 100).is_err());
    assert_eq!(doc.page_size(2).unwrap(), [42., 21.]);
    assert!(doc.page_info(0).is_err());
    assert!(doc.page_info(3).is_err());
}

#[test]
fn rendered_size_includes_inherited_crop_rotation_and_user_unit() {
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 100 80]/CropBox[10 10 90 60]/Rotate 90/Count 1/Kids[3 0 R]>>"
            .to_vec(),
        b"<</Type/Page/Parent 2 0 R/UserUnit 2/Contents 4 0 R>>".to_vec(),
        stream("", b"1 0 0 rg 10 10 30 24 re f"),
    ]))
    .unwrap();
    let mut renderer = doc.renderer();
    let expected = doc
        .renderer()
        .render_region(1, 1.5, [0, 0, 150, 240])
        .unwrap();
    for _ in 0..2 {
        let (size, image) = renderer.render_with_size(1, 240).unwrap();
        assert_eq!(size, [100., 160.]);
        assert_eq!(size, doc.page_size(1).unwrap());
        assert_eq!(image.dimensions(), (150, 240));
        assert!(image.as_raw() == expected.as_raw());
    }
}
