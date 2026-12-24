//! Un mismo color debe verse igual en un relleno, un sombreado, una malla y
//! una paleta, sea cual sea su espacio (ISO 32000-2, 8.6 y 8.7.4.3).
use centollo_pdf::native::{Document, Error, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};

const D65: &str = "/WhitePoint [0.9505 1 1.089]";
const D50: &str = "/WhitePoint [0.9642 1 0.8249]";
const PHOSPHORS: &str =
    "/Gamma [1.8 1.8 1.8] /Matrix [0.4497 0.2446 0.0252 0.3163 0.672 0.1412 0.1845 0.0833 0.9227]";

struct Case {
    name: &'static str,
    space: String,
    // Componentes en las unidades del espacio, y los mismos de 0 a 1.
    color: Vec<f64>,
    scaled: Vec<f64>,
}
// El objeto 5 es el perfil o la función que necesite el espacio.
fn cases() -> Vec<(Case, Vec<u8>)> {
    let case = |name, space: String, color: &[f64], scaled: &[f64]| Case {
        name,
        space,
        color: color.to_vec(),
        scaled: scaled.to_vec(),
    };
    let same = |name, space: String, color: &[f64]| case(name, space, color, color);
    let lab = format!("[/Lab << {D50} /Range [-100 100 -50 150] >>]");
    let all = vec![
        (
            same(
                "CalGray",
                format!("[/CalGray << {D50} /Gamma 2.2 >>]"),
                &[0.6],
            ),
            vec![],
        ),
        (
            same(
                "CalRGB",
                format!("[/CalRGB << {D65} {PHOSPHORS} >>]"),
                &[0.8, 0.4, 0.2],
            ),
            vec![],
        ),
        (
            case("Lab", lab.clone(), &[60., 40., -30.], &[0.6, 0.7, 0.1]),
            vec![],
        ),
        (
            same(
                "Separation",
                "[/Separation /Tinta /DeviceCMYK 5 0 R]".into(),
                &[0.6],
            ),
            tint(1, 4, "{ dup 0.5 mul exch 0 exch 0.2 mul 0 }"),
        ),
        (
            same(
                "Separation Lab",
                format!("[/Separation /Tinta {lab} 5 0 R]"),
                &[0.6],
            ),
            tint(1, 3, "{ 100 mul 40 -30 }"),
        ),
        (
            same(
                "DeviceN",
                "[/DeviceN [/Uno /Dos] /DeviceRGB 5 0 R]".into(),
                &[0.8, 0.2],
            ),
            tint(2, 3, "{ 2 copy add 2 div }"),
        ),
    ];
    #[cfg(feature = "icc")]
    let all = {
        use moxcms::ColorProfile;
        let mut all = all;
        let icc = |n: usize, bytes: &[u8]| stream(&format!("/N {n}"), bytes);
        let gray = ColorProfile::new_gray_with_gamma(1.).encode().unwrap();
        let rgb = ColorProfile::new_adobe_rgb().encode().unwrap();
        let cmyk = include_bytes!("../assets/icc/CGATS001Compat-v2-micro.icc");
        let space = || "[/ICCBased 5 0 R]".to_owned();
        all.push((same("ICC gris", space(), &[0.4]), icc(1, &gray)));
        all.push((same("ICC RGB", space(), &[0.2, 0.8, 0.4]), icc(3, &rgb)));
        all.push((
            same("ICC CMYK", space(), &[0.6, 0.2, 0., 0.2]),
            icc(4, cmyk),
        ));
        all
    };
    all
}
/// Función de tinta con código de calculadora.
fn tint(inputs: usize, outputs: usize, code: &str) -> Vec<u8> {
    let domain = "0 1 ".repeat(inputs);
    let range = "-200 200 ".repeat(outputs);
    stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [{range}]"),
        code.as_bytes(),
    )
}
fn list(values: &[f64]) -> String {
    values.iter().map(|v| format!("{v} ")).collect()
}
fn document(resources: &str, content: &str, support: &[u8], extra: &[Vec<u8>]) -> Document {
    let none = b"null".to_vec();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources << {resources} >> /Contents 4 0 R >>")
            .into_bytes(),
        stream("", content.as_bytes()),
        if support.is_empty() {
            none
        } else {
            support.to_vec()
        },
    ];
    objects.extend_from_slice(extra);
    Document::from_bytes(pdf(&objects)).unwrap()
}
fn pixel(image: &RgbImage) -> [u8; 3] {
    image[(5, 3)].0
}
fn fill(space: &str, color: &[f64], support: &[u8]) -> [u8; 3] {
    let body = format!("/C cs {} scn 0 0 16 8 re f", list(color));
    let doc = document(
        &format!("/ColorSpace << /C {space} >>"),
        &body,
        support,
        &[],
    );
    pixel(&doc.renderer().render(1, 16).unwrap())
}
#[track_caller]
fn near(a: [u8; 3], b: [u8; 3], name: &str) {
    assert!(
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1),
        "{name}: {a:?} {b:?}"
    );
}

