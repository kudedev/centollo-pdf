//! Lectura de imágenes: máscaras, imágenes en línea y códecs que traen su
//! propio color (ISO 32000-2, 7.4.8, 7.4.9, 8.9.6 y 8.9.7).
use centollo_pdf::native::{Document, Error, RgbImage};
#[allow(dead_code)]
mod support;
use support::{pdf, stream};

// Página de 16 × 8 con el contenido dado y los objetos a partir del 5.
fn page(resources: &str, content: &[u8], extra: &[Vec<u8>]) -> Result<RgbImage, Error> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources << {resources} >> /Contents 4 0 R >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend_from_slice(extra);
    Document::from_bytes(pdf(&objects))?
        .renderer()
        .render(1, 16)
}
fn image(entries: &str, data: &[u8]) -> Vec<u8> {
    stream(&format!("/Subtype /Image {entries}"), data)
}
fn shown(extra: &[Vec<u8>]) -> RgbImage {
    page("/XObject << /I 5 0 R >>", b"16 0 0 8 0 0 cm /I Do", extra).unwrap()
}

#[test]
#[cfg(feature = "ccitt")]
fn fax_preserves_row_padding_and_decode_polarity() {
    // Grupo 3, filas de nueve muestras. Dos negras y siete blancas,
    // luego dos blancas y siete negras. El segundo byte tiene un solo píxel.
    let fax = [0x35, 0xfc, 0x71, 0x80];
    let params = "/Filter /CCITTFaxDecode /DecodeParms << /Columns 9 /Rows 2 /EncodedByteAlign true /EndOfBlock false";
    for black in [false, true] {
        let mut raw = [0x3f, 0x80, 0xc0, 0];
        if black {
            raw = raw.map(|v| !v);
        }
        for decode in ["", "/Decode [1 0]", "/Mask [1 1]"] {
            let entries =
                format!("/Width 9 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray {decode}");
            let filtered = format!("{entries} {params} /BlackIs1 {black} >>");
            let expected = shown(&[image(&entries, &raw)]);
            assert_ne!(expected[(0, 1)], expected[(15, 1)]);
            assert_eq!(shown(&[image(&filtered, &fax)]), expected);
        }
    }
}

#[test]
fn masks_keep_their_own_resolution() {
    // Una imagen de 2 × 1 y máscaras de 3 y de 16 columnas.
    let base = "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let soft = image(
        "/Width 3 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[255, 0, 255],
    );
    let found = shown(&[image(&format!("{base} /SMask 6 0 R"), &[0, 100]), soft]);
    let row = |p: &RgbImage| (0..16).map(|x| p[(x, 3)].0[0]).collect::<Vec<_>>();
    let mut expected = vec![0; 5];
    expected.extend([255; 6]);
    expected.extend([100; 5]);
    assert_eq!(row(&found), expected);

    // Un 1 en la máscara explícita tapa. Decode lo invierte.
    for (decode, first) in [("", 0), ("/Decode [1 0]", 255)] {
        let mask = image(
            &format!("/ImageMask true /Width 16 /Height 1 /BitsPerComponent 1 {decode}"),
            &[0b0101_0101, 0b0101_0101],
        );
        let found = shown(&[image(&format!("{base} /Mask 6 0 R"), &[0, 0]), mask]);
        let expected: Vec<u8> = (0..16)
            .map(|x| if x % 2 == 0 { first } else { 255 - first })
            .collect();
        assert_eq!(row(&found), expected, "{decode}");
    }
}

#[test]
fn color_keys_compare_raw_samples_at_any_depth() {
    for (bits, data, range) in [
        (1, vec![0b0100_0000], "0 0"),
        (2, vec![0b0111_0000], "0 1"),
        (4, vec![0x3c], "2 3"),
        (8, vec![30, 200], "10 30"),
        // El byte alto coincide. Solo el bajo distingue las dos muestras.
        (16, vec![0x40, 0x10, 0x40, 0x20], "0 16400"),
    ] {
        let entries = format!(
            "/Width 2 /Height 1 /BitsPerComponent {bits} /ColorSpace /DeviceGray /Decode [0 0.5] /Mask [{range}]"
        );
        let found = shown(&[image(&entries, &data)]);
        assert_eq!(found[(3, 3)].0, [255; 3], "{bits}");
        assert!(found[(12, 3)].0[0] < 130, "{bits}");
    }
    // Al reducir solo cuentan las muestras visibles, sin mezclar el color oculto.
    let data: Vec<u8> = (0..64 * 32)
        .map(|i| if i % 2 == 0 { 0 } else { 200 })
        .collect();
    let entries = "/Width 64 /Height 32 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0 0]";
    let found = shown(&[image(entries, &data)]);
    // Media cobertura de 200 sobre el blanco.
    assert!(found[(5, 3)].0[0].abs_diff(228) <= 1, "{:?}", found[(5, 3)]);
}

