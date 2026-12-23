//! Los documentos se generan con un escritor independiente en checks/protected.py.
use centollo_pdf::{Document, Error};

const OPEN: &[u8] = include_bytes!("data/standard-r4.pdf");
const LOCKED: &[u8] = include_bytes!("data/standard-r6.pdf");

#[cfg(not(feature = "passwords"))]
#[test]
fn encrypted_input_requires_feature() {
    assert!(matches!(
        Document::from_bytes(OPEN.to_vec()),
        Err(Error::Unsupported("cifrado"))
    ));
    // El índice de la segunda muestra está comprimido. El perfil mínimo
    // encuentra el filtro antes de llegar al diccionario de protección.
    #[cfg(feature = "flate")]
    assert!(matches!(
        Document::from_bytes(LOCKED.to_vec()),
        Err(Error::Unsupported("cifrado"))
    ));
}

#[cfg(not(feature = "flate"))]
#[test]
fn compressed_index_requires_flate() {
    assert!(matches!(
        Document::from_bytes(LOCKED.to_vec()),
        Err(Error::Unsupported("Flate"))
    ));
    #[cfg(feature = "passwords")]
    assert!(
        Document::from_bytes(OPEN.to_vec())
            .unwrap()
            .access()
            .unwrap()
            .copy
    );
}

#[cfg(all(feature = "passwords", feature = "flate"))]
#[test]
fn authenticated_streams_metadata_and_permissions() {
    let open = Document::from_bytes(OPEN.to_vec()).unwrap();
    let access = open.access().unwrap();
    assert!(access.copy && !access.owner && !access.modify);
    let mut raw = vec![0; OPEN.len()];
    open.read_at(0, &mut raw).unwrap();
    assert_eq!(raw, OPEN);
    assert_eq!(open.metadata().unwrap()["Title"], "Prueba de Centollo");
    assert!(matches!(
        Document::from_bytes(LOCKED.to_vec()),
        Err(Error::Password)
    ));
    assert!(matches!(
        Document::from_bytes_with_password(LOCKED.to_vec(), "incorrecta"),
        Err(Error::Password)
    ));
    let reader = Document::from_bytes_with_password(LOCKED.to_vec(), "lector-demo").unwrap();
    let owner = Document::from_bytes_with_password(LOCKED.to_vec(), "propietario-demo").unwrap();
    let access = reader.access().unwrap();
    assert!(!access.copy && !access.owner && !access.modify);
    assert!(access.print && !access.print_high_resolution);
    assert!(owner.access().unwrap().owner);
    assert!(owner.access().unwrap().print_high_resolution);
    assert_eq!(reader.metadata().unwrap()["Title"], "Prueba de Centollo");
    #[cfg(feature = "fonts")]
    {
        assert_eq!(open.text(1).unwrap().trim(), "Centollo");
        assert!(matches!(reader.text(1), Err(Error::CopyRestricted)));
        assert!(matches!(
            reader.text_reader().page(1),
            Err(Error::CopyRestricted)
        ));
        assert!(matches!(reader.reading_page(1), Err(Error::CopyRestricted)));
        assert_eq!(owner.text(1).unwrap().trim(), "Centollo");
        let reference = open.renderer().render(1, 128).unwrap();
        assert_eq!(reference[(5, 80)].0, [255, 0, 0]);
        assert_eq!(reference[(80, 80)].0, [0, 0, 255]);
        for doc in [reader, owner] {
            let mut r = doc.renderer();
            let image = r.render(1, 128).unwrap();
            assert!(reference == image);
            assert_eq!(
                r.render_region(1, 1., [64, 48, 32, 32]).unwrap()[(3, 3)].0,
                [0, 0, 255]
            );
        }
    }
}

#[test]
#[cfg(all(feature = "passwords", feature = "flate"))]
fn authenticated_attachments_obey_extraction_permission() {
    let reader = Document::from_bytes(OPEN.to_vec()).unwrap();
    assert_eq!(
        reader.attachment_bytes("test.txt").unwrap(),
        b"Centollo PDF test"
    );
    let restricted = Document::from_bytes_with_password(LOCKED.to_vec(), "lector-demo").unwrap();
    assert!(matches!(
        restricted.attachment_bytes("test.txt"),
        Err(Error::CopyRestricted)
    ));
    let owner = Document::from_bytes_with_password(LOCKED.to_vec(), "propietario-demo").unwrap();
    assert_eq!(
        owner.attachment_bytes("test.txt").unwrap(),
        b"Centollo PDF test"
    );
    #[cfg(feature = "write")]
    assert!(owner.edit().is_err());
}

