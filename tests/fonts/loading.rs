//! La carga de una fuente: lo que rechaza de su diccionario, lo que solo
//! admite para mostrar la página y lo que toma de su descriptor y de su programa.
use super::*;
use centollo_pdf::native::Options;

/// Fuente TrueType de cajas: la A ocupa la celda entera y la B, la mitad de arriba.
pub(super) fn letters() -> Vec<u8> {
    truetype(&[(3, 1, &[(0x41, 1), (0x42, 2)])], ["x", "y"])
}
/// Página de 16 × 16 con la fuente /F en el objeto 5. Los de `extra` van
/// detrás, y el 6 es además la fuente /G.
pub(super) fn sheet(font: &str, content: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![font.as_bytes().to_vec()];
    objects.extend_from_slice(extra);
    page(
        [16, 16],
        "/Font << /F 5 0 R /G 6 0 R >>",
        content.as_bytes(),
        &objects,
    )
}
/// Apertura estricta: lo que no se puede leer es un error.
pub(super) fn strict(bytes: &[u8]) -> Document {
    Document::from_bytes(bytes.to_vec()).unwrap()
}
/// Apertura para mostrar la página, que aprovecha lo que se pueda leer.
pub(super) fn viewed(bytes: &[u8]) -> Document {
    Document::from_bytes_for_rendering(bytes.to_vec(), Options::default()).unwrap()
}
/// Lo que hay en cada celda de 4 × 4 de la página, por filas y de arriba
/// abajo: `#` la caja entera, `^` su mitad de arriba, `_` su cuarto de abajo,
/// `.` nada y `?` otra cosa, como una letra de la sustituta.
pub(super) fn cells(image: &RgbImage) -> String {
    let mut out = String::new();
    for row in (0..4).rev() {
        for column in 0..4 {
            let dark = |dy: u32| at(image, column * 4 + 1, row * 4 + dy) != WHITE;
            out.push(match [dark(3), dark(1), dark(0)] {
                [true, true, true] => '#',
                [true, false, false] => '^',
                [false, false, true] => '_',
                [false, false, false] => '.',
                _ => '?',
            });
        }
        if row != 0 {
            out.push('/');
        }
    }
    out
}
/// El dibujo de la página a un píxel por punto, o su error, y las partes
/// ilegibles que dice haber omitido.
pub(super) fn drawn(doc: &Document) -> (String, u64) {
    let mut renderer = doc.renderer();
    let found = match renderer.render(1, 16) {
        Ok(image) => cells(&image),
        Err(e) => format!("{e:?}"),
    };
    (found, renderer.stats().recovered)
}
/// El texto de la página, o su error.
pub(super) fn read(doc: &Document) -> String {
    match doc.text_page(1) {
        Ok(text) => text.content,
        Err(e) => format!("{e:?}"),
    }
}
/// Dónde empieza y dónde acaba cada glifo, en milésimas de punto.
pub(super) fn spans(doc: &Document) -> Vec<[i64; 2]> {
    let text = doc.text_page(1).unwrap();
    let spans = text.glyphs.iter();
    spans
        .map(|g| [g.quad[0][0], g.quad[1][0]].map(|x| (x * 1000.).round() as i64))
        .collect()
}
/// El dibujo, cuatro veces mayor, para comparar letras de verdad.
pub(super) fn large(doc: &Document) -> RgbImage {
    doc.renderer().render(1, 64).unwrap()
}
/// Con las dos aperturas, el error de dibujar y el de leer el texto.
pub(super) fn rejected(bytes: &[u8]) -> [String; 4] {
    let (strict, view) = (strict(bytes), viewed(bytes));
    [drawn(&strict).0, read(&strict), drawn(&view).0, read(&view)]
}
pub(super) fn all(message: &str) -> [String; 4] {
    [(); 4].map(|_| message.to_string())
}

pub(super) const BLANK: &str = "..../..../..../....";
/// Las tres letras ABA de la fuente de cajas, arriba a la izquierda.
const SHOW: &str = "BT /F 4 Tf 0 12 Td (ABA) Tj ET";
const ABA: &str = "#^#./..../..../....";
/// Descriptor de la fuente de cajas, con su archivo en el objeto 8.
const DESCRIPTOR: &str = "<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontFile2 8 0 R >>";
const HELVETICA: &str =
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
/// Fuente simple de cajas: su descriptor es el objeto 7.
fn boxes(more: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Box /FontDescriptor 7 0 R /Encoding /WinAnsiEncoding {more} >>"
    )
}
/// La página de la fuente de cajas con otro descriptor y lo que siga al archivo.
fn boxed(more: &str, descriptor: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        b"null".to_vec(),
        descriptor.as_bytes().to_vec(),
        stream("", &letters()),
    ];
    objects.extend_from_slice(extra);
    sheet(&boxes(more), SHOW, &objects)
}
/// Fuente compuesta de cajas con el descendiente en el objeto 6: el CID 1
/// es la caja entera y el 2, su mitad de arriba.
const CHILD: &str = "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity >>";
fn composite(font: &str) -> Vec<u8> {
    sheet(
        font,
        "BT /F 4 Tf 0 12 Td <00010002> Tj ET",
        &[
            CHILD.into(),
            DESCRIPTOR.into(),
            stream("", &letters()),
            stream("", b"2 beginbfchar <0001> <0041> <0002> <0042> endbfchar"),
        ],
    )
}

#[test]
fn a_damaged_to_unicode_is_ignored_only_for_viewing() {
    let page = |map: &str| {
        boxed(
            "/ToUnicode 9 0 R",
            DESCRIPTOR,
            &[stream("", map.as_bytes())],
        )
    };
    // El mapa da el texto y no elige los contornos.
    let good = page("1 beginbfchar <41> <0058> endbfchar");
    assert_eq!(drawn(&strict(&good)), (ABA.into(), 0));
    assert_eq!(read(&strict(&good)), "XBX\n");
    // Uno dañado es un error. Para mostrar la página se prescinde de él y
    // queda la codificación de la fuente, sin anotar nada: no falta ninguna
    // letra.
    for (map, message) in [
        (
            "1 beginbfrange <42> <41> <0041> endbfrange",
            "Pdf(\"intervalo de CMap\")",
        ),
        (
            "<< 1 beginbfchar <41> <0058> endbfchar",
            "Pdf(\"diccionario de CMap\")",
        ),
    ] {
        let bytes = page(map);
        assert_eq!(drawn(&strict(&bytes)), (message.into(), 0));
        assert_eq!(read(&strict(&bytes)), message);
        assert_eq!(drawn(&viewed(&bytes)), (ABA.into(), 0));
        assert_eq!(read(&viewed(&bytes)), "ABA\n");
    }
    // Un límite de lectura no se perdona nunca.
    let huge = page("70000 beginbfchar <41> <0058> endbfchar");
    assert_eq!(rejected(&huge), all("Limit(\"CMap\")"));
}

