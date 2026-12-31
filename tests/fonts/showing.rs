//! La muestra de una cadena: lo que rechaza, dónde deja cada glifo, cómo lo
//! pinta en cada modo y qué texto da al extraerlo.
use super::loading::{all, cells, drawn, letters, read, rejected, spans, strict, viewed};
use super::*;

/// Los objetos 5 a 12: /F es la fuente de cajas, con la A en la celda entera y
/// la B en su mitad de arriba; /H, Helvetica sin incrustar; /C, la compuesta
/// de cajas, con el CID 1 y el 2; y /R, una sin incrustar con texto árabe.
const FONTS: &str = "/Font << /F 5 0 R /H 6 0 R /C 8 0 R /R 10 0 R >>";
fn fonts() -> Vec<Vec<u8>> {
    vec![
        b"<< /Type /Font /Subtype /TrueType /BaseFont /Box /FontDescriptor 7 0 R /Encoding /WinAnsiEncoding >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontFile2 12 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [9 0 R] >>".to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Desconocida /Encoding /WinAnsiEncoding /ToUnicode 11 0 R >>".to_vec(),
        stream("", b"2 beginbfchar <41> <0628> <42> <0627> endbfchar"),
        stream("", &letters()),
    ]
}
/// Página de 16 × 16 con esas fuentes y el estado gráfico /G.
fn sheet(content: &str, state: &str) -> Vec<u8> {
    let resources = format!("{FONTS} /ExtGState << /G << {state} >> >>");
    page([16, 16], &resources, content.as_bytes(), &fonts())
}
fn plain(content: &str) -> Vec<u8> {
    sheet(content, "")
}
/// La misma página con una capa apagada, /Off.
fn layered(content: &str) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [13 0 R] /D << /OFF [13 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources << {FONTS} /Properties << /Off 13 0 R >> >> /Contents 4 0 R >>").into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(fonts());
    objects.push(b"<< /Type /OCG /Name (Apagada) >>".to_vec());
    pdf(&objects)
}
fn image(bytes: &[u8]) -> RgbImage {
    strict(bytes).renderer().render(1, 16).unwrap()
}
/// Los píxeles que no son blancos, con el origen abajo.
fn inked(bytes: &[u8]) -> Vec<(u32, u32, [u8; 3])> {
    let image = image(bytes);
    let mut out = Vec::new();
    for y in 0..16 {
        for x in 0..16 {
            let pixel = at(&image, x, y);
            if pixel != WHITE {
                out.push((x, y, pixel));
            }
        }
    }
    out
}
fn text(bytes: &[u8]) -> String {
    read(&strict(bytes))
}
const BLUE: [u8; 3] = [0, 0, 255];

#[test]
fn a_string_is_checked_before_it_is_shown() {
    for (content, message) in [
        ("BT 0 12 Td (A) Tj ET", "Pdf(\"Tf ausente\")"),
        ("BT /F 4 Tf [(A) /X (A)] TJ ET", "Pdf(\"cadena de texto\")"),
        ("BT /F 4 Tf [(A) [1] (A)] TJ ET", "Pdf(\"cadena de texto\")"),
        ("BT /C 4 Tf <000100> Tj ET", "Pdf(\"cadena CID\")"),
        ("BT /C 4 Tf [<0001> <02>] TJ ET", "Pdf(\"cadena CID\")"),
        // La fuente, antes que el modo, y el modo, antes que la cadena.
        ("BT 8 Tr (A) Tj ET", "Pdf(\"Tf ausente\")"),
    ] {
        let bytes = plain(content);
        assert_eq!(rejected(&bytes)[..2], all(message)[..2], "{content}");
        // Para mostrar la página se salta la cadena y se anota.
        assert_eq!(
            drawn(&viewed(&bytes)),
            (super::loading::BLANK.into(), 1),
            "{content}"
        );
        assert_eq!(rejected(&bytes)[3], message, "{content}");
    }
    // Una cadena CID impar no deja ni su primer glifo: tampoco en el recorte.
    let odd = plain("BT /C 4 Tf 7 Tr 0 12 Td <000100> Tj ET 1 0 0 rg 0 0 16 16 re f");
    let image = viewed(&odd).renderer().render(1, 16).unwrap();
    assert_eq!([at(&image, 1, 13), at(&image, 8, 4)], [RED, RED]);
    let whole = plain("BT /C 4 Tf 7 Tr 0 12 Td <0001> Tj ET 1 0 0 rg 0 0 16 16 re f");
    let image = viewed(&whole).renderer().render(1, 16).unwrap();
    assert_eq!([at(&image, 1, 13), at(&image, 8, 4)], [RED, WHITE]);
    // Un modo de texto que no existe no se puede saltar.
    for content in [
        "BT /F 4 Tf 8 Tr (A) Tj ET",
        "BT /F 4 Tf 8 Tr [(A) /X] TJ ET",
    ] {
        assert_eq!(
            rejected(&plain(content)),
            all("Unsupported(\"modo de texto\")"),
            "{content}"
        );
    }
    // El modo 7 es el último: solo recorta.
    let clipped = plain("BT /F 4 Tf 7 Tr 0 12 Td (A) Tj ET 1 0 0 rg 0 0 16 16 re f");
    let found = inked(&clipped);
    assert_eq!(found.len(), 16);
    assert!(
        found
            .iter()
            .all(|&(x, y, color)| x < 4 && y >= 12 && color == RED)
    );
}

