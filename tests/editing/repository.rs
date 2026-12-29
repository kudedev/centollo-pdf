//! Los PDF del repositorio (`vendor/tests` y `tests/data`): qué se ofrece para
//! editar y qué se guarda. Los que no están cifrados no declaran `/ID`, así que
//! su salida no lleva nada aleatorio y se compara byte a byte.
use super::*;

const RISE: &[u8] = include_bytes!("../../vendor/tests/pdfs/custom/text_with_rise.pdf");
#[cfg(feature = "fonts")]
const HEADER: &[u8] = include_bytes!("../../vendor/tests/pdfs/other/version_header.pdf");
#[cfg(feature = "fonts")]
const CATALOG: &[u8] = include_bytes!("../../vendor/tests/pdfs/other/version_catalog.pdf");
const REWRITTEN: &[u8] = b"\
    %PDF-1.7\n\
    %\xe2\xe3\xcf\xd3\n\
    1 0 obj\n\
    << /Pages 2 0 R /Type /Catalog >>\n\
    endobj\n\
    2 0 obj\n\
    << /Count 1 /Kids [3 0 R ] /Type /Pages >>\n\
    endobj\n\
    3 0 obj\n\
    << /Contents 4 0 R /MediaBox [0 0 612 792 ] /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Type /Page >>\n\
    endobj\n\
    4 0 obj\n\
    << /Length 77 >>\n\
    stream\n\
    BT /F1 12 Tf 72 720 Td (Normal) Tj 4 Ts (Elevado) Tj -2 Ts (Bajo) Tj 0 Ts ET\n\
    \n\
    endstream\n\
    endobj\n\
    5 0 obj\n\
    << /BaseFont /Helvetica /Subtype /Type1 /Type /Font >>\n\
    endobj\n\
    xref\n\
    0 6\n\
    0000000000 65535 f \n\
    0000000015 00000 n \n\
    0000000064 00000 n \n\
    0000000122 00000 n \n\
    0000000249 00000 n \n\
    0000000376 00000 n \n\
    trailer\n\
    << /Root 1 0 R /Size 6 >>\n\
    startxref\n\
    446\n\
    %%EOF\n";
#[cfg(feature = "fonts")]
const REMOVED: &[u8] = b"\
    \n\
    3 0 obj\n\
    << /Contents 6 0 R /MediaBox [0 0 612 792 ] /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Type /Page >>\n\
    endobj\n\
    6 0 obj\n\
    << /Length 28 >>\n\
    stream\n\
    BT /F1 12 Tf 72 720 Td   ET\n\
    \n\
    endstream\n\
    endobj\n\
    xref\n\
    3 1\n\
    0000000590 00000 n \n\
    6 1\n\
    0000000717 00000 n \n\
    trailer\n\
    << /Prev 406 /Root 1 0 R /Size 7 >>\n\
    startxref\n\
    795\n\
    %%EOF\n";
#[cfg(feature = "fonts")]
const REMOVED_WHOLE: &[u8] = b"\
    %PDF-1.7\n\
    %\xe2\xe3\xcf\xd3\n\
    1 0 obj\n\
    << /Pages 2 0 R /Type /Catalog >>\n\
    endobj\n\
    2 0 obj\n\
    << /Count 1 /Kids [3 0 R ] /Type /Pages >>\n\
    endobj\n\
    3 0 obj\n\
    << /Contents 6 0 R /MediaBox [0 0 612 792 ] /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Type /Page >>\n\
    endobj\n\
    5 0 obj\n\
    << /BaseFont /Helvetica /Subtype /Type1 /Type /Font >>\n\
    endobj\n\
    6 0 obj\n\
    << /Length 28 >>\n\
    stream\n\
    BT /F1 12 Tf 72 720 Td   ET\n\
    \n\
    endstream\n\
    endobj\n\
    xref\n\
    0 7\n\
    0000000000 65535 f \n\
    0000000015 00000 n \n\
    0000000064 00000 n \n\
    0000000122 00000 n \n\
    0000000000 65535 f \n\
    0000000249 00000 n \n\
    0000000319 00000 n \n\
    trailer\n\
    << /Root 1 0 R /Size 7 >>\n\
    startxref\n\
    397\n\
    %%EOF\n";
#[cfg(feature = "fonts")]
const REPLACED: &[u8] = b"\
    \n\
    3 0 obj\n\
    << /Contents 6 0 R /MediaBox [0 0 612 792 ] /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Type /Page >>\n\
    endobj\n\
    6 0 obj\n\
    << /Length 68 >>\n\
    stream\n\
    BT /F1 12 Tf 72 720 Td  <45646963696F6E20283129205C2066696E> Tj  ET\n\
    \n\
    endstream\n\
    endobj\n\
    xref\n\
    3 1\n\
    0000000590 00000 n \n\
    6 1\n\
    0000000717 00000 n \n\
    trailer\n\
    << /Prev 406 /Root 1 0 R /Size 7 >>\n\
    startxref\n\
    835\n\
    %%EOF\n";