#[test]
fn a_composite_font_needs_its_encoding_and_one_descendant() {
    let font = |more: &str| format!("<< /Type /Font /Subtype /Type0 /BaseFont /Box {more} >>");
    let good = composite(&font("/Encoding /Identity-H /DescendantFonts [6 0 R]"));
    assert_eq!(drawn(&strict(&good)), ("#^../..../..../....".into(), 0));
    assert_eq!(spans(&strict(&good)), [[0, 4000], [4000, 8000]]);
    for (more, message) in [
        ("/DescendantFonts [6 0 R]", "Pdf(\"clave obligatoria\")"),
        ("/Encoding /Identity-H", "Pdf(\"clave obligatoria\")"),
        (
            "/Encoding /Identity-H /DescendantFonts []",
            "Pdf(\"descendiente CID\")",
        ),
        (
            "/Encoding /Identity-H /DescendantFonts [6 0 R 6 0 R]",
            "Pdf(\"descendiente CID\")",
        ),
        (
            "/Encoding /Identity-H /DescendantFonts 6 0 R",
            "Pdf(\"array\")",
        ),
        (
            "/Encoding /Identity-H /DescendantFonts [3]",
            "Pdf(\"diccionario\")",
        ),
    ] {
        let bytes = composite(&font(more));
        assert_eq!(drawn(&strict(&bytes)), (message.into(), 0), "{more}");
        assert_eq!(read(&strict(&bytes)), message, "{more}");
        // Para mostrar la página, la fuente se cambia por otra con su nombre
        // y la página lo anota. El texto no se puede leer.
        assert_eq!(drawn(&viewed(&bytes)), (BLANK.into(), 1), "{more}");
        assert_eq!(read(&viewed(&bytes)), message, "{more}");
    }
    // Una codificación desconocida no se puede suplir, y se mira antes que
    // los descendientes.
    let unknown = composite(&font("/Encoding /Nada-H /DescendantFonts []"));
    assert_eq!(rejected(&unknown), all("Unsupported(\"codificación CID\")"));
}

#[test]
fn a_lost_descendant_is_replaced_only_with_identity_h_and_a_text_map() {
    let font = |more: &str| {
        composite(&format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Helvetica /DescendantFonts [null] {more} >>"
        ))
    };
    let lost = font("/Encoding /Identity-H /ToUnicode 9 0 R");
    assert_eq!(rejected(&lost)[..2], all("Pdf(\"diccionario\")")[..2]);
    // ToUnicode dice qué letras son, y cada una avanza un em.
    let view = viewed(&lost);
    assert_eq!(drawn(&view), ("??../..../..../....".into(), 0));
    assert_eq!(read(&view), "AB\n");
    assert_eq!(spans(&view), [[0, 4000], [4000, 8000]]);
    // Sin ese mapa, o con otra codificación, no se sabe qué letras son.
    for more in [
        "/Encoding /Identity-H",
        "/Encoding /Identity-V /ToUnicode 9 0 R",
    ] {
        let bytes = font(more);
        assert_eq!(drawn(&viewed(&bytes)), (BLANK.into(), 1), "{more}");
        assert_eq!(read(&viewed(&bytes)), "Pdf(\"diccionario\")", "{more}");
    }
}

