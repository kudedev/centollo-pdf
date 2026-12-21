#![cfg(all(feature = "write", feature = "flate"))]
use centollo_pdf::{
    Document, Error,
    write::{RasterPdf, Redaction, SaveMode},
};
#[test]
fn remove_content_on_rotated_page_and_keep_only_flattened_pixels() {
    let mut e = Document::blank(800., 1200.).unwrap().edit().unwrap();
    e.draw_rect(1, [0., 0., 800., 1200.], None, Some([255, 0, 0]))
        .unwrap();
    e.set_metadata("Title", "PRIVATE_PROPERTY").unwrap();
    e.add_attachment("secret.txt", b"PRIVATE_ATTACHMENT".to_vec(), None, None)
        .unwrap();
    #[cfg(feature = "fonts")]
    e.draw_text(1, [20., 32.], "PRIVATE_TEXT", 10., [0; 3])
        .unwrap();
    e.rotate_page(1, 90).unwrap();
    let mut sheets = e.preview().unwrap().organize().unwrap();
    sheets.insert_blank(2, 144., 72.).unwrap();
    let original = sheets.preview().unwrap();
    let a = Redaction {
        page: 1,
        rect: [1100.1, 0., 99.9, 100.],
    };
    let b = Redaction {
        page: 1,
        rect: [100., 245., 1000., 80.],
    };
    let c = Redaction {
        page: 2,
        rect: [0., 0., 10., 10.],
    };
    let bytes = original.redacted_pdf(144, &[a, b, c], || false).unwrap();
    for token in [
        "PRIVATE",
        "/Metadata",
        "/Info",
        "/Prev",
        "/Annots",
        "/Font",
        "/EmbeddedFiles",
    ] {
        assert!(!bytes.windows(token.len()).any(|x| x == token.as_bytes()));
    }
    let copy = Document::from_bytes(bytes).unwrap();
    assert_eq!(copy.page_count(), 2);
    assert_eq!(copy.page_size(1).unwrap(), [1200., 800.]);
    assert!(copy.attachments().unwrap().is_empty());
    assert!(copy.metadata().unwrap().is_empty());
    #[cfg(feature = "fonts")]
    assert!(copy.text(1).unwrap().trim().is_empty());
    let mut r = copy.renderer();
    let p = r.render(1, 2400).unwrap();
    for y in 0..200 {
        for x in 2201..2400 {
            assert_eq!(p[(x, y)].0, [0; 3]);
        }
    }
    for x in 201..2199 {
        assert_eq!(p[(x, 512)].0, [0; 3]);
    }
    assert_eq!(p[(100, 100)].0, [255, 0, 0]);
    assert_eq!(r.render(2, 288).unwrap()[(5, 5)].0, [0; 3]);
    assert!(matches!(
        original.redacted_pdf(144, &[b], || true),
        Err(Error::Cancelled)
    ));
    for rect in [
        [0., 0., f64::NAN, 1.],
        [0., 0., 0., 1.],
        [1200., 0., 1., 1.],
    ] {
        assert!(
            original
                .redacted_pdf(144, &[Redaction { page: 1, rect }], || false)
                .is_err()
        );
    }
    assert!(original.redacted_pdf(144, &[], || false).is_err());
    assert!(original.to_pdf_bytes(SaveMode::Full).is_ok());
}
#[test]
fn raster_writer_checks_limits_and_exact_lengths() {
    assert!(RasterPdf::new(1).is_err());
    assert!(RasterPdf::new(1000).unwrap().finish().is_err());
    assert!(
        RasterPdf::new(1000)
            .unwrap()
            .rgb([12., 34.], [2, 1], &[0; 5])
            .is_err()
    );
    #[cfg(feature = "jpeg")]
    assert!(
        RasterPdf::new(1000)
            .unwrap()
            .jpeg([12., 34.], &[255, 217])
            .is_err()
    );
}

#[test]
fn gray_alpha_and_rgb_pages_are_independent() {
    let size = [4., 4.];
    let pixels = [4, 4];
    assert!(
        RasterPdf::new(8192)
            .unwrap()
            .gray(size, pixels, &[0; 15])
            .is_err()
    );
    assert!(
        RasterPdf::new(8192)
            .unwrap()
            .rgba(size, pixels, &[0; 63])
            .is_err()
    );
    let bytes = RasterPdf::new(8192)
        .unwrap()
        .rgba(size, pixels, &[255, 0, 0, 128].repeat(16))
        .unwrap()
        .gray(size, pixels, &[67; 16])
        .unwrap()
        .rgba(size, pixels, &[0, 255, 0, 255].repeat(16))
        .unwrap()
        .finish()
        .unwrap();
    let doc = Document::from_bytes(bytes).unwrap();
    assert_eq!(doc.page_count(), 3);
    let mut r = doc.renderer();
    let [red, g, b] = r.render(1, 4).unwrap()[(2, 2)].0;
    assert!(red == 255 && g == b && (126..=128).contains(&g));
    assert_eq!(r.render(2, 4).unwrap()[(2, 2)].0, [67; 3]);
    assert_eq!(r.render(3, 4).unwrap()[(2, 2)].0, [0, 255, 0]);
}
