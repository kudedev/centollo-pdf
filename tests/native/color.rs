//! Color: perfiles ICC, sobreimpresión, funciones de transferencia, tintas planas y planchas.
use super::*;
fn icc_document(profile: &[u8], channels: usize, samples: &[u8]) -> Document {
    resources(
        "/XObject<</I 5 0 R>>",
        b"16 0 0 8 0 0 cm /I Do",
        &[
            stream(
                "/Type/XObject/Subtype/Image/Width 2/Height 1/BitsPerComponent 8/ColorSpace[/ICCBased 6 0 R]",
                samples,
            ),
            stream(&format!("/N {channels}"), profile),
        ],
    )
}

#[test]
#[cfg(feature = "icc")]
fn embedded_rgb_gray_and_cmyk_profiles_convert_to_srgb() {
    use moxcms::ColorProfile;
    let profile = ColorProfile::new_srgb().encode().unwrap();
    let mut r = icc_document(&profile, 3, &[255, 0, 0, 0, 255, 0]).renderer();
    let page = r.render(1, 16).unwrap();
    for (a, b) in [((0, 0), [255, 0, 0]), ((13, 2), [0, 255, 0])] {
        for (p, q) in page[a].0.into_iter().zip(b) {
            assert!(p.abs_diff(q) <= 2)
        }
    }
    assert_eq!(
        r.render_region(1, 1., [8, 0, 4, 5]).unwrap()[(1, 1)],
        page[(9, 1)]
    );
    assert!(matches!(
        icc_document(&profile, 1, &[0, 255])
            .renderer()
            .render(1, 16),
        Err(Error::Pdf(_))
    ));
    let gray = ColorProfile::new_gray_with_gamma(1.).encode().unwrap();
    let out = icc_document(&gray, 1, &[0, 128])
        .renderer()
        .render(1, 16)
        .unwrap();
    assert!(out[(0, 1)].0[0] < 3);
    for c in out[(9, 1)].0 {
        assert!((180..=195).contains(&c), "{c}")
    }
    let cmyk = include_bytes!("../../assets/icc/CGATS001Compat-v2-micro.icc");
    let out = icc_document(cmyk, 4, &[0, 0, 0, 0, 0, 0, 0, 255])
        .renderer()
        .render(1, 16)
        .unwrap();
    assert!(out[(0, 1)].0.iter().all(|&v| v > 220));
    assert!(out[(9, 1)].0.iter().all(|&v| v < 95));
}
#[test]
#[cfg(not(feature = "icc"))]
fn icc_requires_feature() {
    assert!(matches!(
        icc_document(&[], 3, &[0; 6]).renderer().render(1, 16),
        Err(Error::Unsupported("ICC"))
    ));
}

/// Sin la opción no se lee ningún perfil: el error es siempre el mismo, también
/// si el espacio está mal escrito y con `icc` daría otro.
#[test]
#[cfg(not(feature = "icc"))]
fn without_icc_every_profile_space_gives_the_same_error() {
    for space in [
        "[/ICCBased 5 0 R]",
        "[/ICCBased 7]",
        "[/ICCBased 5 0 R /De-mas]",
        "[/Separation /Ink [/ICCBased 5 0 R] 6 0 R]",
        "[/Indexed [/ICCBased 5 0 R] 0 <00>]",
    ] {
        let doc = resources(
            &format!("/ColorSpace << /C {space} >>"),
            b"/C cs 0 0 16 8 re f",
            &[
                stream("/N 1", b"no es un perfil"),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_vec(),
            ],
        );
        let result = doc.renderer().render(1, 16);
        assert!(
            matches!(result, Err(Error::Unsupported("ICC"))),
            "{space}: {:?}",
            result.err()
        );
    }
}