#[test]
fn inline_images_take_palettes_named_spaces_and_lengths() {
    let resources =
        "/ColorSpace << /C [/Indexed /DeviceRGB 1 <0000FFFF0000>] /DeviceGray /DeviceRGB >>";
    let paint = |image: &[u8]| {
        let content = [b"q 16 0 0 8 0 0 cm ", image, b" Q 0 g 0 0 1 1 re f"].concat();
        page(resources, &content, &[]).unwrap()
    };
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    for text in [
        &b"BI /W 2 /H 1 /BPC 1 /CS [/I /RGB 1 <FF00000000FF>] ID \x40 EI"[..],
        b"BI /W 2 /H 1 /BPC 1 /CS [/Indexed /DeviceRGB 1 (\\377\\000\\000\\000\\000\\377)] /L 1 ID \x40 EI",
        b"BI /W 2 /H 1 /BPC 1 /CS /C ID \x80 EI",
        b"BI /Width 2 /Height 1 /BitsPerComponent 1 /ColorSpace /C /D [1 0] /F /AHx ID 40> EI",
    ] {
        let found = paint(text);
        assert_eq!((found[(3, 3)].0, found[(12, 3)].0), (red, blue), "{}", text.escape_ascii());
        // Lo que sigue a la imagen se interpreta como contenido.
        assert_eq!(found[(0, 7)].0, [0; 3]);
    }
    // Un nombre de dispositivo nunca se busca en los recursos.
    let gray = paint(b"BI /W 2 /H 1 /BPC 8 /CS /G ID \x20\x80 EI");
    assert_eq!(gray[(3, 3)].0, [32; 3]);
    // Con filtro, «EI» entre blancos puede formar parte de los datos.
    for length in ["", "/L 9 "] {
        let text = [
            b"BI /W 2 /H 4 /BPC 8 /CS /G /F /RL ",
            length.as_bytes(),
            b"ID \x07\x00 EI \x01\x02\x03 EI",
        ]
        .concat();
        let found = paint(&text);
        assert_eq!(found[(3, 1)].0, [0; 3], "{length}");
        assert_eq!(found[(12, 5)].0, [1; 3], "{length}");
    }
}

#[test]
#[cfg(feature = "jpeg")]
fn jpeg_color_transform_applies_without_the_adobe_marker() {
    let jpeg = include_bytes!("data/rgb.jpg");
    let size = u16::from_be_bytes;
    let at = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    let (h, w) = (
        size([jpeg[at + 5], jpeg[at + 6]]),
        size([jpeg[at + 7], jpeg[at + 8]]),
    );
    let draw = |parameters: &str, data: &[u8]| {
        let entries = format!(
            "/Width {w} /Height {h} /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode {parameters}"
        );
        shown(&[image(&entries, data)])
    };
    let usual = draw("", jpeg);
    assert_eq!(usual, draw("/DecodeParms << /ColorTransform 1 >>", jpeg));
    let raw = draw("/DecodeParms << /ColorTransform 0 >>", jpeg);
    assert_ne!(usual, raw);
    // Las muestras sin transformar son la luminancia y las dos diferencias.
    let ([r, g, b], [y, cb, cr]) = (usual[(8, 4)].0.map(f64::from), raw[(8, 4)].0.map(f64::from));
    assert!((0.299 * r + 0.587 * g + 0.114 * b - y).abs() < 4.);
    assert!(((b - y) * 0.564 + 128. - cb).abs() < 4. && ((r - y) * 0.713 + 128. - cr).abs() < 4.);
    // La marca de Adobe tiene prioridad sobre el diccionario.
    let marker = b"\xff\xee\x00\x0eAdobe\x00\x64\x00\x00\x00\x00\x01";
    let marked = [&jpeg[..2], marker, &jpeg[2..]].concat();
    assert_eq!(usual, draw("/DecodeParms << /ColorTransform 0 >>", &marked));
}

#[test]
#[cfg(feature = "jpeg2000")]
fn jpeg2000_separate_opacity_matches_interleaved_pixels() {
    use centollo_jpeg2000::{DecoderContext, Image};
    let image = Image::new(include_bytes!("data/rgba.jp2"), &Default::default()).unwrap();
    let mut context = DecoderContext::default();
    let decoded = image.decode(&mut context).unwrap();
    let pixels = decoded.data_u8().unwrap();
    let rgb = decoded.data_u8_without_last().unwrap();
    let alpha = decoded.last_u8().unwrap();
    assert_eq!((rgb.len(), alpha.len()), (8 * 4 * 3, 8 * 4));
    for (i, rgba) in pixels.chunks_exact(4).enumerate() {
        assert_eq!(&rgb[3 * i..3 * i + 3], &rgba[..3]);
        assert_eq!(alpha[i], rgba[3]);
    }
}

