//! Selección de glifos en fuentes simples, compuestas y Type 3
//! (ISO 32000-2, 9.6.4, 9.6.5 y 9.7.6.3).
#![cfg(feature = "fonts")]
use centollo_pdf::native::{Document, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};
#[allow(dead_code)]
#[path = "support/drawing.rs"]
mod drawing;
use drawing::{at, page};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLACK: [u8; 3] = [0; 3];
const WHITE: [u8; 3] = [255; 3];

type Subtable<'a> = (u16, u16, &'a [(u16, u16)]);

fn be(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}
/// Fuente TrueType de tres glifos con caja en la celda de 1000 unidades:
/// .notdef ocupa el cuarto inferior, el 1 la celda entera y el 2 la mitad
/// superior.
fn truetype(tables: &[Subtable], names: [&str; 2]) -> Vec<u8> {
    let outline = |low: i16, high: i16| {
        let mut b = be(&[1, 0, low as u16, 1000, high as u16, 3, 0]);
        b.extend([1; 4]);
        for d in [0, 1000, 0, -1000, low, 0, high - low, 0] {
            b.extend(d.to_be_bytes());
        }
        b
    };
    let shapes = [outline(0, 250), outline(0, 1000), outline(500, 1000)];
    let size = shapes[0].len() as u16;
    let mut cmap = be(&[0, tables.len() as u16]);
    let mut subtables = vec![];
    for (platform, encoding, codes) in tables {
        let offset = 4 + 8 * tables.len() + subtables.len();
        cmap.extend(be(&[*platform, *encoding, 0, offset as u16]));
        if *platform == 1 {
            subtables.extend(be(&[0, 262, 0]));
            subtables.extend((0..256).map(|code| {
                let found = codes.iter().find(|(key, _)| *key == code);
                found.map_or(0, |(_, id)| *id as u8)
            }));
            continue;
        }
        // Formato 4 con un segmento por código.
        let n = codes.len() as u16 + 1;
        subtables.extend(be(&[4, 16 + 8 * n, 0, 2 * n, 0, 0, 0]));
        let ends = codes.iter().map(|(code, _)| *code).chain([0xffff]);
        let ends: Vec<_> = ends.collect();
        subtables.extend(be(&ends));
        subtables.extend(be(&[0]));
        subtables.extend(be(&ends));
        let deltas = codes.iter().map(|(code, id)| id.wrapping_sub(*code));
        subtables.extend(be(&deltas.chain([1]).collect::<Vec<_>>()));
        subtables.extend(be(&vec![0; usize::from(n)]));
    }
    cmap.extend(subtables);
    let mut post = be(&[2, 0]);
    post.extend([0; 28]);
    post.extend(be(&[3, 0, 258, 259]));
    for name in names {
        post.push(name.len() as u8);
        post.extend(name.bytes());
    }
    let mut head = be(&[1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 0, 1000]);
    head.extend([0; 16]);
    head.extend(be(&[0, 0, 1000, 1000, 0, 8, 2, 0, 0]));
    let mut maxp = be(&[1, 0, 3, 4, 1]);
    maxp.extend([0; 22]);
    let mut hhea = be(&[1, 0, 1000, 0, 0, 1000]);
    hhea.extend([0; 22]);
    hhea.extend(be(&[3]));
    let tables: [(&[u8; 4], Vec<u8>); 8] = [
        (b"cmap", cmap),
        (b"glyf", shapes.concat()),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", be(&[1000, 0, 1000, 0, 1000, 0])),
        (b"loca", be(&[0, size / 2, size, size / 2 * 3])),
        (b"maxp", maxp),
        (b"post", post),
    ];
    let mut font = be(&[1, 0, 8, 128, 3, 0]);
    let mut data = vec![];
    for (tag, table) in tables {
        let offset = 12 + 16 * 8 + data.len() as u32;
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
fn render(font: &str, content: &str, extra: &[Vec<u8>]) -> RgbImage {
    // La fuente es el objeto 5 y los demás van detrás.
    let mut objects = vec![font.as_bytes().to_vec()];
    objects.extend_from_slice(extra);
    let bytes = page(
        [16, 16],
        "/Font << /F 5 0 R >>",
        content.as_bytes(),
        &objects,
    );
    let doc = Document::from_bytes(bytes).unwrap();
    doc.renderer().render(1, 16).unwrap()
}
#[derive(Debug, PartialEq)]
enum Shape {
    Blank,
    Missing,
    Full,
    Top,
}
/// Forma con la que se dibuja un carácter que ocupa toda la página.
fn shape(image: &RgbImage) -> Shape {
    match [1, 6, 12].map(|y| at(image, 8, y) == BLACK) {
        [false, false, false] => Shape::Blank,
        [true, false, false] => Shape::Missing,
        [true, true, true] => Shape::Full,
        [false, false, true] => Shape::Top,
        other => panic!("{other:?}"),
    }
}
fn simple(file: &[u8], flags: u32, encoding: &str, code: u8) -> Shape {
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Box /FirstChar 0 /LastChar 0 /Widths [1000] /FontDescriptor 6 0 R {encoding} >>"
    );
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /Box /Flags {flags} /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 1000 /StemV 80 /FontFile2 7 0 R >>"
    );
    let extra = [descriptor.into_bytes(), stream("", file)];
    shape(&render(
        &font,
        &format!("BT /F 16 Tf <{code:02x}> Tj ET"),
        &extra,
    ))
}