#[test]
fn only_the_known_font_types_are_loaded() {
    let page = |font: &str| sheet(font, "BT /F 4 Tf 0 12 Td (AB) Tj ET", &[]);
    let unknown = page("<< /Type /Font /Subtype /Otro /BaseFont /Helvetica >>");
    assert_eq!(rejected(&unknown), all("Unsupported(\"tipo de fuente\")"));
    // Una fuente de varios ejes se trata como una Type 1.
    let simple = page("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let axes = page("<< /Type /Font /Subtype /MMType1 /BaseFont /Helvetica >>");
    assert_eq!(large(&strict(&axes)), large(&strict(&simple)));
    assert_eq!(read(&strict(&axes)), "AB\n");
    assert_eq!(spans(&strict(&axes)), spans(&strict(&simple)));
}

#[test]
fn widths_come_from_the_font_and_missing_ones_from_its_descriptor() {
    let missing =
        "<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontFile2 8 0 R /MissingWidth 250 >>";
    let narrow = "/FirstChar 65 /LastChar 65 /Widths [500]";
    for (more, descriptor, expected) in [
        // Sin Widths avanza lo que diga el programa: un em cada caja.
        ("", DESCRIPTOR, [[0, 4000], [4000, 8000], [8000, 12000]]),
        // Con Widths, un código que no está en ella no avanza.
        (narrow, DESCRIPTOR, [[0, 2000], [2000, 2000], [2000, 4000]]),
        // O avanza MissingWidth, en milésimas de em.
        (narrow, missing, [[0, 2000], [2000, 3000], [3000, 5000]]),
        // Que sin Widths no cuenta.
        ("", missing, [[0, 4000], [4000, 8000], [8000, 12000]]),
    ] {
        let doc = strict(&boxed(more, descriptor, &[]));
        assert_eq!(read(&doc), "ABA\n");
        assert_eq!(spans(&doc), expected, "{more} {descriptor}");
    }
}

#[test]
fn the_descriptor_is_read_before_the_widths() {
    let with = |keys: &str| {
        format!("<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontFile2 8 0 R {keys} >>")
    };
    let plain = with("");
    for (more, descriptor, message) in [
        ("/FontDescriptor 3", plain.clone(), "Pdf(\"diccionario\")"),
        ("", with("/MissingWidth (x)"), "Pdf(\"número\")"),
        ("/FirstChar (x)", plain.clone(), "Pdf(\"número\")"),
        ("/Widths (x)", plain.clone(), "Pdf(\"array\")"),
        ("/Widths [(x)]", plain.clone(), "Pdf(\"número\")"),
        // El descriptor, antes que las anchuras.
        (
            "/FontDescriptor 3 /Widths (x)",
            plain.clone(),
            "Pdf(\"diccionario\")",
        ),
        ("/Widths (x)", with("/MissingWidth (x)"), "Pdf(\"número\")"),
        // MissingWidth, antes que el archivo, y el archivo, antes que las anchuras.
        (
            "",
            "<< /Type /FontDescriptor /FontFile2 3 /MissingWidth (x) >>".to_string(),
            "Pdf(\"número\")",
        ),
        (
            "/Widths (x)",
            "<< /Type /FontDescriptor /FontFile2 3 >>".to_string(),
            "Pdf(\"referencia\")",
        ),
        // Y FirstChar, antes que Widths.
        (
            "/FirstChar (x) /Widths (y)",
            plain.clone(),
            "Pdf(\"número\")",
        ),
        ("/FirstChar 1 /Widths (y)", plain.clone(), "Pdf(\"array\")"),
    ] {
        let bytes = boxed(more, &descriptor, &[]);
        assert_eq!(drawn(&strict(&bytes)), (message.into(), 0), "{more}");
        assert_eq!(read(&strict(&bytes)), message, "{more}");
    }
}

#[test]
fn the_program_is_taken_from_the_first_file_key_that_applies() {
    let garbage = stream("", b"esto no es una fuente");
    let page = |subtype: &str, keys: &str| {
        let font = format!(
            "<< /Type /Font /Subtype /{subtype} /BaseFont /Box /FontDescriptor 7 0 R /Encoding /WinAnsiEncoding >>"
        );
        let descriptor = format!("<< /Type /FontDescriptor /FontName /Box /Flags 32 {keys} >>");
        sheet(
            &font,
            SHOW,
            &[
                b"<< >>".to_vec(),
                descriptor.into_bytes(),
                stream("", &letters()),
                garbage.clone(),
            ],
        )
    };
    // FontFile2 antes que FontFile3, y los dos antes que FontFile. El
    // formato lo dicen los bytes, no la clave.
    for (subtype, keys) in [
        ("TrueType", "/FontFile2 8 0 R"),
        ("TrueType", "/FontFile2 8 0 R /FontFile3 9 0 R"),
        ("TrueType", "/FontFile2 8 0 R /FontFile 9 0 R"),
        ("Type1", "/FontFile3 8 0 R /FontFile 9 0 R"),
        ("Type1", "/FontFile3 8 0 R"),
        ("Type1", "/FontFile 8 0 R"),
        ("Type1", "/FontFile2 8 0 R"),
    ] {
        let doc = strict(&page(subtype, keys));
        assert_eq!(drawn(&doc), (ABA.into(), 0), "{keys}");
        assert_eq!(spans(&doc), [[0, 4000], [4000, 8000], [8000, 12000]]);
    }
    for (keys, message) in [
        ("/FontFile2 3", "Pdf(\"referencia\")"),
        ("/FontFile2 6 0 R", "Pdf(\"archivo de fuente\")"),
        ("/FontFile2 9 0 R", "Unsupported(\"formato de fuente\")"),
        ("/FontFile3 9 0 R", "Unsupported(\"formato de fuente\")"),
        ("/FontFile 9 0 R", "Unsupported(\"formato de fuente\")"),
        (
            "/FontFile2 9 0 R /FontFile 8 0 R",
            "Unsupported(\"formato de fuente\")",
        ),
    ] {
        let bytes = page("TrueType", keys);
        assert_eq!(drawn(&strict(&bytes)), (message.into(), 0), "{keys}");
        assert_eq!(read(&strict(&bytes)), message, "{keys}");
    }
}

#[test]
fn an_unreadable_program_is_replaced_only_for_viewing() {
    let page = |keys: &str| {
        let descriptor = format!("<< /Type /FontDescriptor /FontName /Box /Flags 32 {keys} >>");
        sheet(
            &boxes(""),
            SHOW,
            &[
                b"null".to_vec(),
                descriptor.into_bytes(),
                stream("", b"esto no es una fuente"),
            ],
        )
    };
    let unreadable = page("/FontFile2 8 0 R");
    assert_eq!(
        rejected(&unreadable)[..2],
        all("Unsupported(\"formato de fuente\")")[..2]
    );
    // Para mostrar la página queda como una fuente sin incrustar: las letras
    // de la sustituta con sus anchuras, sin anotar nada.
    let absent = strict(&page(""));
    let view = viewed(&unreadable);
    assert_eq!(drawn(&view).1, 0);
    assert_eq!(large(&view), large(&absent));
    assert_eq!(read(&view), "ABA\n");
    assert_eq!(spans(&view), spans(&absent));
    assert_eq!(spans(&view), [[0, 2668], [2668, 5336], [5336, 8004]]);
    // Tampoco cuenta ya como TrueType: el primer código de un subconjunto
    // simbólico no enseña el glifo que falta de la sustituta, aunque su
    // anchura sea la de ese glifo.
    let first = |keys: &str| {
        sheet(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Box /FirstChar 1 /LastChar 1 /Widths [750] /FontDescriptor 6 0 R /ToUnicode 8 0 R >>",
            "BT /F 14 Tf 1 2 Td <01> Tj ET",
            &[
                format!("<< /Type /FontDescriptor /FontName /Box /Flags 4 {keys} >>").into_bytes(),
                stream("", b"esto no es una fuente"),
                stream("", b"1 beginbfchar <01> <0058> endbfchar"),
            ],
        )
    };
    let view = viewed(&first("/FontFile2 7 0 R"));
    assert_eq!(drawn(&view), (BLANK.into(), 0));
    assert_eq!(read(&view), "X\n");
    assert_eq!(spans(&view), [[1000, 11500]]);
    assert_eq!(drawn(&strict(&first(""))), (BLANK.into(), 0));
}

/// Lleva una tabla al final del archivo, para que un corte la alcance antes
/// que a las demás.
fn last(font: &mut Vec<u8>, tag: &[u8; 4]) {
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    for at in (0..count).map(|i| 12 + 16 * i) {
        if &font[at..at + 4] == tag {
            let field = |i: usize| u32::from_be_bytes(font[at + i..at + i + 4].try_into().unwrap());
            let (offset, len) = (field(8) as usize, field(12) as usize);
            let end = font.len() as u32;
            font[at + 8..at + 12].copy_from_slice(&end.to_be_bytes());
            font.extend_from_within(offset..offset + len);
        }
    }
}
/// La fuente de cajas en hexadecimal, sin los 34 bytes del contorno de la B y
/// con un carácter que no es hexadecimal donde se corta. Y su longitud entera.
fn cut() -> (Vec<u8>, usize) {
    let mut font = letters();
    last(&mut font, b"glyf");
    let kept = &font[..font.len() - 34];
    let mut hex: Vec<u8> = kept
        .iter()
        .flat_map(|b| format!("{b:02x}").into_bytes())
        .collect();
    hex.extend(b"zz");
    (hex, font.len())
}

#[test]
fn a_damaged_program_keeps_its_readable_outlines_only_for_viewing() {
    let (hex, whole) = cut();
    let simple = boxes("");
    let page = |file: &str| {
        sheet(
            &simple,
            "BT /F 4 Tf 0 12 Td (AB) Tj /G 4 Tf 0 -4 Td (AB) Tj ET",
            &[
                simple.clone().into_bytes(),
                DESCRIPTOR.into(),
                stream(&format!("/Filter /ASCIIHexDecode {file}"), &hex),
            ],
        )
    };
    let damaged = page(&format!("/Length1 {whole}"));
    assert_eq!(rejected(&damaged)[..2], all("Pdf(\"ASCIIHex\")")[..2]);
    // Para mostrar la página se aprovecha lo que se lee: la A es la de la
    // fuente y la B, que ha perdido su contorno, la de un repuesto. Las dos
    // fuentes comparten el archivo, y cada una lleva su repuesto.
    let view = viewed(&damaged);
    assert_eq!(drawn(&view), ("#?../#?../..../....".into(), 0));
    assert_eq!(read(&view), "ABAB\n");
    assert_eq!(spans(&view)[..2], [[0, 4000], [4000, 8000]]);
    // Lo que falta se completa con ceros hasta Length1. Sin esa longitud no
    // queda ningún contorno y las dos letras son del repuesto.
    for file in ["", "/Length1 10"] {
        assert_eq!(
            drawn(&viewed(&page(file))),
            ("??../??../..../....".into(), 0),
            "{file}"
        );
    }
}

#[test]
fn a_damaged_composite_program_has_no_spare() {
    let (hex, whole) = cut();
    let bytes = sheet(
        "<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>",
        "BT /F 4 Tf 0 12 Td <00010002> Tj ET",
        &[
            CHILD.into(),
            DESCRIPTOR.into(),
            stream(&format!("/Filter /ASCIIHexDecode /Length1 {whole}"), &hex),
            stream("", b"2 beginbfchar <0001> <0041> <0002> <0042> endbfchar"),
        ],
    );
    assert_eq!(rejected(&bytes)[..2], all("Pdf(\"ASCIIHex\")")[..2]);
    // El glifo que falta se queda en blanco, aunque ToUnicode diga qué letra es.
    let view = viewed(&bytes);
    assert_eq!(drawn(&view), ("#.../..../..../....".into(), 0));
    assert_eq!(read(&view), "AB\n");
}

#[test]
#[cfg(feature = "flate")]
fn a_truncated_flate_program_is_damaged_too() {
    let mut font = letters();
    last(&mut font, b"glyf");
    let mut data = support::stored(&font);
    // Sin la suma final ni el contorno de la B.
    data.truncate(data.len() - 4 - 34);
    let file = stream(
        &format!("/Filter /FlateDecode /Length1 {}", font.len()),
        &data,
    );
    let bytes = sheet(
        &boxes(""),
        "BT /F 4 Tf 0 12 Td (AB) Tj ET",
        &[b"null".to_vec(), DESCRIPTOR.into(), file],
    );
    assert_eq!(
        rejected(&bytes)[..2],
        all("Pdf(\"datos incompletos\")")[..2]
    );
    assert_eq!(drawn(&viewed(&bytes)), ("#?../..../..../....".into(), 0));
}

/// Liberation Sans, y la misma con el formato de su tabla de posiciones mal
/// declarado: 256 en lugar de 1.
fn misplaced() -> [Vec<u8>; 2] {
    let good = include_bytes!("../../assets/liberation/LiberationSans-Regular.ttf").to_vec();
    let mut wrong = good.clone();
    let count = usize::from(u16::from_be_bytes([wrong[4], wrong[5]]));
    let head = (0..count)
        .map(|i| 12 + 16 * i)
        .find(|&at| &wrong[at..at + 4] == b"head")
        .unwrap();
    let offset = u32::from_be_bytes(wrong[head + 8..head + 12].try_into().unwrap()) as usize;
    assert_eq!(wrong[offset + 50..offset + 52], [0, 1]);
    wrong[offset + 50..offset + 52].copy_from_slice(&[1, 0]);
    [good, wrong]
}

#[test]
fn truetype_locations_are_restored_only_for_viewing() {
    let [good, wrong] = misplaced();
    let page = |font: &str, text: &str, file: &[u8]| {
        sheet(
            font,
            &format!("BT /F 14 Tf 1 2 Td {text} Tj ET"),
            &[CHILD.into(), DESCRIPTOR.into(), stream("", file)],
        )
    };
    let simple = |subtype: &str| {
        format!(
            "<< /Type /Font /Subtype /{subtype} /BaseFont /Box /FontDescriptor 7 0 R /Encoding /WinAnsiEncoding >>"
        )
    };
    let composite = "<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [6 0 R] >>";
    // El glifo 0x24 de Liberation Sans es la A.
    for (font, text, restored) in [
        (simple("TrueType"), "(A)", true),
        (composite.to_string(), "<0024>", true),
        // Solo en una fuente TrueType o en una compuesta con ese programa.
        (simple("Type1"), "(A)", false),
    ] {
        let expected = large(&strict(&page(&font, text, &good)));
        let bytes = page(&font, text, &wrong);
        assert_ne!(large(&strict(&bytes)), expected, "{font}");
        let view = viewed(&bytes);
        assert_eq!(large(&view) == expected, restored, "{font}");
        assert_eq!(drawn(&view).1, 0);
    }
}

#[test]
fn the_program_is_limited_to_32_mebibytes() {
    // Ceros en tramos de 128, con RunLengthDecode.
    let page = |len: usize| {
        let mut data = [129, 0].repeat(len / 128);
        data.extend([0, 0].repeat(len % 128));
        data.push(128);
        sheet(
            &boxes(""),
            SHOW,
            &[
                b"null".to_vec(),
                DESCRIPTOR.into(),
                stream("/Filter /RunLengthDecode", &data),
            ],
        )
    };
    // Con 32 MiB justos se descomprime, y no es una fuente.
    assert_eq!(
        rejected(&page(32 << 20))[..2],
        all("Unsupported(\"formato de fuente\")")[..2]
    );
    // Con un byte más no se descomprime, tampoco para mostrar la página.
    assert_eq!(
        rejected(&page((32 << 20) + 1)),
        all("Limit(\"bytes decodificados\")")
    );
}

#[test]
fn a_font_is_kept_for_the_next_page_only_while_its_program_fits() {
    // Dos páginas con las mismas dos fuentes compuestas, /F y /G, que usan el
    // mismo programa. Lleva ceros detrás de las tablas hasta medio mebibyte.
    let mut program = letters();
    program.resize(512 << 10, 0);
    let sheet = "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R /G 10 0 R >> >> /Contents 4 0 R >>";
    let font = |child: u32| {
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [{child} 0 R] >>")
            .into_bytes()
    };
    let bytes = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 9 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
        sheet.into(),
        stream("", b"BT /F 4 Tf 0 12 Td <00010002> Tj /G 4 Tf <0001> Tj ET"),
        font(6),
        CHILD.into(),
        DESCRIPTOR.into(),
        stream("", &program),
        sheet.into(),
        font(11),
        CHILD.into(),
    ]);
    // Cuántas fuentes de la primera página recibe la segunda ya cargadas.
    let reused = |cache_bytes| {
        let options = Options {
            cache_bytes,
            ..Default::default()
        };
        let mut renderer = Document::from_bytes_with(bytes.clone(), options)
            .unwrap()
            .renderer();
        let first = renderer.render(1, 16).unwrap();
        assert_eq!(cells(&first), "#^#./..../..../....");
        assert!(renderer.render(2, 16).unwrap() == first);
        let hits = renderer.stats().font_hits;
        // Al volver a la primera, otras tantas: lo guardado no se cuenta dos
        // veces. A otro tamaño, porque al mismo se repite sin pedir fuentes.
        renderer.render(1, 32).unwrap();
        assert_eq!(renderer.stats().font_hits, 2 * hits);
        hits
    };
    // Lo que se guarda de una página a otra tiene un octavo de la caché, y
    // cada fuente cuenta el programa entero, también la que lo comparte. En
    // 1.152 KiB caben las dos; en 576, solo la primera; en 448, ninguna.
    assert_eq!(reused(9 << 20), 2);
    assert_eq!(reused(9 << 19), 1);
    assert_eq!(reused(7 << 19), 0);
}

