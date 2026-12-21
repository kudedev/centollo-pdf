use centollo_pdf::Document;
use std::{fmt::Write, path::Path};

fn main() {
    let dir = std::env::temp_dir().join(format!("centollo-consumer-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rotated.pdf");
    let mut bytes = String::from("%PDF-1.7\n");
    let mut xref = String::from("xref\n0 5\n0000000000 65535 f \n");
    let paint = "1 0 0 rg 10 20 100 50 re f 0 0 1 rg 110 20 100 50 re f\n";
    for (i, body) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 220 90] /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /CropBox [10 20 210 70] /Rotate 90 /Contents 4 0 R >>",
        &format!("<< /Length {} >>\nstream\n{paint}endstream", paint.len()),
    ]
    .iter()
    .enumerate()
    {
        writeln!(xref, "{:010} 00000 n ", bytes.len()).unwrap();
        writeln!(bytes, "{} 0 obj\n{body}\nendobj", i + 1).unwrap();
    }
    let pos = bytes.len();
    writeln!(
        bytes,
        "{xref}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF"
    )
    .unwrap();
    std::fs::write(&file, &bytes).unwrap();
    for doc in [
        Document::open(&file).unwrap(),
        Document::from_bytes(bytes.into_bytes()).unwrap(),
    ] {
        assert_eq!(doc.page_count(), 1);
        concurrent(&doc);
        assert_eq!(doc.page_size(1).unwrap(), [50., 200.]);
        let mut r = doc.renderer();
        let image = r.render(1, 200).unwrap();
        assert_eq!(image.dimensions(), (50, 200));
        assert_eq!(image[(20, 10)].0, [255, 0, 0]);
        assert_eq!(
            r.render_region(1, 2., [20, 300, 10, 10]).unwrap()[(0, 0)].0,
            [0, 0, 255]
        );
        assert!(matches!(
            r.render(2, 100),
            Err(centollo_pdf::Error::Page(2))
        ));
    }
    #[cfg(feature = "write_copy")]
    {
        use centollo_pdf::write::{SaveMode, Style};
        let doc = Document::open(&file).unwrap();
        let mut edit = doc.edit().unwrap();
        edit.note(1, [1., 2., 12., 12.], "Nota", Style::default())
            .unwrap();
        let copy = dir.join("copy.pdf");
        edit.save_copy(&copy, SaveMode::Incremental).unwrap();
        let reopened = Document::open(&copy).unwrap();
        let full = reopened.to_pdf_bytes(SaveMode::Full).unwrap();
        let notes = Document::from_bytes(full).unwrap().annotations(1).unwrap();
        assert_eq!(notes[0].contents.as_deref(), Some("Nota"));
        assert!(doc.annotations(1).unwrap().is_empty());
        std::fs::remove_file(copy).unwrap();
    }
    if let Some(sample) = std::env::args_os().nth(1) {
        let doc = Document::open(Path::new(&sample)).unwrap();
        #[cfg(feature = "read_text")]
        {
            let text = doc.reading_page(1).unwrap();
            assert!(!text.find("Normal").is_empty());
            assert!(
                text.glyphs
                    .iter()
                    .all(|span| text.content.get(span.range.clone()).is_some())
            );
        }
        let mut r = doc.renderer();
        assert_eq!(r.render(1, 256).unwrap().dimensions(), (198, 256));
        assert_eq!(
            r.render_region(1, 1., [0, 0, 32, 32]).unwrap().dimensions(),
            (32, 32)
        );
    }
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

fn concurrent(doc: &Document) {
    use centollo_pdf::native::{Format, Region, Session};
    fn shared<T: Send + Sync + 'static>() {}
    shared::<Document>();
    shared::<Session>();
    let serial = doc.renderer().render(1, 200).unwrap();
    let views = [(0, 0), (1, 125)].map(|(x, y)| {
        let session = doc.session();
        std::thread::spawn(move || {
            let mut r = session.renderer();
            let tile = r
                .region(
                    1,
                    1.,
                    Region {
                        x,
                        y,
                        width: 13,
                        height: 17,
                    },
                )
                .unwrap();
            let mut rgba = [53u8; 53 * 17];
            tile.write_to(&mut rgba, 53, Format::Rgba).unwrap();
            assert!(rgba.chunks(53).all(|row| row[52] == 53 && row[51] == 255));
            (x, y, tile)
        })
    });
    for view in views {
        let (x, y, tile) = view.join().unwrap();
        for (u, v, pixel) in tile.enumerate_pixels() {
            assert_eq!(serial[(x as u32 + u, y as u32 + v)], *pixel);
        }
    }
}
