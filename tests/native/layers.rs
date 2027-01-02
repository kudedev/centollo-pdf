//! Capas: vistas, pertenencia y contenido oculto.
use super::*;

#[test]
fn layer_views_keep_their_own_paint_and_annotations() {
    let a=layers(b"/OC /Ink BDC 1 0 0 rg 0 0 4 8 re f /OC /Paper BDC 4 0 4 8 re f EMC EMC /OC /Both BDC 0 0 1 rg 8 0 4 8 re f EMC /A Do");
    let list = a.layers().unwrap();
    assert_eq!(list[0].name, "Tinta");
    assert!(!list[0].visible && list[1].visible);
    let b = a.with_layer(list[0].id, true).unwrap();
    let c = b.with_layer(list[1].id, false).unwrap();
    let mut r = a.renderer();
    let blank = r.render(1, 16).unwrap();
    assert!(blank.enumerate_pixels().all(|(_, _, p)| p.0 == [255; 3]));
    assert!(!a.annotations(1).unwrap()[0].visible);
    assert!(b.annotations(1).unwrap()[0].visible);
    let mut view = b.renderer();
    let painted = view.render(1, 16).unwrap();
    assert_eq!(
        [1, 5, 9, 13].map(|x| painted[(x, 2)].0),
        [[255, 0, 0], [255, 0, 0], [0, 0, 255], [0; 3]]
    );
    assert_eq!(
        view.render_region(1, 2., [16, 0, 6, 6]).unwrap()[(0, 1)].0,
        [0, 0, 255]
    );
    let partial = c.renderer().render(1, 16).unwrap();
    assert_eq!(
        [1, 5, 9, 13].map(|x| partial[(x, 2)].0),
        [[255, 0, 0], [255; 3], [255; 3], [0; 3]]
    );
    assert_eq!(blank, r.render(1, 16).unwrap());
}

#[test]
fn membership_dictionaries_follow_expressions_and_ignore_missing_groups() {
    // El grupo 5 está visible y el 6 oculto. El 9 no existe y el 7 no está declarado.
    let shown = |membership: &str| {
        let doc = Document::from_bytes(pdf(&[
            b"<</Type/Catalog/Pages 2 0 R/OCProperties <</OCGs[5 0 R 6 0 R]/D <</OFF[6 0 R]>>>>>>".to_vec(),
            b"<</Type/Pages/MediaBox[0 0 16 8]/Count 1/Kids[3 0 R]>>".to_vec(),
            format!("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Properties<</M {membership}>>>>>>").into_bytes(),
            stream("", b"/OC /M BDC 0 0 16 8 re f EMC"),
            b"<</Type/OCG/Name(A)>>".to_vec(),
            b"<</Type/OCG/Name(B)>>".to_vec(),
            b"<</Type/OCG/Name(C)>>".to_vec(),
            b"[/Or 6 0 R [/Not 6 0 R]]".to_vec(),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).map(|p| p[(3, 3)].0 == [0; 3])
    };
    for (membership, expected) in [
        ("/VE [/And 5 0 R [/Not 6 0 R]]", true),
        ("/VE [/Or 6 0 R [/Not 5 0 R]]", false),
        ("/VE [/And 5 0 R 6 0 R]", false),
        ("/VE [/And 5 0 R 8 0 R]", true),
        // VE tiene prioridad sobre OCGs y P.
        ("/VE [/Not 6 0 R] /OCGs [6 0 R] /P /AllOn", true),
        // Una expresión mal formada no oculta nada.
        ("/VE [/Not 5 0 R 6 0 R]", true),
        ("/VE [/Xor 6 0 R]", true),
        ("/P /AllOff", true),
        ("/OCGs [] /P /AnyOff", true),
        ("/OCGs [null 9 0 R]", true),
        ("/OCGs [null 9 0 R 6 0 R]", false),
        ("/OCGs [null 5 0 R] /P /AllOn", true),
        ("/OCGs 6 0 R", false),
    ] {
        let found = shown(&format!("<</Type/OCMD {membership}>>")).unwrap();
        assert_eq!(found, expected, "{membership}");
    }
    // Un grupo sin declarar o de otro tipo no es contenido opcional.
    assert!(shown("7 0 R").unwrap() && shown("<</MCID 1>>").unwrap());
    let deep = format!(
        "<</Type/OCMD/VE {}5 0 R{}>>",
        "[/Not ".repeat(40),
        "]".repeat(40)
    );
    assert!(matches!(shown(&deep), Err(Error::Limit(_))));
}

#[test]
#[cfg(feature = "fonts")]
fn hidden_text_advances_without_appearing_in_search_or_paint() {
    let a = layers(b"BT /F 6 Tf 0 1 Td /OC /Ink BDC (X) Tj EMC (Y) Tj ET");
    let b = a.with_layer(a.layers().unwrap()[0].id, true).unwrap();
    assert_eq!(a.text(1).unwrap(), "Y\n");
    assert_eq!(b.text(1).unwrap(), "XY\n");
    let glyph = |d: &Document| d.text_page(1).unwrap().glyphs.pop().unwrap().quad;
    assert_eq!(glyph(&a), glyph(&b));
    assert_ne!(
        a.renderer().render(1, 160).unwrap(),
        b.renderer().render(1, 160).unwrap()
    );
}