/// Dos páginas iguales con /F en el objeto 6. ¿La segunda recibe la fuente entera?
fn font_hits(content: &str, objects: &[Vec<u8>], cache_bytes: usize) -> u64 {
    let sheet =
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 6 0 R >> >> /Contents 5 0 R >>";
    let mut parts = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
        sheet.to_vec(),
        sheet.to_vec(),
        stream("", content.as_bytes()),
    ];
    parts.extend_from_slice(objects);
    let options = Options {
        cache_bytes,
        ..Default::default()
    };
    let mut r = Document::from_bytes_with(pdf(&parts), options)
        .unwrap()
        .renderer();
    let first = r.render(1, 64).unwrap();
    assert_eq!(first, r.render(2, 64).unwrap());
    assert!(r.cached_list_bytes() + r.cached_pixel_bytes() + r.cached_image_bytes() <= cache_bytes);
    r.stats().font_hits
}

#[test]
fn simple_fonts_pay_for_the_name_index_only_when_built() {
    let reused = |font: &str, program: &[u8], cache_bytes| {
        font_hits(
            SHOW,
            &[font.into(), DESCRIPTOR.into(), stream("", program)],
            cache_bytes,
        )
    };
    // Con 128 KiB para fuentes y formularios cabe la sustituta WinAnsi.
    // Una diferencia por nombre crea el índice aunque pida la misma A.
    let named = HELVETICA.replace(
        "/WinAnsiEncoding",
        "<< /BaseEncoding /WinAnsiEncoding /Differences [65 /A] >>",
    );
    assert_eq!(reused(HELVETICA, &[], 1 << 20), 1);
    assert_eq!(reused(&named, &[], 1 << 20), 0);
    assert_eq!(reused(&named, &[], 4 << 20), 1);

    // El programa incrustado sigue contando aunque no necesite el índice.
    let data = include_bytes!("../../assets/liberation/LiberationSans-Regular.ttf");
    assert_eq!(reused(&boxes(""), data, 2 << 20), 0);
    assert_eq!(reused(&boxes(""), data, 6 << 20), 1);
}