/// Sin la opción, CMYK se convierte restando: cada camino redondea donde lo ha
/// hecho siempre.
#[test]
#[cfg(not(feature = "icc"))]
fn without_icc_cmyk_is_a_plain_subtraction() {
    let ink = [25u8, 51, 230, 26];
    let image = |space: &str, data: &[u8]| {
        let head = "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace";
        stream(&format!("{head} {space}"), data)
    };
    let shading = b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 16 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.2 0.9 0.1] /C1 [0.1 0.2 0.9 0.1] /N 1 >> >>";
    let draw = |body: &str| {
        let doc = resources(
            "/XObject << /I 5 0 R /P 6 0 R >> /Shading << /S 7 0 R >> /ColorSpace << /T [/Separation /Ink /DeviceCMYK 8 0 R] >>",
            body.as_bytes(),
            &[
                image("/DeviceCMYK", &ink),
                image("[/Indexed /DeviceCMYK 0 <1933E61A>]", &[0]),
                shading.to_vec(),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.2 0.9 0.1] /N 1 >>"
                    .to_vec(),
            ],
        );
        doc.renderer().render(1, 16).unwrap()[(8, 4)].0
    };
    let whole = "0 0 16 8 re f";
    assert_eq!(draw("16 0 0 8 0 0 cm /I Do"), [204, 178, 0]);
    assert_eq!(draw("16 0 0 8 0 0 cm /P Do"), [204, 178, 0]);
    assert_eq!(draw("/S sh"), [204, 179, 0]);
    assert_eq!(draw(&format!("/T cs 1 scn {whole}")), [204, 179, 0]);
    assert_eq!(draw(&format!("0.1 0.2 0.9 0.1 k {whole}")), [204, 179, 0]);
    // Negro: todas las tintas, solo la negra y el color inicial de DeviceCMYK.
    for black in ["1 1 1 1 k", "0 0 0 1 k", "/DeviceCMYK cs"] {
        assert_eq!(draw(&format!("{black} {whole}")), [0; 3], "{black}");
    }
}

/// Sin la opción, el color de unas tintas no depende solo de sus bytes: un
/// degradado grande no puede dar por igual un tramo que no lo es.
#[test]
#[cfg(not(feature = "icc"))]
fn without_icc_every_pixel_of_a_cmyk_gradient_is_evaluated() {
    let doc = resources(
        "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 16 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.3 0.61 0 0.17] /N 1 >> >> >>",
        b"/S sh",
        &[],
    );
    let width = 1024;
    let page = doc.renderer().render(1, width).unwrap();
    for x in 0..width {
        let t = (f64::from(x) + 0.5) / f64::from(width);
        let expected = [0.3, 0.61, 0.].map(|v| ((1. - (v * t + 0.17 * t)) * 255.).round() as u8);
        assert_eq!(page[(x, 200)].0, expected, "columna {x}");
    }
}

/// Una imagen reducida promedia sus muestras y después las convierte: el atajo
/// de las celdas pequeñas es solo para las que no tienen perfil.
#[test]
#[cfg(feature = "icc")]
fn a_reduced_icc_image_is_converted_after_averaging() {
    let gray = moxcms::ColorProfile::new_gray_with_gamma(1.)
        .encode()
        .unwrap();
    let draw = |[w, h]: [usize; 2], samples: &[u8]| {
        let head =
            "/Type /XObject /Subtype /Image /BitsPerComponent 8 /ColorSpace [/ICCBased 6 0 R]";
        let image = stream(&format!("{head} /Width {w} /Height {h}"), samples);
        resources(
            "/XObject << /I 5 0 R >>",
            b"16 0 0 8 0 0 cm /I Do",
            &[image, stream("/N 1", &gray)],
        )
        .renderer()
        .render(1, 16)
        .unwrap()[(5, 3)]
    };
    let expected = draw([16, 8], &[128; 128]);
    assert!(expected.0[0] > 180);
    assert_eq!(draw([32, 8], &[100, 156].repeat(128)), expected);
    assert_eq!(draw([32, 16], &[100, 156].repeat(256)), expected);
}

/// `cs` deja el color inicial, y un cambio de intención posterior parte de él y
/// no de los componentes que se eligieron antes.
#[test]
#[cfg(feature = "icc")]
fn choosing_a_space_forgets_the_previous_components() {
    let gray = moxcms::ColorProfile::new_gray_with_gamma(1.)
        .encode()
        .unwrap();
    for body in [
        "/A cs 1 sc /A cs /Perceptual ri 0 0 16 8 re f",
        "/A CS 1 SC /A CS /Perceptual ri 8 w 0 4 m 16 4 l S",
    ] {
        let doc = resources(
            "/ColorSpace << /A [/ICCBased 5 0 R] >>",
            body.as_bytes(),
            &[stream("/N 1", &gray)],
        );
        assert_eq!(
            doc.renderer().render(1, 16).unwrap()[(8, 4)].0,
            [0; 3],
            "{body}"
        );
    }
}