#[test]
fn a_tiny_glyph_leaves_a_speck_of_its_area() {
    let gray = |level: u8| [level; 3];
    // Una caja de medio punto cubre un cuarto de píxel, y su mitad, un octavo.
    for (content, expected) in [
        ("BT /F 0.5 Tf 3 5 Td (A) Tj ET", vec![(3, 5, gray(191))]),
        ("BT /F 0.5 Tf 3 5 Td (B) Tj ET", vec![(3, 5, gray(223))]),
        ("BT /F 0.5 Tf 3 5 Td [(A)] TJ ET", vec![(3, 5, gray(191))]),
        // Avanza con su anchura y con el espaciado: 4,5 puntos.
        (
            "BT /F 0.5 Tf 4 Tc 3 5 Td (AA) Tj ET",
            vec![(3, 5, gray(191)), (7, 5, gray(191))],
        ),
        (
            "BT /F 0.5 Tf 4 Tc 3 5 Td (A) Tj (A) Tj ET",
            vec![(3, 5, gray(191)), (7, 5, gray(191))],
        ),
        (
            "BT /F 0.5 Tf 4 Tc 3 5 Td [(A) (A)] TJ ET",
            vec![(3, 5, gray(191)), (7, 5, gray(191))],
        ),
        // La elevación la sube.
        (
            "BT /F 0.5 Tf 3 Ts 3 5 Td (A) Tj ET",
            vec![(3, 8, gray(191))],
        ),
        (
            "BT /F 0.5 Tf 3 Ts 3 5 Td [(A)] TJ ET",
            vec![(3, 8, gray(191))],
        ),
        // Los códigos de una compuesta son de dos bytes.
        (
            "BT /C 0.5 Tf 4 Tc 3 5 Td <00010002> Tj ET",
            vec![(3, 5, gray(191)), (7, 5, gray(223))],
        ),
        // El modo invisible no deja nada.
        ("BT /F 0.5 Tf 3 Tr 3 5 Td (A) Tj ET", vec![]),
        ("BT /F 0.5 Tf 3 Tr 3 5 Td [(A)] TJ ET", vec![]),
        // Ni una mota que no llega a cambiar el píxel.
        ("BT /F 0.01 Tf 3 5 Td (A) Tj ET", vec![]),
    ] {
        assert_eq!(inked(&plain(content)), expected, "{content}");
    }
    // Solo el relleno se reduce a una mota. El trazo se dibuja, y con su color.
    for content in [
        "BT /F 0.5 Tf 1 Tr 1 0 0 rg 0 0 1 RG 3 5 Td (A) Tj ET",
        "BT /F 0.5 Tf 1 Tr 1 0 0 rg 0 0 1 RG 3 5 Td [(A)] TJ ET",
    ] {
        let found = inked(&plain(content));
        assert_eq!(found.len(), 4, "{content}");
        assert!(found.contains(&(3, 5, BLUE)), "{content}");
        assert!(
            found.iter().all(|&(.., [r, g, b])| r == g && b == 255),
            "{content}"
        );
    }
    // Y el recorte recorta: el relleno que sigue solo toca ese píxel.
    for content in [
        "BT /F 0.5 Tf 7 Tr 3 5 Td (A) Tj ET 1 0 0 rg 0 0 16 16 re f",
        "BT /F 0.5 Tf 7 Tr 3 5 Td [(A)] TJ ET 1 0 0 rg 0 0 16 16 re f",
    ] {
        assert_eq!(
            inked(&plain(content)),
            [(3, 5, [255, 192, 192])],
            "{content}"
        );
    }
    // Lo diminuto es el glifo entero: con una sola dirección grande se dibuja.
    let narrow = inked(&plain("BT /F 4 Tf 10 Tz 3 5 Td (A) Tj ET"));
    assert_eq!(narrow, [5, 6, 7, 8].map(|y| (3, y, gray(153))));
}

