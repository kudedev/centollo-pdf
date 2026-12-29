//! Página única para las pruebas de dibujo y lectura de sus píxeles.
use crate::support::{pdf, stream};
use centollo_pdf::native::RgbImage;

/// Documento de una página de `width` × `height` puntos, con sus recursos y
/// su contenido. Los objetos de `extra` empiezan en el 5.
pub fn page(
    [width, height]: [u32; 2],
    resources: &str,
    content: &[u8],
    extra: &[Vec<u8>],
) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 {width} {height}] >>")
            .into_bytes(),
        format!("<< /Type /Page /Parent 2 0 R /Resources << {resources} >> /Contents 4 0 R >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend_from_slice(extra);
    pdf(&objects)
}
/// Píxel en coordenadas del PDF, con el origen abajo.
pub fn at(image: &RgbImage, x: u32, y: u32) -> [u8; 3] {
    image[(x, image.height() - 1 - y)].0
}