#[cfg(feature = "flate")]
#[test]
fn a_font_can_fit_after_releasing_the_unused_decode_buffer() {
    let program = |length| {
        let mut data = letters();
        data.resize(length, 0);
        [
            boxes("").into_bytes(),
            DESCRIPTOR.into(),
            stream("/Filter /FlateDecode", &support::stored(&data)),
        ]
    };
    // La reserva inicial de Flate supera los 256 KiB. El programa y
    // sus glifos caben en esa cuota, pero no en 64 KiB.
    let objects = program(96 << 10);
    assert_eq!(font_hits(SHOW, &objects, 2 << 20), 1);
    assert_eq!(font_hits(SHOW, &objects, 512 << 10), 0);
    // Al superar 1 MiB, el búfer crece a 2 MiB y se conserva entero.
    // Aunque los datos cabrían en 1,5 MiB, la reserva no cabe.
    let large = program((1 << 20) + 1);
    assert_eq!(font_hits(SHOW, &large, 12 << 20), 0);
    assert_eq!(font_hits(SHOW, &large, 24 << 20), 1);
}

#[test]
fn only_a_whole_page_without_replaced_fonts_keeps_them_for_the_next() {
    // Dos páginas que usan la misma fuente simple.
    let show = "BT /F 4 Tf 0 12 Td (AB) Tj ET";
    let turn = |open: fn(&[u8]) -> Document, font: &str, first: &str| {
        let sheet = |contents: u32| {
            format!("<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 7 0 R >> >> /Contents {contents} 0 R >>")
                .into_bytes()
        };
        let mut renderer = open(&pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
            sheet(5),
            sheet(6),
            stream("", first.as_bytes()),
            stream("", show.as_bytes()),
            font.into(),
        ]))
        .renderer();
        let whole = renderer.render(1, 16).is_ok();
        renderer.render(2, 16).unwrap();
        (
            whole,
            renderer.stats().font_hits,
            renderer.stats().recovered,
        )
    };
    assert_eq!(turn(strict, HELVETICA, show), (true, 1, 0));
    // La primera se interrumpe después de usar la fuente.
    let broken = format!("{show} /X Do");
    assert_eq!(turn(strict, HELVETICA, &broken), (false, 0, 0));
    // Una fuente ilegible se cambia por otra: cada página tiene que decirlo.
    let nameless = "<< /Type /Font /Subtype /Type1 >>";
    assert_eq!(turn(viewed, nameless, show), (true, 0, 2));
}

