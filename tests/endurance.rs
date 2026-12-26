//! Trabajo que crece de golpe con archivos pequeños: miles de rectángulos,
//! transparencias en cada marca, objetos que se citan muchas veces y daños que
//! se repiten. Aquí basta con acabar pronto y dibujar lo mismo que por partes.
use centollo_pdf::native::{Document, Error, Options, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};

/// Una página cuadrada con sus recursos y los objetos del 5 en adelante.
fn page(side: u32, resources: &str, content: &str, more: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {side} {side}] \
             /Resources << {resources} >> /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend_from_slice(more);
    pdf(&objects)
}
fn view(bytes: Vec<u8>, side: u32) -> Result<RgbImage, Error> {
    let doc = Document::from_bytes_for_rendering(bytes, Options::default())?;
    doc.renderer().render(1, side)
}
/// Si algún canal cambia más de lo que puede cambiar el redondeo.
fn differ(a: &RgbImage, b: &RgbImage) -> usize {
    assert_eq!(a.dimensions(), b.dimensions());
    let pairs = a.enumerate_pixels().zip(b.enumerate_pixels());
    let far = |(a, b): (&u8, &u8)| a.abs_diff(*b) > 2;
    pairs
        .filter(|(a, b)| a.2.0.iter().zip(&b.2.0).any(far))
        .count()
}
/// Rectángulos separados, más de los que se guardan como puntos.
fn boxes(range: std::ops::Range<usize>) -> String {
    range
        .map(|i| format!("{} {} 1.3 1.4 re\n", i % 90 * 2 + 5, i / 90 * 3 + 5))
        .collect()
}
const COUNT: usize = 5000;

#[test]
fn thousands_of_boxes_match_the_same_boxes_in_smaller_paths() {
    let states = "/ExtGState << /G << /ca 0.5 /CA 0.4 >> /M << /BM /Difference >> >>";
    let halves = [0..COUNT / 2, COUNT / 2..COUNT];
    for setup in ["", "/G gs", "/M gs", "/M gs /G gs"] {
        for paint in ["f", "f*", "0.4 w S", "0.4 w B"] {
            let setup = format!("{setup} 0.9 0.4 0.1 rg 0.1 0.3 0.8 RG");
            let whole = format!("{setup} {} {paint}", boxes(0..COUNT));
            let parts = halves.clone().map(|part| boxes(part) + paint + " ");
            let parts = format!("{setup} {}", parts.concat());
            let [whole, parts] =
                [whole, parts].map(|ops| view(page(190, states, &ops, &[]), 380).unwrap());
            let blank = |(_, _, p): (_, _, &centollo_pdf::native::Rgb)| p.0 == [255; 3];
            assert!(!whole.enumerate_pixels().all(blank), "{setup} {paint}");
            assert_eq!(differ(&whole, &parts), 0, "{setup} {paint}");
        }
    }
}

#[test]
fn a_clip_admits_thousands_of_boxes() {
    let ops = |boxes: String| format!("{boxes} W n 0 0.5 1 rg 0 0 190 190 re f");
    let clipped = view(page(190, "", &ops(boxes(0..COUNT)), &[]), 380).unwrap();
    let filled = format!("0 0.5 1 rg {} f", boxes(0..COUNT));
    assert_eq!(clipped, view(page(190, "", &filled, &[]), 380).unwrap());
}

#[test]
fn a_form_with_many_boxes_can_be_used_many_times() {
    let uses: String = (0..1500)
        .map(|i| format!("q 1 0 0 1 {} {} cm /X Do Q\n", i % 40, i / 40))
        .collect();
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [-600 -600 1200 1200]",
        format!("0 0 1 rg {} f", boxes(0..4200)).as_bytes(),
    );
    let image = view(page(300, "/XObject << /X 5 0 R >>", &uses, &[form]), 600).unwrap();
    assert_eq!(image[(60, 520)].0, [0, 0, 255]);
}

