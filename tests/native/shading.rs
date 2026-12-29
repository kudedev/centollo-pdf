//! Sombreados: funciones, degradados, mallas y parches.
use super::*;

#[test]
fn function_shading_is_invariant_across_tiles() {
    let doc = resources(
        "/Shading <</S 5 0 R>>",
        b"/S sh",
        &[
            b"<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 16 0 8] /Function 6 0 R >>"
                .to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 16 0 8] /Range [0 1 0 1 0 1]",
                b"{ 8 div exch 16 div exch 0 }",
            ),
        ],
    );
    let mut r = doc.renderer();
    let img = r.render(1, 16).unwrap();
    assert_eq!(img[(0, 0)].0, [8, 239, 0]);
    let tile = r.render_region(1, 1., [7, 1, 6, 6]).unwrap();
    for (x, y, c) in tile.enumerate_pixels() {
        assert_eq!(*c, img[(x + 7, y + 1)])
    }
}
/// Bloques cuadráticos con y sin valor absoluto, y bloques de enteros.
/// Todos admiten una versión reducida del programa.
fn long_functions() -> [String; 4] {
    let step = "2 copy dup mul exch dup mul add 4 lt { 2 copy mul 2 mul 3 1 roll dup mul exch dup mul sub neg 4 index add exch 3 index add 3 2 roll 1 add 3 1 roll } if ";
    let quadratic = format!(
        "{{ 0 0 0 {} pop pop 301 div 3 1 roll pop pop dup 1 exch sub 0 }}",
        step.repeat(301)
    );
    let absolute = quadratic.replace("sub neg", "sub neg abs");
    let mut modular = String::from("{ cvi exch cvi exch ");
    for i in 0..400 {
        modular += &format!("dup dup mul {} add 3 2 roll add 997 mod ", 919 * i % 997);
    }
    let tail = [
        "997 div exch 997 div exch 2 copy add 2 div }",
        // El final con saltos no se puede evaluar por columnas.
        "997 div exch 997 div exch 2 copy gt { 2 copy sub } { 0 } ifelse }",
    ];
    let [plain, jumps] = tail.map(|t| format!("{modular}{t}"));
    [quadratic, absolute, plain, jumps]
}
#[test]
fn an_analysed_function_is_kept_reduced_and_gives_the_same_pixels() {
    for (kind, program) in long_functions().iter().enumerate() {
        let document = |domain: &str, options: Options| {
            let bytes = pdf(&[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Shading << /S 5 0 R >> >> >>".to_vec(),
                stream("", b"/S sh"),
                b"<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [-2 2 -2 2] /Matrix [4 0 0 2 8 4] /Function 6 0 R >>".to_vec(),
                stream(
                    &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1]"),
                    program.as_bytes(),
                ),
            ]);
            Document::from_bytes_with(bytes, options).unwrap()
        };
        // Solo la resta sin abs necesita el programa entero al sumar -0,0.
        let domains = if kind < 2 {
            ["-2 2 -2 2", "-0.0 2 -0.0 2"]
        } else {
            ["0 2 0 2", "-0.0 2 -0.0 2"]
        };
        for (signed, domain) in domains.into_iter().enumerate() {
            let doc = document(domain, Options::default());
            let page = doc.renderer().region(1, 8., whole(128, 64)).unwrap();
            let mut r = doc.renderer();
            let mut decoded = vec![];
            for (turn, (x, y)) in [(0, 0), (64, 0), (0, 32), (64, 32)].into_iter().enumerate() {
                let part = Region {
                    x,
                    y,
                    width: 64,
                    height: 32,
                };
                let tile = r.region(1, 8., part).unwrap();
                for (i, j, c) in tile.enumerate_pixels() {
                    assert_eq!(*c, page[(x as u32 + i, y as u32 + j)], "{kind} {domain}");
                }
                decoded.push(r.stats().bytes_decoded);
                if signed == 0 || kind > 0 {
                    assert_eq!(r.program_hits(), turn as u64);
                }
            }
            if signed == 0 || kind > 0 {
                // No se ha vuelto a descomprimir el programa.
                assert!(decoded[3] - decoded[0] < program.len() as u64);
            } else {
                assert!(r.program_hits() < 3, "{:?}", r.stats());
            }
            let hits = r.program_hits();
            r.clear();
            r.region(1, 8., whole(16, 16)).unwrap();
            assert_eq!(r.program_hits(), hits);
        }
        // Sin espacio para guardarlo se analiza cada vez.
        let small = Options {
            cache_bytes: 1024,
            ..Default::default()
        };
        let mut r = document(domains[0], small).renderer();
        for side in [16, 17] {
            r.region(1, 8., whole(side, side)).unwrap();
        }
        assert_eq!(r.program_hits(), 0);
    }
}
#[test]
fn tiny_clipped_gradients_keep_page_coordinates_and_charge_only_their_bounds() {
    let shading = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray
        /Coords [0 0 16 8] /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> >>";
    let full = resources(shading, b"/S sh", &[]);
    // Los detalles del dibujo técnico comparten el degradado, pero sus
    // recortes se desplazan. El último queda fuera de la página.
    let clipped = resources(
        shading,
        b"q 2 1 2 2 re W n /S sh Q q 12 5 2 2 re W n /S sh Q q 20 1 2 2 re W n /S sh Q",
        &[],
    );
    // A mayor escala el mismo recorte se reparte entre varias bandas.
    for scale in [1, 10] {
        let expected = full.renderer().render(1, 16 * scale).unwrap();
        let mut draw = clipped.renderer();
        let image = draw.render(1, 16 * scale).unwrap();
        assert_eq!(draw.stats().calculations, u64::from(8 * scale * scale));
        for (x, y, pixel) in image.enumerate_pixels() {
            let (i, j) = (x / scale, y / scale);
            let visible = ((2..4).contains(&i) && (5..7).contains(&j))
                || ((12..14).contains(&i) && (1..3).contains(&j));
            let color = if visible {
                expected[(x, y)].0
            } else {
                [255; 3]
            };
            assert_eq!(pixel.0, color);
        }
    }
}