/// Sin `ColorSpace`, cuenta el perfil que trae la propia imagen.
#[test]
#[cfg(all(feature = "icc", feature = "jpeg2000"))]
fn the_profile_inside_a_jpeg2000_image_is_used() {
    let plain = include_bytes!("../data/rgb.jp2");
    let profile = moxcms::ColorProfile::new_adobe_rgb().encode().unwrap();
    // La caja `colr` es la última de `jp2h`: del byte 62 al 77.
    let mut color = (11 + profile.len() as u32).to_be_bytes().to_vec();
    color.extend(b"colr\x02\0\0");
    color.extend(&profile);
    let header = (30 + color.len() as u32).to_be_bytes();
    let own = [&plain[..32], &header, &plain[36..62], &color, &plain[77..]].concat();
    let draw = |space: &str, data: &[u8]| {
        let head = "/Type /XObject /Subtype /Image /Width 4 /Height 3 /Filter /JPXDecode";
        resources(
            "/XObject << /I 5 0 R >>",
            b"16 0 0 8 0 0 cm /I Do",
            &[
                stream(&format!("{head} {space}"), data),
                stream("/N 3", &profile),
            ],
        )
        .renderer()
        .render(1, 16)
        .unwrap()[(8, 4)]
    };
    let expected = draw("/ColorSpace [/ICCBased 6 0 R]", plain);
    assert_ne!(draw("", plain), expected);
    assert_eq!(draw("", &own), expected);
    assert_eq!(draw("/ColorSpace /DeviceRGB", &own), draw("", plain));
}

#[test]
fn overprint_of_process_black_respects_mode_and_save_restore() {
    let states = "/ExtGState << /Ink << /OP true /OPM 1 >> /Outline << /OP true /op false >> >>";
    let doc = resources(
        states,
        b"0 1 0 rg q /Ink gs 0 0 0 1 k 0 0 8 8 re f Q 8 0 8 8 re f",
        &[],
    );
    let mut r = doc.renderer();
    let page = r.render(1, 16).unwrap();
    assert_eq!(page[(4, 4)].0, [0; 3]);
    assert_eq!(page[(12, 4)].0, [0, 255, 0]);
    let doc = resources(states, b"/Outline gs 1 0 0 rg 0 0 0 1 K 0 0 16 8 re B", &[]);
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(6, 4)].0, [255, 0, 0]);
    let r=resources(states,b"1 0 0 rg 0 0 16 8 re f q /Ink gs 0 0 0 0.5 k 0 0 8 8 re f 0 0 0 0 K 2 w 12 0 m 12 8 l S Q",&[]);
    let im = r.renderer().render(1, 16).unwrap();
    assert!((126..=129).contains(&im[(4, 4)].0[0]));
    assert_eq!(im[(4, 4)].0[1..], [0, 0]);
    assert_eq!(im[(12, 4)].0, [255, 0, 0]);
    // Lo que no se puede simular se pinta como si no hubiera sobreimpresión
    // (ISO 32000-2, 8.6.7), sin perder la página.
    for (state, op) in [
        ("/Ink gs", "0.2 0 0 0.9 k 0 0 8 8 re f"),
        ("/Ink gs", "0 0 0 1 k 0 0 1 rg 0 0 8 8 re f"),
        ("/Outline gs", "1 0 0 0 K 0 0 8 8 re S"),
        ("/Ink gs /Dark gs", "0 0 0 0.5 k 0 0 8 8 re f"),
        ("/Ink gs", "0 0 0 0.5 k /S sh 8 0 0 8 0 0 cm /I Do"),
    ] {
        let draw = |state: &str| {
            let body = format!("0 1 0 rg 0 0 16 8 re f /Darken gs {state} {op}");
            let states = states.replace("/Ink", "/Darken << >> /Dark << /BM /Darken >> /Ink");
            let res = format!("{states} /XObject << /I 5 0 R >> /Shading << /S 6 0 R >>");
            resources(
                &res,
                body.as_bytes(),
                &[
                    stream("/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8", &[200, 100, 50]),
                    b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [8 0 16 0] /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >>".to_vec(),
                ],
            )
            .renderer()
            .render(1, 16)
            .unwrap()
        };
        let plain = state
            .replace("/Ink", "/Darken")
            .replace("/Outline", "/Darken");
        assert_eq!(draw(state), draw(&plain), "{state} {op}");
    }
}

