//! Flujos de contenido: trazados, estado gráfico, formularios, teselas de patrón y lotes de geometría.
use super::*;
#[test]
fn partition_invariance_and_known_pixels() {
    let expected = Document::from_bytes(scene(&[PAINT], false))
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(expected[(0, 0)].0, [255, 0, 0]);
    assert_eq!(expected[(14, 0)].0, [255; 3]);
    assert_eq!(expected[(5, 6)].0, [0, 255, 0]);
    assert_eq!(expected[(10, 6)].0, [0, 0, 255]);
    for cut in boundaries(PAINT) {
        let a = &PAINT[..cut];
        let b = &PAINT[cut..];
        for parts in [
            vec![PAINT],
            vec![a, b],
            vec![a, &[], b],
            vec![&[], a, b, &[]],
        ] {
            let doc = Document::from_bytes(scene(&parts, true)).unwrap();
            let mut r = doc.renderer();
            assert_eq!(r.render(1, 16).unwrap(), expected);
            assert_eq!(
                r.render_region(1, 1., [5, 6, 6, 1]).unwrap()[(5, 0)].0,
                [0, 0, 255]
            );
        }
    }
}
#[test]
fn consecutive_curves_keep_stream_boundaries_replay_and_operator_limits() {
    let path = b"0 0 1 rg 1 1 m 1 4 2 6 4 7 c % curve\n5 7 6 6 8 4 c 8 2 9 1 10 1 c 9 2 l h f";
    let regular =
        b"0 0 1 rg 1 1 m 1 4 2 6 4 7 c 0 0 1 rg 5 7 6 6 8 4 c 0 0 1 rg 8 2 9 1 10 1 c 9 2 l h f";
    let mut baseline = Document::from_bytes(scene(&[regular], false))
        .unwrap()
        .renderer();
    let expected = baseline.render(1, 63).unwrap();
    let zoom = baseline.render(1, 121).unwrap();
    for cut in boundaries(path) {
        let doc = Document::from_bytes(scene(&[&path[..cut], &path[cut..]], true)).unwrap();
        let mut r = doc.renderer();
        assert_eq!(r.render(1, 63).unwrap(), expected, "corte {cut}");
        assert_eq!(r.stats().operations, 8);
        assert_eq!(r.render(1, 121).unwrap(), zoom, "zoom {cut}");
        assert_eq!(r.stats().list_hits, 1);
    }
    let options = Options {
        operations: 3,
        ..Default::default()
    };
    let doc = Document::from_bytes_with(scene(&[path], false), options).unwrap();
    assert!(matches!(
        doc.renderer().render(1, 63),
        Err(Error::Limit("operaciones"))
    ));
}
// La unión de dos flujos de Contents equivale a un blanco. Sin él, «10» y
// «60» se leerían como 1060 y el resultado cambiaría sin ningún aviso.
#[test]
fn content_streams_are_joined_with_white_space() {
    let whole = b"0 0 1 rg 1 1 5 6 re f 1 0 0 rg 8 1 6 6 re f";
    let mut r = Document::from_bytes(scene(&[whole], false))
        .unwrap()
        .renderer();
    let expected = r.render(1, 64).unwrap();
    let operations = r.stats().operations;
    for parts in [
        [&b"0 0 1 rg 1 1 5"[..], b"6 re f 1 0 0 rg 8 1 6 6 re f"],
        [b"0 0 1 rg 1 1 5 6 re f 1 0 0 rg 8 1", b"6 6 re f"],
        [b"0 0 1 rg 1 1 5 6 re", b"f 1 0 0 rg 8 1 6 6 re f"],
        // Un comentario termina con el flujo que lo contiene.
        [b"0 0 1 rg 1 1 5 6 re f % azul", b"1 0 0 rg 8 1 6 6 re f"],
    ] {
        for flate in [false, cfg!(feature = "flate")] {
            let doc = Document::from_bytes(encoded_scene(&parts, true, flate)).unwrap();
            let mut r = doc.renderer();
            assert_eq!(r.render(1, 64).unwrap(), expected);
            assert_eq!(r.stats().operations, operations);
        }
    }
}
#[test]
fn flate_singleton_arrays_and_indirect_lengths() {
    let content = b"1 0 0 rg 0 0 16 8 re f";
    let z = stored(content);
    let mut data = b"<</Length 5 0 R /Filter [/FlateDecode]>>\nstream\n".to_vec();
    data.extend(&z);
    data.extend(b"\nendstream");
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 16 8]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents[4 0 R]>>".to_vec(),
        data,
        z.len().to_string().into_bytes(),
    ]))
    .unwrap();
    let result = doc.renderer().render(1, 16);
    #[cfg(feature = "flate")]
    assert_eq!(result.unwrap()[(8, 4)].0, [255, 0, 0]);
    #[cfg(not(feature = "flate"))]
    assert!(matches!(result, Err(Error::Unsupported("Flate"))));
}
#[test]
fn areas_and_cached_regions_preserve_clip() {
    let content=b"q 0 0 12 8 re W n 1 0 0 rg 0 0 16 8 re f 4 0 8 8 re W n 0 1 0 rg 0 0 m 16 0 l 16 8 l 0 8 l f Q";
    let doc = Document::from_bytes(scene(&[content], false)).unwrap();
    let page = doc.renderer().render(1, 16).unwrap();
    assert_eq!(page[(0, 0)].0, [255, 0, 0]);
    assert_eq!(page[(8, 2)].0, [0, 255, 0]);
    assert_eq!(page[(15, 2)].0, [255; 3]);
}
#[test]
fn tiling_preserves_offset_and_negative_coordinates() {
    let doc = resources(
        "/Pattern <</P 5 0 R>>",
        b"/Pattern cs /P scn 0 0 16 8 re f",
        &[stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [-2 0 2 4] /XStep 4 /YStep 4 /Resources << >> /Matrix [1 0 0 1 1 0]",
            b"0 g -2 0 2 4 re f 1 0 0 rg 0 0 2 4 re f",
        )],
    );
    let img = doc.renderer().render(1, 16).unwrap();
    for x in 0..16 {
        assert_eq!(
            img[(x, 2)].0,
            if matches!(x % 4, 1 | 2) {
                [255, 0, 0]
            } else {
                [0; 3]
            }
        )
    }
}
#[test]
fn ignores_extensions_only_inside_bx_ex() {
    let doc = Document::from_bytes(scene(&[b"BX /X 42 Foo BX Bar EX EX ", PAINT], true)).unwrap();
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(0, 0)].0, [255, 0, 0]);
}
#[test]
fn scaled_replay_matches_streamed_page_and_respects_budget() {
    let input = scene(&[PAINT, b" 1 1 0 rg 0 0 m 8 8 l 9 2 12 3 16 8 c h f"], true);
    let mut cached = Document::from_bytes(input.clone()).unwrap().renderer();
    let mut streamed = Document::from_bytes_with(
        input,
        Options {
            cache_bytes: 0,
            ..Default::default()
        },
    )
    .unwrap()
    .renderer();
    for size in [32, 101, 64] {
        assert_eq!(
            cached.render(1, size).unwrap(),
            streamed.render(1, size).unwrap()
        );
    }
    assert_eq!(cached.stats().list_hits, 2);
    assert_eq!(streamed.stats().list_hits, 0);
    assert!(cached.cached_list_bytes() > 0);
    cached.clear();
    assert_eq!(cached.cached_list_bytes(), 0);
    assert_eq!(cached.cached_image_bytes(), 0);
    assert_eq!(cached.cached_pixel_bytes(), 0);
}