#[test]
fn shading_budget_is_exact_and_belongs_to_each_drawing() {
    let bytes = |content: &[u8]| {
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Shading << /S 5 0 R >> >> >>"
                .to_vec(),
            stream("", content),
        ];
        objects.push(
            b"<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 16 0 8] /Function 6 0 R >>"
                .to_vec(),
        );
        objects.push(stream(
            "/FunctionType 4 /Domain [0 16 0 8] /Range [0 1 0 1 0 1]",
            b"{ 8 div exch 16 div exch 2 copy mul }",
        ));
        pdf(&objects)
    };
    let open = |content: &[u8], calculations, threads| {
        let options = Options {
            calculations,
            threads,
            ..Default::default()
        };
        Document::from_bytes_with(bytes(content), options).unwrap()
    };
    let limited =
        |result: Result<_, Error>| matches!(result, Err(Error::Limit("cálculos de sombreado")));
    let default = Options::default().calculations;
    let mut free = open(b"/S sh", default, 1).renderer();
    let expected = free.render(1, 16).unwrap();
    // El coste es el de la función por cada píxel de la superficie.
    let page = free.stats().calculations;
    assert!(page > 0 && page.is_multiple_of(16 * 8));
    for threads in [1, 4] {
        for (content, cost) in [(&b"/S sh"[..], page), (b"/S sh /S sh", 2 * page)] {
            let draw = |calculations| {
                open(content, calculations, threads)
                    .renderer()
                    .render(1, 16)
            };
            assert_eq!(draw(cost).unwrap(), expected);
            assert!(limited(draw(cost - 1)));
        }
        // Cada región es un dibujo con su propio presupuesto. Una página que
        // lo supera entera puede obtenerse por partes con los mismos ajustes.
        let mut r = open(b"/S sh", page / 2, threads).renderer();
        assert!(limited(r.render(1, 16)));
        assert_eq!(r.stats().draws, 0);
        for x in [0, 8] {
            let half = r.render_region(1, 1., [x, 0, 8, 8]).unwrap();
            for (i, j, c) in half.enumerate_pixels() {
                assert_eq!(*c, expected[(x + i, j)]);
            }
        }
        assert_eq!(r.stats().calculations, page);
        assert!(limited(r.render_region(1, 1., [0, 0, 9, 8])));
        // El presupuesto también se aplica dentro de la página, antes de
        // evaluar la función. Cada píxel se muestrea en su posición original.
        let content = b"5 2 4 2 re W n /S sh";
        let cost = page / 16;
        let clipped = open(content, cost, threads)
            .renderer()
            .render(1, 16)
            .unwrap();
        for y in 4..6 {
            for x in 5..9 {
                assert_eq!(clipped[(x, y)], expected[(x, y)]);
            }
        }
        assert!(limited(
            open(content, cost - 1, threads).renderer().render(1, 16)
        ));
    }
}
#[test]
fn mesh_covers_both_triangles() {
    let mut data = vec![];
    for y in [0, 65535u16] {
        for x in [0, 65535u16] {
            data.extend(x.to_be_bytes());
            data.extend(y.to_be_bytes());
            data.extend([(x >> 8) as u8, (y >> 8) as u8, 0]);
        }
    }
    let doc = resources(
        "/Shading <</S 5 0 R>>",
        b"/S sh",
        &[stream(
            "/ShadingType 5 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /VerticesPerRow 2 /Decode [0 16 0 8 0 1 0 1 0 1]",
            &data,
        )],
    );
    let img = doc.renderer().render(1, 16).unwrap();
    assert_eq!(img[(0, 7)].0, [8, 16, 0]);
    assert_eq!(img[(15, 0)].0, [247, 239, 0]);
}
#[test]
fn sampled_and_stitched_gradients_are_continuous() {
    let doc = resources(
        "/Shading <</S 5 0 R>>",
        b"/S sh",
        &[
            b"<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 16 0] /Function 6 0 R>>"
                .to_vec(),
            b"<</FunctionType 3 /Domain[0 1]/Functions[7 0 R 7 0 R]/Bounds[0.5]/Encode[0 1 1 0]>>"
                .to_vec(),
            stream(
                "/FunctionType 0 /Domain[0 1]/Range[0 1]/Size[2]/BitsPerSample 4",
                &[15],
            ),
        ],
    );
    let image = doc.renderer().render(1, 16).unwrap();
    for x in 0..8 {
        assert_eq!(image[(x, 0)], image[(15 - x, 7)]);
        assert_eq!(
            image[(x, 0)].0,
            [((x as f64 + 0.5) / 8. * 255.).round() as u8; 3]
        )
    }
    let doc = resources(
        "/Shading <</S 5 0 R>>",
        b"/S sh",
        &[
            b"<</ShadingType 1 /Domain[0 16 0 8] /ColorSpace /DeviceRGB /Function 6 0 R>>".to_vec(),
            stream(
                "/FunctionType 0 /Domain[0 16 0 8]/Range[0 1 0 1 0 1]/Size[2 2]/BitsPerSample 8",
                &[0, 0, 0, 255, 0, 0, 0, 255, 0, 255, 255, 0],
            ),
        ],
    );
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(0, 0)].0, [8, 239, 0]);
}
#[test]
fn mesh_free_triangle_continuations_match_lattice() {
    let mut regular = vec![];
    let mut points = vec![];
    for y in [0, 65535u16] {
        for x in [0, 65535u16] {
            let mut p = x.to_be_bytes().to_vec();
            p.extend(y.to_be_bytes());
            p.extend([(x >> 8) as u8, (y >> 8) as u8, 0]);
            regular.extend_from_slice(&p);
            points.push(p)
        }
    }
    let render = |params: &str, bytes: &[u8]| {
        resources("/Shading <</S 5 0 R>>",b"/S sh",&[stream(
            &format!("{params} /ColorSpace/DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /Decode[0 16 0 8 0 1 0 1 0 1]"),bytes)])
            .renderer().render(1,64).unwrap()
    };
    let expected = render("/ShadingType 5 /VerticesPerRow 2", &regular);
    for bits in [2, 4, 8] {
        let mut bytes = vec![];
        for (i, p) in points.iter().enumerate() {
            let mut word = u64::from(i == 3);
            for &b in p {
                word = (word << 8) | b as u64
            }
            bytes.extend((word << (8 - bits)).to_be_bytes());
        }
        assert_eq!(
            render(&format!("/ShadingType 4 /BitsPerFlag {bits}"), &bytes),
            expected
        );
    }
}

