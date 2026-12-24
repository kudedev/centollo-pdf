//! Valores escritos como referencias (ISO 32000-2, 7.3.10).
use centollo_pdf::native::{Document, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};

const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255; 3];

fn render(objects: &[Vec<u8>]) -> RgbImage {
    let doc = Document::from_bytes(pdf(objects)).unwrap();
    doc.renderer().render(1, 16).unwrap()
}

#[test]
fn every_value_can_be_a_reference() {
    let object = |text: &str| text.as_bytes().to_vec();
    let page = render(&[
        object("<< /Type 17 0 R /Pages 2 0 R >>"),
        object(
            "<< /Type 18 0 R /Count 13 0 R /Kids [3 0 R] /MediaBox [12 0 R 12 0 R 14 0 R 14 0 R] >>",
        ),
        object(
            "<< /Type 19 0 R /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /X 5 0 R >> >> >>",
        ),
        stream("", b"/X Do"),
        // Traslada la caja al cuadrante superior derecho.
        stream(
            "/Type /XObject /Subtype 6 0 R /BBox 7 0 R /Matrix 8 0 R /Resources 9 0 R /Filter 10 0 R /DecodeParms 11 0 R",
            b"2f53207368>",
        ),
        object("/Form"),
        object("[12 0 R 12 0 R 15 0 R 15 0 R]"),
        object("[13 0 R 0 0 13 0 R 15 0 R 15 0 R]"),
        object("<< /Shading << /S 16 0 R >> >>"),
        object("[20 0 R]"),
        object("[21 0 R]"),
        object("0"),
        object("1"),
        object("16"),
        object("8"),
        object(
            "<< /ShadingType 22 0 R /ColorSpace 23 0 R /Coords [0 0 15 0 R 0] /Function 24 0 R /Extend [25 0 R 25 0 R] >>",
        ),
        object("/Catalog"),
        object("/Pages"),
        object("/Page"),
        object("/ASCIIHexDecode"),
        object("null"),
        object("2"),
        object("/DeviceRGB"),
        object(
            "<< /FunctionType 22 0 R /Domain [12 0 R 13 0 R] /N 13 0 R /C0 26 0 R /C1 26 0 R >>",
        ),
        object("true"),
        object("[13 0 R 12 0 R 12 0 R]"),
    ]);
    assert_eq!(page.dimensions(), (16, 16));
    // El origen de la imagen está arriba.
    assert_eq!(page[(12, 3)].0, RED);
    for (x, y) in [(3, 3), (3, 12), (12, 12)] {
        assert_eq!(page[(x, y)].0, WHITE);
    }
}

#[test]
fn circular_and_repeated_references_stay_bounded() {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << >> /C 5 0 R /W 6 0 R /H 7 0 R >>".to_vec(),
        stream("", b"1 0 0 rg 0 0 16 16 re f"),
        // Un array que se contiene, dos referencias en círculo y veinte niveles
        // de cien copias cada uno.
        b"[5 0 R 5 0 R]".to_vec(),
        b"8 0 R".to_vec(),
        b"[9 0 R]".to_vec(),
        b"6 0 R".to_vec(),
    ];
    for level in 9..29 {
        objects.push(format!("[{}]", format!("{} 0 R ", level + 1).repeat(100)).into_bytes());
    }
    objects.push(b"1".to_vec());
    assert_eq!(render(&objects)[(8, 8)].0, RED);
}

#[test]
fn a_palette_cannot_be_its_own_base() {
    let object = |text: &str| text.as_bytes().to_vec();
    let palette = format!("[/Indexed 6 0 R 255 <{}>]", "00".repeat(768));
    let doc = Document::from_bytes(pdf(&[
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object("<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>"),
        object("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /ColorSpace << /C 6 0 R >> /XObject << /Im 5 0 R >> >> >>"),
        stream("", b"q 16 0 0 16 0 0 cm /Im Do Q /C cs 0 sc 0 0 4 4 re f"),
        stream("/Type /XObject /Subtype /Image /Width 8 /Height 8 /BitsPerComponent 8 /ColorSpace 6 0 R", &[0; 64]),
        object(&palette),
    ]))
    .unwrap();
    // Un error o una página sin la imagen, pero nunca una recursión sin fin.
    let _ = doc.renderer().render(1, 16);
}

#[test]
fn a_long_string_is_not_copied_for_every_reference() {
    let object = |text: &str| text.as_bytes().to_vec();
    let widths = "6 0 R ".repeat(50_000);
    let start = std::time::Instant::now();
    let doc = Document::from_bytes(pdf(&[
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object("<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>"),
        object("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>"),
        stream("", b"1 0 0 rg 0 0 16 16 re f BT /F 9 Tf 1 1 Td (A) Tj ET"),
        object(&format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 0 /LastChar 255 /Widths [{widths}] >>")),
        object(&format!("({})", "x".repeat(1 << 20))),
    ]))
    .unwrap();
    let _ = doc.renderer().render(1, 16);
    // Copiarla cada vez pediría 50 GB y tardaría mucho más.
    assert!(start.elapsed().as_secs() < 20);
}
