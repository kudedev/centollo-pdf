//! Anotaciones sin /AP. La página se dibuja siempre y cada tipo se pinta a
//! partir de sus claves (ISO 32000-2, 12.5.6).
use centollo_pdf::native::{Document, Error, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};
#[allow(dead_code)]
#[path = "support/drawing.rs"]
mod drawing;
use drawing::at;

const PAPER: [u8; 3] = [200, 220, 240];
const RED: [u8; 3] = [255, 0, 0];

fn source(annotations: &[&str]) -> Vec<u8> {
    let refs: Vec<_> = (0..annotations.len())
        .map(|i| format!("{} 0 R", i + 5))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [{}] >>",
            refs.join(" ")
        )
        .into_bytes(),
        stream("", b"0.784314 0.862745 0.941176 rg 0 0 100 100 re f"),
    ];
    objects.extend(
        annotations
            .iter()
            .map(|a| format!("<< {a} >>").into_bytes()),
    );
    pdf(&objects)
}
fn document(annotations: &[&str]) -> Document {
    Document::from_bytes(source(annotations)).unwrap()
}
fn draw(annotation: &str) -> RgbImage {
    document(&[annotation])
        .renderer()
        .render(1, 100)
        .unwrap_or_else(|e| panic!("{annotation}: {e}"))
}

#[test]
fn no_annotation_type_hides_the_page() {
    let blank = draw("/Subtype /Popup /Rect [10 10 90 90]");
    assert!(blank.enumerate_pixels().all(|(_, _, p)| p.0 == PAPER));
    for kind in [
        "Text",
        "Link",
        "FreeText",
        "Line",
        "Square",
        "Circle",
        "Polygon",
        "PolyLine",
        "Highlight",
        "Underline",
        "Squiggly",
        "StrikeOut",
        "Caret",
        "Stamp",
        "Ink",
        "Popup",
        "FileAttachment",
        "Sound",
        "Movie",
        "Screen",
        "PrinterMark",
        "TrapNet",
        "Watermark",
        "3D",
        "Redact",
        "Projection",
        "RichMedia",
        "PRIV_Otra",
    ] {
        let image = draw(&format!("/Subtype /{kind} /Rect [10 10 90 90]"));
        assert_eq!(at(&image, 3, 3), PAPER, "{kind}");
        if matches!(
            kind,
            "Popup" | "Watermark" | "Redact" | "Movie" | "PRIV_Otra"
        ) {
            assert_eq!(image, blank, "{kind}");
        }
    }
}

#[test]
fn closed_shapes_use_border_interior_and_opacity() {
    let square = "/Subtype /Square /Rect [10 10 90 90] /C [1 0 0] /IC [0 0 1] /BS << /W 6 >>";
    let image = draw(square);
    // El borde queda dentro del rectángulo.
    assert_eq!(at(&image, 8, 50), PAPER);
    assert_eq!(at(&image, 12, 50), RED);
    assert_eq!(at(&image, 18, 50), [0, 0, 255]);
    let image = draw(&format!("{square} /RD [20 0 0 30]"));
    assert_eq!(at(&image, 12, 60), PAPER);
    assert_eq!(at(&image, 32, 60), RED);
    assert_eq!(at(&image, 60, 38), PAPER);
    assert_eq!(at(&image, 60, 42), RED);
    let image = draw(&square.replace("/Square", "/Circle"));
    assert_eq!(at(&image, 13, 13), PAPER);
    assert_eq!(at(&image, 12, 50), RED);
    assert_eq!(at(&image, 50, 50), [0, 0, 255]);
    // CA vale también para el relleno si no hay ca.
    let image = draw(&format!("{square} /CA 0.5"));
    for (x, color) in [(12, RED), (50, [0, 0, 255])] {
        for (v, (c, p)) in at(&image, x, 50)
            .into_iter()
            .zip(color.into_iter().zip(PAPER))
        {
            assert!(v.abs_diff((u16::from(c) + u16::from(p)).div_ceil(2) as u8) <= 1);
        }
    }
    let image = draw(&format!("{square} /ca 0"));
    assert_eq!([at(&image, 12, 50), at(&image, 50, 50)], [RED, PAPER]);
    // Una matriz de color vacía es transparente. Sin C se usa el negro.
    let image = draw("/Subtype /Square /Rect [10 10 90 90] /C [] /IC [0 1 0]");
    assert_eq!(at(&image, 11, 50), [0, 255, 0]);
    let image = draw("/Subtype /Square /Rect [10 10 90 90] /BS << /W 4 >>");
    assert_eq!([at(&image, 12, 50), at(&image, 50, 50)], [[0; 3], PAPER]);
    let image = draw(
        "/Subtype /Polygon /Rect [10 10 90 90] /Vertices [10 10 90 10 90 90] /C [1 0 0] /IC [0 1 0]",
    );
    assert_eq!(
        [at(&image, 70, 30), at(&image, 30, 70)],
        [[0, 255, 0], PAPER]
    );
}

