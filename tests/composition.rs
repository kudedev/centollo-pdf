#[allow(dead_code)]
mod support;
use centollo_pdf::Document;
use support::{pdf, stream};

fn swatch(mode: &str, bg: &str, fg: &str, alpha: f64) -> Document {
    let resources = format!("<</ExtGState << /Ink << /BM {mode} /ca {alpha} >> >> >>");
    let ops = format!("{bg} rg 0 0 16 8 re f /Ink gs {fg} rg 0 0 16 8 re f");
    Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources {resources} /Contents 4 0 R >>")
            .into_bytes(),
        stream("", ops.as_bytes()),
    ]))
    .unwrap()
}

#[test]
fn blend_extremes_midtones_opacity_and_regions() {
    for (mode, bg, fg, alpha, expected) in [
        ("/ColorDodge", "0 1 0.2", "1 0 0.8", 1., [0, 255, 255]),
        ("/ColorBurn", "1 0 0.8", "0 1 0.2", 1., [255, 0, 0]),
        (
            "[/Other /ColorDodge]",
            "0.2 0.4 0.6",
            "0.2 0.2 0.2",
            1.,
            [64, 128, 191],
        ),
        ("/ColorBurn", "0.2 0.4 0.6", "0.8 0.8 0.8", 1., [0, 64, 128]),
        ("/SoftLight", "0.2 0.4 0.6", "1 1 0", 1., [114, 161, 92]),
        ("/SoftLight", "0.2 0.4 0.6", "1 1 0", 0.5, [83, 132, 122]),
    ] {
        let doc = swatch(mode, bg, fg, alpha);
        let mut r = doc.renderer();
        let image = r.render(1, 16).unwrap();
        let pixel = image[(8, 3)].0;
        assert!(
            pixel
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "{mode} {pixel:?}"
        );
        assert_eq!(
            r.render_region(1, 1., [6, 1, 6, 6]).unwrap()[(2, 2)].0,
            pixel
        );
    }
}