#[test]
fn transfer_functions_change_opaque_marks_once() {
    let invert = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let zero = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1 >>";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 16 8]";
    let paint = b"1 0 0 rg 0 0 8 8 re f";
    let draw = |state: &str, body: &[u8]| {
        let res = format!(
            "/ExtGState << /G << {state} >> /Half << /ca 0.5 >> /Off << /TR2 /Default >> >> /XObject << /I 5 0 R /F 6 0 R /T 7 0 R >>"
        );
        let image = "/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8";
        resources(
            &res,
            body,
            &[
                stream(image, &[255, 0, 0]),
                stream(form, paint),
                stream(
                    &format!("{form} /Group << /S /Transparency /I true >>"),
                    paint,
                ),
            ],
        )
        .renderer()
        .render(1, 16)
        .unwrap()[(3, 3)]
            .0
    };
    let whole = format!("/TR {invert}");
    for body in [
        b"/G gs 1 0 0 rg 0 0 8 8 re f".as_slice(),
        b"/G gs 1 0 0 RG 8 w 0 4 m 8 4 l S",
        b"/G gs q 8 0 0 8 0 0 cm /I Do Q",
        b"/G gs /F Do",
        b"/G gs /T Do",
    ] {
        assert_eq!(draw(&whole, body), [0, 255, 255]);
    }
    let red = b"/G gs 1 0 0 rg 0 0 8 8 re f";
    // Una función por canal. La cuarta es para dispositivos grises.
    let split = format!("/TR [{invert} /Identity {invert} {zero}]");
    assert_eq!(draw(&split, red), [0, 0, 255]);
    assert_eq!(
        draw(&format!("/TR {zero} /TR2 {invert}"), red),
        [0, 255, 255]
    );
    // Un objeto translúcido usa la transferencia predeterminada.
    let half = draw(&whole, b"/G gs /Half gs 1 0 0 rg 0 0 8 8 re f");
    assert_eq!(half[0], 255);
    assert!(half[1].abs_diff(128) <= 1);
    assert_eq!(
        draw(&whole, b"/G gs /Off gs 1 0 0 rg 0 0 8 8 re f"),
        [255, 0, 0]
    );
}

#[test]
#[cfg(feature = "icc")]
fn vector_print_colors_match_icc_samples_and_keep_overprint_local() {
    let cmyk = include_bytes!("../../assets/icc/CGATS001Compat-v2-micro.icc");
    let samples = icc_document(cmyk, 4, &[255, 0, 0, 0, 0, 0, 0, 255])
        .renderer()
        .render(1, 16)
        .unwrap();
    let doc = resources(
        "/ColorSpace << /Print [/ICCBased 5 0 R] >> /ExtGState << /Ink << /OP true /OPM 1 >> >>",
        b"1 0 0 0 k 0 0 4 8 re f /Print cs 1 0 0 0 scn 4 0 4 8 re f 0 0 0 1 k q /Ink gs 8 0 4 8 re f Q 12 0 4 8 re f",
        &[stream("/N 4", cmyk)],
    );
    let out = doc.renderer().render(1, 16).unwrap();
    assert_eq!(out[(2, 4)], samples[(2, 4)]);
    assert_eq!(out[(6, 4)], samples[(2, 4)]);
    assert_eq!(out[(10, 4)].0, [0; 3]);
    assert_eq!(out[(14, 4)], samples[(14, 4)]);
}

#[test]
#[cfg(feature = "icc")]
fn cmyk_vectors_images_palettes_and_decode_agree() {
    let cmyk = include_bytes!("../../assets/icc/CGATS001Compat-v2-micro.icc");
    let ink = [255, 0, 0, 0, 0, 0, 0, 255];
    let expected = icc_document(cmyk, 4, &ink)
        .renderer()
        .render(1, 16)
        .unwrap();
    let raw = "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK";
    let cmyk_space = resources(
        "/ColorSpace << /Ink /DeviceCMYK >>",
        b"/DeviceCMYK cs 1 0 0 0 sc 0 0 8 8 re f /Ink cs 8 0 8 8 re f",
        &[],
    );
    for doc in [
        cmyk_space,
        sample_image(raw, &ink),
        sample_image(
            &format!("{raw} /Decode [1 0 1 0 1 0 1 0]"),
            &ink.map(|v| 255 - v),
        ),
        sample_image(
            "/Width 2 /Height 1 /BitsPerComponent 1 /ColorSpace [/Indexed /DeviceCMYK 1 <FF000000000000FF>]",
            &[0x40],
        ),
    ] {
        let im = doc.renderer().render(1, 16).unwrap();
        for x in [2, 14] {
            assert_eq!(im[(x, 4)], expected[(x, 4)]);
        }
    }
    let im = sample_image(&format!("{raw} /Mask [255 255 0 0 0 0 0 0]"), &ink)
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(im[(2, 4)].0, [255; 3]);
    assert_eq!(im[(14, 4)], expected[(14, 4)]);
}