#[test]
fn shading_pattern_uses_matrix_and_restores_clip() {
    let doc=resources("/Pattern << /P 5 0 R >>", b"/Pattern cs /P scn 4 0 8 8 re f 0 0 1 rg 0 0 2 8 re f", &[
        b"<< /Type /Pattern /PatternType 2 /Matrix [1 0 0 1 4 0] /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 8 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 1 0] /N 1 >> >> >>".to_vec()
    ]);
    let page = doc.renderer().render(1, 16).unwrap();
    assert_eq!(page[(1, 3)].0, [0, 0, 255]);
    assert!(page[(4, 3)].0[0] > 220);
    assert!(page[(11, 3)].0[1] > 220);
    assert_eq!(page[(12, 3)].0, [255; 3]);
}

#[test]
fn patches_interpolate_corners_and_reuse_a_shared_edge() {
    let point = |data: &mut Vec<u8>, (x, y): (u16, u16)| {
        data.extend((x * 10922).to_be_bytes());
        data.extend((y * 21845).to_be_bytes());
    };
    for ty in [6, 7] {
        let draw = |bytes: &[u8]| {
            resources("/Shading << /S 5 0 R >>",b"/S sh",&[
            stream(&format!("/ShadingType {ty} /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 16 0 8 0 1 0 1 0 1]"),bytes)
        ]).renderer().render(1,16)
        };
        let mut bytes = vec![0];
        for v in [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (3, 1),
            (3, 2),
            (3, 3),
            (2, 3),
            (1, 3),
            (0, 3),
            (0, 2),
            (0, 1),
        ] {
            point(&mut bytes, v);
        }
        if ty == 7 {
            for v in [(1, 1), (2, 1), (2, 2), (1, 2)] {
                point(&mut bytes, v);
            }
        }
        bytes.extend([255, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 0]);
        bytes.push(1);
        for v in [
            (4, 3),
            (5, 3),
            (6, 3),
            (6, 2),
            (6, 1),
            (6, 0),
            (5, 0),
            (4, 0),
        ] {
            point(&mut bytes, v);
        }
        if ty == 7 {
            for v in [(4, 1), (4, 2), (5, 2), (5, 1)] {
                point(&mut bytes, v);
            }
        }
        bytes.extend([0, 0, 255, 0, 0, 255]);
        let page = draw(&bytes).unwrap();
        for (x, k) in [(0, 0), (7, 1), (8, 1), (15, 2)] {
            assert!(page[(x, 4)].0[k] > 220, "{ty} {x} {:?}", page[(x, 4)].0);
        }
        assert!(draw(&bytes[..bytes.len() - 1]).is_err());
        bytes[0] = 3;
        assert!(draw(&bytes).is_err());
    }
}