#[test]
fn a_group_reaches_the_far_side_of_a_large_view() {
    for (state, expected) in [("", [128; 3]), ("/ca 0.5", [192; 3])] {
        let resources = format!("/ExtGState << /G << {state} >> >> /XObject << /X 5 0 R >>");
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /I true >>",
            b"0.5 g 0 0 300 300 re f",
        );
        let image = view(page(300, &resources, "/G gs /X Do", &[form]), 3000).unwrap();
        for at in [(5, 5), (2000, 2000), (2990, 2990), (2990, 5)] {
            assert_eq!(image[at].0, expected, "{at:?}");
        }
    }
}

#[test]
fn a_large_group_uses_the_pixels_of_the_page() {
    let marks: String = (0..40)
        .map(|i| {
            let (x, y) = (f64::from(i * 37 % 190), f64::from(i * 53 % 190));
            format!(
                "0.{} g {x} {y} m {} {} l {} {y} l f\n",
                i % 9,
                x + 9.3,
                y + 7.7,
                x + 4.1
            )
        })
        .collect();
    let direct = view(page(200, "", &marks, &[]), 411).unwrap();
    for matrix in ["", "/Matrix [0 1 -1 0 200 0]"] {
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] {matrix} \
             /Group << /S /Transparency /I true >>"
        );
        let turn = match matrix {
            "" => "/X Do",
            // Deshace el giro del formulario.
            _ => "0 -1 1 0 0 200 cm /X Do",
        };
        let form = stream(&dict, marks.as_bytes());
        let image = view(page(200, "/XObject << /X 5 0 R >>", turn, &[form]), 411).unwrap();
        assert_eq!(differ(&image, &direct), 0, "{matrix}");
    }
}

#[test]
fn a_page_mixed_with_other_modes_admits_much_drawing() {
    let resources = "/ExtGState << /D << /BM /Difference >> /N << /BM /Normal >> >>";
    let marks: String = (0..30000)
        .map(|i| {
            let (x, y) = (i * 37 % 380, i * 53 % 379);
            format!(
                "0.{} g {x} {y} m {} {y} l {x} {} l f\n",
                i % 9,
                x + 15,
                y + 17
            )
        })
        .collect();
    // Con el papel a la vista y con un fondo que lo cubre.
    for ground in ["0 0 200 400 re f", "0 0 400 400 re f"] {
        let ops = format!("0.2 0.3 0.4 rg {ground} /D gs 0 0 9 9 re f /N gs {marks}");
        let image = view(page(400, resources, &ops, &[]), 400).unwrap();
        assert_ne!(image[(200, 200)].0, [255; 3]);
    }
}

#[test]
fn an_undefined_tint_leaves_the_rest_of_the_image() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
         /ColorSpace [/DeviceN [/A /B] /DeviceRGB 6 0 R]",
        &[0, 9, 255, 9],
    );
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ pop 0.5 exch div dup 0 }",
    );
    let ops = "20 0 0 20 0 0 cm /I Do";
    let bytes = page(20, "/XObject << /I 5 0 R >>", ops, &[image, tint]);
    let image = view(bytes, 20).unwrap();
    assert_eq!(image[(5, 10)].0, [255, 255, 0]);
    assert_eq!(image[(15, 10)].0, [128, 128, 0]);
}

#[test]
fn a_gradient_may_join_more_than_a_thousand_functions() {
    let count = 1500;
    let list = |value: &dyn Fn(usize) -> String, n: usize| (0..n).map(value).collect::<String>();
    let functions = list(
        &|i| {
            let [a, b] = [i, i + 1].map(|v| v as f64 / count as f64);
            format!("<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [{a} 0 0] /C1 [{b} 0 0] >>")
        },
        count,
    );
    let bounds = list(
        &|i| format!("{} ", (i + 1) as f64 / count as f64),
        count - 1,
    );
    let encode = "0 1 ".repeat(count);
    let shading = format!(
        "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function \
         << /FunctionType 3 /Domain [0 1] /Functions [{functions}] /Bounds [{bounds}] \
         /Encode [{encode}] >> >> >>"
    );
    let image = view(page(100, &shading, "/S sh", &[]), 100).unwrap();
    for x in [10, 50, 90] {
        let expected = (f64::from(x) + 0.5) * 2.55;
        assert!((f64::from(image[(x, 50)].0[0]) - expected).abs() < 2.);
    }
}