#[test]
#[cfg(feature = "icc")]
fn indexed_spaces_share_the_icc_profile_but_keep_their_own_palette() {
    let profile = moxcms::ColorProfile::new_gray_with_gamma(1.)
        .encode()
        .unwrap();
    let res = "/ColorSpace << /A [/Indexed [/ICCBased 5 0 R] 1 <8000>]
                            /B [/Indexed [/ICCBased 5 0 R] 1 <0080>] >>";
    let body = b"/A cs 0 sc 0 0 8 8 re f /B cs 0 sc 8 0 8 8 re f";
    let mut r = resources(res, body, &[stream("/N 1", &profile)]).renderer();
    let im = r.render(1, 16).unwrap();
    assert!((180..=195).contains(&im[(3, 3)].0[0]));
    assert_eq!(im[(12, 3)].0, [0; 3]);
    assert_eq!(r.stats().bytes_decoded, (body.len() + profile.len()) as u64);
}

#[test]
#[cfg(feature = "icc")]
fn vector_icc_reuses_a_profile_and_validates_components() {
    let profile = moxcms::ColorProfile::new_gray_with_gamma(1.)
        .encode()
        .unwrap();
    let res = "/ColorSpace << /A [/ICCBased 5 0 R] /B [/ICCBased 5 0 R] >>";
    let body = b"/A cs 0.5 scn 0 0 8 8 re f /B CS 0.5 SC 4 w 12 0 m 12 8 l S";
    let mut r = resources(res, body, &[stream("/N 1", &profile)]).renderer();
    let im = r.render(1, 16).unwrap();
    assert_eq!(im[(3, 3)], im[(12, 3)]);
    assert!((180..=195).contains(&im[(3, 3)].0[0]));
    assert_eq!(r.stats().bytes_decoded, (body.len() + profile.len()) as u64);
    for operands in [b"/A cs 1 0 0 sc".as_slice(), b"/B CS 0 1 0 0 0 SCN"] {
        let doc = resources(res, operands, &[stream("/N 1", &profile)]);
        assert!(matches!(doc.renderer().render(1, 16), Err(Error::Pdf(_))));
    }
}

#[test]
#[cfg(feature = "icc")]
fn cmyk_tints_shading_and_initial_overprint_use_the_print_profile() {
    let doc = resources(
        "/ColorSpace << /Spot [/Separation /Cyan /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] /Alias /DeviceCMYK >>
         /ExtGState << /Ink << /OP true /OPM 1 >> >>
         /Shading << /Cyan << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 16 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>",
        b"/Cyan sh /Spot cs 1 scn 4 0 4 8 re f 1 0 0 0 k 8 0 4 8 re f q /Ink gs /Alias cs 12 0 4 8 re f Q",
        &[],
    );
    let im = doc.renderer().render(1, 16).unwrap();
    assert_eq!(im[(2, 4)], im[(10, 4)]);
    assert_eq!(im[(6, 4)], im[(10, 4)]);
    assert_ne!(im[(2, 4)].0, [0, 255, 255]);
    assert_eq!(im[(14, 4)].0, [0; 3]);
}

#[test]
#[cfg(feature = "icc")]
fn bounded_icc_values_are_clamped_before_color_conversion() {
    let profile = moxcms::ColorProfile::new_gray_with_gamma(1.)
        .encode()
        .unwrap();
    let data = "/ColorSpace << /A [/ICCBased 5 0 R] >>";
    let im = resources(
        data,
        b"/A cs 0 sc 0 0 8 8 re f 1 sc 8 0 8 8 re f",
        &[stream("/N 1 /Range [0.25 0.75]", &profile)],
    )
    .renderer()
    .render(1, 16)
    .unwrap();
    let expected = resources(
        data,
        b"/A cs 0.25 sc 0 0 8 8 re f 0.75 sc 8 0 8 8 re f",
        &[stream("/N 1", &profile)],
    )
    .renderer()
    .render(1, 16)
    .unwrap();
    assert!(im == expected);
    let extended = resources(
        data,
        b"/A cs -1 sc 0 0 8 8 re f 1.5 sc 8 0 8 8 re f",
        &[stream("/N 1 /Range [-1 2]", &profile)],
    )
    .renderer()
    .render(1, 16)
    .unwrap();
    let unit = resources(
        data,
        b"/A cs 0 sc 0 0 8 8 re f 1 sc 8 0 8 8 re f",
        &[stream("/N 1", &profile)],
    )
    .renderer()
    .render(1, 16)
    .unwrap();
    assert_eq!(extended, unit);
    assert!(
        resources(data, b"/A cs", &[stream("/N 1 /Range [0.9 0.2]", &profile)])
            .renderer()
            .render(1, 16)
            .is_err()
    );
}