#[test]
fn a_function_is_not_evaluated_outside_the_gradient() {
    // El degradado no se extiende y cubre media página. La función falla en
    // cero, un valor que ningún píxel cubierto alcanza.
    let mut code = String::from("{ dup 900 mul cvi ");
    for i in 0..80 {
        code += &format!("{} mul {} add 997 mod ", 3 + i % 5, 7 * i);
    }
    code += "997 div exch 1 exch div pop dup dup }";
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Shading << /S 5 0 R >> >> >>"
            .to_vec(),
        stream("", b"/S sh"),
        b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 8 0] /Function 6 0 R >>".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
            code.as_bytes(),
        ),
    ];
    let doc = Document::from_bytes(pdf(&objects)).unwrap();
    let image = doc.renderer().render(1, 160).unwrap().as_raw();
    let pixels = image.as_chunks::<3>().0;
    let blank = |x: usize| (0..80).all(|y| pixels[y * 160 + x] == [255; 3]);
    assert!((80..160).all(blank));
    assert!(!(0..80).any(blank));
}

#[test]
fn background_is_applied_only_in_a_shading_pattern() {
    let doc=resources("/Pattern << /P 5 0 R >> /Shading << /G 6 0 R >>",
    b"0 1 0 rg 0 0 16 8 re f /G sh /Pattern cs /P scn 4 0 8 8 re f",&[
        b"<< /Type /Pattern /PatternType 2 /Shading 6 0 R >>".to_vec(),
        b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Background [0 0 1] /Coords [0 0 6 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >> >>".to_vec()
    ]);
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(5, 4)].0, [255, 0, 0]);
    assert_eq!(image[(7, 4)].0, [0, 0, 255]);
    assert_eq!(image[(13, 4)].0, [0, 255, 0]);
}