const SYMBOLIC: u32 = 4;
const NONSYMBOLIC: u32 = 32;
const WIN: &str = "/Encoding /WinAnsiEncoding";
const MAC: &str = "/Encoding /MacRomanEncoding";

#[test]
fn names_reach_unicode_roman_and_post_tables_in_that_order() {
    // La letra ä es 0xe4 en WinAnsi y 0x8a en Mac OS Roman.
    let wide = truetype(&[(1, 0, &[(0x8a, 2)]), (3, 1, &[(0xe4, 1)])], ["x", "y"]);
    assert_eq!(simple(&wide, NONSYMBOLIC, WIN, 0xe4), Shape::Full);
    assert_eq!(simple(&wide, NONSYMBOLIC, MAC, 0x8a), Shape::Full);
    let roman = truetype(&[(1, 0, &[(0x8a, 2)])], ["x", "y"]);
    assert_eq!(simple(&roman, NONSYMBOLIC, WIN, 0xe4), Shape::Top);
    assert_eq!(simple(&roman, NONSYMBOLIC, MAC, 0x8a), Shape::Top);
    // La tabla de símbolos no sustituye a la de Mac OS Roman.
    let both = truetype(&[(1, 0, &[(0x8a, 2)]), (3, 0, &[(0xf0e4, 1)])], ["x", "y"]);
    assert_eq!(simple(&both, NONSYMBOLIC, WIN, 0xe4), Shape::Top);

    let changes = "/Encoding << /Type /Encoding /Differences [65 /adieresis /own /B] >>";
    let own = truetype(&[(3, 1, &[(0x42, 2), (0xe4, 1)])], ["B", "own"]);
    assert_eq!(simple(&own, NONSYMBOLIC, changes, 65), Shape::Full);
    assert_eq!(simple(&own, NONSYMBOLIC, changes, 66), Shape::Top);
    // cmap prevalece sobre post, que asigna B al otro glifo.
    assert_eq!(simple(&own, NONSYMBOLIC, changes, 67), Shape::Top);
}

#[test]
fn post_fills_only_missing_codes_before_symbol_fallback() {
    let font = truetype(
        &[(3, 0, &[(0xf042, 1), (0xf043, 1)]), (3, 1, &[(0x41, 2)])],
        ["A", "B"],
    );
    // A viene de cmap, B de post y C de la tabla de símbolos.
    assert_eq!(simple(&font, NONSYMBOLIC, WIN, b'A'), Shape::Top);
    assert_eq!(simple(&font, NONSYMBOLIC, WIN, b'B'), Shape::Top);
    assert_eq!(simple(&font, NONSYMBOLIC, WIN, b'C'), Shape::Full);
    // Con dos nombres iguales sigue prevaleciendo el último glifo.
    let repeated = truetype(&[], ["B", "B"]);
    assert_eq!(simple(&repeated, NONSYMBOLIC, WIN, b'B'), Shape::Top);
}

