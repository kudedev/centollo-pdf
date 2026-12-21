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