#[test]
fn indexed_fills_respect_state_clipping_and_curves() {
    let source=b"1 0 0 rg 10 0 6 8 re f 1 1 m 2 7 3 6 4 4 c 2 1 l h f* q 0 0 4 8 re W n 0 1 0 rg 0 0 16 3 re f Q q 4 0 0 8 12 0 cm /Im Do Q";
    let doc = Document::from_bytes(scene(&[source], false)).unwrap();
    let mut r = doc.renderer();
    let full = r.render(1, 32).unwrap();
    for x in [0, 8, 16, 24] {
        let tile = r.render_region(1, 2., [x, 0, 8, 16]).unwrap();
        for (i, j, p) in tile.enumerate_pixels() {
            assert_eq!(p, &full[(x + i, j)]);
        }
    }
    assert!(r.stats().culled >= 5);
    assert_eq!(r.stats().list_hits, 4);
}

// Tramas, separaciones y claves ajenas: la página es la misma sin ellas.
#[test]
fn printing_and_unknown_state_parameters_keep_the_page() {
    let function = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let body = b"0.2 0.6 0.4 rg /G gs 0 0 9 8 re f 0.1 0.2 0.3 0.1 k 9 0 7 8 re f";
    let draw = |state: &str| {
        let res = format!("/ExtGState << /G << {state} >> >>");
        resources(&res, body, &[]).renderer().render(1, 16).unwrap()
    };
    let expected = draw("");
    for state in [
        "/TK true",
        "/TK false",
        &format!("/BG {function} /UCR {function}"),
        "/BG2 /Default /UCR2 /Default",
        "/HT /Default /HTO [0 0]",
        "/HT << /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round >>",
        "/TR /Identity",
        &format!("/TR {function} /TR2 /Default"),
        "/UseBlackPtComp /ON",
        "/AIS true",
        "/OP true /op true /OPM 0",
        "/PRIV_Clave << /Dato 1 >>",
    ] {
        assert_eq!(draw(state), expected, "{state}");
    }
}
#[test]
fn vector_spaces_keep_stroke_fill_and_saved_state_separate() {
    let doc=resources(
        "/ColorSpace << /Spot [/Separation /Blue /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] /Mix [/DeviceN [/R /G] /DeviceRGB 5 0 R] /Palette [/Indexed /DeviceRGB 1 <FF000000FF00>] /Neutral [/Lab << /WhitePoint [0.9642 1 0.8249] >>] >>",
        b"/Spot cs 1 scn /Palette CS 1 SCN q /Mix cs 1 0 scn 0 0 4 8 re f Q 4 0 4 8 re f 2 w 6 2 m 6 6 l S /Palette cs 1 sc 8 0 4 8 re f /Neutral cs 50 0 0 scn 12 0 4 8 re f",
        &[stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]", b"{ 0 }")],
    );
    let page = doc.renderer().render(1, 16).unwrap();
    assert_eq!(page[(1, 3)].0, [255, 0, 0]);
    assert_eq!(page[(4, 3)].0, [0, 0, 255]);
    assert_eq!(page[(6, 3)].0, [0, 255, 0]);
    assert_eq!(page[(9, 3)].0, [0, 255, 0]);
    for c in page[(13, 3)].0 {
        assert!(c.abs_diff(119) <= 1, "{c}");
    }
}
// El contenido de un Form XObject se comparte entre páginas, el estado
// gráfico y el fondo pueden cambiar de una invocación a la siguiente.
fn shared_forms(form: &[u8], options: Options) -> Document {
    let pages = [
        "1 0 0 rg 0 0 16 8 re f 0 0 1 rg /F Do",
        "0 1 0 rg 0 0 16 8 re f 0 0 1 rg /F Do",
        "1 0 0 rg /F Do",
        "0 0 1 rg 1 0 0 1 4 0 cm /F Do",
        "0 0 1 rg 0 0 4 8 re W n /F Do",
        "0 0 1 rg 0 0 2 8 re 6 0 2 8 re W n /F Do",
    ];
    let mut objects=vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 6 /Kids [4 0 R 5 0 R 6 0 R 7 0 R 8 0 R 9 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 16 8]",form),
    ];
    for i in 0..pages.len() {
        let rgb = if i == 0 { "ff0000" } else { "00ff00" };
        objects.push(format!("<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F 3 0 R >> /ColorSpace << /C [/Indexed /DeviceRGB 0 <{rgb}>] >> >> /Contents {} 0 R >>",i+10).into_bytes());
    }
    objects.extend(pages.iter().map(|s| stream("", s.as_bytes())));
    Document::from_bytes_with(pdf(&objects), options).unwrap()
}