#[test]
fn calibrated_colors_match_the_colorimetric_formulas() {
    // Calculados aparte: XYZ, adaptación de Bradford a D65 y curva sRGB.
    for (space, color, expected) in [
        (format!("[/CalGray << {D65} >>]"), vec![0.5], [188; 3]),
        (
            format!("[/CalGray << {D50} /Gamma 2.2 >>]"),
            vec![0.5],
            [128; 3],
        ),
        (
            format!("[/CalRGB << {D65} {PHOSPHORS} >>]"),
            vec![0.8, 0.3, 0.1],
            [219, 100, 39],
        ),
        (
            format!("[/CalRGB << {D65} {PHOSPHORS} >>]"),
            vec![0.2, 0.6, 0.9],
            [53, 169, 233],
        ),
        (format!("[/Lab << {D50} >>]"), vec![50., 0., 0.], [119; 3]),
        (
            format!("[/Lab << {D50} >>]"),
            vec![60., 40., -30.],
            [193, 117, 199],
        ),
        (
            format!("[/Lab << {D50} /BlackPoint [0.05 0.05 0.05] >>]"),
            vec![30., -20., 25.],
            [47, 79, 29],
        ),
    ] {
        near(fill(&space, &color, &[]), expected, &space);
    }
    // Fuera del intervalo se usa el valor válido más cercano.
    let gray = format!("[/CalGray << {D65} >>]");
    assert_eq!(fill(&gray, &[7.], &[]), [255; 3]);
    for bad in [
        "[/CalGray << /Gamma 1 >>]",
        "[/CalGray << /WhitePoint [0.95 0.9 1] >>]",
        "[/CalRGB << /WhitePoint [0.95 1 1] /Gamma [1 0 1] >>]",
    ] {
        let doc = document(&format!("/ColorSpace << /C {bad} >>"), "/C cs", &[], &[]);
        assert!(doc.renderer().render(1, 16).is_err(), "{bad}");
    }
}

#[test]
fn shadings_accept_the_spaces_that_fills_accept() {
    for (case, support) in cases() {
        let expected = fill(&case.space, &case.color, &support);
        let c = list(&case.color);
        let whole = format!("<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [{c}] /C1 [{c}] >>");
        // Una función de n salidas equivale a n funciones de una.
        let parts: String = case
            .color
            .iter()
            .map(|v| format!("<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [{v}] /C1 [{v}] >> "))
            .collect();
        for function in [whole, format!("[{parts}]")] {
            for shape in [
                "/ShadingType 2 /Coords [0 0 16 0]",
                "/ShadingType 3 /Coords [5 4 0 5 4 9]",
            ] {
                let shading = format!(
                    "<< {shape} /ColorSpace {} /Function {function} >>",
                    case.space
                );
                let doc = document(
                    &format!("/Shading << /S {shading} >>"),
                    "/S sh",
                    &support,
                    &[],
                );
                let image = doc.renderer().render(1, 16).unwrap();
                near(pixel(&image), expected, case.name);
            }
        }
        // El fondo de un patrón usa el mismo espacio.
        let pattern = format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /Coords [90 0 99 0] /Background [{c}] /ColorSpace {} /Function << /FunctionType 2 /Domain [0 1] /N 1 /C0 [{c}] /C1 [{c}] >> >> >>",
            case.space
        );
        let doc = document(
            "/Pattern << /P 6 0 R >>",
            "/Pattern cs /P scn 0 0 16 8 re f",
            &support,
            &[pattern.into_bytes()],
        );
        near(
            pixel(&doc.renderer().render(1, 16).unwrap()),
            expected,
            case.name,
        );
    }
}