#[test]
#[cfg(all(feature = "passwords", feature = "write"))]
fn protected_copy_keeps_content_and_applies_the_requested_permissions() {
    let mut edit = Document::blank(80., 160.).unwrap().edit().unwrap();
    edit.note(
        1,
        [14., 20., 36., 42.],
        "Visible",
        centollo_pdf::write::Style {
            color: [255, 0, 0],
            opacity: 1.,
            author: "Ana".into(),
        },
    )
    .unwrap();
    let source = edit.preview().unwrap();
    let owner = "owner-example";
    let user = "reader-example";
    assert!(source.protected_copy(owner, owner, true, true).is_err());
    assert!(source.protected_copy(owner, "short", true, true).is_err());
    for (print, copy) in [(true, false), (false, true), (true, true), (false, false)] {
        let data = source.protected_copy(owner, user, print, copy).unwrap();
        assert!(matches!(
            Document::from_bytes(data.clone()),
            Err(Error::Password)
        ));
        let opened = Document::from_bytes_with_password(data.clone(), user).unwrap();
        assert_eq!(opened.page_size(1).unwrap(), [80., 160.]);
        let access = opened.access().unwrap();
        assert_eq!(
            (access.print, access.copy, access.modify, access.owner),
            (print, copy, false, false)
        );
        let admin = Document::from_bytes_with_password(data, owner).unwrap();
        assert!(admin.access().unwrap().owner);
        assert_eq!(
            admin.annotations(1).unwrap()[0].contents.as_deref(),
            Some("Visible")
        );
        assert_eq!(
            admin.renderer().render(1, 160).unwrap(),
            source.renderer().render(1, 160).unwrap()
        );
        assert!(admin.protected_copy(owner, user, true, true).is_err());
    }
}

#[cfg(all(feature = "passwords", feature = "write", feature = "fonts"))]
#[test]
fn incremental_owner_edits_preserve_encryption_and_permissions() {
    use centollo_pdf::write::Style;
    let original = Document::blank(180., 150.).unwrap();
    assert!(original.edit_protected().is_err());
    let owner = "owner-example";
    let reader = "reader-example";
    let input = original.protected_copy(owner, reader, true, false).unwrap();
    let user = Document::from_bytes_with_password(input.clone(), reader).unwrap();
    assert!(user.edit_protected().is_err());
    let doc = Document::from_bytes_with_password(input.clone(), owner).unwrap();
    assert!(doc.edit().is_err());
    let mut editor = doc.edit_protected().unwrap();
    editor
        .note(1, [10., 10., 20., 20.], "Nueva revision", Style::default())
        .unwrap();
    editor
        .draw_text(1, [12., 89.], "Texto editado", 16., [254, 0, 0])
        .unwrap();
    assert!(editor.undo() && editor.redo());
    assert!(editor.to_bytes("incorrecta").is_err());
    assert!(editor.to_bytes(reader).is_err());
    let bytes = editor.to_bytes(owner).unwrap();
    assert!(bytes.starts_with(&input));
    assert!(Document::from_bytes(bytes.clone()).is_err());
    let copy = Document::from_bytes_with_password(bytes.clone(), reader).unwrap();
    assert_eq!(copy.access(), user.access());
    assert!(copy.text(1).is_err());
    assert!(copy.edit_protected().is_err());
    let verify = Document::from_bytes_with_password(bytes, owner).unwrap();
    assert_eq!(
        verify.annotations(1).unwrap()[0].contents.as_deref(),
        Some("Nueva revision")
    );
    assert_eq!(verify.text(1).unwrap().trim(), "Texto editado");
    assert_eq!(
        verify.renderer().render(1, 180).unwrap(),
        copy.renderer().render(1, 180).unwrap()
    );
    assert!(doc.annotations(1).unwrap().is_empty());
}

#[cfg(all(feature = "passwords", feature = "write", feature = "flate"))]
#[test]
fn annotation_permission_does_not_authorize_content_changes() {
    use centollo_pdf::write::{Image, Style};
    for (input, password) in [(OPEN, ""), (LOCKED, "lector-demo")] {
        let doc = Document::from_bytes_with_password(input.to_vec(), password).unwrap();
        let access = doc.access().unwrap();
        assert!(access.annotate && !access.modify && !access.owner);
        let mut edit = doc.edit_protected().unwrap();
        edit.note(1, [2., 3., 15., 18.], "Comentario", Style::default())
            .unwrap();
        let pixel = Image::rgb(1, 1, vec![255; 3]).unwrap();
        assert!(matches!(
            edit.image(1, [0., 0., 12., 12.], pixel, 0.),
            Err(Error::CopyRestricted)
        ));
        let bytes = edit.to_bytes(password).unwrap();
        assert!(bytes.starts_with(input));
        let copy = Document::from_bytes_with_password(bytes, password).unwrap();
        assert_eq!(copy.access(), Some(access));
        assert_eq!(copy.annotations(1).unwrap().len(), 1);
    }
}