#[test]
fn hidden_content_advances_without_ink() {
    // La caja apagada no se pinta y la que sigue queda en su sitio.
    let boxes = layered("BT /F 4 Tf 0 12 Td /OC /Off BDC (A) Tj EMC (B) Tj ET");
    assert_eq!(cells(&image(&boxes)), ".^../..../..../....");
    let tiny = layered("BT /F 0.5 Tf 4 Tc 3 5 Td /OC /Off BDC (A) Tj EMC (A) Tj ET");
    assert_eq!(inked(&tiny), [(7, 5, [191; 3])]);
    // Un tramo árabe apagado es como uno invisible.
    #[cfg(feature = "arabic")]
    {
        let off = layered("BT /R 4 Tf 0 8 Td /OC /Off BDC (AB) Tj EMC (AB) Tj ET");
        let unseen = layered("BT /R 4 Tf 0 8 Td 3 Tr (AB) Tj 0 Tr (AB) Tj ET");
        assert_eq!(image(&off), image(&unseen));
        let twice = layered("BT /R 4 Tf 0 8 Td (AB) Tj (AB) Tj ET");
        assert_ne!(image(&off), image(&twice));
        assert!(!inked(&off).is_empty());
    }
}

#[test]
fn each_string_starts_a_new_path() {
    // El modo 4 rellena y guarda el contorno para el recorte. La cadena
    // siguiente no vuelve a pintar ese contorno con su color.
    let bytes = plain("BT /F 4 Tf 4 Tr 1 0 0 rg 0 12 Td (A) Tj 0 Tr 0 0 1 rg (A) Tj ET");
    let found = inked(&bytes);
    assert_eq!(found.len(), 32);
    for (x, y, color) in found {
        assert!(y >= 12);
        assert_eq!(color, if x < 4 { RED } else { BLUE }, "({x}, {y})");
    }
}

#[test]
fn glyphs_follow_the_scale_the_spacing_and_the_rise() {
    for (content, expected) in [
        ("BT /F 4 Tf 0 12 Td (AA) Tj ET", [[0, 4000], [4000, 8000]]),
        // La escala horizontal estrecha el glifo y su avance.
        (
            "BT /F 4 Tf 50 Tz 0 12 Td (AA) Tj ET",
            [[0, 2000], [2000, 4000]],
        ),
        // Y el espaciado de caracteres, el de palabras y el ajuste de TJ.
        (
            "BT /F 4 Tf 50 Tz 2 Tc 0 12 Td (AA) Tj ET",
            [[0, 2000], [3000, 5000]],
        ),
        (
            "BT /F 4 Tf 2 Tc 0 12 Td (AA) Tj ET",
            [[0, 4000], [6000, 10000]],
        ),
        (
            "BT /F 4 Tf 0 12 Td [(A) -1000 (A)] TJ ET",
            [[0, 4000], [8000, 12000]],
        ),
        (
            "BT /F 4 Tf 50 Tz 0 12 Td [(A) -1000 (A)] TJ ET",
            [[0, 2000], [4000, 6000]],
        ),
        (
            "BT /F 4 Tf 0 12 Td [(A) 500 (A)] TJ ET",
            [[0, 4000], [2000, 6000]],
        ),
    ] {
        assert_eq!(spans(&strict(&plain(content))), expected, "{content}");
    }
    // El dibujo coincide: con la escala al 50 %, dos cajas ocupan una celda.
    let narrow = plain("BT /F 4 Tf 50 Tz 0 12 Td (AA) Tj (A) Tj ET");
    let found = inked(&narrow);
    assert_eq!(found.len(), 24);
    assert!(
        found
            .iter()
            .all(|&(x, y, color)| x < 6 && y >= 12 && color == BLACK)
    );
    let spread = plain("BT /F 4 Tf 50 Tz 0 12 Td [(A) -1000 (A)] TJ ET");
    let columns: Vec<u32> = inked(&spread)
        .iter()
        .filter(|p| p.1 == 12)
        .map(|p| p.0)
        .collect();
    assert_eq!(columns, [0, 1, 4, 5]);
    // La elevación sube el glifo sin mover la línea.
    let raised = plain("BT /F 4 Tf 4 Ts 0 8 Td (A) Tj 0 Ts (A) Tj ET");
    assert_eq!(cells(&image(&raised)), "#.../.#../..../....");
    assert_eq!(spans(&strict(&raised)), [[0, 4000], [4000, 8000]]);
}

