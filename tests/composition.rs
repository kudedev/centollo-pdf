#[allow(dead_code)]
mod support;
use centollo_pdf::Document;
use support::{pdf, stream};

fn swatch(mode: &str, bg: &str, fg: &str, alpha: f64) -> Document {
    let resources = format!("<</ExtGState << /Ink << /BM {mode} /ca {alpha} >> >> >>");
    let ops = format!("{bg} rg 0 0 16 8 re f /Ink gs {fg} rg 0 0 16 8 re f");
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources {resources} /Contents 4 0 R >>")
            .into_bytes(),
        stream("", ops.as_bytes()),
    ]))
    .unwrap()
}

#[test]
fn blend_extremes_midtones_opacity_and_regions() {
    for (mode, bg, fg, alpha, expected) in [
        ("/ColorDodge", "0 1 0.2", "1 0 0.8", 1., [0, 255, 255]),
        ("/ColorBurn", "1 0 0.8", "0 1 0.2", 1., [255, 0, 0]),
        (
            "[/Other /ColorDodge]",
            "0.2 0.4 0.6",
            "0.2 0.2 0.2",
            1.,
            [64, 128, 191],
        ),
        ("/ColorBurn", "0.2 0.4 0.6", "0.8 0.8 0.8", 1., [0, 64, 128]),
        ("/SoftLight", "0.2 0.4 0.6", "1 1 0", 1., [114, 161, 92]),
        ("/SoftLight", "0.2 0.4 0.6", "1 1 0", 0.5, [83, 132, 122]),
    ] {
        let doc = swatch(mode, bg, fg, alpha);
        let mut r = doc.renderer();
        let image = r.render(1, 16).unwrap();
        let pixel = image[(8, 3)].0;
        assert!(
            pixel
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "{mode} {pixel:?}"
        );
        assert_eq!(
            r.render_region(1, 1., [6, 1, 6, 6]).unwrap()[(2, 2)].0,
            pixel
        );
    }
}

// Un rectángulo puede dar dos esquinas opuestas cualesquiera (ISO 32000-2,
// 7.9.5) y ser mucho mayor que la página.
#[test]
fn groups_accept_any_corners_and_any_extent() {
    let render = |bbox: &str, matrix: &str| {
        let content = "q /Half gs /G Do Q 0 0 1 rg 0 0 2 2 re f";
        let group =
            format!("/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency >>");
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [16 16 0 0] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /Half << /ca 0.5 >> >> /XObject << /G 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", content.as_bytes()),
            stream(&format!("{group} {matrix}"), b"1 0 0 rg 4 4 8 8 re f"),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).unwrap()
    };
    let expected = render("0 0 16 16", "");
    assert_eq!(expected[(8, 8)].0, [255, 128, 128]);
    // Con la caja enorme los bordes siguen nítidos.
    for bbox in ["16 0 0 16", "16 16 0 0", "-32768 32767 32767 -32768"] {
        assert_eq!(render(bbox, "").as_raw(), expected.as_raw(), "{bbox}");
    }
    // Una caja vacía, fuera de la página o sin superficie no pinta nada.
    let far = "/Matrix [1 0 0 1 90000 0]";
    let flat = "/Matrix [0 0 0 0 8 8]";
    for (bbox, matrix) in [
        ("4 4 4 12", ""),
        ("-32768 32767 32767 -32768", far),
        ("0 0 16 16", flat),
    ] {
        let page = render(bbox, matrix);
        assert_eq!(page[(8, 8)].0, [255; 3], "{bbox} {matrix}");
        assert_eq!(page[(0, 15)].0, [0, 0, 255]);
    }
}

// La misma equivalencia para formularios, máscaras, celdas y anotaciones.
#[test]
fn every_box_accepts_any_two_opposite_corners() {
    let render = |bbox: &str, rect: &str| {
        let content = "/Soft gs 1 0 0 rg 0 0 8 16 re f /None gs /F Do \
            /Pattern cs /P scn 8 0 4 8 re f";
        let form = format!("/Type /XObject /Subtype /Form /BBox [{bbox}]");
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 16] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [9 0 R] /Resources << \
              /ExtGState << /Soft << /SMask << /S /Luminosity /G 6 0 R >> >> /None << /SMask /None >> >> \
              /XObject << /F 5 0 R >> /Pattern << /P 7 0 R >> >> >>".to_vec(),
            stream("", content.as_bytes()),
            stream(&form, b"0 1 0 rg 0 0 16 16 re f"),
            stream(
                &format!("{form} /Group << /S /Transparency /CS /DeviceGray >>"),
                b"1 g 0 0 16 16 re f",
            ),
            stream(
                &format!("/PatternType 1 /PaintType 1 /TilingType 1 /XStep 16 /YStep 16 /Resources << >> /BBox [{bbox}]"),
                b"0 0 1 rg 0 0 16 16 re f",
            ),
            stream(&form, b"0 g 0 0 16 16 re f"),
            format!("<< /Type /Annot /Subtype /Stamp /F 4 /Rect [{rect}] /AP << /N 8 0 R >> >>").into_bytes(),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).unwrap()
    };
    let expected = render("4 0 12 12", "12 12 16 16");
    for (x, y, color) in [
        (2, 8, [255; 3]),
        (6, 2, [255; 3]),
        (6, 8, [0, 255, 0]),
        (10, 12, [0, 0, 255]),
        (14, 2, [0; 3]),
    ] {
        assert_eq!(expected[(x, y)].0, color, "{x} {y}");
    }
    for (bbox, rect) in [
        ("12 12 4 0", "16 16 12 12"),
        ("4 12 12 0", "12 16 16 12"),
        ("12 0 4 12", "16 12 12 16"),
    ] {
        assert!(render(bbox, rect).as_raw() == expected.as_raw(), "{bbox}");
    }
}