#[test]
fn fonts_are_kept_only_in_what_the_cached_forms_leave() {
    // De los 576 KiB de la cuota, la fuente ocupa más de 512 y el formulario,
    // unos 240: caben por separado, pero no juntos.
    let mut program = letters();
    program.resize(512 << 10, 0);
    let marks: String = (0..20)
        .map(|n| format!("{} 0 .05 8 re ", f64::from(n) / 10.))
        .collect();
    // Aciertos de formularios y de fuentes en la segunda de dos páginas iguales.
    let turn = |content: &str| {
        let sheet = b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 6 0 R >> /XObject << /X 9 0 R >> >> /Contents 5 0 R >>";
        let bytes = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
            sheet.to_vec(),
            sheet.to_vec(),
            stream("", content.as_bytes()),
            boxes("").into(),
            DESCRIPTOR.into(),
            stream("", &program),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 16 16]",
                format!("{marks} f").as_bytes(),
            ),
        ]);
        let options = Options {
            cache_bytes: 9 << 19,
            ..Default::default()
        };
        let mut renderer = Document::from_bytes_with(bytes, options)
            .unwrap()
            .renderer();
        for n in 1..=2 {
            renderer.render(n, 256).unwrap();
        }
        (renderer.stats().form_hits, renderer.stats().font_hits)
    };
    assert_eq!(turn("BT /F 4 Tf 0 12 Td (A) Tj ET"), (0, 1));
    assert_eq!(turn("/X Do"), (1, 0));
    assert_eq!(turn("/X Do BT /F 4 Tf 0 12 Td (A) Tj ET"), (1, 0));
}

#[test]
fn a_range_of_to_unicode_counts_like_its_single_codes() {
    // Un intervalo de 256 códigos se guarda sin desplegar. Tiene que ganar
    // igual a los nombres de la codificación.
    let page = |font: &str, map: &str| {
        sheet(
            font,
            "BT /F 4 Tf 0 12 Td (AB) Tj ET",
            &[
                b"null".to_vec(),
                b"null".to_vec(),
                b"null".to_vec(),
                stream("", map.as_bytes()),
            ],
        )
    };
    let range = "1 beginbfrange <00> <FF> <0100> endbfrange";
    for encoding in [
        "",
        "/Encoding /WinAnsiEncoding",
        "/Encoding << /Differences [65 /Alpha] >>",
    ] {
        let font = format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 9 0 R {encoding} >>"
        );
        assert_eq!(read(&strict(&page(&font, range))), "Łł\n", "{encoding}");
    }
    // Y sus letras árabes piden la fuente árabe de reserva, como las de un
    // código suelto.
    #[cfg(feature = "arabic")]
    {
        let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode 9 0 R >>";
        let latin = large(&strict(&page(font, range)));
        let ranged = strict(&page(font, "1 beginbfrange <00> <FF> <05E7> endbfrange"));
        assert_eq!(read(&ranged), "بة\n");
        assert_ne!(large(&ranged), latin);
        let single = strict(&page(
            font,
            "2 beginbfchar <41> <0628> <42> <0629> endbfchar",
        ));
        assert_eq!(large(&ranged), large(&single));
    }
}

#[test]
#[cfg(feature = "arabic")]
fn the_arabic_fallback_is_only_for_horizontal_fonts_without_a_program() {
    let arabic = stream("", b"2 beginbfchar <41> <0628> <42> <0627> endbfchar");
    let wide = stream("", b"2 beginbfchar <0041> <0628> <0042> <0627> endbfchar");
    // Con su programa se dibujan sus contornos, diga lo que diga ToUnicode.
    let embedded = sheet(
        &boxes("/ToUnicode 9 0 R"),
        "BT /F 4 Tf 0 12 Td (AB) Tj ET",
        &[
            b"null".to_vec(),
            DESCRIPTOR.into(),
            stream("", &letters()),
            arabic,
        ],
    );
    assert_eq!(drawn(&strict(&embedded)), ("#^../..../..../....".into(), 0));
    assert_eq!(read(&strict(&embedded)), "با\n");
    // Una fuente vertical sin incrustar sigue bajando la página: su tinta es
    // más alta que ancha. La horizontal forma un tramo árabe, más ancho.
    let reach = |encoding: &str| {
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Desconocida /Encoding /{encoding} /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>"
        );
        let bytes = sheet(
            &font,
            "BT /F 4 Tf 4 8 Td <00410042> Tj ET",
            &[
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Desconocida /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>".to_vec(),
                b"null".to_vec(),
                b"null".to_vec(),
                wide.clone(),
            ],
        );
        let image = large(&strict(&bytes));
        let inked = |x: u32, y: u32| at(&image, x, y) != WHITE;
        let columns = (0..64).filter(|&x| (0..64).any(|y| inked(x, y))).count();
        let rows = (0..64).filter(|&y| (0..64).any(|x| inked(x, y))).count();
        [columns, rows]
    };
    let [columns, rows] = reach("Identity-V");
    assert!(rows > 2 * columns, "{columns} × {rows}");
    let [columns, rows] = reach("Identity-H");
    assert!(columns > rows, "{columns} × {rows}");
}

#[test]
fn a_substitute_follows_the_name_and_the_kind_of_font() {
    let one = stream("", b"1 beginbfchar <0041> <0041> endbfchar");
    let page = |font: &str, child: &str, text: &str| {
        let bytes = sheet(
            font,
            &format!("BT /F 14 Tf 1 2 Td {text} Tj ET"),
            &[
                child.as_bytes().to_vec(),
                b"null".to_vec(),
                b"null".to_vec(),
                one.clone(),
            ],
        );
        large(&strict(&bytes))
    };
    let simple = |subtype: &str, name: &str| {
        let font = format!("<< /Type /Font /Subtype /{subtype} /BaseFont /{name} >>");
        page(&font, "null", "(A)")
    };
    // Tres caras distintas: la romana estándar, la de remates y la de palo seco.
    let roman = simple("Type1", "Times-Roman");
    let serif = simple("TrueType", "Times-Roman");
    let sans = simple("Type1", "Helvetica");
    assert_ne!(roman, serif);
    assert_ne!(roman, sans);
    assert_ne!(serif, sans);
    // La romana estándar es solo para una Type 1 simple.
    assert_eq!(simple("MMType1", "Times-Roman"), serif);
    // Un nombre desconocido usa la de palo seco.
    assert_eq!(simple("Type1", "Desconocida"), sans);
    let composite = |name: &str, encoding: &str, ordering: &str| {
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /{encoding} /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>"
        );
        let child = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering ({ordering}) /Supplement 0 >> >>"
        );
        page(&font, &child, "<0041>")
    };
    assert_eq!(composite("Times-Roman", "Identity-H", "Identity"), serif);
    assert_eq!(composite("Desconocida", "Identity-H", "Identity"), sans);
    // Una compuesta de nombre desconocido usa la de remates si su CMap es
    // de los predefinidos o si su colección de caracteres es conocida.
    #[cfg(feature = "cjk")]
    {
        assert_eq!(composite("Desconocida", "UniJIS-UCS2-H", "Identity"), serif);
        assert_eq!(composite("Desconocida", "Identity-H", "Japan1"), serif);
    }
}