#[test]
fn each_mode_fills_strokes_or_does_neither() {
    let colors = "1 0 0 rg 0 0 1 RG";
    let draw = |mode: u32| {
        image(&plain(&format!(
            "BT /F 4 Tf {mode} Tr {colors} 4 8 Td (A) Tj ET"
        )))
    };
    // La caja ocupa de 4 a 8 en los dos ejes. Su centro dice si hay relleno
    // y su borde, si hay trazo, de un punto de ancho.
    let look = |mode: u32| {
        let image = draw(mode);
        [
            at(&image, 5, 9),
            at(&image, 6, 10),
            at(&image, 3, 9),
            at(&image, 8, 9),
        ]
    };
    let edge = [128, 128, 255];
    assert_eq!(look(0), [RED, RED, WHITE, WHITE]);
    assert_eq!(look(1), [WHITE, WHITE, edge, edge]);
    assert_eq!(look(2), [RED, RED, edge, edge]);
    assert_eq!(look(3), [WHITE; 4]);
    // Los modos 4 a 7 pintan igual que los cuatro primeros.
    for mode in 0..4 {
        assert_eq!(draw(mode + 4), draw(mode), "{mode}");
    }
    assert!(draw(3).as_raw().iter().all(|&v| v == 255));
}

#[test]
fn glyphs_are_filled_one_by_one_only_where_the_page_blends() {
    // Dos cajas que se pisan dos puntos, con el borde de arriba a media altura
    // de un píxel.
    let overlap = |state: &str, mode: u32| {
        image(&sheet(
            &format!("/G gs BT /F 4 Tf {mode} Tr 0 0 1 RG -2 Tc 0 11.5 Td (AA) Tj ET"),
            state,
        ))
    };
    // Sobre una página opaca, TK no cambia nada: el borde común se cubre una vez.
    let opaque = overlap("/TK false", 0);
    assert_eq!(opaque, overlap("/TK true", 0));
    assert_eq!(at(&opaque, 0, 15), [128; 3]);
    assert_eq!(at(&opaque, 2, 15), [128; 3]);
    assert_eq!(at(&opaque, 2, 13), BLACK);
    // Dos cajas que acaban y empiezan dentro del mismo píxel lo cubren entero.
    let touching = |state: &str| {
        image(&sheet(
            "/G gs BT /F 4 Tf -0.25 Tc 0.5 12 Td (AA) Tj ET",
            state,
        ))
    };
    let joined = touching("/TK false");
    assert_eq!(joined, touching("/TK true"));
    assert_eq!(at(&joined, 4, 13), BLACK);
    assert_eq!(at(&joined, 0, 13), [128; 3]);
    // Con transparencia y TK false, cada caja se compone sobre la anterior.
    let apart = overlap("/TK false /ca 0.5", 0);
    assert_eq!(at(&apart, 0, 13), [128; 3]);
    assert_eq!(at(&apart, 2, 13), [64; 3]);
    let together = overlap("/TK true /ca 0.5", 0);
    assert_eq!(at(&together, 0, 13), [128; 3]);
    assert_eq!(at(&together, 2, 13), [128; 3]);
    // Con trazo se rellenan juntas, y el trazo sigue ahí.
    let stroked = overlap("/TK false /ca 0.5", 2);
    assert_eq!(stroked, overlap("/TK true /ca 0.5", 2));
    assert_eq!(at(&stroked, 6, 13), [128, 128, 255]);
}