#[cfg(feature = "fonts")]
const BLOCK: &[u8] = b"\
    \n\
    3 0 obj\n\
    << /Contents 6 0 R /MediaBox [0 0 612 792 ] /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Type /Page >>\n\
    endobj\n\
    6 0 obj\n\
    << /Length 74 >>\n\
    stream\n\
    BT /F1 12 Tf 72 720 Td  /F1 9 Tf (Uno) Tj 0 -11 Td (Dos) Tj /F1 12 Tf  ET\n\
    \n\
    endstream\n\
    endobj\n\
    xref\n\
    3 1\n\
    0000000604 00000 n \n\
    6 1\n\
    0000000731 00000 n \n\
    trailer\n\
    << /Prev 420 /Root 1 0 R /Size 7 >>\n\
    startxref\n\
    855\n\
    %%EOF\n";
#[cfg(feature = "fonts")]
const BLOCK_WHOLE: &[u8] = b"\
    %PDF-1.7\n\
    %\xe2\xe3\xcf\xd3\n\
    1 0 obj\n\
    << /Pages 2 0 R /Type /Catalog /Version /1.7 >>\n\
    endobj\n\
    2 0 obj\n\
    << /Count 1 /Kids [3 0 R ] /Type /Pages >>\n\
    endobj\n\
    3 0 obj\n\
    << /Contents 6 0 R /MediaBox [0 0 612 792 ] /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Type /Page >>\n\
    endobj\n\
    5 0 obj\n\
    << /BaseFont /Helvetica /Subtype /Type1 /Type /Font >>\n\
    endobj\n\
    6 0 obj\n\
    << /Length 74 >>\n\
    stream\n\
    BT /F1 12 Tf 72 720 Td  /F1 9 Tf (Uno) Tj 0 -11 Td (Dos) Tj /F1 12 Tf  ET\n\
    \n\
    endstream\n\
    endobj\n\
    xref\n\
    0 7\n\
    0000000000 65535 f \n\
    0000000015 00000 n \n\
    0000000078 00000 n \n\
    0000000136 00000 n \n\
    0000000000 65535 f \n\
    0000000263 00000 n \n\
    0000000333 00000 n \n\
    trailer\n\
    << /Root 1 0 R /Size 7 >>\n\
    startxref\n\
    457\n\
    %%EOF\n";

fn same(found: &[u8], expected: &[u8]) {
    assert!(
        found == expected,
        "se esperaba\n{}\ny se obtuvo\n{}",
        expected.escape_ascii(),
        found.escape_ascii()
    );
}
#[cfg(feature = "fonts")]
fn near<const N: usize>(found: [f64; N], expected: [f64; N]) -> bool {
    found
        .iter()
        .zip(expected)
        .all(|(a, b)| (a - b).abs() < 1e-9)
}
/// Lo que se añade al original al guardar por incrementos y el archivo
/// entero al reescribirlo.
#[cfg(feature = "fonts")]
fn saved(edit: &centollo_pdf::write::Editor, original: &[u8]) -> [Vec<u8>; 2] {
    let grown = edit.to_bytes(SaveMode::Incremental).unwrap();
    assert!(grown.starts_with(original));
    [
        grown[original.len()..].to_vec(),
        edit.to_bytes(SaveMode::Full).unwrap(),
    ]
}

#[test]
fn unchanged_document_is_copied_or_rewritten() {
    let edit = Document::from_bytes(RISE.to_vec()).unwrap().edit().unwrap();
    same(&edit.to_bytes(SaveMode::Incremental).unwrap(), RISE);
    same(&edit.to_bytes(SaveMode::Full).unwrap(), REWRITTEN);
}

#[cfg(feature = "fonts")]
#[test]
fn plain_text_is_offered_with_its_box() {
    for bytes in [HEADER, CATALOG] {
        let doc = Document::from_bytes(bytes.to_vec()).unwrap();
        let (objects, graphics) = doc.page_selections(1).unwrap();
        assert!(graphics.is_empty());
        let [text] = objects.as_slice() else {
            panic!("{} objetos", objects.len())
        };
        assert!(matches!(
            text.kind(),
            ObjectKind::Text { value, font, size }
                if value == "Version" && font == "Helvetica" && *size == 12.
        ));
        assert_eq!(text.page(), 1);
        assert!(!text.vertical_text());
        // El origen está arriba: la línea base queda a 72 puntos del borde.
        assert!(near(text.bounds(), [72., 62.4, 112.68, 74.4]));
        for (found, expected) in text.corners().into_iter().zip([
            [72., 74.4],
            [112.68, 74.4],
            [112.68, 62.4],
            [72., 62.4],
        ]) {
            assert!(near(found, expected), "{found:?}");
        }
        assert!(text.contains([80., 70.]) && !text.contains([80., 80.]));
    }
    // Un bloque con elevación (`Ts`) no se ofrece.
    let (objects, graphics) = Document::from_bytes(RISE.to_vec())
        .unwrap()
        .page_selections(1)
        .unwrap();
    assert!(objects.is_empty() && graphics.is_empty());
}

