use centollo_pdf::{Document, Error, MAX_SIDE};
use std::fmt::Write;

// Página apaisada de 320 × 160 pt. Rojo a la izquierda y azul a la derecha.
// La segunda hoja comparte el contenido, pero gira 90 grados.
fn example() -> Vec<u8> {
    let paint = "1 0 0 rg 0 0 160 160 re f 0 0 1 rg 160 0 160 160 re f\n";
    let stream = format!("<< /Length {} >>\nstream\n{paint}endstream", paint.len());
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 320 160] /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>",
        "<< /Type /Page /Parent 2 0 R /Rotate 90 /Contents 5 0 R >>",
        &stream,
    ];
    let mut pdf = String::from("%PDF-1.7\n");
    let mut xref = String::from("xref\n0 6\n0000000000 65535 f \n");
    for (i, body) in objects.iter().enumerate() {
        writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{body}\nendobj", i + 1).unwrap();
    }
    let start = pdf.len();
    writeln!(
        pdf,
        "{xref}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    )
    .unwrap();
    pdf.into_bytes()
}

#[test]
fn dimensions_rotation_and_reuse() {
    let doc = Document::from_bytes(example()).unwrap();
    assert_eq!(doc.page_count(), 2);
    assert_eq!(doc.page_size(1).unwrap(), [320., 160.]);
    assert_eq!(doc.page_size(2).unwrap(), [160., 320.]);
    let mut renderer = doc.renderer();
    let first = renderer.render(1, 80).unwrap();
    assert_eq!(first.dimensions(), (80, 40));
    assert_eq!(first[(10, 10)].0, [255, 0, 0]);
    assert_eq!(first[(60, 10)].0, [0, 0, 255]);
    let second = renderer.render(2, 80).unwrap();
    assert_eq!(second.dimensions(), (40, 80));
    assert_eq!(second[(10, 60)].0, [0, 0, 255]);
    assert_eq!(renderer.render(1, 80).unwrap(), first);
}

#[test]
fn zoom_matches_region_at_tile_boundaries() {
    let doc = Document::from_bytes(example()).unwrap();
    let mut renderer = doc.renderer();
    let page = renderer.render(1, 1280).unwrap();
    let region = renderer.render_region(1, 4., [500, 500, 600, 80]).unwrap();
    for (x, y, pixel) in region.enumerate_pixels() {
        assert_eq!(pixel, &page[(x + 500, y + 500)]);
        assert_eq!(pixel.0, if x < 140 { [255, 0, 0] } else { [0, 0, 255] });
    }
    let edge = renderer.render_region(1, 1., [319, 159, 2, 2]).unwrap();
    assert_eq!(edge[(0, 0)].0, [0, 0, 255]);
    assert_eq!(edge[(1, 1)].0, [255; 3]);
}

#[test]
fn rejects_invalid_inputs_and_keeps_renderer_usable() {
    assert!(matches!(Document::from_bytes(vec![]), Err(Error::Pdf(_))));
    let doc = Document::from_bytes(example()).unwrap();
    assert!(matches!(doc.page_size(0), Err(Error::Page(0))));
    let mut renderer = doc.renderer();
    assert!(matches!(renderer.render(3, 256), Err(Error::Page(3))));
    for side in [0, MAX_SIDE + 1] {
        assert!(matches!(renderer.render(1, side), Err(Error::Size)));
    }
    for scale in [f32::NAN, f32::INFINITY, 0., -1., 65537.] {
        assert!(matches!(
            renderer.render_region(1, scale, [0, 0, 1, 1]),
            Err(Error::Size)
        ));
    }
    for rect in [
        [320, 0, 1, 1],
        [0, 160, 1, 1],
        [0, 0, 0, 1],
        [0, 0, 1, MAX_SIDE + 1],
    ] {
        assert!(matches!(
            renderer.render_region(1, 1., rect),
            Err(Error::Size)
        ));
    }
    assert_eq!(renderer.render(1, 1).unwrap().dimensions(), (1, 1));
}

#[test]
fn single_surface_enlargement_matches_a_region_at_the_requested_scale() {
    let doc = Document::from_bytes(example()).unwrap();
    let mut renderer = doc.renderer();
    for page in [1, 2] {
        let full = renderer.render(page, 853).unwrap();
        let (w, h) = full.dimensions();
        let region = renderer
            .render_region(page, 853. / 320., [0, 0, w, h])
            .unwrap();
        assert_eq!(full, region);
    }
}