/// El texto de una cadena con la fuente del objeto 5.
fn shown(font: &str, content: &str) -> String {
    let bytes = super::loading::sheet(
        font,
        content,
        &[
            b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>".to_vec(),
            b"<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontFile2 8 0 R >>".to_vec(),
            stream("", &letters()),
            stream("", b"1 beginbfchar <41> <0058> endbfchar"),
        ],
    );
    text(&bytes)
}

#[test]
fn a_utf16_label_is_read_only_from_hidden_text_of_a_plain_font_without_its_own_text() {
    let label = "BT /F 4 Tf 3 Tr 0 12 Td <FEFF00410042> Tj ET";
    let simple = |more: &str| {
        shown(
            &format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica {more} >>"),
            label,
        )
    };
    // Una fuente sin incrustar que no dice qué texto lleva: ni con ToUnicode
    // ni con nombres de glifo.
    assert_eq!(simple(""), "AB\n");
    assert_eq!(simple("/Encoding /WinAnsiEncoding"), "AB\n");
    assert_eq!(simple("/ToUnicode 9 0 R"), "þÿ\u{fffd}X\u{fffd}B\n");
    assert_eq!(
        simple("/Encoding << /Differences [65 /Alpha] >>"),
        "þÿ\u{fffd}Α\u{fffd}B\n"
    );
    // Una incrustada o una compuesta dan sus códigos.
    let embedded = "<< /Type /Font /Subtype /TrueType /BaseFont /Box /FontDescriptor 7 0 R >>";
    assert_eq!(shown(embedded, label), "þÿ\0A\0B\n");
    let composite = "<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [6 0 R] >>";
    assert_eq!(shown(composite, label), "\u{fffd}\u{fffd}\u{fffd}\n");
    // Y el texto que se ve nunca es una etiqueta.
    let visible = "BT /F 4 Tf 0 12 Td <FEFF00410042> Tj ET";
    assert_eq!(
        shown(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            visible
        ),
        "þÿ\u{fffd}A\u{fffd}B\n"
    );
}

#[test]
fn controls_are_kept_only_in_hidden_text() {
    // Un tabulador de una fuente sin incrustar no tiene glifo.
    assert_eq!(
        text(&plain("BT /H 4 Tf 0 12 Td <410942> Tj ET")),
        "A\u{fffd}B\n"
    );
    assert_eq!(
        text(&plain("BT /H 4 Tf 3 Tr 0 12 Td <410942> Tj ET")),
        "A\tB\n"
    );
    // Una incrustada puede tener un glifo en ese código.
    assert_eq!(text(&plain("BT /F 4 Tf 0 12 Td <410942> Tj ET")), "A\tB\n");
    assert_eq!(
        text(&plain("BT /F 4 Tf 3 Tr 0 12 Td <410942> Tj ET")),
        "A\tB\n"
    );
}