#[test]
fn repeated_form_composes_over_new_background_and_checks_matrix_clip_and_tint() {
    let form = b"q 0.02 0.03 7.61 7.55 re f /DeviceRGB cs 0 0 0 scn 2 2 2 2 re f Q";
    let doc = shared_forms(form, Options::default());
    let control = shared_forms(
        form,
        Options {
            cache_bytes: 0,
            ..Default::default()
        },
    );
    let mut r = doc.renderer();
    let mut plain = control.renderer();
    for page in 1..=6 {
        let img = r.render(page, 512).unwrap();
        let expected = plain.render(page, 512).unwrap();
        assert!(img.as_raw() == expected.as_raw(), "página {page}");
        assert_eq!(r.stats().form_hits, u64::from(page >= 2));
    }
    assert_eq!(plain.stats().form_hits, 0);
    assert!(r.cached_list_bytes() > 0);
    r.trim_cache(0);
    assert_eq!(
        r.cached_list_bytes() + r.cached_image_bytes() + r.cached_pixel_bytes(),
        0
    );
    r.render(1, 512).unwrap();
    r.render(2, 768).unwrap();
    assert_eq!(r.stats().form_hits, 1);
    r.clear();
    r.render(1, 512).unwrap();
    assert_eq!(r.stats().form_hits, 1);
}