#[test]
fn shading_interpolates_in_its_own_space() {
    // A mitad de camino entre el negro y el blanco de Lab hay un gris de L 50.
    let shading = format!(
        "<< /ShadingType 2 /Coords [0 0 16 0] /ColorSpace [/Lab << {D50} >>] /Function << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0] /C1 [100 0 0] >> >>"
    );
    let doc = document(&format!("/Shading << /S {shading} >>"), "/S sh", &[], &[]);
    let image = doc.renderer().render(1, 16).unwrap();
    let at = |l: f64| fill(&format!("[/Lab << {D50} >>]"), &[l, 0., 0.], &[]);
    for x in [0, 7, 15] {
        near(image[(x, 3)].0, at((f64::from(x) + 0.5) * 6.25), "Lab");
    }
}

#[test]
fn meshes_with_three_components_convert_their_colors() {
    for (case, support) in cases().into_iter().filter(|(c, _)| c.color.len() == 3) {
        let expected = fill(&case.space, &case.color, &support);
        // Decode lleva las muestras de 0 a 1 a las unidades del espacio.
        let decode: String = case
            .color
            .iter()
            .map(|v| format!("{} {} ", v - 0.4 * v.abs(), v + 0.4 * v.abs()))
            .collect();
        let mut data = vec![];
        for (y, x) in [(0, 0), (0, 65535u16), (65535u16, 0), (65535, 65535)] {
            data.extend(x.to_be_bytes());
            data.extend(y.to_be_bytes());
            data.extend([128, 128, 128]);
        }
        let mesh = stream(
            &format!(
                "/ShadingType 5 /VerticesPerRow 2 /ColorSpace {} /BitsPerCoordinate 16 /BitsPerComponent 8 /Decode [0 16 0 8 {decode}]",
                case.space
            ),
            &data,
        );
        let doc = document("/Shading << /S 6 0 R >>", "/S sh", &support, &[mesh]);
        let found = pixel(&doc.renderer().render(1, 16).unwrap());
        assert!(
            found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3),
            "{}: {found:?} {expected:?}",
            case.name
        );
    }
}

#[test]
fn palettes_convert_any_base_space() {
    for (case, support) in cases() {
        let bytes: Vec<u8> = case
            .scaled
            .iter()
            .map(|v| (v * 255.).round() as u8)
            .collect();
        let hex = |b: &[u8]| b.iter().map(|v| format!("{v:02x}")).collect::<String>();
        let zeros = vec![0; bytes.len()];
        let space = format!(
            "[/Indexed {} 1 <{}{}>]",
            case.space,
            hex(&zeros),
            hex(&bytes)
        );
        let expected = fill(&case.space, &case.color, &support);
        let close = |found: [u8; 3]| {
            // El byte de la paleta redondea cada componente.
            assert!(
                found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
                "{}: {found:?} {expected:?}",
                case.name
            );
        };
        close(fill(&space, &[1.], &support));
        let image = stream(
            &format!("/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 /ColorSpace {space}"),
            &[0x80],
        );
        let doc = document(
            "/XObject << /I 6 0 R >>",
            "16 0 0 8 0 0 cm /I Do",
            &support,
            &[image],
        );
        close(pixel(&doc.renderer().render(1, 16).unwrap()));
    }
    for base in ["[/Pattern /DeviceRGB]", "[/Indexed /DeviceGray 0 <00>]"] {
        let res = format!("/ColorSpace << /C [/Indexed {base} 0 <000000>] >>");
        let doc = document(&res, "/C cs", &[], &[]);
        assert!(
            matches!(doc.renderer().render(1, 16), Err(Error::Pdf(_))),
            "{base}"
        );
    }
}

