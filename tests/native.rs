//! Páginas sintéticas con resultados independientes del motor anterior.
use centollo_pdf::native::{Document, Error, Format, Options, Region, Renderer, Session};
mod support;
use support::*;
#[path = "native/cache.rs"]
mod cache;
#[path = "native/color.rs"]
mod color;
#[path = "native/content.rs"]
mod content;
#[allow(dead_code)]
#[path = "support/drawing.rs"]
mod drawing;
#[path = "native/image_reading.rs"]
mod image_reading;
#[path = "native/images.rs"]
mod images;
#[path = "native/layers.rs"]
mod layers;
#[path = "native/limits.rs"]
mod limits;
#[path = "native/pages.rs"]
mod pages;
#[path = "native/plates.rs"]
mod plates;
#[cfg(feature = "fonts")]
#[path = "native/reading.rs"]
mod reading;
#[path = "native/shading.rs"]
mod shading;
#[cfg(feature = "fonts")]
#[path = "native/text.rs"]
mod text;
#[path = "native/transparency.rs"]
mod transparency;
fn resources(res: &str, content: &[u8], extra: &[Vec<u8>]) -> Document {
    Document::from_bytes(drawing::page([16, 8], res, content, extra)).unwrap()
}

fn sample_image(dict: &str, bytes: &[u8]) -> Document {
    resources(
        "/XObject << /I 5 0 R >>",
        b"16 0 0 8 0 0 cm /I Do",
        &[stream(
            &format!("/Type /XObject /Subtype /Image {dict}"),
            bytes,
        )],
    )
}
fn whole(width: u32, height: u32) -> Region {
    Region {
        x: 0,
        y: 0,
        width,
        height,
    }
}
fn layers(content: &[u8]) -> Document {
    Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R/OCProperties <</OCGs[5 0 R 6 0 R]/D <</BaseState/OFF /ON[6 0 R]>>>>>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 16 8]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Properties<</Ink 5 0 R/Paper 6 0 R/Both 7 0 R>>/Font<</F 8 0 R>>/XObject<</A 9 0 R>>>>/Annots[10 0 R]>>".to_vec(),
        stream("",content),
        b"<</Type/OCG/Name(Tinta)>>".to_vec(),
        b"<</Type/OCG/Name(Papel)>>".to_vec(),
        b"<</Type/OCMD/OCGs[5 0 R 6 0 R]/P/AllOn>>".to_vec(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
        stream("/Type/XObject/Subtype/Form/BBox[12 0 16 8]/OC 5 0 R",b"0 g 12 0 4 8 re f"),
        b"<</Subtype/Link/Rect[0 0 1 1]/Border[0 0 0]/OC 5 0 R>>".to_vec()
    ])).unwrap()
}

/// Página de 16 × 8 puntos con un contenido y otros recursos.
fn page_with(resources: &str, content: &str, options: Options) -> Document {
    let page =
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << {resources} >> >>");
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        page.into_bytes(),
        stream("", content.as_bytes()),
    ];
    Document::from_bytes_with(pdf(&objects), options).unwrap()
}