#[test]
fn inherited_color_resources_are_never_baked_into_shared_marks() {
    let doc = shared_forms(b"/C cs 0 scn 1 1 6 6 re f", Options::default());
    let mut render = doc.renderer();
    assert_eq!(render.render(1, 512).unwrap()[(95, 106)].0, [255, 0, 0]);
    assert_eq!(render.render(2, 512).unwrap()[(95, 106)].0, [0, 255, 0]);
    assert_eq!(render.stats().form_hits, 0);
}

#[cfg(feature = "flate")]
#[test]
fn streamed_geometry_matches_serial_including_mixed_content_and_budget() {
    use std::fmt::Write;
    let mut scene = String::from("q 1 1 1 rg 0 0 16 8 re f\n");
    for i in 0..74000 {
        if i % 16384 == 0 {
            // El lector general debe retomar el estado en los límites.
            scene.push_str(
                " Q q % f no delimita un grupo dentro de un comentario\n0 0 16 8 re W n\n",
            );
        }
        let x = i % 16;
        let y = (i / 16) % 8;
        writeln!(scene,"/DeviceRGB cs .3 .{} .9 scn {x}.1 {y} m {x}.3 {y}.3 {x}.6 {y}.2 {x}.8 {y}.6 c {x}.3 {y}.9 l h f",i%10).unwrap();
    }
    scene.push_str("Q 1 0 0 rg 0 0 1 1 re f");
    let bytes = encoded_scene(&[scene.as_bytes()], false, true);
    assert!(bytes.len() > 4 << 20);
    let render = |threads, operations| {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                threads,
                operations,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 63)?;
        Ok::<_, Error>((image, r.stats()))
    };
    let (a, sa) = render(1, 2_000_000).unwrap();
    assert_eq!(sa.geometry_batches, 0);
    for threads in [4, 5, 8] {
        let (b, sb) = render(threads, 2_000_000).unwrap();
        assert_eq!(a, b);
        assert_eq!(sa.operations, sb.operations);
        assert_eq!(sa.bytes_decoded, sb.bytes_decoded);
        // La geometría se reparte desde dos puestos. Con dos en total,
        // depende de que Flate ya haya liberado el suyo en el último bloque.
        if sb.max_workers != 2 {
            assert_eq!(
                sb.geometry_batches > 0,
                sb.max_workers >= 3,
                "hilos solicitados: {threads}, concedidos: {}",
                sb.max_workers
            );
        }
    }
    assert!(matches!(render(8, sa.operations - 5), Err(Error::Limit(_))));
}

#[cfg(feature = "flate")]
#[test]
fn nested_clips_keep_the_valid_fragments_before_an_unsupported_operator() {
    use std::fmt::Write;
    // Círculos encajados, con más puntos que una reserva exacta. El gris no
    // pertenece a los lotes. Aparece cada 180 kB, más que un fragmento y menos
    // que un grupo, así que solo valen los fragmentos anteriores.
    let mut scene = String::from("1 1 1 rg 0 0 16 8 re f\n");
    for i in 0..18000 {
        let r = 3.9 - i as f64 * 0.00018;
        let k = r * 0.5522847498;
        let (x, y) = (8. + (i as f64 * 0.01).sin() * 0.05, 4.);
        writeln!(
            scene,
            "{:.4} {y} m {:.4} {:.4} {:.4} {:.4} {x:.4} {:.4} c {:.4} {:.4} {:.4} {:.4} {:.4} {y} c {:.4} {:.4} {:.4} {:.4} {x:.4} {:.4} c {:.4} {:.4} {:.4} {:.4} {:.4} {y} c W n/DeviceRGB cs .{} .{} .4 sc 0 0 16 8 re f/RelativeColorimetric ri",
            x + r, x + r, y + k, x + k, y + r, y + r, x - k, y + r, x - r, y + k, x - r,
            x - r, y - k, x - k, y - r, y - r, x + k, y - r, x + r, y - k, x + r,
            i % 10, i / 7 % 10
        )
        .unwrap();
        if i % 700 == 699 {
            scene.push_str(".5 g\n");
        }
    }
    // Los flujos menores llegan en bloques que no alcanzan el mínimo de un lote.
    let bytes = encoded_scene(&[scene.as_bytes()], false, true);
    assert!(bytes.len() > 4 << 20);
    let render = |threads| {
        let options = Options {
            threads,
            ..Default::default()
        };
        let doc = Document::from_bytes_with(bytes.clone(), options).unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 256).unwrap();
        (image, r.stats())
    };
    let (serial, control) = render(1);
    assert_eq!(control.geometry_batches, 0);
    let (image, stats) = render(8);
    assert!(image == serial);
    assert_eq!(stats.operations, control.operations);
    if stats.max_workers != 2 {
        assert_eq!(
            stats.geometry_batches > 0,
            stats.max_workers >= 3,
            "hilos concedidos: {}",
            stats.max_workers
        );
    }
}