#[test]
#[cfg(feature = "jpeg2000")]
fn jpeg2000_supplies_color_depth_and_opacity() {
    // 8 × 4 de color [200 100 50], opaco a la izquierda y al 40 % a la derecha.
    let data = include_bytes!("data/rgba.jp2");
    let draw = |entries: &str| {
        let found = shown(&[image(
            &format!("/Width 8 /Height 4 /Filter /JPXDecode {entries}"),
            data,
        )]);
        [found[(3, 3)].0, found[(12, 3)].0]
    };
    let near = |a: [[u8; 3]; 2], b: [[u8; 3]; 2]| {
        let ok = a
            .iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(x, y)| x.abs_diff(*y) <= 1);
        assert!(ok, "{a:?} {b:?}");
    };
    let color = [200, 100, 50];
    // Sin ColorSpace ni profundidad. La opacidad se ignora salvo petición.
    near(draw(""), [color; 2]);
    near(
        draw("/BitsPerComponent 8 /ColorSpace /DeviceRGB"),
        [color; 2],
    );
    // Decode no cuenta si falta ColorSpace.
    near(draw("/Decode [1 0 1 0 1 0]"), [color; 2]);
    near(
        draw("/ColorSpace /DeviceRGB /Decode [1 0 1 0 1 0]"),
        [[55, 155, 205]; 2],
    );
    near(draw("/SMaskInData 1"), [color, [233, 193, 173]]);
    // Con 2 el color ya está multiplicado: 200/0,4 satura y 100/0,4 da 250.
    near(draw("/SMaskInData 2"), [color, [255, 253, 203]]);
    // Cuatro componentes de color según el documento, sin opacidad.
    let four = page(
        "/XObject << /I 5 0 R >>",
        b"16 0 0 8 0 0 cm /I Do",
        &[image(
            "/Width 8 /Height 4 /Filter /JPXDecode /ColorSpace /DeviceCMYK",
            data,
        )],
    );
    assert!(four.unwrap()[(3, 3)].0.iter().all(|v| *v < 60));
}

// ISO 32000-2, 8.9.7: si están las dos formas de una clave, vale la abreviada.
#[test]
fn abbreviated_inline_keys_prevail_over_the_full_ones() {
    let paint = |keys: &str| {
        let content = format!("q 16 0 0 8 0 0 cm BI {keys} ID \x20\x60 EI Q");
        page("", content.as_bytes(), &[]).unwrap()
    };
    let expected = paint("/W 2 /H 1 /BPC 8 /CS /G");
    assert_eq!(expected[(3, 3)].0, [32; 3]);
    for keys in [
        "/W 2 /H 1 /BPC 8 /CS /G /Width 1 /Height 2 /ColorSpace /DeviceRGB",
        "/Width 1 /Height 2 /BitsPerComponent 4 /W 2 /H 1 /BPC 8 /CS /G",
    ] {
        assert_eq!(paint(keys), expected, "{keys}");
    }
}

/// Página cuadrada de `side` píxeles, a un píxel por unidad.
fn placed(side: usize, content: &str, extra: &[Vec<u8>]) -> RgbImage {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 {side} {side}] >>")
            .into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /I 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", content.as_bytes()),
    ];
    objects.extend_from_slice(extra);
    let document = Document::from_bytes(pdf(&objects)).unwrap();
    document.renderer().render(1, side as u32).unwrap()
}
fn noise(n: usize) -> Vec<u8> {
    let mut state = 7u32;
    let next = |_| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    (0..n).map(next).collect()
}

