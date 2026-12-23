//! Mallas de triángulos y de parches con cualquier precisión, espacio de color
//! y función, y funciones muestreadas (ISO 32000-2, 7.10.2 y 8.7.4.5).
use centollo_pdf::native::{Document, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// Junta valores de distinta longitud y completa el último byte.
fn pack(fields: &[(u64, usize)]) -> Vec<u8> {
    let mut bits = vec![];
    for (value, size) in fields {
        bits.extend((0..*size).rev().map(|i| (value >> i) & 1 == 1));
    }
    let byte = |c: &[bool]| (0..8).fold(0, |b, i| b << 1 | u8::from(c.get(i) == Some(&true)));
    bits.chunks(8).map(byte).collect()
}
fn full(bits: usize) -> u64 {
    (1 << bits) - 1
}
fn render(entries: &str, data: &[u8]) -> RgbImage {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /Shading << /S 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", b"/S sh"),
        stream(entries, data),
    ]))
    .unwrap();
    doc.renderer().render(1, 16).unwrap()
}
// Píxel en coordenadas del PDF, con el origen abajo.
fn at(image: &RgbImage, x: u32, y: u32) -> [u8; 3] {
    image[(x, 15 - y)].0
}
fn header(
    kind: u8,
    space: &str,
    [flag, coordinate, component]: [usize; 3],
    colors: &str,
) -> String {
    let more = match kind {
        5 => "/VerticesPerRow 2".to_owned(),
        _ => format!("/BitsPerFlag {flag}"),
    };
    format!(
        "/ShadingType {kind} /ColorSpace {space} /BitsPerCoordinate {coordinate} /BitsPerComponent {component} {more} /Decode [0 16 0 16 {colors}]"
    )
}
/// Cuadrado que cubre la página. Las esquinas van en el orden (0, 0), (0, 1),
/// (1, 1) y (1, 0), con un color cada una.
fn square(kind: u8, [flag, coordinate, component]: [usize; 3], colors: [&[f64]; 4]) -> Vec<u8> {
    let place = |v: f64| {
        (
            (v / 3. * full(coordinate) as f64).round() as u64,
            coordinate,
        )
    };
    let paint = |c: &[f64]| -> Vec<_> {
        let level = |v: &f64| ((v * full(component) as f64).round() as u64, component);
        c.iter().map(level).collect()
    };
    let corner = [[0., 0.], [0., 3.], [3., 3.], [3., 0.]];
    let vertex = |mark: u64, i: usize| {
        let mut fields = if kind == 5 {
            vec![]
        } else {
            vec![(mark, flag)]
        };
        fields.extend(corner[i].map(place));
        fields.extend(paint(colors[i]));
        pack(&fields)
    };
    match kind {
        // El segundo triángulo continúa por el lado entre a y c.
        4 => [vertex(0, 0), vertex(0, 1), vertex(0, 2), vertex(2, 3)].concat(),
        5 => [vertex(0, 0), vertex(0, 1), vertex(0, 3), vertex(0, 2)].concat(),
        _ => {
            let edge = [
                [0, 0],
                [0, 1],
                [0, 2],
                [0, 3],
                [1, 3],
                [2, 3],
                [3, 3],
                [3, 2],
                [3, 1],
            ];
            let mut points = edge.to_vec();
            points.extend([[3, 0], [2, 0], [1, 0]]);
            if kind == 7 {
                points.extend([[1, 1], [1, 2], [2, 2], [2, 1]]);
            }
            let mut fields = vec![(0, flag)];
            fields.extend(points.into_iter().flatten().map(|v| place(f64::from(v))));
            for c in colors {
                fields.extend(paint(c));
            }
            pack(&fields)
        }
    }
}

#[test]
fn every_precision_paints_the_same_square() {
    for kind in 4..=7 {
        let mut layouts = vec![];
        layouts.extend([2, 4, 8, 12, 16, 24, 32].map(|coordinate| [8, coordinate, 8]));
        layouts.extend([1, 2, 4, 8, 12, 16].map(|component| [8, 16, component]));
        layouts.extend([2, 4].map(|flag| [flag, 16, 8]));
        for bits in layouts {
            let colors: [&[f64]; 4] = [&[1., 0., 0.], &[1., 0., 0.], &[0., 0., 1.], &[0., 0., 1.]];
            let page = render(
                &header(kind, "/DeviceRGB", bits, "0 1 0 1 0 1"),
                &square(kind, bits, colors),
            );
            for y in [0, 8, 15] {
                let [left, right] = [at(&page, 0, y), at(&page, 15, y)];
                assert!(left[0] > 240 && left[1] == 0, "{kind} {bits:?} {left:?}");
                assert!(right[2] > 240 && right[1] == 0, "{kind} {bits:?} {right:?}");
            }
        }
    }
}