/// Añade una revisión con objetos nuevos o sustituidos.
#[cfg(all(feature = "passwords", feature = "flate"))]
fn revised(objects: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = OPEN.to_vec();
    let text = String::from_utf8_lossy(OPEN).into_owned();
    let previous = text.rsplit("startxref").next().unwrap();
    let previous = previous.split_whitespace().next().unwrap();
    let trailer = &text[text.rfind("trailer <<").unwrap()..];
    let trailer = trailer[..trailer.find("startxref").unwrap()].trim_end();
    let trailer = trailer.strip_suffix(">>").unwrap();
    let mut table = "xref\n".to_owned();
    bytes.push(b'\n');
    for (number, body) in objects {
        table += &format!("{number} 1\n{:010} 00000 n \n", bytes.len());
        bytes.extend(format!("{number} 0 obj\n").bytes());
        bytes.extend(body);
        bytes.extend(b"\nendobj\n");
    }
    let start = bytes.len();
    bytes.extend(
        format!("{table}{trailer} /Prev {previous} >>\nstartxref\n{start}\n%%EOF\n").bytes(),
    );
    bytes
}
#[cfg(all(feature = "passwords", feature = "flate"))]
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend(data);
    body.extend(b"\nendstream");
    body
}

// ISO 32000-2, 7.4.10 y 7.6.6.
#[cfg(all(feature = "passwords", feature = "flate", feature = "fonts"))]
#[test]
fn streams_choose_their_own_crypt_filter() {
    let plain = b"BT /F 12 Tf 5 70 Td (Identidad) Tj ET";
    for filter in [
        "/Filter /Crypt",
        "/Filter [/Crypt] /DecodeParms [<< /Name /Identity >>]",
        "/Filter /Crypt /DecodeParms << /Type /CryptFilterDecodeParms /Name /Identity >>",
    ] {
        let doc = Document::from_bytes(revised(&[(8, stream(filter, plain))])).unwrap();
        assert_eq!(doc.text(1).unwrap(), "Identidad\n");
    }
    let unknown = "/Filter /Crypt /DecodeParms << /Name /Other >>";
    let doc = Document::from_bytes(revised(&[(8, stream(unknown, plain))])).unwrap();
    assert!(matches!(doc.text(1), Err(Error::Unsupported(_))));

    // El contenido original sigue cifrado con StdCF, aunque ya no sea el filtro
    // general, y el adjunto con el que indica EFF.
    let find = |needle: &[u8], from: usize| {
        let found = OPEN[from..].windows(needle.len()).position(|w| w == needle);
        from + found.unwrap()
    };
    let object = |number: usize| {
        let start = find(format!("\n{number} 0 obj\n").as_bytes(), 0);
        let start = find(b"<<", start);
        OPEN[start..find(b"\nendobj", start)].to_vec()
    };
    let content = object(8);
    let data = find(b"stream\n", find(b"\n8 0 obj\n", 0)) + 7;
    assert!(content.starts_with(b"<< /Length 112 "));
    let named = stream(
        "/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /StdCF >> null]",
        &OPEN[data..data + 112],
    );
    let encrypt = String::from_utf8(object(10)).unwrap();
    let encrypt = encrypt.replace("/StmF /StdCF", "/StmF /Identity /EFF /StdCF");
    let doc = Document::from_bytes(revised(&[(8, named), (10, encrypt.into_bytes())])).unwrap();
    assert_eq!(doc.text(1).unwrap(), "Centollo\n");
    assert_eq!(
        doc.attachment_bytes("test.txt").unwrap(),
        b"Centollo PDF test"
    );
}

#[cfg(all(feature = "passwords", feature = "write"))]
#[test]
fn protected_rotation_preserves_both_passwords_and_reader_permissions() {
    use centollo_pdf::write::SaveMode;
    let original = Document::blank(180., 150.).unwrap();
    let owner = "owner-rotation";
    let reader = "reader-rotation";
    let input = original.protected_copy(owner, reader, true, false).unwrap();
    let user = Document::from_bytes_with_password(input.clone(), reader).unwrap();
    let admin = Document::from_bytes_with_password(input.clone(), owner).unwrap();
    for mode in [SaveMode::Incremental, SaveMode::Full] {
        assert!(matches!(
            user.rotate_protected_page(1, 90, mode, reader),
            Err(Error::CopyRestricted)
        ));
        assert!(
            admin
                .rotate_protected_page(1, 90, mode, "incorrecta")
                .is_err()
        );
        assert!(admin.rotate_protected_page(1, 90, mode, reader).is_err());
        assert!(admin.rotate_protected_page(1, 45, mode, owner).is_err());
        let bytes = admin.rotate_protected_page(1, -90, mode, owner).unwrap();
        assert_eq!(bytes.starts_with(&input), mode == SaveMode::Incremental);
        assert!(Document::from_bytes(bytes.clone()).is_err());
        let copy = Document::from_bytes_with_password(bytes.clone(), reader).unwrap();
        assert_eq!(copy.access(), user.access());
        assert_eq!(copy.page_size(1).unwrap(), [150., 180.]);
        assert_eq!(copy.page_info(1).unwrap().rotation, 270);
        assert!(matches!(
            copy.structure_elements(),
            Err(Error::CopyRestricted)
        ));
        let reopened = Document::from_bytes_with_password(bytes, owner).unwrap();
        assert_eq!(reopened.access(), admin.access());
        assert_eq!(
            reopened.file_identifiers().unwrap().unwrap()[0],
            admin.file_identifiers().unwrap().unwrap()[0]
        );
        assert!(!reopened.is_repaired());
    }
    assert_eq!(admin.page_info(1).unwrap().rotation, 0);
}