// ISO 32000-2, 10.7.4: la posición de la imagen no se redondea a la cuadrícula y
// solo se pintan los píxeles cuyo centro cae dentro. Al reducirla, cada muestra
// cuenta en el píxel que contiene su centro, y las del borde en el más cercano.
#[test]
fn reduced_images_follow_their_exact_place_in_every_direction() {
    const SIDE: usize = 80;
    let [w, h] = [97, 71];
    let data = noise(w * h);
    let gray = "/Width 97 /Height 71 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let bit = "/Width 97 /Height 71 /BitsPerComponent 1 /ColorSpace /DeviceGray";
    let packed: Vec<u8> = data
        .chunks(w)
        .flat_map(|row| {
            row.chunks(8)
                .map(|p| (0..8).fold(0, |v, k| v << 1 | p.get(k).map_or(0, |v| v >> 7)))
        })
        .collect();
    let table: String = (0..=255)
        .map(|v| format!("{v:02x}{0:02x}{0:02x}", 255 - v))
        .collect();
    let palette = format!(
        "/Width 97 /Height 71 /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceRGB 255 <{table}>]"
    );
    let black = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 6 0 R";
    // Objetos, y lo que vale en ellos cada muestra en el canal rojo.
    type Sample<'a> = &'a dyn Fn(u8) -> u8;
    let kinds: [(&str, Vec<Vec<u8>>, Sample); 5] = [
        ("gris", vec![image(gray, &data)], &|v| v),
        (
            "invertida",
            vec![image(&format!("{gray} /Decode [1 0]"), &data)],
            &|v| 255 - v,
        ),
        ("un bit", vec![image(bit, &packed)], &|v| v / 128 * 255),
        ("paleta", vec![image(&palette, &data)], &|v| v),
        // Tinta negra con la opacidad de cada muestra sobre papel blanco.
        (
            "máscara",
            vec![image(black, &[0]), image(gray, &data)],
            &|v| 255 - v,
        ),
    ];
    for [width, height] in [[31.37, 23.41], [57.3, 40.18], [60.2, 11.9]] {
        for turn in 0..8 {
            let [a, d] = [1, 2].map(|bit| if turn & bit == 0 { 1. } else { -1. });
            // Lo que ocupa en la página, y su esquina de menores coordenadas.
            let turned = turn & 4 != 0;
            let [across, down] = if turned {
                [height, width]
            } else {
                [width, height]
            };
            let start = |sign: f64, corner: f64, size: f64| {
                if sign < 0. { corner + size } else { corner }
            };
            let (m, signs) = match turned {
                false => ([a * width, 0., 0., d * height], [a, d]),
                true => ([0., a * width, d * height, 0.], [d, a]),
            };
            let [x, y] = [start(signs[0], 9.33, across), start(signs[1], 7.81, down)];
            let content = format!("{} {} {} {} {x} {y} cm /I Do", m[0], m[1], m[2], m[3]);
            let top = SIDE as f64 - 7.81 - down;
            let bounds = |low: f64, size: f64| [low, low + size].map(|v| (v - 0.5).ceil() as usize);
            let ([left, right], [first, last]) = (bounds(9.33, across), bounds(top, down));
            for (name, extra, value) in &kinds {
                let mut sums = vec![[0u32; 2]; SIDE * SIDE];
                for (i, &v) in data.iter().enumerate() {
                    let u = ((i % w) as f64 + 0.5) / w as f64;
                    let v1 = 1. - ((i / w) as f64 + 0.5) / h as f64;
                    let px = m[0] * u + m[2] * v1 + x;
                    let py = SIDE as f64 - (m[1] * u + m[3] * v1 + y);
                    let px = (px as usize).clamp(left, right - 1);
                    let py = (py as usize).clamp(first, last - 1);
                    let cell = &mut sums[py * SIDE + px];
                    *cell = [cell[0] + u32::from(value(v)), cell[1] + 1];
                }
                let found = placed(SIDE, &content, extra);
                for (i, [sum, count]) in sums.into_iter().enumerate() {
                    let at = (i % SIDE, i / SIDE);
                    let expected = (sum + count / 2).checked_div(count).unwrap_or(255);
                    let red = u32::from(found[(at.0 as u32, at.1 as u32)].0[0]);
                    let margin = u32::from(*name != "gris");
                    assert!(
                        red.abs_diff(expected) <= margin,
                        "{name} {content} {at:?}: {red} y no {expected}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_repeated_image_does_not_depend_on_what_was_drawn_before() {
    const SIDE: usize = 400;
    // Una se guarda desde el principio y otra solo cuando se repite.
    for [w, h] in [[150, 90], [610, 500]] {
        let entries = format!("/Width {w} /Height {h} /BitsPerComponent 8 /ColorSpace /DeviceGray");
        let extra = [image(&entries, &noise(w * h))];
        let places = [[3.2, 5.7], [140.45, 5.7], [3.2, 120.9], [201.71, 260.13]];
        let draw = |[x, y]: [f64; 2]| format!("q 101.3 0 0 83.9 {x} {y} cm /I Do Q\n");
        let all = placed(SIDE, &places.map(draw).concat(), &extra);
        for place in places {
            let alone = placed(SIDE, &draw(place), &extra);
            let [left, bottom] = place.map(|v| v as u32);
            for y in SIDE as u32 - bottom - 85..SIDE as u32 - bottom {
                for x in left..left + 103 {
                    assert_eq!(all[(x, y)], alone[(x, y)], "{w} {place:?} {x} {y}");
                }
            }
        }
    }
}