#[test]
fn process_black_separation_can_overprint_without_erasing_the_background() {
    let res = "/ExtGState << /Ink << /OP true /OPM 1 >> >> /ColorSpace << /Spot [/Separation /Black /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    let im = resources(res,b"0 1 0 rg 0 0 16 8 re f /Ink gs /Spot cs 0.5 scn 0 0 8 8 re f /Spot CS 0 SCN 2 w 12 0 m 12 8 l S",&[]).renderer().render(1,16).unwrap();
    assert!((126..=129).contains(&im[(4, 4)].0[1]));
    assert_eq!(im[(12, 4)].0, [0, 255, 0]);
}

#[test]
fn non_marking_plate_keeps_clipping_and_process_overprint_preserves_other_channels() {
    let res = "/ExtGState << /Ink << /OP true /OPM 1 >> >> /ColorSpace << /Skip [/Separation /None /DeviceGray 5 0 R] /Reg [/Separation /All /DeviceGray 5 0 R] /C [/Separation /Cyan /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] >>";
    let im=resources(res,b"1 0 1 rg 0 0 16 8 re f /Skip cs /Skip CS 2 w 1 1 14 6 re B q 0 0 4 8 re W f /Reg cs 1 scn 0 0 16 8 re f Q /Ink gs /C cs 1 scn 8 0 4 8 re f /C CS 0.5 SCN 14 0 m 14 8 l S",&[b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_vec()]).renderer().render(1,16).unwrap();
    assert_eq!(im[(2, 3)].0, [0, 0, 0]);
    assert_eq!(im[(6, 1)].0, [255, 0, 255]);
    assert_eq!(im[(10, 3)].0, [0, 0, 255]);
    let [r, g, b] = im[(14, 3)].0;
    assert!((126..=129).contains(&r));
    assert_eq!([g, b], [0, 255]);
}
#[test]
fn devicen_calculator_accepts_five_inks_and_rejects_bad_arity() {
    let res = "/ColorSpace << /N [/DeviceN [/A /B /C /D /E] /DeviceRGB 5 0 R] >>";
    let program = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ add add }",
    );
    let pdf = resources(
        res,
        b"/N cs 1 0 .1 .2 .3 scn 0 0 16 8 re f",
        std::slice::from_ref(&program),
    );
    assert_eq!(
        pdf.renderer().render(1, 16).unwrap()[(2, 2)].0,
        [255, 0, 153]
    );
    assert!(
        resources(res, b"/N cs 1 0 .1 .2 scn 0 0 16 8 re f", &[program])
            .renderer()
            .render(1, 16)
            .is_err()
    );
}

#[test]
fn devicen_sampled_table_interpolates_in_pdf_order_and_checks_length() {
    let res = "/ColorSpace << /N [/DeviceN [/A /B /C /D] /DeviceRGB 5 0 R] >>";
    let header = "/FunctionType 0 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1] /Size [2 2 2 2] /BitsPerSample 8";
    let data: Vec<u8> = (0..16)
        .flat_map(|i| {
            [
                255 * (i & 1),
                255 * ((i >> 1) & 1),
                255 * u8::from(i & 12 == 12),
            ]
        })
        .collect();
    let commands = b"/N cs .25 .75 .5 .5 scn 0 0 8 8 re f 0 1 1 1 scn 8 0 8 8 re f";
    let im = resources(res, commands, &[stream(header, &data)])
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(im[(4, 3)].0, [64, 191, 64]);
    assert_eq!(im[(12, 3)].0, [0, 255, 255]);
    assert!(
        resources(res, commands, &[stream(header, &data[..47])])
            .renderer()
            .render(1, 16)
            .is_err()
    );
}