// El fondo de una máscara de luminosidad va en el espacio de color de su grupo
// (ISO 32000-2, tabla 142).
#[test]
fn mask_backdrops_use_any_color_space() {
    let render = |space: &str, backdrop: &str| {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 16] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R /BC [{backdrop}] >> >> >> >> >>"
            )
            .into_bytes(),
            stream("", b"/M gs 1 0 0 rg 0 0 16 16 re f"),
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 8 16] /Group << /S /Transparency /CS {space} >>"),
                b"0 g 0 0 8 16 re f",
            ),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).map(|page| {
            // Dentro del grupo la máscara es negra y no se pinta nada.
            assert_eq!(page[(4, 8)].0, [255; 3], "{space}");
            page[(12, 8)].0
        })
    };
    let white = "/WhitePoint [0.9505 1 1.089]";
    for (space, backdrop) in [
        ("/DeviceGray".to_string(), "1"),
        ("/DeviceCMYK".to_string(), "0 0 0 0"),
        (format!("[/CalGray << {white} /Gamma 2.2 >>]"), "1"),
        (
            format!(
                "[/CalRGB << {white} /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]"
            ),
            "1 1 1",
        ),
        (format!("[/Lab << {white} >>]"), "100 0 0"),
    ] {
        assert_eq!(render(&space, backdrop).unwrap(), [255, 0, 0], "{space}");
    }
    let dark = format!("[/Lab << {white} >>]");
    assert_eq!(render(&dark, "0 0 0").unwrap(), [255; 3]);
    assert!(render("/DeviceRGB", "1").is_err());
}

// El papel no forma parte del grupo de la página (ISO 32000-2, 11.4.7).
#[test]
fn the_first_mark_of_a_page_has_no_backdrop_to_blend_with() {
    let modes = ["Difference", "Screen", "Color", "HardLight", "Multiply"];
    for mode in modes {
        let resources = "/XObject << /X 5 0 R >>";
        let states = format!("/ExtGState << /B << /BM /{mode} >> >>");
        for (content, form) in [
            ("/B gs 0.8 0.2 0.4 rg 0 0 8 8 re f", ""),
            // Un grupo no aislado mezcla con lo que haya detrás de él.
            (
                "/X Do",
                "/Group << /S /Transparency /K true /CS /DeviceRGB >>",
            ),
        ] {
            let doc = Document::from_bytes(pdf(&[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
                format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << {resources} {states} >> >>")
                    .into_bytes(),
                stream("", content.as_bytes()),
                stream(
                    &format!("/Subtype /Form /BBox [0 0 16 8] {form} /Resources << {states} >>"),
                    b"/B gs 0.8 0.2 0.4 rg 0 0 8 8 re f",
                ),
            ]))
            .unwrap();
            let mut renderer = doc.renderer();
            let image = renderer.render(1, 16).unwrap();
            assert_eq!(image[(4, 4)].0, [204, 51, 102], "{mode} {content}");
            assert_eq!(image[(12, 4)].0, [255; 3], "{mode} {content}");
            // Una vista posterior ya sabe cómo dibujar la página.
            renderer.render(1, 160).unwrap();
            assert_eq!(renderer.render(1, 16).unwrap(), image);
        }
    }
    // Donde ya hay pintura, la mezcla es la de siempre.
    let image = swatch("/Difference", "1 1 0", "1 0 1", 1.)
        .renderer()
        .render(1, 16);
    assert_eq!(image.unwrap()[(8, 4)].0, [0, 255, 255]);
}

// Un grupo que no está aislado mezcla con lo que tiene debajo (ISO 32000-2,
// 11.4.5), esté donde esté el modo de fusión.
#[test]
fn a_group_blends_with_its_backdrop_from_any_depth() {
    const GROUP: &str = "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency";
    const MULTIPLY: &str = "/ExtGState << /M 7 0 R >>";
    let paint = b"/M gs 0.5 g 0 0 16 8 re f";
    let render = |group: Vec<u8>, inner: Vec<u8>| {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /G 5 0 R >> >> /Contents 4 0 R >>"
                .to_vec(),
            stream("", b"0.5 g 0 0 16 8 re f /G Do"),
            group,
            inner,
            b"<< /BM /Multiply >>".to_vec(),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).unwrap()[(8, 4)].0[0]
    };
    let direct = |extra: &str| {
        let dict = format!("{GROUP} {extra} >> /Resources << {MULTIPLY} >>");
        render(stream(&dict, paint), b"null".to_vec())
    };
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 16 8]";
    let nested = |outer: &str, inner: &str| {
        let dict = format!("{GROUP} >> /Resources << /XObject << /F 6 0 R >> {outer} >>");
        render(
            stream(&dict, b"/F Do"),
            stream(&format!("{form} {inner}"), paint),
        )
    };
    let own = format!("/Resources << {MULTIPLY} >>");
    let cell = format!(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 16 8] /XStep 16 /YStep 8 {own}"
    );
    let pattern = render(
        stream(
            &format!("{GROUP} >> /Resources << /Pattern << /P 6 0 R >> >>"),
            b"/Pattern cs /P scn 0 0 16 8 re f",
        ),
        stream(&cell, paint),
    );
    // Aislado, no ve el fondo.
    assert_eq!(direct("/I true"), 128);
    assert_eq!(direct(""), 64);
    assert_eq!(nested("", &own), 64);
    // Un formulario sin recursos usa los del grupo.
    assert_eq!(nested(MULTIPLY, ""), 64);
    // Una celda empieza sin nada debajo y se coloca con mezcla normal.
    assert_eq!(pattern, 128);
}