#[test]
fn undefined_codes_of_a_dictionary_come_from_the_standard_encoding() {
    // El código 0x27 es quoteright en StandardEncoding y quotesingle en WinAnsi.
    let font = truetype(&[(3, 1, &[(0x27, 1), (0x2019, 2)])], ["x", "y"]);
    let empty = "/Encoding << /Type /Encoding >>";
    let base = "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding >>";
    assert_eq!(simple(&font, NONSYMBOLIC, empty, 0x27), Shape::Top);
    assert_eq!(simple(&font, NONSYMBOLIC, base, 0x27), Shape::Full);
}

#[test]
fn symbolic_fonts_receive_the_code_without_translating_it() {
    for high in [0, 0xf000, 0xf100, 0xf200] {
        let codes = [(high | 0x41, 1), (high | 0x8a, 2)];
        let font = truetype(&[(3, 0, &codes)], ["x", "y"]);
        for encoding in ["", MAC, "/Encoding << /Differences [65 /y] >>"] {
            assert_eq!(simple(&font, SYMBOLIC, encoding, 0x41), Shape::Full);
            assert_eq!(simple(&font, SYMBOLIC, encoding, 0x8a), Shape::Top);
        }
    }
    let font = truetype(&[(1, 0, &[(0x8a, 1)]), (3, 1, &[(0xe4, 2)])], ["x", "y"]);
    assert_eq!(simple(&font, SYMBOLIC, "", 0x8a), Shape::Full);
}

#[test]
fn missing_glyphs_never_reject_the_page() {
    let font = truetype(&[(3, 1, &[(0x41, 1)])], ["x", "y"]);
    assert_eq!(simple(&font, NONSYMBOLIC, WIN, 0x5a), Shape::Blank);
    let changes = "/Encoding << /Differences [65 /unknown.name] >>";
    assert_eq!(simple(&font, NONSYMBOLIC, changes, 65), Shape::Blank);

    // En una fuente compuesta se usa el glifo del CID 0.
    let composite = |map: &str, code: &str| {
        let font = "<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [6 0 R] >>";
        let child = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap {map} >>"
        );
        let descriptor = "<< /Type /FontDescriptor /FontName /Box /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 1000 /Descent 0 /StemV 80 /FontFile2 8 0 R >>";
        let extra = [
            child.into_bytes(),
            descriptor.into(),
            stream("", &truetype(&[], ["x", "y"])),
            stream("", &be(&[0, 2])),
        ];
        shape(&render(
            font,
            &format!("BT /F 16 Tf <{code}> Tj ET"),
            &extra,
        ))
    };
    assert_eq!(composite("/Identity", "0002"), Shape::Top);
    assert_eq!(composite("9 0 R", "0001"), Shape::Top);
    assert_eq!(composite("9 0 R", "0009"), Shape::Missing);
}

/// Un rango notdef elige el glifo de los códigos sin CID y de los que tienen
/// uno que falta en la fuente. Los demás usan el CID 0 (9.7.6.3).
#[test]
fn notdef_ranges_replace_missing_cids() {
    let program = "2 begincodespacerange <00> <7F> <8000> <8FFF> endcodespacerange \
        1 beginnotdefrange <10> <2F> 2 endnotdefrange \
        3 begincidchar <11> 900 <12> 1 <8001> 1 endcidchar 1 begincidchar <41> 900 endcidchar";
    let draw = |text: &str| {
        shape(&render(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding 8 0 R /DescendantFonts [6 0 R] >>",
            &format!("BT /F 16 Tf <{text}> Tj ET"),
            &[
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity >>".to_vec(),
                b"<< /Type /FontDescriptor /FontName /Box /Flags 4 /FontFile2 9 0 R >>".to_vec(),
                stream("/Type /CMap /CMapName /Box", program.as_bytes()),
                stream("", &truetype(&[], ["a", "b"])),
            ],
        ))
    };
    assert_eq!(draw("12"), Shape::Full);
    assert_eq!(draw("8001"), Shape::Full);
    assert_eq!(draw("10"), Shape::Top); // Sin CID, con rango notdef.
    assert_eq!(draw("11"), Shape::Top); // Con un CID que no está en la fuente.
    assert_eq!(draw("40"), Shape::Missing); // Sin CID ni rango notdef.
    assert_eq!(draw("41"), Shape::Missing); // Con CID y sin glifo ni rango.
    assert_eq!(draw("8002"), Shape::Missing);
    assert_eq!(draw("FF"), Shape::Missing); // Fuera de los rangos de códigos.
}