#[test]
fn the_symbol_tables_are_only_for_fonts_without_a_program_or_a_base_encoding() {
    let page = |font: &str| {
        sheet(
            font,
            "BT /F 4 Tf 0 12 Td (abA) Tj ET",
            &[b"null".to_vec(), DESCRIPTOR.into(), stream("", &letters())],
        )
    };
    let symbol = |more: &str| {
        strict(&page(&format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Symbol {more} >>"
        )))
    };
    // La tabla da el texto y las anchuras, en milésimas de em: 631, 549 y 722.
    let table = [[0, 2524], [2524, 4720], [4720, 7608]];
    for more in ["", "/FirstChar 97"] {
        assert_eq!(read(&symbol(more)), "αβΑ\n", "{more}");
        assert_eq!(spans(&symbol(more)), table, "{more}");
    }
    // Con Widths mandan las suyas, y lo que no está en ellas no avanza.
    let own = symbol("/FirstChar 97 /Widths [500]");
    assert_eq!(read(&own), "αβΑ\n");
    assert_eq!(spans(&own), [[0, 2000], [2000, 2000], [2000, 2000]]);
    // Differences se aplica sobre la tabla.
    let changed = symbol("/Encoding << /Differences [98 /gamma] >>");
    assert_eq!(read(&changed), "αγΑ\n");
    assert_eq!(spans(&changed), table);
    // Con una codificación de base no hay tabla.
    assert_eq!(read(&symbol("/Encoding /WinAnsiEncoding")), "abA\n");
    let based = symbol("/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [98 /gamma] >>");
    assert_eq!(read(&based), "aγA\n");
    // Ni con el programa incrustado, aunque se llame igual.
    let embedded = strict(&page(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Symbol /FontDescriptor 7 0 R >>",
    ));
    assert_eq!(read(&embedded), "abA\n");
    assert_eq!(drawn(&embedded), ("..#./..../..../....".into(), 0));
    assert_eq!(spans(&embedded), [[0, 4000], [4000, 8000], [8000, 12000]]);
}

#[test]
fn a_font_without_a_name_is_helvetica_only_for_viewing() {
    let page = |font: &str| sheet(font, "BT /F 14 Tf 1 2 Td (A) Tj ET", &[]);
    let expected = large(&strict(&page(HELVETICA)));
    for (name, message) in [
        ("", "Pdf(\"clave obligatoria\")"),
        ("/BaseFont 3", "Pdf(\"nombre\")"),
    ] {
        let bytes = page(&format!(
            "<< /Type /Font /Subtype /Type1 /Encoding /WinAnsiEncoding {name} >>"
        ));
        assert_eq!(rejected(&bytes)[..2], all(message)[..2]);
        let view = viewed(&bytes);
        assert_eq!(drawn(&view).1, 0);
        assert_eq!(large(&view), expected);
        assert_eq!(read(&view), "A\n");
    }
    // Sin Encoding, además, la tabla de símbolos pregunta por el nombre: la
    // página se muestra igual, pero anota la fuente y su texto no se lee.
    let bytes = page("<< /Type /Font /Subtype /Type1 >>");
    let view = viewed(&bytes);
    assert_eq!(drawn(&view).1, 1);
    let named = page("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    assert_eq!(large(&view), large(&strict(&named)));
    assert_eq!(read(&view), "Pdf(\"clave obligatoria\")");
}

#[test]
fn the_first_code_of_a_symbolic_subset_is_drawn_only_with_the_flag_and_without_an_encoding() {
    // El código 0x20 lleva al glifo 0, el cuarto de abajo de la celda, y el
    // 0x21, a la caja entera.
    let font = truetype(&[(3, 0, &[(0xf020, 0), (0xf021, 1)])], ["a", "b"]);
    let page = |flags: u32, more: &str| {
        sheet(
            &format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Box /FirstChar 32 /LastChar 33 /Widths [1000 1000] /FontDescriptor 6 0 R /ToUnicode 8 0 R {more} >>"
            ),
            "BT /F 4 Tf 0 12 Td <2021> Tj ET",
            &[
                format!(
                    "<< /Type /FontDescriptor /FontName /ABCDEF+Box /Flags {flags} /FontFile2 7 0 R >>"
                )
                .into_bytes(),
                stream("", &font),
                stream("", b"1 beginbfchar <20> <00E4> endbfchar"),
            ],
        )
    };
    // Algunos subconjuntos simbólicos empiezan en el glifo 0. Solo se enseña
    // para mostrar la página.
    let subset = page(4, "");
    assert_eq!(drawn(&viewed(&subset)), ("_#../..../..../....".into(), 0));
    assert_eq!(drawn(&strict(&subset)), (".#../..../..../....".into(), 0));
    // Sin la marca de simbólica, o con una codificación, el glifo 0 es el
    // del carácter que falta, y no se dibuja.
    for (flags, more) in [(32, ""), (4, "/Encoding /WinAnsiEncoding")] {
        let other = page(flags, more);
        assert_eq!(
            drawn(&viewed(&other)),
            (".#../..../..../....".into(), 0),
            "{flags} {more}"
        );
    }
}

// Sin archivo ni ToUnicode, un CID de Arial es el número de glifo de la fuente
// original. Con un CMap propio, el CID ya no es ese número.
#[test]
#[cfg(feature = "font-styles")]
fn a_windows_font_with_its_own_cmap_is_not_read_by_glyph_number() {
    let page = |encoding: &str, width: u32| {
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Arial /Encoding {encoding} /DescendantFonts [6 0 R] >>"
        );
        let child = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Arial /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW {width} >>"
        );
        let own = stream(
            "/Type /CMap",
            b"begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <0000> <FFFF> 0 endcidrange endcmap",
        );
        large(&strict(&sheet(
            &font,
            "BT /F 12 Tf 1 3 Td <0024> Tj ET",
            &[child.into_bytes(), own],
        )))
    };
    let letter = large(&strict(&sheet(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding >>",
        "BT /F 12 Tf 1 3 Td (A) Tj ET",
        &[],
    )));
    // 0x24 es la A, con la anchura de Arial.
    assert!(page("/Identity-H", 667) == letter);
    let missing = page("/Identity-H", 300);
    assert!(missing != letter);
    assert!(page("7 0 R", 667) == missing);
}