// Estrella con curvas, bastante más cara de rellenar que de leer.
fn star(x: f64, y: f64, r: f64, lobes: usize) -> String {
    use std::fmt::Write;
    let point = |i: usize, k: f64| {
        let a = i as f64 * std::f64::consts::TAU / (3 * lobes) as f64;
        format!("{:.4} {:.4}", x + r * k * a.cos(), y + r * k * a.sin())
    };
    let mut path = format!("{} m\n", point(0, 1.));
    for i in 0..lobes {
        writeln!(
            path,
            "{} {} {} c",
            point(3 * i + 1, 0.3),
            point(3 * i + 2, 1.4),
            point(3 * i + 3, 1.)
        )
        .unwrap();
    }
    path + "h"
}

#[test]
fn overlapped_heavy_fills_keep_paint_order_and_state() {
    let s = |i: usize| star(2. + i as f64 * 0.9, 4., 2.5, 60);
    // Entre los rellenos pesados hay cambios de recorte, matriz, opacidad,
    // color heredado, formas, trazos y rellenos de otras clases.
    let content = [
        format!("1 1 0.9 rg 0 0 16 8 re f 0 0.2 0.8 rg {} f", s(0)),
        format!("{} f* 1 0 0 rg 1 1 2 2 re f .3 g {} f", s(1), s(2)),
        format!("q 3 1 4 5 re W n 0 1 0 rg {} f Q {} f", s(3), s(4)),
        format!("q .9 0 0 .9 .3 0 cm 0.5 0 0.5 rg {} F Q", s(5)),
        format!("q /G gs 0 0 0 rg {} f Q 0 1 1 rg {} f", s(6), s(7)),
        format!("/F Do 0.1 w {} S 1 .5 0 rg {} {} f", s(8), s(9), s(10)),
        format!("{} B 0 0 1 rg {} f /DeviceRGB cs {} f", s(11), s(12), s(13)),
        format!("3 1 9 6 re W n 0.6 0.1 0.1 rg {} f", s(14)),
    ]
    .join("\n");
    let open = |threads, cache_bytes, operations| {
        let form = format!("0.2 0.7 0.3 rg {} f", star(8., 4., 3., 40));
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /F 5 0 R >> /ExtGState << /G << /ca 0.5 >> >> >> >>"
                .to_vec(),
            stream("", content.as_bytes()),
            stream(
                "/Type /XObject /Subtype /Form /Resources << >> /BBox [0 0 16 8]",
                form.as_bytes(),
            ),
        ];
        let options = Options {
            threads,
            cache_bytes,
            operations,
            ..Default::default()
        };
        Document::from_bytes_with(pdf(&objects), options).unwrap()
    };
    let sizes = [512, 1300, 512];
    let mut control = open(1, 0, 1_000_000).renderer();
    let expected = sizes.map(|side| control.render(1, side).unwrap());
    let region = control.render_region(1, 40., [100, 30, 300, 200]).unwrap();
    for threads in [2, 4, 7, 12] {
        for cache in [0, Options::default().cache_bytes] {
            let mut r = open(threads, cache, 1_000_000).renderer();
            for (side, image) in sizes.into_iter().zip(&expected) {
                assert!(
                    r.render(1, side).unwrap() == *image,
                    "{threads} {cache} {side}"
                );
            }
            // Con caché, las vistas siguientes repiten la lista grabada.
            assert_eq!(r.stats().list_hits > 0, cache > 0);
            assert!(r.render_region(1, 40., [100, 30, 300, 200]).unwrap() == region);
        }
    }
    // El límite cuenta también los operadores con el relleno aplazado.
    let count = control.stats().operations / control.stats().draws;
    for threads in [1, 7] {
        let draw = |limit| open(threads, 0, limit).renderer().render(1, 512);
        assert!(draw(count).unwrap() == expected[0]);
        assert!(matches!(draw(count - 1), Err(Error::Limit("operaciones"))));
    }
}