#[test]
fn uncolored_patterns_take_their_color_from_any_space() {
    for (case, support) in cases() {
        let cell = stream(
            "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /Resources << >>",
            b"0 0 4 4 re f",
        );
        let doc = document(
            &format!(
                "/ColorSpace << /C [/Pattern {}] >> /Pattern << /P 6 0 R >>",
                case.space
            ),
            &format!("/C cs {} /P scn 0 0 16 8 re f", list(&case.color)),
            &support,
            &[cell],
        );
        let expected = fill(&case.space, &case.color, &support);
        near(
            pixel(&doc.renderer().render(1, 16).unwrap()),
            expected,
            case.name,
        );
    }
}

#[test]
fn the_none_ink_leaves_no_marks() {
    let ink = tint(1, 3, "{ pop 0 0 0 }");
    for space in [
        "[/Separation /None /DeviceRGB 5 0 R]",
        "[/DeviceN [/None] /DeviceRGB 5 0 R]",
    ] {
        let shading = format!(
            "<< /ShadingType 2 /Coords [0 0 16 0] /Background [1] /ColorSpace {space} /Function << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 [1] >> >>"
        );
        let cell = "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /Resources << >>";
        let resources = format!(
            "/ColorSpace << /C {space} /D [/Pattern {space}] >> /Shading << /S {shading} >> /Pattern << /P 6 0 R >>"
        );
        for content in [
            "/C cs 1 scn 0 0 16 8 re f",
            "/S sh",
            "/D cs 1 /P scn 0 0 16 8 re f",
        ] {
            let extra = [stream(cell, b"0 0 4 4 re f")];
            let doc = document(&resources, content, &ink, &extra);
            let found = pixel(&doc.renderer().render(1, 16).unwrap());
            assert_eq!(found, [255; 3], "{space} {content}");
        }
    }
}

fn picture(space: &str, more: &str, data: &[u8]) -> Vec<u8> {
    stream(&format!("/Subtype /Image /ColorSpace {space} {more}"), data)
}
fn shown(support: &[u8], extra: &[Vec<u8>]) -> RgbImage {
    let doc = document(
        "/XObject << /I 6 0 R >>",
        "16 0 0 8 0 0 cm /I Do",
        support,
        extra,
    );
    doc.renderer().render(1, 16).unwrap()
}

#[test]
fn image_samples_convert_like_fills() {
    for (case, support) in cases() {
        let expected = fill(&case.space, &case.color, &support);
        let close = |found: [u8; 3], detail: &str| {
            assert!(
                found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
                "{} {detail}: {found:?} {expected:?}",
                case.name
            );
        };
        let bytes: Vec<u8> = case
            .scaled
            .iter()
            .map(|v| (v * 255.).round() as u8)
            .collect();
        let size = "/Width 2 /Height 1";
        let row = [bytes.clone(), bytes.clone()].concat();
        let deep = format!("{size} /BitsPerComponent 8");
        close(
            pixel(&shown(&support, &[picture(&case.space, &deep, &row)])),
            "8 bits",
        );
        // Con 16 bits por componente cuenta el byte alto.
        let wide: Vec<u8> = row.iter().flat_map(|v| [*v, *v]).collect();
        let deep = format!("{size} /BitsPerComponent 16");
        close(
            pixel(&shown(&support, &[picture(&case.space, &deep, &wide)])),
            "16 bits",
        );
        // Decode en las unidades del espacio: el 0 da el color y el 1 otro.
        let decode: String = case.color.iter().map(|v| format!("{v} 0 ")).collect();
        let more = format!("{size} /BitsPerComponent 1 /Decode [{decode}]");
        let zeros = vec![0; (2 * case.color.len()).div_ceil(8)];
        close(
            pixel(&shown(&support, &[picture(&case.space, &more, &zeros)])),
            "Decode",
        );
    }
}