#[test]
fn lines_paths_and_leaders_follow_their_points() {
    let line = "/Subtype /Line /Rect [0 0 100 100] /C [1 0 0] /BS << /W 4 >> /L [20 50 80 50]";
    let image = draw(line);
    assert_eq!([at(&image, 50, 50), at(&image, 10, 50)], [RED, PAPER]);
    // Con LL positivo la línea queda a la izquierda de L (figura 80).
    for (length, on, off) in [(30, 80, 20), (-30, 20, 80)] {
        let image = draw(&format!("{line} /LL {length}"));
        assert_eq!(at(&image, 50, on), RED, "{length}");
        assert_eq!([at(&image, 50, off), at(&image, 50, 50)], [PAPER; 2]);
        assert_eq!(
            [
                at(&image, 20, on.midpoint(50)),
                at(&image, 79, off.midpoint(on).midpoint(on))
            ],
            [RED; 2]
        );
    }
    assert_eq!(at(&draw(&format!("{line} /LLO 20")), 50, 50), RED);
    let image = draw(&format!("{line} /LE [/None /Square] /IC [0 0 1]"));
    assert_eq!([at(&image, 80, 50), at(&image, 80, 61)], [[0, 0, 255], RED]);
    assert_eq!(at(&image, 20, 61), PAPER);
    let ink = "/Subtype /Ink /Rect [0 0 100 100] /C [1 0 0] /BS << /W 6 >>";
    for path in [
        "/InkList [[10 20 90 20] [10 80 90 80]]",
        "/Path [[10 20] [90 20] [90 80] [60 80 40 80 10 80]]",
    ] {
        let image = draw(&format!("{ink} {path}"));
        assert_eq!([at(&image, 50, 20), at(&image, 50, 80)], [RED; 2], "{path}");
        assert_eq!(at(&image, 50, 50), PAPER);
    }
    let shape = "/Rect [0 0 100 100] /C [1 0 0] /BS << /W 6 >> /Vertices [10 10 90 10 90 90]";
    let [open, closed] = ["PolyLine", "Polygon"].map(|k| draw(&format!("/Subtype /{k} {shape}")));
    assert_eq!([at(&open, 90, 50), at(&closed, 90, 50)], [RED; 2]);
    assert_eq!([at(&open, 50, 50), at(&closed, 50, 50)], [PAPER, RED]);
}

#[test]
fn text_marks_accept_both_vertex_orders() {
    // Orden de la norma y el que escriben muchos programas.
    for quad in ["10 40 90 40 90 80 10 80", "10 80 90 80 10 40 90 40"] {
        let mark = |kind: &str, extra: &str| {
            draw(&format!(
                "/Subtype /{kind} /Rect [10 40 90 80] /QuadPoints [{quad}] {extra}"
            ))
        };
        // El resalte multiplica, para que el texto siga viéndose.
        let image = mark("Highlight", "/C [1 1 0]");
        assert_eq!(at(&image, 50, 60), [200, 220, 0]);
        assert_eq!(at(&image, 50, 35), PAPER);
        assert_eq!(at(&mark("Highlight", ""), 50, 60), PAPER);
        for (kind, y) in [("Underline", 41), ("StrikeOut", 60), ("Squiggly", 42)] {
            let image = mark(kind, "/C [1 0 0]");
            let marked = |y: u32| (12..88).any(|x| at(&image, x, y) != PAPER);
            assert!(marked(y), "{kind} {quad}");
            assert!(!marked(70) && !marked(78) && !marked(50), "{kind} {quad}");
        }
    }
}