#[test]
fn short_curved_content_uses_batches_with_inherited_color_and_comments() {
    use std::fmt::Write;
    let mut content = String::from("0.9 1 1 rg 0 0 16 8 re f 0.8 0.1 0 rg\n");
    for i in 0..60 {
        let x = 1. + (i % 15) as f64;
        let y = 1. + (i / 15) as f64 * 2.;
        content += &star(x, y, 0.8, 12);
        // Un operador dentro de un comentario no es una frontera.
        writeln!(content, " % nota {i} f f* 1 0 0 rg f ").unwrap();
        content += if i % 7 == 6 { "f*" } else { "f" };
        if i % 11 == 10 {
            write!(content, " 0 .{} 0.4 rg", i % 10).unwrap();
        }
        // El gris interrumpe un fragmento sin perder sus rellenos.
        content += if i == 41 { " .2 g\n" } else { "\n" };
    }
    assert!((24 << 10..160 << 10).contains(&content.len()));
    let render = |threads| {
        let options = Options {
            threads,
            // Sin lista de repetición el contenido admite lotes.
            cache_bytes: 0,
            ..Default::default()
        };
        let doc = Document::from_bytes_with(scene(&[content.as_bytes()], false), options).unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 700).unwrap();
        (image, r.stats())
    };
    let (expected, control) = render(1);
    assert_eq!(control.geometry_batches, 0);
    // Un flujo sin comprimir admite lotes desde el segundo hilo disponible.
    for threads in [2, 3, 4, 9] {
        let (image, stats) = render(threads);
        assert!(image == expected);
        assert_eq!(stats.operations, control.operations);
        assert_eq!(stats.geometry_batches > 0, stats.max_workers >= 2);
    }
}

#[test]
fn invisible_ink_leaves_no_marks_after_a_fragment_outside_the_page() {
    // La tinta no deja marca. Los rellenos del primer fragmento tampoco se
    // verían con otra, porque caen fuera, y no dicen nada de los siguientes.
    let row = |x: f64| -> String {
        let star = |i: usize| star(x + (i % 15) as f64, 1. + (i / 15) as f64 * 2., 0.8, 12);
        (0..45).map(|i| star(i) + " f\n").collect()
    };
    let content = format!(
        "0.9 1 1 rg 0 0 16 8 re f /Skip cs 1 scn\n{}{}0 0 1 rg {} f",
        row(-90.),
        row(1.),
        star(8., 4., 1., 12)
    );
    assert!((50 << 10..160 << 10).contains(&content.len()));
    let skip = "/ColorSpace << /Skip [/Separation /None /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>";
    let render = |threads| {
        let options = Options {
            threads,
            cache_bytes: 0,
            ..Default::default()
        };
        let doc = page_with(skip, &content, options);
        doc.renderer().render(1, 320).unwrap().as_raw()
    };
    let expected = render(1);
    // Solo se ve la estrella azul del final.
    let marks = |image: &[u8]| {
        let other = |p: &&[u8; 3]| **p != [230, 255, 255];
        image.as_chunks::<3>().0.iter().filter(other).count()
    };
    let visible = marks(&expected);
    assert!((500..5000).contains(&visible), "{visible}");
    for threads in [4, 5, 12] {
        assert_eq!(marks(&render(threads)), visible, "{threads}");
        assert!(render(threads) == expected, "{threads}");
    }
}
#[test]
fn polygon_streams_keep_order_limits_and_fallback() {
    // Caben varios grupos paralelos y el segundo flujo empieza en un operando.
    let mut body = "0.01 w 0.1 0.3 0.2 RG ".to_owned();
    for _ in 0..9000 {
        body.push_str("0.5 0.5 m 1 0.5 l 1 1 l 0.5 1 l h 3 2 0.25 0.25 re ");
    }
    body.push_str("S % h no es un operador\n 1 0 0 rg 7 3 1 1 re f ");
    // Controles implícitos y explícitos. El primer operador tras un
    // corte puede necesitar el punto final del segmento anterior.
    for _ in 0..4800 {
        body.push_str("2 2 m 2 2 3 2 3 2 c 3 3 3 3 v 2 3 2 3 y h ");
    }
    body.push('S');
    let cut = 217_103 + body[217_103..].find(' ').unwrap();
    let (a, b) = body.as_bytes().split_at(cut);
    let bytes = scene(&[a, b], true);
    let render = |threads, operations| {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                threads,
                operations,
                cache_bytes: 0,
                ..Default::default()
            },
        )?;
        let mut r = doc.renderer();
        Ok::<_, Error>((r.render(1, 63)?, r.stats().operations))
    };
    let single = render(1, 200_000).unwrap();
    assert_eq!(single, render(8, 200_000).unwrap());
    assert!(matches!(render(8, single.1 - 1), Err(Error::Limit(_))));
}