#[test]
fn many_inks_and_reduced_images_keep_their_channels() {
    // La primera tinta, la central y la última hacen de rojo, verde y azul.
    for n in [8, 12, 32] {
        let middle = n / 2;
        let program = format!(
            "{{ {} index {} index 2 index {} 3 roll {} }}",
            n - 1,
            n - middle,
            n + 3,
            "pop ".repeat(n)
        );
        let ink = tint(n, 3, &program);
        let names: String = (0..n).map(|i| format!("/T{i} ")).collect();
        let space = format!("[/DeviceN [{names}] /DeviceRGB 5 0 R]");
        let mut color = vec![0.; n];
        [color[0], color[middle], color[n - 1]] = [0.8, 0.4, 0.2];
        let expected = fill(&space, &color, &ink);
        assert_eq!(expected, [204, 102, 51], "{n}");
        let sample: Vec<u8> = color.iter().map(|v| (v * 255.) as u8).collect();
        // Mayor que la página, para que se reduzca al leer.
        let more = "/Width 64 /Height 32 /BitsPerComponent 8";
        let image = shown(&ink, &[picture(&space, more, &sample.repeat(64 * 32))]);
        near(pixel(&image), expected, "imagen");
    }
    // Una tabla con diez entradas de las que solo varían dos.
    let table = stream(
        &format!(
            "/FunctionType 0 /Domain [{}] /Range [0 1 0 1 0 1] /BitsPerSample 8 /Size [2 {} 2]",
            "0 1 ".repeat(10),
            "1 ".repeat(8)
        ),
        &[0, 0, 0, 255, 0, 0, 0, 0, 255, 255, 0, 255],
    );
    let space = "[/DeviceN [/A /B /C /D /E /F /G /H /I /J] /DeviceRGB 5 0 R]";
    let color = [0.4, 1., 1., 1., 1., 1., 1., 1., 1., 0.2];
    assert_eq!(fill(space, &color, &table), [102, 0, 51]);
}

#[test]
fn color_keys_and_none_inks_leave_the_background() {
    let ink = tint(1, 3, "{ dup 0 }");
    let space = "[/Separation /Tinta /DeviceRGB 5 0 R]";
    let more = "/Width 2 /Height 1 /BitsPerComponent 8";
    let masked = format!("{more} /Mask [10 20]");
    let image = shown(&ink, &[picture(space, &masked, &[15, 255])]);
    assert_eq!(image[(3, 3)].0, [255; 3]);
    assert_eq!(image[(12, 3)].0, [255, 255, 0]);

    let mask = picture("/DeviceGray", more, &[255, 255]);
    let covered = format!("{more} /SMask 7 0 R");
    for space in [
        "[/Separation /None /DeviceRGB 5 0 R]",
        "[/DeviceN [/None] /DeviceRGB 5 0 R]",
        "[/Indexed [/Separation /None /DeviceRGB 5 0 R] 255 5 0 R]",
    ] {
        let image = shown(&ink, &[picture(space, &covered, &[0, 255]), mask.clone()]);
        assert_eq!(pixel(&image), [255; 3], "{space}");
    }
    // Una muestra no puede ser un patrón.
    let doc = document(
        "/XObject << /I 6 0 R >>",
        "16 0 0 8 0 0 cm /I Do",
        &[],
        &[picture("[/Pattern /DeviceRGB]", more, &[0; 6])],
    );
    assert!(doc.renderer().render(1, 16).is_err());
}

#[test]
fn matte_uses_the_space_of_its_image() {
    // Un color ya mezclado al 50 % con el mate vuelve a su valor original.
    let more = "/Width 1 /Height 1 /BitsPerComponent 8";
    let ink = tint(1, 3, "{ dup dup }");
    let half = |c: f64, matte: f64| ((c + matte) / 2. * 255.).round() as u8;
    for (space, matte, data) in [
        (
            "[/Separation /Tinta /DeviceRGB 5 0 R]",
            "1",
            vec![half(0.4, 1.)],
        ),
        ("/DeviceRGB", "1 1 1", vec![half(0.4, 1.); 3]),
    ] {
        let color = picture(space, &format!("{more} /SMask 7 0 R"), &data);
        let mask = picture("/DeviceGray", &format!("{more} /Matte [{matte}]"), &[128]);
        let found = pixel(&shown(&ink, &[color, mask]));
        // El original, 102, sobre el blanco de la página al 50 %.
        assert!(
            found.iter().all(|v| v.abs_diff(178) <= 2),
            "{space} {found:?}"
        );
    }
}