#[cfg(feature = "fonts")]
#[test]
fn text_edits_write_exact_bytes() {
    let doc = Document::from_bytes(HEADER.to_vec()).unwrap();
    let items = doc.page_objects(1).unwrap();
    let mut edit = doc.edit().unwrap();
    // La fuente no declara codificación: solo admite la estándar.
    assert!(matches!(
        edit.replace_text(&items[0], "ñ"),
        Err(Error::Unsupported("carácter no representable en la fuente"))
    ));
    assert!(matches!(
        edit.transform_image(&items[0], [10., 20.], [2., 1.], 90.),
        Err(Error::Unsupported("se requiere una imagen"))
    ));
    same(&edit.to_bytes(SaveMode::Incremental).unwrap(), HEADER);

    edit.remove_object(&items[0]).unwrap();
    let [added, whole] = saved(&edit, HEADER);
    same(&added, REMOVED);
    same(&whole, REMOVED_WHOLE);
    for bytes in [[HEADER, &added].concat(), whole] {
        let copy = Document::from_bytes(bytes).unwrap();
        assert!(copy.page_objects(1).unwrap().is_empty());
        assert!(copy.text(1).unwrap().trim().is_empty());
    }
    assert!(edit.undo());
    same(&edit.to_bytes(SaveMode::Incremental).unwrap(), HEADER);

    edit.replace_text(&items[0], "Edicion (1) \\ fin").unwrap();
    let [added, whole] = saved(&edit, HEADER);
    same(&added, REPLACED);
    for bytes in [[HEADER, &added].concat(), whole] {
        let copy = Document::from_bytes(bytes).unwrap();
        assert_eq!(copy.text(1).unwrap().trim(), "Edicion (1) \\ fin");
        let [text] = copy.page_objects(1).unwrap().try_into().ok().unwrap();
        assert!(
            near(text.bounds(), [72., 62.4, 152.028, 74.4]),
            "{:?}",
            text.bounds()
        );
    }
}

#[cfg(feature = "fonts")]
#[test]
fn text_block_keeps_the_catalog_version() {
    let doc = Document::from_bytes(CATALOG.to_vec()).unwrap();
    let items = doc.page_objects(1).unwrap();
    let mut edit = doc.edit().unwrap();
    edit.replace_text_block(&items[0], "Uno\nDos", b"F1", 9., 11.)
        .unwrap();
    let [added, whole] = saved(&edit, CATALOG);
    same(&added, BLOCK);
    same(&whole, BLOCK_WHOLE);
    for bytes in [[CATALOG, &added].concat(), whole] {
        let copy = Document::from_bytes(bytes).unwrap();
        let lines = copy.page_objects(1).unwrap();
        assert_eq!(lines.len(), 2);
        for (line, (text, bounds)) in lines.iter().zip([
            ("Uno", [72., 64.8, 88.506, 73.8]),
            ("Dos", [72., 75.8, 88.002, 84.8]),
        ]) {
            assert!(matches!(
                line.kind(),
                ObjectKind::Text { value, font, size }
                    if value == text && font == "Helvetica" && *size == 9.
            ));
            assert!(near(line.bounds(), bounds), "{:?}", line.bounds());
        }
    }
}

/// Los cifrados no admiten `edit`, y la edición protegida cifra con
/// vectores aleatorios: de su salida se comprueba lo que se lee al abrirla.
#[cfg(all(feature = "fonts", feature = "passwords", feature = "flate"))]
mod protected {
    use super::*;
    use centollo_pdf::write::GraphicKind;

    const SEALED: &[u8] =
        include_bytes!("../../vendor/tests/pdfs/custom/catalog-in-objstm-aes.pdf");
    const OPEN: &[u8] = include_bytes!("../data/standard-r4.pdf");
    const LOCKED: &[u8] = include_bytes!("../data/standard-r6.pdf");
    const OWNER: &str = "propietario-demo";
    const READER: &str = "lector-demo";
    const GREEN: [u8; 3] = [0, 255, 0];

    fn refused(doc: &Document) -> bool {
        matches!(
            doc.edit(),
            Err(Error::Unsupported("escritura de PDF cifrado"))
        )
    }