#[test]
fn link_borders_can_be_transparent_dashed_or_underlined() {
    let link = "/Subtype /Link /Rect [10 10 90 90] /Dest [3 0 R /Fit]";
    let count = |extra: &str| {
        let image = draw(&format!("{link} {extra}"));
        let row = |y| (0..100).filter(|&x| at(&image, x, y) != PAPER).count();
        (row(10), row(50), row(90))
    };
    assert_eq!(count("/C [] /Border [0 0 4]"), (0, 0, 0));
    let solid = count("/C [1 0 0] /BS << /W 4 >>");
    assert!(solid.0 > 80 && solid.1 == 8 && solid.2 > 80);
    for dashed in ["/BS << /W 4 /S /D /D [8 8] >>", "/Border [0 0 4 [8 8]]"] {
        let dashed = count(dashed);
        assert!((30..60).contains(&dashed.0), "{dashed:?}");
    }
    let under = count("/BS << /W 4 /S /U >>");
    assert!(under.0 >= 80 && under.1 == 0 && under.2 == 0);
}

#[test]
fn invisible_only_hides_types_outside_the_standard() {
    let appearance = |kind: &str, flags: u32| {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
            format!("<< /Subtype /{kind} /Rect [0 0 100 100] /F {flags} /AP << /N 5 0 R >> >>")
                .into_bytes(),
            stream("/Subtype /Form /BBox [0 0 1 1]", b"1 0 0 rg 0 0 1 1 re f"),
        ]))
        .unwrap();
        let image = doc.renderer().render(1, 100).unwrap();
        let drawn = at(&image, 50, 50) == RED;
        assert_eq!(doc.annotations(1).unwrap()[0].visible, drawn);
        drawn
    };
    assert!(appearance("Stamp", 0) && appearance("Stamp", 1) && appearance("PRIV_Otra", 0));
    assert!(!appearance("PRIV_Otra", 1));
    for flags in [2, 32, 3] {
        assert!(!appearance("Stamp", flags) && !appearance("PRIV_Otra", flags));
    }
}

#[test]
fn malformed_colors_and_paths_are_reported() {
    for bad in [
        "/Subtype /Square /C [1 0]",
        "/Subtype /Ink /Path [[1 2] [3 4 5 6]]",
        "/Subtype /Link /Border [0]",
    ] {
        let doc = document(&[&format!("{bad} /Rect [10 10 90 90]")]);
        assert!(
            matches!(doc.renderer().render(1, 100), Err(Error::Pdf(_))),
            "{bad}"
        );
    }
    // Sin los puntos obligatorios no hay nada que dibujar.
    for kind in ["Line", "Polygon", "PolyLine", "Ink", "Highlight"] {
        let image = draw(&format!("/Subtype /{kind} /Rect [10 10 90 90] /C [1 0 0]"));
        assert!(
            image.enumerate_pixels().all(|(_, _, p)| p.0 == PAPER),
            "{kind}"
        );
    }
}