fn type3(more: &str, content: &str, glyphs: [&str; 2]) -> RgbImage {
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 6 0 R /Agravesmall 7 0 R >> /FirstChar 97 /LastChar 97 /Widths [1] /Resources << /ColorSpace << /P [/Pattern /DeviceRGB] >> /Pattern << /T 8 0 R >> >> {more} >>"
    );
    let cell = "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>";
    let mut extra = glyphs.map(|g| stream("", g.as_bytes())).to_vec();
    extra.push(stream(cell, b"1 0 0 rg 0 0 1 .5 re f 1 0 0 RG"));
    render(&font, content, &extra)
}

#[test]
fn colorless_descriptions_ignore_every_color_operator() {
    let names = "/Encoding << /Differences [97 /a /Agravesmall] >>";
    let image = "BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 00> EI";
    let shaped = format!(
        "1 0 0 0 1 1 d1 1 0 0 rg /DeviceRGB cs 1 0 0 sc 0 0 .5 1 re f q .5 0 0 1 .5 0 cm {image} Q"
    );
    let colored = "1 0 d0 1 0 0 rg 0 0 1 1 re f";
    let page = type3(
        names,
        "0 1 0 rg BT /F 8 Tf (a) Tj 0 8 Td (b) Tj ET",
        [&shaped, colored],
    );
    assert_eq!(at(&page, 2, 2), GREEN);
    // Una imagen que no es una máscara tampoco deja marca.
    assert_eq!(at(&page, 6, 2), WHITE);
    assert_eq!(at(&page, 2, 12), RED);

    // La celda sin color toma el del patrón, también desde un glifo.
    let filled = "1 0 d0 /P cs 0 1 0 /T scn 0 0 1 1 re f";
    let page = type3(names, "BT /F 16 Tf (a) Tj ET", [filled, colored]);
    assert_eq!(at(&page, 4, 4), GREEN);
    assert_eq!(at(&page, 4, 12), WHITE);
}

#[test]
fn type_3_text_can_be_invisible_and_lack_glyphs_or_widths() {
    let names = "/Encoding << /Differences [97 /a /Agravesmall] >>";
    let glyph = "1 0 d0 0 1 0 rg 0 0 1 1 re f";
    for mode in [3, 7] {
        let content = format!("BT {mode} Tr /F 8 Tf (a) Tj 0 Tr (a) Tj ET");
        let page = type3(names, &content, [glyph, glyph]);
        assert_eq!(at(&page, 4, 4), WHITE);
        assert_eq!(at(&page, 12, 4), GREEN);
    }
    // El código z no tiene glifo. El b tampoco tiene anchura y no avanza.
    let red = "1 0 d0 1 0 0 rg 0 0 .5 .5 re f";
    let page = type3(names, "BT /F 8 Tf (zba) Tj ET", [glyph, red]);
    assert_eq!(at(&page, 4, 4), GREEN);
    assert_eq!(at(&page, 12, 4), WHITE);
    // El código 0x88 es Agravesmall en MacExpertEncoding.
    let expert = "/Encoding /MacExpertEncoding";
    let page = type3(expert, "BT /F 16 Tf <88> Tj ET", [red, glyph]);
    assert_eq!(at(&page, 12, 12), GREEN);
}

#[test]
fn first_symbolic_glyph_needs_matching_width_and_visible_unicode() {
    let font = truetype(&[(3, 0, &[(0xf020, 0), (0xf021, 1)])], ["a", "b"]);
    let page = |width: usize, code: &str| {
        pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("", b"BT /F 16 Tf <20> Tj ET"),
        format!("<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Box /FirstChar 32 /LastChar 33 /Widths [{width} 1000] /FontDescriptor 6 0 R /ToUnicode 8 0 R >>").into_bytes(),
        b"<< /Type /FontDescriptor /FontName /ABCDEF+Box /Flags 4 /FontFile2 7 0 R >>".to_vec(),
        stream("", &font),
        stream("", format!("1 beginbfchar <20> <{code}> endbfchar").as_bytes()),
    ])
    };
    let draw = |doc: Document| shape(&doc.renderer().render(1, 16).unwrap());
    assert_eq!(
        draw(Document::from_bytes(page(1000, "00E4")).unwrap()),
        Shape::Blank
    );
    for (width, code, expected) in [
        (1000, "00E4", Shape::Missing),
        (800, "00E4", Shape::Blank),
        (1000, "0020", Shape::Blank),
    ] {
        let doc =
            Document::from_bytes_for_rendering(page(width, code), Default::default()).unwrap();
        assert_eq!(draw(doc), expected);
    }
}