#[test]
fn indexed_strokes_include_thick_caps_hairlines_and_transforms() {
    let doc=Document::from_bytes(scene(&[b"q 0.1 w 0 0 m 0 8 l S Q q 0 w 1 0 m 1 8 l S Q q 3 w 1 J 1 j 1 0 0 1 3 0 cm 7 0 m 7 8 l S Q q 0 0 1 RG 0.2 w 14 0 m 16 6 l S Q"],false)).unwrap();
    let mut r = doc.renderer();
    let page = r.render(1, 64).unwrap();
    for x in (0..64).step_by(4) {
        let tile = r.render_region(1, 4., [x, 0, 4, 32]).unwrap();
        for (u, y, px) in tile.enumerate_pixels() {
            assert_eq!(page[(x + u, y)], *px);
        }
    }
    assert!(r.stats().culled > 0);
    assert_ne!(page[(35, 16)].0, [255; 3]);
}

#[test]
#[cfg(feature = "flate")]
fn long_stored_stream_falls_back_without_replaying_marks() {
    // Un flujo de bloques almacenados no ofrece fronteras dinámicas.
    // Dividir operadores en el borde de 1 MiB y comprobar el último bloque.
    let mut body = Vec::new();
    for i in 1..=33 {
        body.resize((i << 20) - 2, b' ');
        body.extend_from_slice(b"0.5 g 2 0 6 8 re f ");
    }
    let bytes = encoded_scene(&[&body], false, true);
    let load = |n, limit| {
        Document::from_bytes_with(
            bytes.clone(),
            Options {
                threads: n,
                decoded_bytes: limit,
                cache_bytes: 0,
                ..Default::default()
            },
        )
        .unwrap()
        .renderer()
    };
    let mut serial = load(1, body.len() as u64);
    let mut parallel = load(24, body.len() as u64);
    assert_eq!(
        parallel.render(1, 128).unwrap(),
        serial.render(1, 128).unwrap()
    );
    assert_eq!(parallel.stats().operations, 99);
    assert_eq!(parallel.stats().bytes_decoded, body.len() as u64);
    assert!(matches!(
        load(24, body.len() as u64 - 1).render(1, 128),
        Err(Error::Limit(_))
    ));
    let mut corrupt = bytes;
    let end = corrupt
        .windows(10)
        .rposition(|w| w == b"\nendstream")
        .unwrap();
    corrupt[end - 1] ^= 1;
    let doc = Document::from_bytes(corrupt).unwrap();
    assert!(doc.renderer().render(1, 128).is_err());
}

#[test]
fn repeated_contours_preserve_winding_and_even_odd_holes() {
    let render = |n: usize, rule: &str| {
        let path = format!(
            "{}1 1 m 1 5 l 5 1 l h {rule}",
            "0 0 m 12 0 l 0 8 l h ".repeat(n)
        );
        Document::from_bytes(scene(&[path.as_bytes()], false))
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()
    };
    assert_eq!(render(8200, "f*"), render(0, "f*"));
    assert_eq!(render(8201, "f*"), render(1, "f*"));
    assert_ne!(render(1, "f"), render(8200, "f"));
    assert_eq!(render(2, "f"), render(8200, "f"));
}

#[test]
fn uncolored_cells_reuse_geometry_but_keep_fill_and_stroke_tints_local() {
    let resources_spec = "/ColorSpace <</Colors [/Pattern /DeviceRGB]>> /Pattern <</P 5 0 R>>";
    let p = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /Resources << >>",
        b"0 0 1 4 re f 1 w 2.5 0 m 2.5 4 l S",
    );
    let doc = resources(
        resources_spec,
        b"/Colors cs 1 0 0 /P scn q 0 0 1 /P scn 8 0 8 8 re f Q 0 0 8 8 re f",
        std::slice::from_ref(&p),
    );
    let image = doc.renderer().render(1, 16).unwrap();
    for x in 0..16 {
        let expected = if x % 2 == 1 {
            [255; 3]
        } else if x < 8 {
            [255, 0, 0]
        } else {
            [0, 0, 255]
        };
        assert_eq!(image[(x, 2)].0, expected);
    }
    for bad in [
        "/Colors cs 1 /P scn 0 0 8 8 re f",
        "/Pattern cs /P scn 0 0 8 8 re f",
    ] {
        assert!(
            resources(resources_spec, bad.as_bytes(), std::slice::from_ref(&p))
                .renderer()
                .render(1, 16)
                .is_err()
        );
    }
}