#[test]
fn an_unreadable_form_does_not_hide_the_page() {
    let ops = format!("0 0 1 rg 5 5 50 50 re f {}", "/X Do ".repeat(120_000));
    let form = stream("/Type /XObject /Subtype /Form /BBox 6 0 R", b"");
    let numbers = format!("[0 0 1 1 {}]", "0 ".repeat(8100)).into_bytes();
    let bytes = page(60, "/XObject << /X 5 0 R >>", &ops, &[form, numbers]);
    assert_eq!(view(bytes, 60).unwrap()[(30, 30)].0, [0, 0, 255]);
}

#[test]
fn streams_that_do_not_close_their_object_are_told_apart() {
    // Sin tabla ni longitudes, y con el contenido en un objeto sin `endobj`.
    let bytes = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >>\n\
        2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >>\n\
        3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R >>\n\
        4 0 obj << /Length 9 0 R >> stream\n0 1 0 rg 0 0 20 20 re f\nendstream\n\
        5 0 obj << /Length 9 0 R >> stream\n1 0 0 rg 0 0 20 20 re f\nendstream\nendobj\n";
    let image = view(bytes.to_vec(), 20).unwrap();
    assert_eq!(image[(10, 10)].0, [0, 255, 0]);
    // Buscar cada cierre hasta el final del archivo sería cuadrático.
    let mut many = bytes.to_vec();
    for k in 10..60_000 {
        let object = format!("{k} 0 obj << /Length 0 0 R >> stream\nabc\nendstream x\n");
        many.extend_from_slice(object.as_bytes());
    }
    assert_eq!(view(many, 20).unwrap(), image);
}

#[cfg(feature = "passwords")]
#[test]
fn an_encryption_dictionary_is_not_copied_with_what_it_does_not_use() {
    let fan = |id: usize| -> String { (0..1500).map(|i| format!("/K{i} {id} 0 R ")).collect() };
    let zeros = "00".repeat(32);
    let mut bytes = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n".to_vec();
    for object in [
        "2 0 obj << /Type /Pages /Kids [] /Count 0 >>".to_string(),
        format!(
            "5 0 obj << /Filter /Standard /V 2 /R 3 /Length 128 /P -4 /O <{zeros}> /U <{zeros}> \
             /CF 6 0 R {} >>",
            fan(6)
        ),
        format!("6 0 obj << {} >>", fan(7)),
        format!("7 0 obj << {} >>", fan(8)),
        "8 0 obj << /A 1 >>".to_string(),
        "trailer << /Root 1 0 R /Encrypt 5 0 R /ID [<00> <00>] >>".to_string(),
    ] {
        bytes.extend_from_slice(object.as_bytes());
        bytes.extend_from_slice(b"\nendobj\n");
    }
    assert!(matches!(view(bytes, 20), Err(Error::Password)));
}

#[cfg(feature = "jpeg")]
#[test]
fn a_jpeg_may_hold_two_inks() {
    // Un bloque de 8 por 8 con las tintas en 168 y en 88.
    let mut data = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    data.extend([8; 64]);
    data.extend([0xff, 0xc0, 0, 14, 8, 0, 8, 0, 8, 2, 1, 0x11, 0, 2, 0x11, 0]);
    data.extend([0xff, 0xc4, 0, 21, 0, 1, 1]);
    data.extend([0; 14]);
    data.extend([0, 6, 0xff, 0xc4, 0, 20, 0x10, 1]);
    data.extend([0; 15]);
    data.extend([0, 0xff, 0xda, 0, 10, 2, 1, 0, 2, 0, 0, 63, 0]);
    data.extend([0xa8, 0x4b, 0xbf, 0xff, 0xd9]);
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /BitsPerComponent 8 \
         /Filter /DCTDecode /ColorSpace [/DeviceN [/A /B] /DeviceRGB 6 0 R]",
        &data,
    );
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ 0 }",
    );
    let ops = "20 0 0 20 0 0 cm /I Do";
    let bytes = page(20, "/XObject << /I 5 0 R >>", ops, &[image, tint]);
    let [r, g, b] = view(bytes, 20).unwrap()[(10, 10)].0;
    assert!(
        r.abs_diff(168) <= 1 && g.abs_diff(88) <= 1 && b == 0,
        "{r} {g} {b}"
    );
}