#[test]
#[cfg(feature = "fonts")]
fn free_text_wraps_inside_the_box_and_is_never_read_as_operators() {
    let boxed = "/Subtype /FreeText /Rect [10 10 90 90] /DA (/Helv 10 Tf 1 0 0 rg) /BS << /W 0 >>";
    let marks = |contents: &str, extra: &str| {
        let image = draw(&format!("{boxed} /Contents ({contents}) {extra}"));
        let hit = |x: u32, y: u32| at(&image, x, y) != PAPER;
        let side = |r: std::ops::Range<u32>| {
            r.flat_map(|x| (0..100).map(move |y| (x, y)))
                .filter(|&(x, y)| hit(x, y))
                .count()
        };
        assert_eq!(side(0..10) + side(90..100), 0);
        let rows = (0..100).filter(|&y| (0..100).any(|x| hit(x, y))).count();
        (rows, side(10..50), side(50..90))
    };
    let (one, left, right) = marks("mmm", "");
    assert!(left > 0 && right == 0);
    let (_, left, right) = marks("mmm", "/Q 2");
    assert!(left == 0 && right > 0);
    let (wrapped, ..) = marks("mmmmmm mmmmmm mmmmmm", "");
    assert!(wrapped > 2 * one);
    assert_eq!(marks("mmm\\\\rmmm", "").0, marks("mmm\\\\nmmm", "").0);
    // El contenido solo puede ser texto, aunque parezca código.
    let (_, left, right) = marks("> Tj ET 0 0 100 100 re f BT <", "");
    assert!(left + right < 1500);
    // C es el fondo y DA da el color del borde.
    let image = draw(&format!("{boxed} /C [0 1 0]").replace("/W 0", "/W 4"));
    assert_eq!([at(&image, 11, 50), at(&image, 50, 50)], [RED, [0, 255, 0]]);
    // El sello escribe su nombre y la línea su rótulo.
    let image = draw("/Subtype /Stamp /Name /TopSecret /Rect [10 30 90 70] /C [1 0 0]");
    assert_eq!([at(&image, 11, 50), at(&image, 50, 34)], [RED, PAPER]);
    assert!((14..86).any(|x| at(&image, x, 50) != PAPER));
    let line = "/Subtype /Line /Rect [0 0 100 100] /L [5 50 95 50] /BS << /W 2 >>";
    let gaps = |extra: &str| {
        let image = draw(&format!("{line} /Contents (.) {extra}"));
        (5..95).filter(|&x| at(&image, x, 50) == PAPER).count()
    };
    assert_eq!([gaps(""), gaps("/Cap true /CP /Top")], [0; 2]);
    assert!((4..12).contains(&gaps("/Cap true")));
}

#[test]
fn widget_without_border_color_keeps_the_underlying_paper() {
    let render = |data: &str| {
        let bytes = source(&[&format!(
            "/Subtype /Widget /T (Campo) /Rect [20 20 80 80] {data}"
        )]);
        Document::from_bytes_for_rendering(bytes, Default::default())
            .unwrap()
            .renderer()
            .render(1, 100)
            .unwrap()
    };
    for field in [
        "/FT /Tx",
        "/FT /Tx /MK << /BC [] >>",
        "/FT /Btn /V /Off",
        "/FT /Tx /MK << /BC [1 0 0] >> /BS << /W 0 >>",
    ] {
        assert!(
            render(field)
                .enumerate_pixels()
                .all(|(_, _, p)| p.0 == PAPER),
            "{field}"
        );
    }
    let framed = render("/FT /Tx /MK << /BC [1 0 0] >> /BS << /W 4 >>");
    assert_eq!(framed[(20, 50)].0, RED);
    let checked = render("/FT /Btn /V /Yes /AS /Yes");
    assert!(checked.enumerate_pixels().any(|(_, _, p)| p.0 == [0; 3]));
    assert_eq!(checked[(23, 50)].0, PAPER);
}

#[test]
fn repeated_ink_paths_count_against_the_remaining_operations() {
    use centollo_pdf::native::Options;
    let render = |paths: &str, operations| {
        let doc = Document::from_bytes_with(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
            format!("<< /Type /Annot /Subtype /Ink /Rect [0 0 100 100] /C [1 0 0] /InkList [{paths}] >>").into_bytes(),
            b"[10 10 90 90]".to_vec(),
        ]), Options { operations, ..Default::default() }).unwrap();
        let mut renderer = doc.renderer();
        let image = renderer.render(1, 100)?;
        Ok::<_, Error>((image, renderer.stats().operations))
    };
    let (a, count) = render("5 0 R 5 0 R", 100).unwrap();
    let (b, _) = render("[10 10 90 90] [10 10 90 90]", count).unwrap();
    assert_eq!(a, b);
    assert!(matches!(
        render("5 0 R 5 0 R", count - 1),
        Err(Error::Limit("operaciones"))
    ));
    assert!(matches!(
        render(&"5 0 R ".repeat(1000), 50),
        Err(Error::Limit("operaciones"))
    ));
}