#[test]
fn a_lone_unicode_table_also_receives_symbolic_codes() {
    let font = truetype(&[(0, 0, &[(0x0b, 2), (0x41, 1)])], ["x", "y"]);
    assert_eq!(simple(&font, SYMBOLIC, "", 0x41), Shape::Full);
    assert_eq!(simple(&font, SYMBOLIC, "", 0x0b), Shape::Top);
}

#[test]
fn a_named_space_is_never_another_glyph() {
    let font = truetype(&[(1, 0, &[(0x42, 1)])], ["x", "y"]);
    let changes = "/Encoding << /Differences [66 /space] >>";
    assert_eq!(simple(&font, NONSYMBOLIC, changes, 0x42), Shape::Blank);
}

/// Dibuja con una fuente sin incrustar.
fn substitute(font: &str, text: &str, extra: &str) -> RgbImage {
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /X /Flags {NONSYMBOLIC} /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 700 /StemV 80 >>"
    );
    render(
        font,
        &format!("BT /F 12 Tf 1 3 Td {text} Tj ET"),
        &[descriptor.into_bytes(), extra.as_bytes().to_vec()],
    )
}

#[test]
fn substitutes_without_an_encoding_use_the_standard_one() {
    let font = |encoding: &str| {
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /ArialMT /FontDescriptor 6 0 R {encoding} >>"
        )
    };
    // El código 0xf1 es æ en StandardEncoding y ñ en WinAnsi.
    let ae = substitute(&font(WIN), "<e6>", "null");
    assert_eq!(substitute(&font(""), "<f1>", "null"), ae);
    assert_ne!(substitute(&font(WIN), "<f1>", "null"), ae);
    // Un código sin carácter no dibuja nada.
    let blank = substitute(&font(""), "<a0>", "null");
    assert!(blank.as_raw().iter().all(|&v| v == 255));
}

#[test]
fn only_unknown_families_are_narrowed_to_their_widths() {
    let draw = |name: &str, width: u32| {
        let font = format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /{name} /FontDescriptor 6 0 R /FirstChar 72 /LastChar 72 /Widths [{width}] {WIN} >>"
        );
        let image = substitute(&font, "(H)", "null");
        (0..16)
            .filter(|&x| (0..16).any(|y| at(&image, x, y) != WHITE))
            .count()
    };
    assert_eq!(draw("Arial", 722), draw("Arial", 400));
    assert!(draw("Desconocida", 400) + 2 < draw("Desconocida", 722));
}

// Sin archivo ni ToUnicode, un CID es el número de glifo de la fuente original.
#[test]
#[cfg(feature = "font-styles")]
fn known_windows_fonts_are_read_by_glyph_number() {
    let font = "<< /Type /Font /Subtype /Type0 /BaseFont /Arial /Encoding /Identity-H /DescendantFonts [7 0 R] >>";
    let descendant = |width: u32| {
        format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Arial /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R /DW {width} >>"
        )
    };
    let simple = "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R /Encoding /WinAnsiEncoding >>";
    // 0x24 es la A y 0x70 la é, con las anchuras de Arial.
    for (cid, letter, width) in [("<0024>", "(A)", 667), ("<0070>", "<e9>", 556)] {
        let expected = substitute(simple, letter, "null");
        assert_eq!(substitute(font, cid, &descendant(width)), expected);
        // Con otra anchura no es la misma fuente.
        assert_ne!(substitute(font, cid, &descendant(300)), expected);
    }
}

#[path = "fonts/loading.rs"]
mod loading;
#[path = "fonts/showing.rs"]
mod showing;