#[test]
fn spot_plate_preserves_devicen_components_overprint_and_registration() {
    let res = "/ColorSpace << /N [/DeviceN [/Gold /Varnish] /DeviceRGB 5 0 R] /R [/Separation /All /DeviceGray 6 0 R] >> /ExtGState << /Ink << /OP true >> >>";
    let doc=resources(res,b"/N cs .25 .75 scn 0 0 16 8 re f q /Ink gs 0 1 0 rg 0 0 4 8 re f Q 0 g 8 0 4 8 re f /R cs 1 scn 12 0 4 8 re f",&[stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",b"{ 0 }"),b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec()]);
    for (name, tone) in [(b"Gold".as_slice(), 191), (b"Varnish", 64)] {
        let im = doc.spot_plate(1, 16, name).unwrap();
        assert_eq!(im[(2, 3)].0, [tone; 3]);
        assert_eq!(im[(6, 3)].0, [tone; 3]);
        assert_eq!(im[(10, 3)].0, [255; 3]);
        assert_eq!(im[(14, 3)].0, [0; 3]);
    }
    assert!(doc.spot_plate(1, 16, b"Other").is_err());
}

#[test]
#[cfg(feature = "icc")]
fn spot_tints_use_the_alternate_icc_before_rgb_conversion() {
    let profile = moxcms::ColorProfile::new_gray_with_gamma(1.)
        .encode()
        .unwrap();
    let direct = resources(
        "/ColorSpace << /A [/ICCBased 5 0 R] >>",
        b"/A cs 0.25 sc 0 0 16 16 re f",
        &[stream("/N 1", &profile)],
    )
    .renderer()
    .render(1, 16)
    .unwrap();
    assert!(direct.as_raw()[0] > 100 && direct.as_raw()[0] < 170);
    for kind in ["Separation /Ocean", "DeviceN [/Ocean]"] {
        let data = format!(
            "/ColorSpace << /A [/{kind} [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>"
        );
        let preview = resources(
            &data,
            b"/A cs 0.75 scn 0 0 16 16 re f",
            &[stream("/N 1", &profile)],
        )
        .renderer()
        .render(1, 16)
        .unwrap();
        assert_eq!(direct.as_raw(), preview.as_raw());
    }
}

#[test]
fn spot_samples_unpack_decode_and_pad_rows_without_rgb_conversion() {
    let image = sample_image(
        "/Width 2 /Height 2 /BitsPerComponent 2 /ColorSpace [/DeviceN [/Gold /Blue] /DeviceRGB 42 0 R] /Decode [0 1 1 0]",
        &[0b0011_1100, 0b0101_1010],
    );
    for ink in ["Gold", "Blue"] {
        let im = image.spot_plate(1, 16, ink.as_bytes()).unwrap();
        assert_eq!(im[(2, 2)].0, [255; 3]);
        assert_eq!(im[(13, 2)].0, [0; 3]);
        assert_eq!(im[(2, 6)].0, if ink == "Gold" { [170; 3] } else { [85; 3] });
    }
    let dict =
        "/Width 3 /Height 2 /BitsPerComponent 1 /ColorSpace [/Separation /Gold /DeviceGray 42 0 R]";
    let image = sample_image(dict, &[0x80, 0x20]);
    let im = image.spot_plate(1, 16, b"Gold").unwrap();
    assert_eq!(im[(1, 1)].0, [0; 3]);
    assert_eq!(im[(14, 6)].0, [0; 3]);
    assert!(
        sample_image(dict, &[0x80])
            .spot_plate(1, 16, b"Gold")
            .is_err()
    );
}
#[test]
fn spot_form_state_and_colored_patterns_preserve_knockout() {
    let res = "/XObject << /F 5 0 R >> /ColorSpace << /G [/Separation /Gold /DeviceGray 7 0 R] >> /Pattern << /P 6 0 R >>";
    let args = [
        stream(
            "/Subtype /Form /BBox [0 0 4 8] /Matrix [1 0 0 1 4 0] /Resources << /ColorSpace << /B [/Separation /Blue /DeviceGray 7 0 R] >> >>",
            b"/B cs 1 scn 0 0 4 8 re f",
        ),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /Resources << /ColorSpace << /G [/Separation /Gold /DeviceGray 7 0 R] >> >>",
            b"/G cs 1 scn 0 0 2 4 re f",
        ),
        b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec(),
    ];
    let doc = resources(
        res,
        b"/G cs .5 scn 0 0 8 8 re f /F Do 1 scn 0 0 2 8 re f /Pattern cs /P scn 8 0 8 8 re f",
        &args,
    );
    let gold = doc.spot_plate(1, 160, b"Gold").unwrap();
    let blue = doc.spot_plate(1, 160, b"Blue").unwrap();
    assert_eq!(gold[(10, 30)].0, [0; 3]);
    assert_eq!(gold[(50, 30)].0, [255; 3]);
    assert_eq!(blue[(50, 30)].0, [0; 3]);
    for x in [90, 130] {
        assert_eq!(gold[(x, 30)].0, [0; 3]);
        assert_eq!(gold[(x + 20, 30)].0, [255; 3]);
    }
}
#[cfg(feature = "fonts")]
#[test]
fn spot_text_color_and_overprint_use_glyph_coverage() {
    let res = "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ColorSpace << /S [/Separation /Ocean /DeviceGray 5 0 R] >> /ExtGState << /Ink << /op true >> >>";
    let body = b"/S cs 1 scn BT /F 7 Tf 1 1 Td (Hi) Tj ET /Ink gs 1 0 0 rg 0 0 16 8 re f";
    let doc = resources(
        res,
        body,
        &[b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec()],
    );
    let p = doc.spot_plate(1, 160, b"Ocean").unwrap();
    assert!(p.as_raw().contains(&0));
    assert_eq!(p[(148, 30)].0, [255; 3]);
}

#[test]
fn devicen_overprint_respects_named_process_channels_and_restores_state() {
    let res = "/ExtGState << /Ink << /OP true /OPM 1 >> >> /ColorSpace << /N [/DeviceN [/Magenta /Cyan] /DeviceCMYK 5 0 R] >>";
    let transform = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch 0 0 }",
    );
    let paint = b"1 1 0 rg 0 0 16 8 re f q /Ink gs /N cs 0 1 scn 0 0 4 8 re f 1 0 scn 4 0 4 8 re f 0 0 scn 8 0 4 8 re f Q 0 0 1 rg 12 0 4 8 re f";
    let doc = resources(res, paint, std::slice::from_ref(&transform));
    let im = doc.renderer().render(1, 16).unwrap();
    assert_eq!(im[(2, 3)].0, [0, 255, 0]);
    assert_eq!(im[(6, 3)].0, [255, 0, 0]);
    assert_eq!(im[(10, 3)].0, [255, 255, 0]);
    assert_eq!(im[(14, 3)].0, [0, 0, 255]);
    for names in ["Magenta /Magenta", "Magenta /Varnish"] {
        let other = resources(
            &res.replace("Magenta /Cyan", names),
            paint,
            std::slice::from_ref(&transform),
        );
        // Una tinta directa o repetida no se puede simular en RGB. Se pinta
        // con su color alternativo, igual que sin sobreimpresión.
        let plain = String::from_utf8_lossy(paint).replace("/Ink gs", "");
        let plain = resources(
            &res.replace("Magenta /Cyan", names),
            plain.as_bytes(),
            std::slice::from_ref(&transform),
        );
        assert_eq!(
            other.renderer().render(1, 16).unwrap(),
            plain.renderer().render(1, 16).unwrap()
        );
    }
}