/// Un INDEX de CFF, con desplazamientos de un byte.
fn index(items: &[&[u8]]) -> Vec<u8> {
    let mut out = be(&[items.len() as u16]);
    if items.is_empty() {
        return out;
    }
    out.push(1);
    let mut end = 1;
    out.push(end);
    for item in items {
        end += item.len() as u8;
        out.push(end);
    }
    out.extend(items.concat());
    out
}
/// Programa CFF con los tres glifos de caja. Su charset da al glifo 1, la
/// caja entera, el número 2, y al glifo 2, la mitad de arriba, el 1. Con
/// `keyed` la fuente es de CID y esos números son sus CID; sin él, son nombres.
fn cff(keyed: bool) -> Vec<u8> {
    cff_with_charset(keyed, [0, 0, 2, 0, 1])
}
fn cff_with_charset(keyed: bool, charset: [u8; 5]) -> Vec<u8> {
    let operand = |n: usize| [&[29][..], &(n as u32).to_be_bytes()].concat();
    let number = |n: i16| [&[28][..], &n.to_be_bytes()].concat();
    // Mover, tres lados y cerrar.
    let shape = |low: i16| {
        let side = |dx: i16, dy: i16, op: u8| [number(dx), number(dy), vec![op]].concat();
        [
            side(0, low, 21),
            side(1000, 0, 5),
            side(0, 1000 - low, 5),
            side(-1000, 0, 5),
            vec![14],
        ]
        .concat()
    };
    let name = index(&[b"Box"]);
    let strings = index(&[b"Adobe", b"Identity"]);
    let select = if keyed { vec![0; 4] } else { vec![] };
    let glyphs = index(&[&[14], &shape(0), &shape(500)]);
    let private = [operand(1000), vec![20]].concat();
    // Los operandos ocupan siempre cinco bytes: el diccionario mide lo mismo
    // con cualquier desplazamiento.
    let top = |at: usize| {
        let charstrings = at + charset.len() + select.len();
        let private_at = charstrings + glyphs.len();
        let own = [operand(private.len()), operand(private_at), vec![18]].concat();
        let mut top = vec![];
        if keyed {
            top.extend([operand(391), operand(392), operand(0), vec![12, 30]].concat());
        }
        top.extend([operand(at), vec![15], operand(charstrings), vec![17]].concat());
        if keyed {
            let array = private_at + private.len();
            top.extend([operand(array), vec![12, 36]].concat());
            top.extend([operand(at + charset.len()), vec![12, 37]].concat());
            (top, index(&[&own]))
        } else {
            top.extend(own);
            (top, vec![])
        }
    };
    let before = 4 + name.len() + 5 + top(0).0.len() + strings.len() + 2;
    let (top, array) = top(before);
    [
        vec![1, 0, 4, 1],
        name,
        index(&[&top]),
        strings,
        index(&[]),
        charset.to_vec(),
        select,
        glyphs,
        private,
        array,
    ]
    .concat()
}
/// Un archivo OpenType con ese programa CFF.
fn opentype(cff: &[u8]) -> Vec<u8> {
    let mut head = be(&[1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 0, 1000]);
    head.extend([0; 16]);
    head.extend(be(&[0, 0, 1000, 1000, 0, 8, 2, 0, 0]));
    let mut hhea = be(&[1, 0, 1000, 0, 0, 1000]);
    hhea.extend([0; 22]);
    hhea.extend(be(&[3]));
    let tables: [(&[u8; 4], Vec<u8>); 5] = [
        (b"CFF ", cff.to_vec()),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", be(&[1000, 0, 1000, 0, 1000, 0])),
        (b"maxp", be(&[0, 0x5000, 3])),
    ];
    let mut font = b"OTTO".to_vec();
    font.extend(be(&[5, 64, 2, 16]));
    let mut data = vec![];
    for (tag, table) in tables {
        let offset = 12 + 16 * 5 + data.len() as u32;
        font.extend(tag);
        font.extend([0; 4]);
        font.extend(offset.to_be_bytes());
        font.extend((table.len() as u32).to_be_bytes());
        data.extend(table);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    font.extend(data);
    font
}

#[test]
fn a_sparse_cff_counts_the_cid_table_once() {
    // Solo tres glifos, pero llegar al CID 65535 ocupa 128 KiB.
    let program = cff_with_charset(true, [0, 255, 255, 0, 1]);
    let objects = [
        b"<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [7 0 R] >>".to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 8 0 R /DW 1000 >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /Box /Flags 4 /FontFile3 9 0 R >>".to_vec(),
        stream("/Subtype /CIDFontType0C", &program),
    ];
    let content = "BT /F 4 Tf 0 12 Td <0001FFFF> Tj ET";
    // Con 128 KiB no cabe. Con 192 KiB cabe una tabla, pero no dos.
    assert_eq!(font_hits(content, &objects, 1 << 20), 0);
    assert_eq!(font_hits(content, &objects, 3 << 19), 1);
}

#[test]
fn the_charset_of_a_cid_keyed_cff_gives_the_glyph_of_each_cid() {
    let page = |subtype: &str, kind: &str, program: Vec<u8>| {
        sheet(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [6 0 R] >>",
            "BT /F 4 Tf 0 12 Td <00010002> Tj ET",
            &[
                format!(
                    "<< /Type /Font /Subtype /{subtype} /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /DW 1000 >>"
                )
                .into_bytes(),
                b"<< /Type /FontDescriptor /FontName /Box /Flags 4 /FontFile3 8 0 R >>".to_vec(),
                stream(&format!("/Subtype /{kind}"), &program),
            ],
        )
    };
    // Dentro de un archivo OpenType los glifos van por su número, y es el
    // charset quien dice cuál es el de cada CID: el del 1 es la mitad de
    // arriba, y el del 2, la caja.
    let keyed = page("CIDFontType0", "OpenType", opentype(&cff(true)));
    assert_eq!(drawn(&strict(&keyed)), ("^#../..../..../....".into(), 0));
    // Lo mismo con el programa suelto, que se lee por sus CID.
    let bare = page("CIDFontType0", "CIDFontType0C", cff(true));
    assert_eq!(drawn(&strict(&bare)), ("^#../..../..../....".into(), 0));
    // Si la fuente CFF no es de CID, su charset da nombres: el CID es el
    // número del glifo.
    let named = page("CIDFontType0", "OpenType", opentype(&cff(false)));
    assert_eq!(drawn(&strict(&named)), ("#^../..../..../....".into(), 0));
    // Y en una CIDFontType2 manda CIDToGIDMap, que sin la clave es la identidad.
    let mapped = page("CIDFontType2", "OpenType", opentype(&cff(true)));
    assert_eq!(drawn(&strict(&mapped)), ("#^../..../..../....".into(), 0));
}