#[test]
fn large_form_batches_preserve_the_outer_clip_and_operation_limit() {
    // Mismo contenido con y sin los lotes de un formulario. El padre cambia
    // el fondo y el recorte, y el hijo mantiene su propia pila gráfica.
    let mut scene = b"q 0 0 12 8 re W n\n".to_vec();
    let fill = b"/DeviceRGB cs .3 .7 .9 scn 1.1 2 m 1.3 2.3 1.6 2.2 1.8 2.6 c 1.3 2.9 l h f\n";
    for _ in 0..18000 {
        scene.extend_from_slice(fill);
    }
    scene.extend_from_slice(b"Q 5 1 1 1 re f");
    let render = |threads, operations| {
        let doc = shared_forms(
            &scene,
            Options {
                threads,
                operations,
                ..Default::default()
            },
        );
        let mut r = doc.renderer();
        let image = r.render(5, 64)?;
        Ok::<_, Error>((image, r.stats()))
    };
    let (a, sa) = render(1, 200_000).unwrap();
    let (b, sb) = render(8, sa.operations).unwrap();
    assert_eq!(a, b);
    assert_eq!(sa.operations, sb.operations);
    assert_eq!(sa.bytes_decoded, sb.bytes_decoded);
    assert_eq!(sb.geometry_batches > 0, sb.max_workers >= 2);
    assert!(matches!(render(8, sa.operations - 1), Err(Error::Limit(_))));
}

#[test]
#[cfg(feature = "fonts")]
fn reusing_a_form_keeps_its_font_names_local_and_counts_each_visit() {
    let calls = "/F Do ".repeat(128);
    let mut names = String::new();
    for i in 0..2048 {
        names.push_str(&format!("/A{i} 6 0 R "));
    }
    let bytes = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream("", format!("{calls}1 0 0 rg 0 0 16 8 re f").as_bytes()),
        stream(
            &format!("/Subtype /Form /BBox [0 0 9 9] /Resources << /Font << {names} >> >>"),
            b"BT /A1 1 Tf /A2047 1 Tf ET",
        ),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ]);
    let mut renderer = Document::from_bytes(bytes).unwrap().renderer();
    let image = renderer.render(1, 16).unwrap();
    assert_eq!(renderer.stats().operations, 128 * 5 + 3);
    assert_eq!(image[(8, 4)].0, [255, 0, 0]);
}

#[test]
fn aliases_of_a_form_count_every_actual_call_but_unused_resources_cost_nothing() {
    fn open(levels: usize, calls: &str, operations: u64) -> Document {
        let mut objects=vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"/F Do"),
        ];
        for i in 0..levels {
            let next = 6 + i;
            let dict = format!(
                "/Subtype /Form /BBox [0 0 16 8] /Resources << /XObject << /A {next} 0 R /B {next} 0 R >> >>"
            );
            objects.push(stream(&dict, calls.as_bytes()));
        }
        objects.push(stream(
            "/Subtype /Form /BBox [0 0 16 8] /Resources << >>",
            b"0 0 16 8 re f",
        ));
        Document::from_bytes_with(
            pdf(&objects),
            Options {
                operations,
                ..Default::default()
            },
        )
        .unwrap()
    }
    let calls = "q .5 0 0 .5 0 0 cm /A Do Q q .5 0 0 .5 8 0 cm /B Do Q";
    let count = 1 + 8 * 7 + 2 * 8;
    let mut exact = open(3, calls, count).renderer();
    exact.render(1, 16).unwrap();
    assert_eq!(exact.stats().operations, count);
    assert!(matches!(
        open(3, calls, count - 1).renderer().render(1, 16),
        Err(Error::Limit("operaciones"))
    ));
    assert!(matches!(
        open(12, "/A Do /B Do /A Do /B Do", 10_000_000)
            .renderer()
            .render(1, 16),
        Err(Error::Limit("operaciones"))
    ));
    let mut unused = open(12, "/A Do", 15).renderer();
    unused.render(1, 16).unwrap();
    assert_eq!(unused.stats().operations, 15);
}