#[test]
#[cfg(feature = "icc")]
fn pdfx_overprint_uses_the_black_ink_of_the_output_profile() {
    let cmyk = include_bytes!("../../assets/icc/CGATS001Compat-v2-micro.icc");
    let draw = |profile: &[u8], body: &[u8]| {
        let data = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /S /GTS_PDFX /DestOutputProfile 5 0 R >>] >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /Ink << /OP true /OPM 1 >> >> >> /Contents 4 0 R >>".to_vec(),
            stream("", body),
            stream("/N 4", profile),
        ]);
        let doc = Document::from_bytes(data).unwrap();
        let mut renderer = doc.renderer();
        let im = renderer.render(1, 16).unwrap();
        (im, renderer.stats().bytes_decoded)
    };
    let ordinary = b"0 0 0 1 k 0 0 16 8 re f /Ink gs 0 0 0 0 K 2 w 1 0 m 1 8 l S";
    assert_eq!(draw(cmyk, ordinary).1, ordinary.len() as u64);
    let body = b"0 0 0 1 k 0 0 4 8 re f 1 0 0 rg 8 0 8 8 re f 0 0 0 1 k /Ink gs 4 0 8 8 re f 0 0 0 1 K 2 w 4 0 m 4 8 l S 0 0 0 0 K 14 0 m 14 8 l S";
    let (im, decoded) = draw(cmyk, body);
    assert_eq!(decoded, (body.len() + cmyk.len()) as u64);
    let black = im[(2, 4)].0;
    assert_ne!(black, [0; 3]);
    assert_eq!(im[(6, 4)].0, black);
    assert_eq!(im[(10, 4)].0, [black[0], 0, 0]);
    assert_eq!(im[(14, 4)].0, [255, 0, 0]);
    assert_eq!(draw(b"bad ICC", body).0[(6, 4)].0, [0; 3]);
}

#[test]
fn overprint_mode_zero_preserves_the_device_black_conversion() {
    let doc = resources(
        "/ExtGState << /Ink << /OP true /op true /OPM 0 >> >>",
        b"0 0 0 1 k 0 0 8 8 re f /Ink gs 8 0 8 8 re f",
        &[],
    );
    let page = doc.renderer().render(1, 16).unwrap();
    assert_eq!(page[(4, 4)].0, page[(12, 4)].0);
}