#[test]
fn reversed_chars_are_read_in_logical_order() {
    let reversed = plain("BT /H 4 Tf 0 12 Td /ReversedChars BMC (CBA) Tj EMC (DE) Tj ET");
    assert_eq!(text(&reversed), "ABCDE\n");
    // Cada glifo conserva su sitio: la A es la tercera por la izquierda.
    let glyphs = spans(&strict(&reversed));
    assert_eq!(glyphs[0], [5556, 8224]);
    assert_eq!(glyphs[2], [0, 2888]);
    assert_eq!(glyphs[3], [8224, 11112]);
    // Y cada uno señala su letra dentro del texto ya ordenado.
    let page = strict(&reversed).text_page(1).unwrap();
    let letters: Vec<_> = page
        .glyphs
        .iter()
        .map(|g| &page.content[g.range.clone()])
        .collect();
    assert_eq!(letters, ["A", "B", "C", "D", "E"]);
    // Cada cadena se invierte por separado.
    let array = plain("BT /H 4 Tf 0 12 Td /ReversedChars BMC [(CB) (A)] TJ EMC ET");
    assert_eq!(text(&array), "BCA\n");
    // Con un ActualText abierto manda ese texto, y al cerrarlo se vuelve a invertir.
    let actual = plain(
        "BT /H 4 Tf 0 12 Td /ReversedChars BMC /Span << /ActualText (xyz) >> BDC (CBA) Tj EMC (ED) Tj EMC ET",
    );
    assert_eq!(text(&actual), "xyzDE\n");
    // Una etiqueta ya está en orden lógico.
    let label = plain("BT /H 4 Tf 3 Tr 0 12 Td /ReversedChars BMC <FEFF004300420041> Tj EMC ET");
    assert_eq!(text(&label), "CBA\n");
    // Fuera de la marca no se invierte nada.
    assert_eq!(text(&plain("BT /H 4 Tf 0 12 Td (CBA) Tj ET")), "CBA\n");
}

#[test]
#[cfg(feature = "arabic")]
fn an_arabic_run_advances_clips_and_gives_its_widths() {
    use super::loading::large;
    let reach = |content: &str| {
        let found = inked(&plain(content));
        found.iter().map(|p| p.0).max().unwrap()
    };
    // El segundo tramo sigue al primero.
    let one = reach("BT /R 4 Tf 0 8 Td (AB) Tj ET");
    let two = reach("BT /R 4 Tf 0 8 Td (AB) Tj (AB) Tj ET");
    assert_eq!([one, two], [4, 9]);
    assert_eq!(two, reach("BT /R 4 Tf 0 8 Td [(AB) (AB)] TJ ET"));
    // Al extraer, cada letra avanza lo que la fuente árabe de reserva.
    let doc = strict(&plain("BT /R 4 Tf 0 8 Td (AB) Tj ET"));
    assert_eq!(read(&doc), "با\n");
    assert_eq!(spans(&doc), [[0, 3972], [3972, 4924]]);
    // El modo invisible no pinta y el de recorte, recorta con el tramo.
    assert!(inked(&plain("BT /R 4 Tf 3 Tr 0 8 Td (AB) Tj ET")).is_empty());
    let filled = inked(&plain("BT /R 4 Tf 0 8 Td (AB) Tj ET"));
    let clipped = inked(&plain(
        "BT /R 4 Tf 7 Tr 0 8 Td (AB) Tj ET 1 0 0 rg 0 0 16 16 re f",
    ));
    assert_eq!(clipped.len(), filled.len());
    for (ink, cut) in filled.iter().zip(&clipped) {
        assert_eq!((ink.0, ink.1), (cut.0, cut.1));
        assert_eq!(cut.2, [255, ink.2[0], ink.2[0]]);
    }
    // El dibujo grande confirma que hay un tramo con forma, no dos letras sueltas.
    assert_ne!(
        large(&strict(&plain("BT /R 4 Tf 0 8 Td (AB) Tj ET"))),
        large(&strict(&plain("BT /R 4 Tf 0 8 Td (BA) Tj ET")))
    );
}

#[test]
fn more_than_four_samples_flatten_each_glyph_in_place() {
    use centollo_pdf::native::Options;
    // Una letra con curvas, rellenada sin más y rellenada y guardada además
    // para el recorte. Con hasta cuatro muestras por píxel el relleno usa una
    // forma guardada de la letra, que no coincide al píxel con su contorno.
    // Con más muestras se aplana el contorno en su sitio, como para el recorte.
    let draw = |mode: u32, samples: usize| {
        let bytes = plain(&format!("BT /H 14 Tf {mode} Tr 2 3 Td (O) Tj ET"));
        let options = Options {
            samples,
            ..Default::default()
        };
        let doc = Document::from_bytes_with(bytes, options).unwrap();
        doc.renderer().render(1, 64).unwrap()
    };
    for samples in [5, 8] {
        let filled = draw(0, samples);
        assert!(filled.as_raw().iter().any(|&v| v < 128), "{samples}");
        assert!(filled == draw(4, samples), "{samples}");
    }
}