#[test]
fn functions_and_other_spaces_apply_after_interpolating() {
    // Verde por debajo de la mitad del parámetro y azul por encima. Si se
    // interpolaran los colores de las esquinas no habría un cambio brusco.
    let halves = "/Function << /FunctionType 3 /Domain [0 10] /Bounds [5] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 1 0] /C1 [0 1 0] >> << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 1] /C1 [0 0 1] >>] >>";
    let bits = [8, 16, 8];
    for kind in 4..=7 {
        let across: [&[f64]; 4] = [&[0.], &[0.], &[1.], &[1.]];
        let data = square(kind, bits, across);
        let page = render(
            &format!("{} {halves}", header(kind, "/DeviceRGB", bits, "0 10")),
            &data,
        );
        assert_eq!([6, 9].map(|x| at(&page, x, 8)), [GREEN, BLUE], "{kind}");
        let page = render(&header(kind, "/DeviceGray", bits, "0 1"), &data);
        let level = at(&page, 8, 8);
        assert!(
            level[0].abs_diff(136) <= 2 && level[0] == level[1],
            "{level:?}"
        );
        // La paleta se consulta con el índice interpolado.
        let palette = "[/Indexed /DeviceRGB 1 <ff00000000ff>]";
        let page = render(&header(kind, palette, bits, "0 1"), &data);
        assert_eq!([4, 12].map(|x| at(&page, x, 8)), [RED, BLUE], "{kind}");
    }
}

#[test]
fn six_inks_reach_meshes_and_gradients() {
    let program = "{ 6 1 roll pop pop pop pop pop 0 0 }";
    let render = |shading: Vec<u8>| {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 16] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Shading << /S 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"/S sh"),
            shading,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
                program.as_bytes(),
            ),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).unwrap()
    };
    let space = "[/DeviceN [/A /B /C /D /E /F] /DeviceRGB 6 0 R]";
    let bits = [8, 16, 8];
    let ink: &[f64] = &[0., 0., 0., 0., 0., 1.];
    let ranges = "0 1 0 1 0 1 0 1 0 1 0 1";
    let mesh = stream(&header(4, space, bits, ranges), &square(4, bits, [ink; 4]));
    assert_eq!(at(&render(mesh), 8, 8), RED);
    let axial = format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 16 0] /Function << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0 0 1] /C1 [1 1 1 1 1 1] >> >>"
    );
    assert_eq!(at(&render(axial.into_bytes()), 8, 8), RED);
}

#[test]
fn flags_only_use_their_two_lower_bits() {
    let bits = [8, 16, 8];
    let colors: [&[f64]; 4] = [&[1., 0., 0.]; 4];
    for kind in [4, 6] {
        let mut data = square(kind, bits, colors);
        data[0] = 0xf4;
        let page = render(&header(kind, "/DeviceRGB", bits, "0 1 0 1 0 1"), &data);
        assert_eq!(at(&page, 2, 12), RED);
    }
}

#[test]
fn folded_patches_keep_the_point_with_the_largest_v() {
    // x = 16 (u - v)² e y = 8 (u + v). El parche se pliega sobre la recta u = v
    // y los puntos (u, v) y (v, u) coinciden. El azul crece con v y el rojo con u.
    let bits = [8, 16, 8];
    let line = [0., 1. / 3., 2. / 3., 1.];
    let square = [0., 0., 1. / 3., 1.];
    let order = [0, 1, 2, 3, 7, 11, 15, 14, 13, 12, 8, 4, 5, 6, 10, 9];
    let mut fields = vec![(0, 8)];
    for index in order {
        let (u, v) = (index / 4, index % 4);
        let x = 16. * (square[u] - 2. * line[u] * line[v] + square[v]);
        let y = 8. * (line[u] + line[v]);
        fields.extend([x, y].map(|n| (((n + 16.) / 32. * 65535_f64).round() as u64, 16)));
    }
    // Esquinas (u, v) en el orden (0, 0), (0, 1), (1, 1) y (1, 0).
    for [r, b] in [[0, 0], [0, 255], [0, 0], [255, 0]] {
        fields.extend([(r, 8), (0, 8), (b, 8)]);
    }
    let header = header(7, "/DeviceRGB", bits, "0 1 0 1 0 1");
    let header = header.replace("[0 16 0 16", "[-16 16 -16 16");
    let page = render(&header, &pack(&fields));
    for (x, y) in [(3, 8), (6, 7), (2, 5), (9, 8)] {
        let [r, _, b] = at(&page, x, y);
        assert!(b > r + 60, "{x} {y}: {r} {b}");
    }
}

#[test]
fn sampled_functions_interpolate_with_a_cubic_spline() {
    let gradient = |order: u8, samples: &[u8]| {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 30 4] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Shading << /S 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"/S sh"),
            b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 30 0] /Function 6 0 R >>".to_vec(),
            stream(
                &format!(
                    "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [{}] /BitsPerSample 8 /Order {order}",
                    samples.len()
                ),
                samples,
            ),
        ]))
        .unwrap();
        doc.renderer().render(1, 30).unwrap()
    };
    // Muestras en x = 0, 10, 20 y 30. En el centro de cada píxel, Catmull-Rom.
    let samples = [40., 40., 200., 200.];
    let page = gradient(3, &samples.map(|v| v as u8));
    for x in 0..30u32 {
        let at = (f64::from(x) + 0.5) / 10.;
        let (i, t) = (at as usize, at.fract());
        let s = |k: usize| samples[(i + k).saturating_sub(1).min(3)];
        let value = s(1)
            + 0.5
                * t
                * (s(2) - s(0)
                    + t * (2. * s(0) - 5. * s(1) + 4. * s(2) - s(3)
                        + t * (3. * (s(1) - s(2)) + s(3) - s(0))));
        let level = f64::from(page[(x, 2)].0[0]);
        assert!((level - value).abs() <= 1., "{x}: {level} {value}");
    }
    // Con menos de cuatro muestras Order no cuenta.
    assert_eq!(gradient(3, &[0, 200, 40]), gradient(1, &[0, 200, 40]));
}