    #[test]
    fn empty_password_document_is_edited_in_place() {
        let doc = Document::from_bytes(SEALED.to_vec()).unwrap();
        let access = doc.access().unwrap();
        assert!(access.copy && access.modify && !access.owner);
        assert!(refused(&doc) && doc.objects().is_err());
        let (objects, graphics) = doc.page_selections(1).unwrap();
        assert!(graphics.is_empty());
        let [text] = objects.as_slice() else {
            panic!("{} objetos", objects.len())
        };
        assert!(matches!(
            text.kind(),
            ObjectKind::Text { value, font, size }
                if value == "Texto cifrado" && font == "Helvetica" && *size == 12.
        ));
        assert!(near(text.bounds(), [72., 62.4, 141.36, 74.4]));
        let mut edit = doc.edit_protected().unwrap();
        edit.replace_text(text, "Otro").unwrap();
        assert!(matches!(edit.to_bytes("otra"), Err(Error::Password)));
        let saved = edit.to_bytes("").unwrap();
        assert!(saved.starts_with(SEALED));
        assert!(!saved[SEALED.len()..].windows(4).any(|part| part == b"Otro"));
        let copy = Document::from_bytes(saved).unwrap();
        assert_eq!(copy.access(), doc.access());
        assert_eq!(copy.text(1).unwrap().trim(), "Otro");
    }

    #[test]
    fn selections_need_permission_to_copy_and_modify() {
        let open = Document::from_bytes(OPEN.to_vec()).unwrap();
        let access = open.access().unwrap();
        assert!(access.copy && !access.modify);
        let reader = Document::from_bytes_with_password(LOCKED.to_vec(), READER).unwrap();
        assert!(!reader.access().unwrap().copy);
        for doc in [open, reader] {
            assert!(refused(&doc));
            assert!(matches!(doc.page_selections(1), Err(Error::CopyRestricted)));
        }
    }

    #[test]
    fn owner_edits_text_image_and_path() {
        let doc = Document::from_bytes_with_password(LOCKED.to_vec(), OWNER).unwrap();
        assert!(refused(&doc));
        let (objects, graphics) = doc.page_selections(1).unwrap();
        let [image, text] = objects.as_slice() else {
            panic!("{} objetos", objects.len())
        };
        let [path] = graphics.as_slice() else {
            panic!("{} trazados", graphics.len())
        };
        assert!(matches!(
            image.kind(),
            ObjectKind::Image {
                width: 1,
                height: 1
            }
        ));
        assert!(near(image.bounds(), [64., 48., 128., 96.]));
        assert!(matches!(
            text.kind(),
            ObjectKind::Text { value, font, size }
                if value == "Centollo" && font == "Helvetica" && *size == 12.
        ));
        assert!(near(text.bounds(), [5., 16.4, 49.016, 28.4]));
        assert_eq!(path.kind(), &GraphicKind::Path);
        assert!(near(path.bounds(), [0., 48., 64., 96.]));

        let mut edit = doc.edit_protected().unwrap();
        edit.replace_text(text, "Cangrejo").unwrap();
        edit.transform_image(image, [8., 4.], [0.5, 0.5], 0.)
            .unwrap();
        edit.replace_image(image, solid(GREEN)).unwrap();
        edit.transform_graphic(path, [0., 10.], [1., 1.], 0.)
            .unwrap();
        assert!(matches!(edit.to_bytes(READER), Err(Error::CopyRestricted)));
        let saved = edit.to_bytes(OWNER).unwrap();
        assert!(saved.starts_with(LOCKED));
        assert!(
            !saved[LOCKED.len()..]
                .windows(8)
                .any(|part| part == b"Cangrejo")
        );
        let copy = Document::from_bytes_with_password(saved, OWNER).unwrap();
        assert_eq!(copy.access(), doc.access());
        assert_eq!(copy.text(1).unwrap().trim(), "Cangrejo");
        let (objects, graphics) = copy.page_selections(1).unwrap();
        assert!(near(objects[0].bounds(), [88., 64., 120., 88.]));
        assert!(near(objects[1].bounds(), [5., 16.4, 53.684, 28.4]));
        assert!(near(graphics[0].bounds(), [0., 58., 64., 106.]));
        let before = doc.renderer().render(1, 128).unwrap();
        let after = copy.renderer().render(1, 128).unwrap();
        for (x, y, was, is) in [
            (104, 76, BLUE, GREEN),
            (76, 56, BLUE, WHITE),
            (110, 92, BLUE, WHITE),
            (32, 52, RED, WHITE),
            (32, 72, RED, RED),
        ] {
            assert_eq!(before[(x, y)].0, was, "antes ({x},{y})");
            assert_eq!(after[(x, y)].0, is, "después ({x},{y})");
        }
    }
}
