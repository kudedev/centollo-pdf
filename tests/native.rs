//! Páginas sintéticas con resultados independientes del motor anterior.
use centollo_pdf::native::{Document, Error, Format, Options, Region, Renderer, Session};
mod support;
use support::*;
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
fn shared_surfaces_follow_document_lifetime_and_isolate_revisions() {
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let barrier = std::sync::Barrier::new(8);
    let results = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    let mut r = doc.renderer();
                    barrier.wait();
                    let image = r.render(1, 768).unwrap();
                    (r.stats(), image)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().map(|(stats, _)| stats.draws).sum::<u64>(), 1);
    assert_eq!(
        results
            .iter()
            .map(|(stats, _)| stats.shared_hits)
            .sum::<u64>(),
        7
    );
    let mut other = Document::from_bytes(scene(&[PAINT], false))
        .unwrap()
        .renderer();
    assert_eq!(other.render(1, 768).unwrap(), results[0].1);
    assert_eq!(other.stats().shared_hits, 0);
    drop(results);
    let mut r = doc.renderer();
    r.render(1, 768).unwrap();
    assert_eq!(r.stats().draws, 1);
}

#[test]
fn shared_handles_scoped_caches_and_stride() {
    fn shared<T: Send + Sync + 'static>() {}
    shared::<Document>();
    shared::<Session>();
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let a = doc.session();
    let b = doc.session();
    a.cancel();
    let pool: Vec<_> = [a, b]
        .into_iter()
        .map(|s| {
            std::thread::spawn(move || {
                let mut r = s.renderer();
                let rgb = r.render(1, 16).unwrap();
                assert_eq!(r.render(1, 16).unwrap(), rgb);
                assert_eq!(r.stats().cache_hits, 1);
                let mut rows = [42; 8 * 65];
                rgb.write_to(&mut rows, 65, Format::Rgba).unwrap();
                assert_eq!(&rows[..4], &[255, 0, 0, 255]);
                assert!(rows.chunks(65).all(|row| row[64] == 42));
                assert!(rgb.write_to(&mut rows, 63, Format::Rgba).is_err());
                rgb
            })
        })
        .collect();
    let mut values = pool.into_iter().map(|t| t.join().unwrap());
    assert_eq!(values.next(), values.next());
}
#[test]
fn document_retains_snapshot_after_changes() {
    for mode in 0..4 {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("original.pdf");
        std::fs::write(&p, scene(&[PAINT], false)).unwrap();
        let doc = Document::open(&p).unwrap();
        match mode {
            0 => std::fs::write(&p, scene(&[b"0 g 0 0 10 5 re f"], false)).unwrap(),
            1 => {
                std::fs::rename(&p, d.path().join("old")).unwrap();
                std::fs::write(&p, b"otro").unwrap()
            }
            2 => std::fs::File::create(&p).unwrap().set_len(0).unwrap(),
            _ => std::fs::remove_file(&p).unwrap(),
        }
        let mut r = doc.renderer();
        assert_eq!(r.render(1, 16).unwrap()[(5, 6)].0, [0, 255, 0]);
        assert_eq!(
            r.render_region(1, 1., [5, 6, 1, 1]).unwrap()[(0, 0)].0,
            [0, 255, 0]
        );
    }
}
#[test]
fn limits_and_unsupported_are_not_blank_successes() {
    let doc = Document::from_bytes(scene(&[b"/Unknown NewOperator"], false)).unwrap();
    assert!(matches!(
        doc.renderer().render(1, 16),
        Err(Error::Unsupported(_))
    ));
    let doc = Document::from_bytes_with(
        scene(&[PAINT], false),
        Options {
            surface_bytes: 2048,
            ..Default::default()
        },
    )
    .unwrap();
    let mut r = doc.renderer();
    assert!(matches!(r.render(1, 512), Err(Error::Limit(_))));
    assert!(
        r.region(
            1,
            1.,
            Region {
                x: u64::MAX,
                y: 0,
                width: 1,
                height: 1
            }
        )
        .is_err()
    );
    assert!(r.render(1, 8).is_ok());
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
#[cfg(feature = "fonts")]
fn text_and_baseline_shift() {
    let doc = Document::from_bytes(
        include_bytes!("../vendor/tests/pdfs/custom/text_with_rise.pdf").to_vec(),
    )
    .unwrap();
    assert_eq!(doc.text(1).unwrap().trim(), "NormalElevadoBajo");
    let page = doc.renderer().render(1, 792).unwrap();
    assert!(
        page.enumerate_pixels()
            .any(|(x, y, p)| x > 72 && y > 50 && y < 80 && p.0[0] < 180)
    );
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
fn resources(res: &str, content: &[u8], extra: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Resources << {res} >> /Contents 4 0 R >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend_from_slice(extra);
    Document::from_bytes(pdf(&objects)).unwrap()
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
#[cfg(feature = "jpeg")]
#[test]
fn jpeg_tiles_keep_their_clip_order_and_decoding_budget() {
    // JPEG gris de 256 × 128. Un DC inicial y 511 bloques sin cambios.
    let mut jpg = vec![255, 216, 255, 219, 0, 67, 0];
    jpg.extend([192; 64]);
    jpg.extend([255, 192, 0, 11, 8, 0, 128, 1, 0, 1, 1, 17, 0]);
    jpg.extend([255, 196, 0, 21, 0, 1, 1]);
    jpg.extend([0; 14]);
    jpg.extend([0, 3]);
    jpg.extend([255, 196, 0, 20, 16, 1]);
    jpg.extend([0; 15]);
    jpg.extend([0, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0, 160]);
    jpg.extend([0; 127]);
    jpg.extend([15, 255, 217]);
    let header = "/Type/XObject/Subtype/Image/Filter/DCTDecode/ColorSpace/DeviceGray/Width 256/Height 128/BitsPerComponent 8";
    let content =
        b"q 16 0 0 8 0 0 cm /A Do Q q 4 0 8 8 re W n 16 0 0 8 0 0 cm /B Do Q 1 0 0 rg 7 0 2 8 re f";
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 16 8]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</XObject<</A 5 0 R/B 6 0 R>>>>/Contents 4 0 R>>"
            .to_vec(),
        stream("", content),
        stream(header, &jpg),
        stream(&format!("{header}/Decode[1 0]"), &jpg),
    ]);
    let render = |threads, decoded_bytes| {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                threads,
                decoded_bytes,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let pixels = r.render(1, 512)?;
        Ok::<_, Error>((pixels, r.stats().bytes_decoded))
    };
    let (a, bytes) = render(1, 1 << 20).unwrap();
    let (b, charged) = render(4, bytes).unwrap();
    assert!(a == b);
    assert_eq!(charged, bytes);
    assert!(b[(10, 30)].0[0] > 200);
    assert!(b[(160, 30)].0[0] < 50);
    assert_eq!(b[(250, 30)].0, [255, 0, 0]);
    assert_eq!(b[(510, 30)], b[(10, 30)]);
    assert!(matches!(render(4, bytes - 1), Err(Error::Limit(_))));
}

#[cfg(feature = "flate")]
#[test]
fn predicted_images_stream_within_surface_and_decoding_budgets() {
    let pixels: Vec<_> = (0..256 * 257).map(|p| (p * 13 + p / 257) as u8).collect();
    let mut encoded = vec![];
    let mut prev = [0u8; 257];
    for row in pixels.as_chunks::<257>().0 {
        encoded.push(2);
        encoded.extend(row.iter().zip(prev).map(|(x, y)| x.wrapping_sub(y)));
        prev.copy_from_slice(row);
    }
    let desc = "/Type /XObject /Subtype /Image /Width 257 /Height 256 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let filter = "/Filter [/FlateDecode] /DecodeParms [<< /Predictor 15 /Columns 257 >>]";
    for matrix in ["32 0 0 32 0 0", "227 0 0 223 -94 -120"] {
        let body = format!("{matrix} cm /I Do");
        let data = |extra: &str, bytes: &[u8]| {
            pdf(&[
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/MediaBox[0 0 32 32]/Count 1/Kids[3 0 R]>>".to_vec(),
                b"<</Type/Page/Parent 2 0 R/Resources<</XObject<</I 5 0 R>>>>/Contents 4 0 R>>"
                    .to_vec(),
                stream("", body.as_bytes()),
                stream(&format!("{desc} {extra}"), bytes),
            ])
        };
        let expected = Document::from_bytes(data("", &pixels))
            .unwrap()
            .renderer()
            .render(1, 32)
            .unwrap();
        let render = |bytes: &[u8], decoded_bytes| {
            Document::from_bytes_with(
                data(filter, &stored(bytes)),
                Options {
                    surface_bytes: 32 << 10,
                    decoded_bytes,
                    ..Default::default()
                },
            )
            .unwrap()
            .renderer()
            .render(1, 32)
        };
        let budget = (body.len() + encoded.len()) as u64;
        assert_eq!(render(&encoded, budget).unwrap(), expected);
        assert!(matches!(render(&encoded, budget - 1), Err(Error::Limit(_))));
        assert!(render(&encoded[..encoded.len() - 258], budget).is_err());
        assert!(render(&encoded[..encoded.len() - 1], budget).is_err());
    }
}
#[test]
fn gray_samples_respect_row_padding_and_decode() {
    let doc = sample_image(
        "/Width 3 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Decode [1 0]",
        &[0xa0, 0x40],
    );
    let im = doc.renderer().render(1, 16).unwrap();
    assert_eq!(im[(0, 1)].0, [0; 3]);
    assert_eq!(im[(8, 1)].0, [255; 3]);
    assert_eq!(im[(0, 7)].0, [255; 3]);
    assert_eq!(im[(8, 7)].0, [0; 3]);
}

#[test]
fn optional_image_codecs() {
    for (enabled, name, data) in [
        (
            cfg!(feature = "jpeg"),
            "DCTDecode",
            include_bytes!("data/rgb.jpg").as_slice(),
        ),
        (
            cfg!(feature = "jpeg2000"),
            "JPXDecode",
            include_bytes!("data/rgb.jp2").as_slice(),
        ),
    ] {
        let result = sample_image(
            &format!(
                "/Width 4 /Height 3 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /{name}"
            ),
            data,
        )
        .renderer()
        .render(1, 16);
        if enabled {
            let p = result.unwrap()[(8, 4)].0;
            assert!(p[0].abs_diff(220) <= 2 && p[1].abs_diff(52) <= 2 && p[2].abs_diff(68) <= 2);
        } else {
            assert!(matches!(result, Err(Error::Unsupported(_))))
        }
    }
}
#[cfg(feature = "ccitt")]
#[test]
fn group_four_white_line() {
    let doc = sample_image(
        "/Width 8 /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /CCITTFaxDecode /DecodeParms << /Columns 8 /Rows 1 /EndOfBlock false /K -1 /BlackIs1 true >>",
        &[0x80],
    );
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(8, 4)].0, [0; 3]);
}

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
fn whole(width: u32, height: u32) -> Region {
    Region {
        x: 0,
        y: 0,
        width,
        height,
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
fn isolated_group_applies_opacity_once_and_reuses_cell() {
    let doc = resources(
        "/XObject <</L 5 0 R>> /ExtGState << /G << /ca 0.5 >> >>",
        b"/G gs /L Do 1 0 0 1 8 0 cm /L Do",
        &[stream(
            "/Type /XObject /Subtype /Form /Group << /S /Transparency /I true >> /Resources << >> /BBox [0 0 8 8]",
            b"1 0 0 rg 0 0 6 8 re f 4 0 4 8 re f",
        )],
    );
    let mut r = doc.renderer();
    let img = r.render(1, 16).unwrap();
    assert_eq!(img[(1, 1)].0, [255, 128, 128]);
    assert_eq!(img[(1, 1)], img[(4, 1)]);
    assert_eq!(img[(1, 1)], img[(14, 1)]);
    assert_eq!(r.stats().layer_hits, 1);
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

#[cfg(feature = "fonts")]
#[test]
fn simple_text_document_from_consumer() {
    let doc = Document::from_bytes(
        include_bytes!("../vendor/tests/pdfs/custom/text_with_rise.pdf").to_vec(),
    )
    .unwrap();
    let img = doc.renderer().render(1, 256).unwrap();
    assert_eq!(img.dimensions(), (198, 256));
    assert!(img.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    assert!(!doc.text(1).unwrap().trim().is_empty())
}
#[test]
fn stencils_inline_bytes_and_stream_boundaries() {
    let data = b"q 0 0 1 rg 16 0 0 8 0 0 cm BI /W 2 /H 1 /IM true ID \x40 EI Q";
    let whole = Document::from_bytes(scene(&[data], false))
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(whole[(0, 1)].0, [0, 0, 255]);
    assert_eq!(whole[(10, 1)].0, [255; 3]);
    // Los datos de la imagen, entre ID y EI, forman parte de un solo operador.
    let find = |key: &[u8]| data.windows(2).position(|w| w == key).unwrap();
    let samples = find(b"ID") + 2..find(b"EI");
    for i in boundaries(data)
        .into_iter()
        .filter(|i| !samples.contains(i))
    {
        let (a, b) = data.split_at(i);
        let doc = Document::from_bytes(scene(&[a, b], true)).unwrap();
        assert_eq!(whole, doc.renderer().render(1, 16).unwrap());
    }
    let doc = resources(
        "",
        b"16 0 0 8 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 ID  EI EI",
        &[],
    );
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(3, 4)].0, *b" EI");
}
#[test]
fn aligned_soft_mask_repeats_the_correct_rows_and_columns() {
    let doc = resources(
        "/XObject <</I 5 0 R>>",
        b"16 0 0 8 0 0 cm /I Do",
        &[
            stream(
                "/Subtype/Image /Width 4 /Height 6 /ColorSpace/DeviceRGB /BitsPerComponent 8 /SMask 6 0 R",
                &[0; 4 * 6 * 3],
            ),
            stream(
                "/Subtype/Image /Width 2 /Height 2 /ColorSpace/DeviceGray /BitsPerComponent 8",
                &[0, 64, 128, 255],
            ),
        ],
    );
    let image = doc.renderer().render(1, 16).unwrap();
    for y in 0..8 {
        for x in 0..16 {
            assert_eq!(
                image[(x, y)].0,
                [[[255, 191], [127, 0]][y as usize / 4][x as usize / 8]; 3]
            );
        }
    }
}

#[test]
fn soft_mask_removes_matte() {
    let doc = resources(
        "/XObject <</I 5 0 R>>",
        b"16 0 0 8 0 0 cm /I Do",
        &[
            stream(
                "/Subtype/Image /Width 1 /Height 1 /ColorSpace/DeviceRGB /BitsPerComponent 8 /SMask 6 0 R",
                &[128, 0, 0],
            ),
            stream(
                "/Subtype/Image /Width 1 /Height 1 /ColorSpace/DeviceGray /BitsPerComponent 8 /Matte [0 0 0]",
                &[128],
            ),
        ],
    );
    assert_eq!(
        doc.renderer().render(1, 16).unwrap()[(3, 4)].0,
        [255, 127, 127]
    );
}

#[test]
fn outlines_links_and_widget_appearances() {
    use centollo_pdf::native::Destination;
    let doc=Document::from_bytes(pdf(&[
 b"<< /Type/Catalog /Pages 2 0 R /Outlines << /First 6 0 R >> >>".to_vec(),
 b"<< /Type/Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
 b"<< /Type/Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
 b"<< /Subtype /Link /Rect [2 1 4 3] /Border [0 0 0] /A << /S /URI /URI (https://example.org/) >> >>".to_vec(),
 b"<< /Subtype /Widget /Rect [0 4 8 8] /AP << /N << /Yes 7 0 R >> >> /AS /Yes >>".to_vec(),
 b"<< /Title <FEFF004100F1> /Dest [3 0 R /Fit] >>".to_vec(),
 stream("/Type /XObject /Subtype /Form /BBox [10 10 30 30] /Resources << >>",b"1 0 0 rg 10 10 20 20 re f")
 ])).unwrap();
    let marks = doc.bookmarks().unwrap();
    assert_eq!(marks[0].title, "Añ");
    let Some(Destination::Page(id)) = marks[0].destination else {
        panic!()
    };
    assert_eq!(doc.page_number(id).unwrap(), 1);
    let ann = doc.annotations(1).unwrap();
    assert_eq!(ann[0].bounds, [2., 5., 4., 7.]);
    assert!(ann[1].has_appearance);
    assert_eq!(
        ann[0].destination,
        Some(Destination::Uri("https://example.org/".to_owned()))
    );
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(4, 2)].0, [255, 0, 0]);
    assert_eq!(image[(3, 6)].0, [255; 3]);
}

#[test]
fn preview_tiles_generation_and_reuse() {
    use centollo_pdf::native::Viewport;
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let s = doc.session();
    let mut r = s.renderer();
    r.render(1, 256).unwrap();
    let view = Viewport {
        page: 1,
        scale: 64.,
        visible: Region {
            x: 40,
            y: 30,
            width: 800,
            height: 450,
        },
        focus: [795, 317],
        tile_side: 256,
    };
    let stale = s
        .request(Viewport {
            focus: [0, 0],
            ..view
        })
        .unwrap();
    let duplicate = s.request(view).unwrap();
    let req = s.request(view).unwrap();
    assert!(duplicate.is_current());
    assert!(matches!(
        r.viewport(&stale, |_| panic!()),
        Err(Error::Cancelled)
    ));
    let mut parts = vec![];
    r.viewport(&req, |p| parts.push(p)).unwrap();
    assert_eq!(parts.len(), 9);
    assert!(parts[0].preview);
    assert_eq!((parts[1].region.x, parts[1].region.y), (768, 256));
    let whole = doc.renderer().render(1, 1024).unwrap();
    for part in &parts[1..] {
        for (x, y, p) in part.image.enumerate_pixels() {
            assert_eq!(
                *p,
                whole[(x + part.region.x as u32, y + part.region.y as u32)]
            );
        }
    }
    let mut count = 0;
    r.viewport(&duplicate, |p| {
        assert!(!p.preview);
        count += 1
    })
    .unwrap();
    assert_eq!(count, 8);
    assert_eq!(r.stats().cache_hits, 8);
    assert!(matches!(
        r.viewport(&req, |_| s.cancel()),
        Err(Error::Cancelled)
    ));
    assert!(r.cached_pixel_bytes() > 0);
    r.clear();
    assert_eq!(r.cached_pixel_bytes(), 0);
}

#[test]
fn image_cache_is_reused_and_cleared_between_tiles() {
    let doc = sample_image(
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
        &[12, 34, 56],
    );
    let mut r = doc.renderer();
    for i in [0, 4, 8] {
        let tile = r.render_region(1, 1., [i, 0, 4, 4]).unwrap();
        assert_eq!(tile[(1, 1)].0, [12, 34, 56]);
    }
    assert_eq!(r.stats().image_hits, 2);
    assert_eq!(r.cached_image_bytes(), 4);
    r.clear();
    assert_eq!(r.cached_image_bytes(), 0);
}
#[cfg(feature = "fonts")]
#[test]
fn cid_mapping_actual_text_and_selection() {
    let doc=resources("/Font << /F 5 0 R >>",b"BT /F 4 Tf 1 2 Td <0001> Tj /Span << /ActualText <FEFF00F1> >> BDC <0002> Tj EMC ET",&[
 b"<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
 b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /W [1 [500 700]] >>".to_vec(),
 stream("",b"1 beginbfrange <0001> <0002> <0041> endbfrange")]);
    let t = doc.text_page(1).unwrap();
    assert_eq!(t.content, "Añ\n");
    let query = t.find("ñ");
    assert_eq!(query[0], 1..3);
    let hit = t.selection(query[0].clone()).next().unwrap();
    assert_eq!(hit.quad[0][0], 3.);
    assert_eq!(doc.renderer().render(1, 16).unwrap().width(), 16);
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
fn palette_expands_before_box_filter_and_bilinear_preserves_alpha() {
    let doc = sample_image(
        "/Width 4 /Height 1 /BitsPerComponent 2 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /Decode [3 0]",
        &[0x1b],
    );
    let img = doc.renderer().render(1, 16).unwrap();
    assert_eq!(img[(0, 1)].0, [255, 255, 0]);
    assert_eq!(img[(6, 1)].0, [0, 0, 255]);
    assert_eq!(doc.renderer().render(1, 2).unwrap()[(0, 0)].0, [128; 3]);
    let doc = sample_image(
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Mask [0 0 0 0 255 255] /Interpolate true",
        &[255, 0, 0, 0, 0, 255],
    );
    let mut renderer = doc.renderer();
    let img = renderer.render(1, 16).unwrap();
    assert_eq!(img[(0, 0)].0, [255, 0, 0]);
    assert_eq!(img[(7, 0)].0, [255, 112, 112]);
    assert_eq!(img[(15, 0)].0, [255; 3]);
    let tile = renderer.render_region(1, 1., [6, 0, 4, 8]).unwrap();
    for (x, y, color) in tile.enumerate_pixels() {
        assert_eq!(*color, img[(6 + x, y)])
    }
}
#[test]
fn origins_rotation_and_user_unit_round_trip() {
    for (angle, origin) in [
        (0, [10., 60.]),
        (90, [10., 20.]),
        (180, [100., 20.]),
        (270, [100., 60.]),
    ] {
        let doc=Document::from_bytes(pdf(&[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            format!("<</Type/Pages/MediaBox[-50 -30 200 300]/Rotate {angle}/CropBox[10 20 100 60]/Count 1/Kids[3 0 R]>>").into_bytes(),
            b"<</Type/Page/Parent 2 0 R/UserUnit 2>>".to_vec()
        ])).unwrap();
        let loc = doc.geometry(1).unwrap();
        assert_eq!(
            loc.size,
            if angle % 180 == 0 {
                [180., 80.]
            } else {
                [80., 180.]
            }
        );
        assert_eq!(loc.to_view(origin), [0., 0.]);
        let p = [47.25, 36.75];
        assert_eq!(loc.to_pdf(loc.to_view(p)).unwrap(), p);
    }
}
#[test]
fn ignores_extensions_only_inside_bx_ex() {
    let doc = Document::from_bytes(scene(&[b"BX /X 42 Foo BX Bar EX EX ", PAINT], true)).unwrap();
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(0, 0)].0, [255, 0, 0]);
}
#[test]
#[cfg(feature = "fonts")]
fn rotated_clipping_text_collects_multiple_runs_and_strokes() {
    let r = "/Font << /F 5 0 R >>";
    let font = [b"<</Type/Font /Subtype/Type1 /BaseFont/Helvetica>>".to_vec()];
    let doc=resources(r,b"BT /F 4 Tf 7 Tr 0 1 -1 0 5 1 Tm (M) Tj 0 1 -1 0 13 1 Tm [(M) 10] TJ ET 1 0 0 rg 0 0 16 8 re f",&font);
    let im = doc.renderer().render(1, 160).unwrap();
    assert_eq!(im[(0, 0)].0, [255; 3]);
    for x in [0..80, 80..160] {
        assert!(
            im.enumerate_pixels()
                .any(|(i, _, v)| x.contains(&i) && v.0 == [255, 0, 0])
        );
    }
    let doc = resources(r, b"0 0 1 RG 0.1 w BT /F 6 Tf 1 Tr 1 1 Td (M) Tj ET", &font);
    let im = doc.renderer().render(1, 160).unwrap();
    assert!(
        im.enumerate_pixels()
            .any(|(_, _, p)| p.0[2] == 255 && p.0[0] < 100)
    );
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
#[cfg(feature = "fonts")]
fn differences_and_tounicode_use_separate_maps() {
    let doc=resources("/Font << /F 5 0 R >>",b"BT /F 6 Tf 1 1 Td (AB) Tj ET",&[
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding<</BaseEncoding/WinAnsiEncoding/Differences[65 /ntilde /C]>>/ToUnicode 6 0 R>>".to_vec(),
        stream("",b"1 beginbfchar <42> <0058> endbfchar")
    ]);
    let reference = resources(
        "/Font << /F 5 0 R >>",
        b"BT /F 6 Tf 1 1 Td <F143> Tj ET",
        &[b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_vec()],
    );
    assert_eq!(doc.text(1).unwrap(), "ñX\n");
    assert_eq!(
        doc.renderer().render(1, 320).unwrap(),
        reference.renderer().render(1, 320).unwrap()
    );
}

#[test]
fn embedded_jbig2_monochrome() {
    // Dos páginas generadas con los valores de fondo opuestos. El segmento
    // de información contiene dimensiones, resolución, banderas y franjas.
    for (flags, value) in [(0, 255), (4, 0)] {
        let mut bytes = vec![0, 0, 0, 1, 48, 0, 1, 0, 0, 0, 19];
        for field in [8u32, 2, 0, 0] {
            bytes.extend(field.to_be_bytes())
        }
        bytes.extend([flags, 0, 0]);
        bytes.extend([0, 0, 0, 2, 49, 0, 1, 0, 0, 0, 0]);
        let mut file = b"\x97JB2\r\n\x1a\n\x01\0\0\0\x01".to_vec();
        file.extend_from_slice(&bytes);
        file.extend([0, 0, 0, 3, 51, 0, 0, 0, 0, 0, 0]);
        for source in [&bytes, &file] {
            let doc = sample_image(
                "/Width 8 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
                source,
            );
            let result = doc.renderer().render(1, 16);
            if cfg!(feature = "jbig2") {
                let image = result.unwrap();
                assert!(image.enumerate_pixels().all(|(_, _, p)| p.0 == [value; 3]));
            } else {
                assert!(matches!(result, Err(Error::Unsupported(_))))
            }
        }
        let wrong = sample_image(
            "/Width 9 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
            &file,
        );
        assert!(wrong.renderer().render(1, 16).is_err());
    }
}
#[test]
fn label_ranges_and_named_destinations_without_drawing() {
    let doc=Document::from_bytes(pdf(&[
        b"<< /Type/Catalog /Pages 2 0 R /PageLabels 7 0 R /Names <</Dests 10 0 R>> /Dests <</legacy [5 0 R/Fit]>>>>".to_vec(),
        b"<</Type/Pages/Count 4/Kids[3 0 R 4 0 R 5 0 R 6 0 R]/MediaBox[0 0 1 1]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Kids[8 0 R 9 0 R]>>".to_vec(),
        b"<</Limits[0 0]/Nums[0 <</S/r/St 4/P(Anexo )>>]>>".to_vec(),
        b"<</Limits[2 3]/Nums[2 <</S/A/St 28>> 3 <</P<FEFF00DA>>>]>>".to_vec(),
        b"<</Kids[11 0 R]>>".to_vec(),
        b"<</Limits[(fn)(fn)]/Names[(fn)<</D[6 0 R/XYZ null null 2]>>]>>".to_vec(),
    ])).unwrap();
    assert_eq!(
        [1, 2, 3, 4].map(|n| doc.page_label(n).unwrap()),
        ["Anexo iv", "Anexo v", "BB", "Ú"]
    );
    for (name, page) in [("legacy", 3), ("fn", 4)] {
        let id = doc.named_destination(name).unwrap().unwrap();
        assert_eq!(doc.page_number(id).unwrap(), page);
    }
    assert!(doc.named_destination("missing").unwrap().is_none());
    assert!(matches!(doc.page_label(0), Err(Error::Page(0))));
    let bytes = scene(&[PAINT], false);
    let doc = Document::from_bytes(bytes.clone()).unwrap();
    assert_eq!(doc.page_label(1).unwrap(), "1");
    assert_eq!(doc.source_len(), bytes.len() as u64);
    let mut result = [0; 5];
    doc.read_at(0, &mut result).unwrap();
    assert_eq!(&result, b"%PDF-");
    assert!(doc.read_at(doc.source_len(), &mut result).is_err());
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

#[test]
fn layer_views_keep_their_own_paint_and_annotations() {
    let a=layers(b"/OC /Ink BDC 1 0 0 rg 0 0 4 8 re f /OC /Paper BDC 4 0 4 8 re f EMC EMC /OC /Both BDC 0 0 1 rg 8 0 4 8 re f EMC /A Do");
    let list = a.layers().unwrap();
    assert_eq!(list[0].name, "Tinta");
    assert!(!list[0].visible && list[1].visible);
    let b = a.with_layer(list[0].id, true).unwrap();
    let c = b.with_layer(list[1].id, false).unwrap();
    let mut r = a.renderer();
    let blank = r.render(1, 16).unwrap();
    assert!(blank.enumerate_pixels().all(|(_, _, p)| p.0 == [255; 3]));
    assert!(!a.annotations(1).unwrap()[0].visible);
    assert!(b.annotations(1).unwrap()[0].visible);
    let mut view = b.renderer();
    let painted = view.render(1, 16).unwrap();
    assert_eq!(
        [1, 5, 9, 13].map(|x| painted[(x, 2)].0),
        [[255, 0, 0], [255, 0, 0], [0, 0, 255], [0; 3]]
    );
    assert_eq!(
        view.render_region(1, 2., [16, 0, 6, 6]).unwrap()[(0, 1)].0,
        [0, 0, 255]
    );
    let partial = c.renderer().render(1, 16).unwrap();
    assert_eq!(
        [1, 5, 9, 13].map(|x| partial[(x, 2)].0),
        [[255, 0, 0], [255; 3], [255; 3], [0; 3]]
    );
    assert_eq!(blank, r.render(1, 16).unwrap());
}

#[test]
fn membership_dictionaries_follow_expressions_and_ignore_missing_groups() {
    // El grupo 5 está visible y el 6 oculto. El 9 no existe y el 7 no está declarado.
    let shown = |membership: &str| {
        let doc = Document::from_bytes(pdf(&[
            b"<</Type/Catalog/Pages 2 0 R/OCProperties <</OCGs[5 0 R 6 0 R]/D <</OFF[6 0 R]>>>>>>".to_vec(),
            b"<</Type/Pages/MediaBox[0 0 16 8]/Count 1/Kids[3 0 R]>>".to_vec(),
            format!("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Properties<</M {membership}>>>>>>").into_bytes(),
            stream("", b"/OC /M BDC 0 0 16 8 re f EMC"),
            b"<</Type/OCG/Name(A)>>".to_vec(),
            b"<</Type/OCG/Name(B)>>".to_vec(),
            b"<</Type/OCG/Name(C)>>".to_vec(),
            b"[/Or 6 0 R [/Not 6 0 R]]".to_vec(),
        ]))
        .unwrap();
        doc.renderer().render(1, 16).map(|p| p[(3, 3)].0 == [0; 3])
    };
    for (membership, expected) in [
        ("/VE [/And 5 0 R [/Not 6 0 R]]", true),
        ("/VE [/Or 6 0 R [/Not 5 0 R]]", false),
        ("/VE [/And 5 0 R 6 0 R]", false),
        ("/VE [/And 5 0 R 8 0 R]", true),
        // VE tiene prioridad sobre OCGs y P.
        ("/VE [/Not 6 0 R] /OCGs [6 0 R] /P /AllOn", true),
        // Una expresión mal formada no oculta nada.
        ("/VE [/Not 5 0 R 6 0 R]", true),
        ("/VE [/Xor 6 0 R]", true),
        ("/P /AllOff", true),
        ("/OCGs [] /P /AnyOff", true),
        ("/OCGs [null 9 0 R]", true),
        ("/OCGs [null 9 0 R 6 0 R]", false),
        ("/OCGs [null 5 0 R] /P /AllOn", true),
        ("/OCGs 6 0 R", false),
    ] {
        let found = shown(&format!("<</Type/OCMD {membership}>>")).unwrap();
        assert_eq!(found, expected, "{membership}");
    }
    // Un grupo sin declarar o de otro tipo no es contenido opcional.
    assert!(shown("7 0 R").unwrap() && shown("<</MCID 1>>").unwrap());
    let deep = format!(
        "<</Type/OCMD/VE {}5 0 R{}>>",
        "[/Not ".repeat(40),
        "]".repeat(40)
    );
    assert!(matches!(shown(&deep), Err(Error::Limit(_))));
}

#[test]
#[cfg(feature = "fonts")]
fn hidden_text_advances_without_appearing_in_search_or_paint() {
    let a = layers(b"BT /F 6 Tf 0 1 Td /OC /Ink BDC (X) Tj EMC (Y) Tj ET");
    let b = a.with_layer(a.layers().unwrap()[0].id, true).unwrap();
    assert_eq!(a.text(1).unwrap(), "Y\n");
    assert_eq!(b.text(1).unwrap(), "XY\n");
    let glyph = |d: &Document| d.text_page(1).unwrap().glyphs.pop().unwrap().quad;
    assert_eq!(glyph(&a), glyph(&b));
    assert_ne!(
        a.renderer().render(1, 160).unwrap(),
        b.renderer().render(1, 160).unwrap()
    );
}
#[test]
#[cfg(feature = "fonts")]
fn type3_colored_and_stencil_glyphs_keep_state_across_tiles() {
    let doc=resources("/Font<</F 5 0 R>>",
      b"q 0 0 11 8 re W n 1 0 0 rg BT /F 8 Tf 1 0 Td [(A) -125 (B)] TJ ET Q",
      &[b"<</Type/Font/Subtype/Type3/FontBBox[0 0 500 1000]/FontMatrix[.001 0 0 .001 0 0]/FirstChar 65/LastChar 66/Widths[1000 500]/Encoding<</Differences[65/A/B]>>/CharProcs<</A 6 0 R/B 7 0 R>>/Resources<</XObject<</Box 8 0 R>>>>/ToUnicode 9 0 R>>".to_vec(),
      stream("",b"1000 0 d0 0 0 1 rg /Box Do"),
      stream("",b"500 0 0 0 500 1000 d1 0 0 500 1000 re f"),
      stream("/Subtype/Form/BBox[0 0 500 1000]",b"0 0 500 1000 re f"),
      stream("",b"1 beginbfchar <41> <00D1> endbfchar")]);
    let text = doc.text_page(1).unwrap();
    assert_eq!(text.content, "ÑB\n");
    assert_eq!(text.glyphs[1].quad[0][0], 10.);
    let mut r = doc.renderer();
    let img = r.render(1, 16).unwrap();
    assert_eq!(img[(2, 3)].0, [0, 0, 255]);
    assert_eq!(img[(6, 3)].0, [255; 3]);
    assert_eq!(img[(10, 3)].0, [255, 0, 0]);
    assert_eq!(img[(11, 3)].0, [255; 3]);
    let tile = r.render_region(1, 2., [19, 1, 6, 5]).unwrap();
    assert_eq!(tile[(1, 0)].0, [255, 0, 0]);
    assert_eq!(tile[(4, 0)].0, [255; 3]);
}
#[test]
#[cfg(feature = "fonts")]
fn identity_v_uses_vertical_origins_and_tj_displacements() {
    let doc=resources("/Font << /F 5 0 R >>",b"BT /F 2 Tf 8 8 Td [<0001> 250 <0002>] TJ <00030004> Tj ET",&[
        b"<< /Subtype /Type0 /Encoding /Identity-V /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /DW 500 /DW2 [750 -750] /W2 [1 [-1000 500 800] 2 3 -500 250 800] >>".to_vec(),
        stream("",b"1 beginbfrange <0001> <0004> <0041> endbfrange")]);
    let t = doc.text_page(1).unwrap();
    assert_eq!(t.content, "ABCD\n");
    assert_eq!(doc.reading_page(1).unwrap().content, t.content);
    for (g, (x, y)) in t
        .glyphs
        .iter()
        .zip([(7., 0.), (7.5, 2.5), (7.5, 3.5), (7.5, 4.4)])
    {
        let [a, b] = g.quad[3];
        assert!((a - x).abs() < 1e-6 && (b - y).abs() < 1e-6, "{a},{b}");
    }
    let mut r = doc.renderer();
    let page = r.render(1, 320).unwrap();
    let tile = r.render_region(1, 20., [130, 0, 50, 160]).unwrap();
    assert!(tile.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    for (x, y, p) in tile.enumerate_pixels() {
        assert_eq!(*p, page[(x + 130, y)]);
    }
}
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
    let cmyk = include_bytes!("../assets/icc/CGATS001Compat-v2-micro.icc");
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
fn directional_prefetch_and_budget_pressure() {
    use centollo_pdf::native::{Direction, Viewport};
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 512 512]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 5 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 5 0 R>>".to_vec(),
        stream("", b"1 0 0 rg 0 0 512 512 re f"),
    ]);
    for capacity in [0, 32 << 20] {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                cache_bytes: capacity,
                ..Default::default()
            },
        )
        .unwrap();
        let s = doc.session();
        let mut r = s.renderer();
        let view = Viewport {
            page: 1,
            scale: 1.,
            visible: Region {
                x: 0,
                y: 0,
                width: 256,
                height: 256,
            },
            focus: [8, 8],
            tile_side: 256,
        };
        let first = s.request(view).unwrap();
        assert!(!r.prefetch_motion(&first, 0.).unwrap());
        assert!(!r.prefetch_motion(&first, -150.).unwrap());
        assert_eq!(r.prefetch_motion(&first, 150.).unwrap(), capacity != 0);
        assert!(!r.prefetch_motion(&first, 150.).unwrap());
        r.clear();
        assert!(!r.prefetch_neighbor(&first, Direction::Backward).unwrap());
        assert_eq!(
            r.prefetch_neighbor(&first, Direction::Forward).unwrap(),
            capacity != 0
        );
        assert!(!r.prefetch_neighbor(&first, Direction::Forward).unwrap());
        let next = s.request(Viewport { page: 2, ..view }).unwrap();
        assert!(matches!(
            r.prefetch_motion(&first, 150.),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            r.prefetch_neighbor(&first, Direction::Forward),
            Err(Error::Cancelled)
        ));
        r.viewport(&next, |p| assert_eq!(p.image[(0, 0)].0, [255, 0, 0]))
            .unwrap();
        assert_eq!(r.stats().cache_hits, u64::from(capacity != 0));
        assert_eq!(
            r.prefetch_neighbor(&next, Direction::Backward).unwrap(),
            capacity != 0
        );
        for limit in [220000, 256, 0] {
            r.trim_cache(limit);
            assert!(
                r.cached_list_bytes() + r.cached_image_bytes() + r.cached_pixel_bytes() <= limit
            )
        }
    }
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

#[test]
fn zoom_reuses_free_image_space_then_returns_it_on_page_change() {
    const LIMIT: usize = 512 << 10;
    let input = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Resources << /XObject << /Im 7 0 R >> >> >>".to_vec(),
        stream("", b"1 0 0 rg 0 0 16 8 re f"),
        stream("", b"q 16 0 0 8 0 0 cm /Im Do Q"),
        stream("/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 200 /Height 200 /BitsPerComponent 8", &vec![27; 120_000]),
    ]);
    let doc = Document::from_bytes_with(
        input,
        Options {
            cache_bytes: LIMIT,
            ..Default::default()
        },
    )
    .unwrap();
    let mut r = doc.renderer();
    let bytes = |r: &centollo_pdf::native::Renderer| {
        r.cached_pixel_bytes() + r.cached_image_bytes() + r.cached_list_bytes()
    };
    for side in [256, 400, 800, 400, 256] {
        assert_eq!(r.render(1, side).unwrap()[(0, 0)].0, [255, 0, 0]);
        assert!(bytes(&r) <= LIMIT);
    }
    assert_eq!(r.stats().cache_hits, 2);
    assert_eq!(r.cached_pixel_bytes(), (256 * 128 + 400 * 200) * 3);
    assert_eq!(r.render(2, 400).unwrap()[(0, 0)].0, [27; 3]);
    assert_eq!(r.cached_image_bytes(), 200 * 200 * 4);
    assert!(bytes(&r) <= LIMIT);
    r.trim_cache(0);
    assert_eq!(bytes(&r), 0);
}

#[test]
fn shared_cache_budget_across_documents_and_sessions() {
    const PER_VIEW: usize = 512 << 10;
    let docs = [b"1 0 0 rg 0 0 16 8 re f", b"0 1 0 rg 0 0 16 8 re f"].map(|paint| {
        Document::from_bytes_with(
            scene(&[paint], false),
            Options {
                cache_bytes: PER_VIEW,
                threads: 2,
                ..Default::default()
            },
        )
        .unwrap()
    });
    let views: Vec<_> = docs
        .iter()
        .flat_map(|doc| [doc.session(), doc.session()])
        .collect();
    let results = std::thread::scope(|scope| {
        let jobs: Vec<_> = views
            .iter()
            .map(|session| {
                scope.spawn(|| {
                    let mut r = session.renderer();
                    for side in [256, 384, 512, 256, 320] {
                        let image = r.render(1, side).unwrap();
                        assert_eq!(image.width(), side);
                    }
                    let bytes = |r: &centollo_pdf::native::Renderer| {
                        r.cached_image_bytes() + r.cached_list_bytes() + r.cached_pixel_bytes()
                    };
                    let peak = bytes(&r);
                    assert!(peak <= PER_VIEW);
                    let retained = r.render(1, 320).unwrap();
                    r.trim_cache(0);
                    assert_eq!(bytes(&r), 0);
                    (peak, retained[(1, 1)].0)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(results.iter().map(|p| p.0).sum::<usize>() <= 4 * PER_VIEW);
    assert_eq!(results[0].1, [255, 0, 0]);
    assert_eq!(results[2].1, [0, 255, 0]);
    assert_eq!(results[0].1, results[1].1);
    assert_eq!(results[2].1, results[3].1);
}

#[test]
#[cfg(all(feature = "jpeg", feature = "flate"))]
fn flate_wrapped_jpeg_matches_plain_stream() {
    let jpeg = include_bytes!("data/rgb.jpg");
    let header = "/Width 4 /Height 3 /BitsPerComponent 8 /ColorSpace /DeviceRGB";
    let plain = sample_image(&format!("{header} /Filter /DCTDecode"), jpeg)
        .renderer()
        .render(1, 16)
        .unwrap();
    let mut wrapped = sample_image(
        &format!("{header} /Filter [/FlateDecode /DCTDecode] /DecodeParms [null null]"),
        &stored(jpeg),
    )
    .renderer();
    assert_eq!(wrapped.render(1, 16).unwrap(), plain);
    assert!(wrapped.stats().bytes_decoded > jpeg.len() as u64);
}
#[test]
#[cfg(feature = "fonts")]
fn unmapped_control_in_unembedded_font_is_replaced() {
    let doc = resources(
        "/Font <</F 5 0 R>>",
        b"BT /F 5 Tf 1 1 Td (A\\003B) Tj ET",
        &[b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_vec()],
    );
    assert_eq!(doc.text(1).unwrap(), "A�B\n");
    doc.renderer().render(1, 32).unwrap();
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
fn alpha_as_shape_keeps_part_of_the_previous_mark_in_a_knockout_group() {
    let draw = |state: &str| {
        resources(
            &format!("/ExtGState << /H << /ca 0.5 {state} >> >> /XObject << /F 5 0 R >>"),
            b"/F Do",
            &[stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency /K true >> /Resources << /ExtGState << /H << /ca 0.5 {state} >> >> >>"),
                b"1 0 0 rg 0 0 16 8 re f /H gs 0 0 1 rg 0 0 8 8 re f",
            )],
        )
        .renderer()
        .render(1, 16)
        .unwrap()
    };
    // Opacidad: el rojo desaparece y se ve el papel. Forma: queda la mitad.
    for (state, expected) in [("", [128, 128, 255]), ("/AIS true", [128, 0, 128])] {
        let image = draw(state);
        for (a, b) in image[(3, 3)].0.into_iter().zip(expected) {
            assert!(a.abs_diff(b) <= 1, "{state} {:?}", image[(3, 3)].0);
        }
        assert_eq!(image[(12, 3)].0, [255, 0, 0]);
    }
}

#[test]
#[cfg(feature = "fonts")]
fn state_dictionaries_select_the_font_and_control_text_knockout() {
    let font = b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec();
    let page = |state: &str, body: &str| {
        let res = format!("/Font << /F 5 0 R >> /ExtGState << /G << {state} >> >>");
        resources(&res, body.as_bytes(), std::slice::from_ref(&font))
    };
    let draw = |state: &str, body: &str| {
        let doc = page(state, body);
        (doc.renderer().render(1, 64).unwrap(), doc.text(1).unwrap())
    };
    let expected = draw("", "BT /F 7 Tf 1 1 Td (Ag) Tj ET");
    assert_eq!(expected.1, "Ag\n");
    assert_eq!(
        draw("/Font [5 0 R 7]", "/G gs BT 1 1 Td (Ag) Tj ET"),
        expected
    );
    // Dos letras en el mismo sitio y a media opacidad.
    let twice = "BT /F 9 Tf -6.003 Tc 2 1 Td (HH) Tj ET";
    let once = draw("/ca 0.5", "/G gs BT /F 9 Tf 2 1 Td (H) Tj ET").0;
    let darkest = |image: &centollo_pdf::native::RgbImage| *image.as_raw().iter().min().unwrap();
    assert!(darkest(&once).abs_diff(127) <= 1);
    for state in ["/ca 0.5", "/ca 0.5 /TK true"] {
        let joined = draw(state, &format!("/G gs {twice}")).0;
        assert!(darkest(&joined).abs_diff(127) <= 1, "{state}");
    }
    let separate = draw("/ca 0.5 /TK false", &format!("/G gs {twice}")).0;
    assert!(darkest(&separate).abs_diff(63) <= 1);
    // Un cambio dentro de BT y ET no tiene efecto.
    let late = draw("/ca 0.5 /TK false", &twice.replace("(HH)", "/G gs (HH)")).0;
    assert!(darkest(&late).abs_diff(127) <= 1);
}

#[test]
fn knockout_accepts_opaque_paths_and_refuses_missing_state() {
    let form =
        "/Type /XObject /Subtype /Form /Group << /S /Transparency /K true >> /BBox [0 0 8 8]";
    let draw = |stream| {
        resources(
            "/XObject << /F 5 0 R >>",
            b"0 1 0 rg 0 0 16 8 re f /F Do",
            &[stream],
        )
        .renderer()
        .render(1, 16)
    };
    assert_eq!(
        draw(stream(form, b"% no marks\n ")).unwrap()[(2, 2)].0,
        [0, 255, 0]
    );
    #[cfg(feature = "flate")]
    assert_eq!(
        draw(stream(&format!("{form} /Filter/FlateDecode"), &stored(b""))).unwrap()[(2, 2)].0,
        [0, 255, 0]
    );
    let im = draw(stream(form, b"1 0 0 rg 0 0 8 8 re f 0 0 1 rg 0 0 4 8 re f")).unwrap();
    assert_eq!(im[(2, 2)].0, [0, 0, 255]);
    assert_eq!(im[(6, 2)].0, [255, 0, 0]);
    assert_eq!(im[(10, 2)].0, [0, 255, 0]);
    assert!(matches!(
        draw(stream(form, b"/Alpha gs 0 0 8 8 re f")),
        Err(Error::Pdf(_))
    ));
}

#[cfg(feature = "fonts")]
mod reading {
    use super::*;
    fn page(body: &[u8]) -> Document {
        resources(
            "/Font << /F 5 0 R >>",
            body,
            &[b"<</Type/Font /Subtype/Type1 /BaseFont/Helvetica>>".to_vec()],
        )
    }

    #[test]
    fn text_keeps_stream_order_and_reading_connects_words_and_lines() {
        let doc=page(b"BT /F 1 Tf 0 1 Td (pie) Tj ET BT /F 1 Tf 0 7 Td [(Una) -320 (pala-)] TJ 0 -1.2 Td (bra) Tj ET");
        assert_eq!(doc.text(1).unwrap(), "pie\nUnapala-bra\n");
        let text = doc.reading_page(1).unwrap();
        assert_eq!(text.content, "Una palabra\npie\n");
        let query = text.find("palabra");
        let boxes: Vec<_> = text.selection(query[0].clone()).collect();
        assert_eq!(boxes.len(), 7);
        assert!(boxes[0].quad[0][1] < boxes[6].quad[0][1]);
        assert_eq!(text.selection(3..4).count(), 0);
        for span in &text.glyphs {
            assert!(text.content.get(span.range.clone()).is_some());
        }
    }

    #[test]
    fn skip_exact_overlays_but_not_repeated_words_or_distinct_positions() {
        let doc=page(b"BT /F 1 Tf 0 5 Td (EE) Tj ET BT /F 1 Tf 0 5 Td (EE) Tj ET BT /F 1 Tf 5 5 Td (EE) Tj ET");
        assert_eq!(doc.text(1).unwrap(), "EE\nEE\nEE\n");
        let text = doc.reading_page(1).unwrap();
        assert_eq!(text.content, "EE EE\n");
        assert_eq!(text.find("EE").len(), 2);
    }

    #[test]
    fn nested_and_named_actual_text_share_all_positions() {
        let doc=resources("/Font << /F 5 0 R >> /Properties << /Alt 6 0 R >>",
          b"BT /F 1 Tf 0 5 Td /Span /Alt BDC (A) Tj /Span << /ActualText (inner) >> BDC (B) Tj EMC (C) Tj EMC (D) Tj ET",
          &[b"<</Type/Font /Subtype/Type1 /BaseFont/Helvetica>>".to_vec(),
            b"<< /ActualText 7 0 R >>".to_vec(),b"<FEFF00F1D83DDE80>".to_vec()]);
        for text in [doc.text_page(1).unwrap(), doc.reading_page(1).unwrap()] {
            assert_eq!(text.content, "ñ🚀D\n");
            assert_eq!(text.selection(2..6).count(), 3);
            assert_eq!(text.glyphs[3].range, 6..7);
            assert_eq!(text.selection(6..7).count(), 1);
        }
    }

    #[test]
    fn invisible_utf16_labels_and_tabs_keep_unicode_and_selection() {
        let doc = page(
            b"BT /F 1 Tf 0 6 Td 3 Tr <FEFF00b100310025> Tj ET BT /F 1 Tf 0 3 Td (A\\tB) Tj ET",
        );
        let text = doc.reading_page(1).unwrap();
        assert_eq!(text.content, "±1%\nA\tB\n");
        assert_eq!(text.selection(0..2).count(), 8);
        let doc = page(b"BT /F 1 Tf <FEFF0041> Tj ET");
        assert_eq!(doc.text(1).unwrap(), "þÿ�A\n");
    }

    #[test]
    fn two_columns_follow_the_heading_before_the_footer() {
        let doc=page(b"BT /F 0.6 Tf 0 7 Td (Title) Tj 0 -2 Td (FirstLine) Tj 8 0 Td (OtherSide) Tj -8 -1 Td (NextLine) Tj 8 0 Td (RightEnd) Tj -8 -3 Td (Footer) Tj ET");
        let text = doc.reading_page(1).unwrap();
        assert_eq!(
            text.content,
            "Title\nFirstLine\nNextLine\nOtherSide\nRightEnd\nFooter\n"
        );
    }

    #[test]
    fn tabular_keys_and_values_stay_in_the_same_row() {
        let doc =
            page(b"BT /F 0.6 Tf 0 7 Td (1) Tj 8 0 Td (One) Tj -8 -1 Td (2) Tj 8 0 Td (Two) Tj ET");
        assert_eq!(doc.reading_page(1).unwrap().content, "1 One\n2 Two\n");
    }
    #[test]
    fn actual_text_and_explicit_widths_work_without_a_drawable_glyph() {
        let doc=resources("/Font << /F 5 0 R >>", b"BT /F 1 Tf 0 4 Td (AA) Tj ET", &[
            b"<</Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 65 /Widths [600] /Encoding << /Differences [65 /missing_name_xyz] >> /ToUnicode 6 0 R >>".to_vec(),
            stream("", b"1 beginbfchar <41> <00660069> endbfchar")]);
        let text = doc.reading_page(1).unwrap();
        assert_eq!(text.content, "fifi\n");
        assert_eq!(text.selection(1..3).count(), 2);
        // Sin glifo se dibuja .notdef (ISO 32000-2, 9.6.5.2).
        doc.renderer().render(1, 16).unwrap();
    }
    #[test]
    fn labels_do_not_interrupt_a_paragraph_or_cross_its_footer() {
        let doc = page(b"BT /F 0.6 Tf 0 7 Td (This is line one.) Tj 0 -0.8 Td (This is line two.) Tj 0 -0.8 Td (This is line three.) Tj 0 -0.8 Td (This is line four.) Tj ET BT /F 0.4 Tf 11 6.6 Td (PIN) Tj 1 -1.6 Td (SIDE) Tj ET BT /F 0.6 Tf 0 1 Td (Footer) Tj ET");
        let text = doc.reading_page(1).unwrap();
        assert_eq!(
            text.content,
            "This is line one.\nThis is line two.\nThis is line three.\nThis is line four.\nPIN\nSIDE\nFooter\n"
        );
        assert_eq!(text.selection(text.find("PIN")[0].clone()).count(), 3);
    }

    #[test]
    fn staggered_columns_are_read_downwards_between_sections() {
        let doc=page(b"BT /F 0.6 Tf 0 7.5 Td (Heading) Tj 0 -2 Td (Left one line) Tj 0 -0.9 Td (Left two line) Tj 0 -0.9 Td (Left end line) Tj ET BT /F 0.6 Tf 9 5.1 Td (Right one line) Tj 0 -0.9 Td (Right two line) Tj 0 -0.9 Td (Right end line) Tj ET BT /F 0.6 Tf 0 1 Td (Footer) Tj ET");
        let text = doc.reading_page(1).unwrap();
        assert_eq!(
            text.content,
            "Heading\nLeft one line\nLeft two line\nLeft end line\nRight one line\nRight two line\nRight end line\nFooter\n"
        );
    }

    #[test]
    fn short_keys_in_tall_table_are_not_split_into_columns() {
        let mut body = String::new();
        let mut target = String::new();
        for row in 0..10 {
            let y = 72 - 7 * row;
            body += &format!(
                "BT /F 0.25 Tf 0 {} Td ({row}) Tj 12 0 Td (V{row}) Tj ET ",
                y as f64 / 10.
            );
            target += &format!("{row} V{row}\n");
        }
        assert_eq!(
            page(body.as_bytes()).reading_page(1).unwrap().content,
            target
        );
    }

    #[test]
    fn diagram_groups_labels_by_empty_channels_at_any_scale() {
        for transform in ["1 0 0 1 0 0", "0 0.5 -0.5 0 12 0"] {
            let mut body = format!("q {transform} cm ");
            let mut expected = String::new();
            for c in 0..6 {
                for r in 0..3 {
                    let x = 0.5 + 2.5 * c as f64;
                    let y = 7. - 0.5 * r as f64;
                    body += &format!("BT /F 0.3 Tf {x} {y} Td ({c}{r}) Tj ET ");
                    expected += &format!("{c}{r}\n");
                }
            }
            body += "Q";
            let text = page(body.as_bytes()).reading_page(1).unwrap();
            assert_eq!(text.content, expected);
            assert_eq!(text.selection(text.find("42")[0].clone()).count(), 2);
        }
    }

    #[test]
    fn diagram_keeps_multiword_labels_searchable_across_text_objects() {
        let mut body =
            String::from("BT /F 0.3 Tf 1 7 Td (Limit) Tj ET BT /F 0.3 Tf 2 7 Td (switch) Tj ET ");
        for i in 0..15 {
            let x = (i % 5) * 3 + 1;
            let y = 4 - i / 5;
            body += &format!("BT /F 0.3 Tf {x} {y} Td (C{i}) Tj ET ");
        }
        let text = page(body.as_bytes()).reading_page(1).unwrap();
        let hits = text.find("Limit switch");
        assert_eq!(hits.len(), 1);
        assert_eq!(text.selection(hits[0].clone()).count(), 11);
    }

    #[test]
    fn adjacent_rotated_labels_keep_local_spaces_and_separate_origins() {
        let doc=page(b"BT /F 0.5 Tf 0 7 Td (Horizontal) Tj 0 1 -1 0 3 2 Tm [(A) -500 (B)] TJ 0 1 -1 0 12 2 Tm (C) Tj ET");
        let text = doc.reading_page(1).unwrap();
        assert_eq!(text.content, "Horizontal\nA B C\n");
        assert_eq!(doc.text(1).unwrap(), "HorizontalABC\n");
    }

    #[test]
    fn rotation_and_superscript_use_the_local_baseline() {
        let doc = page(b"BT /F 1 Tf 0 1 -1 0 2 0 Tm [(A) -500 (B)] TJ 0 1 -1 0 4 0 Tm (C) Tj ET");
        assert_eq!(doc.reading_page(1).unwrap().content, "A B\nC\n");
        let doc = page(b"BT /F 1 Tf 0 3 Td (A) Tj 0.4 Ts /F 0.6 Tf (2) Tj 0 Ts /F 1 Tf (B) Tj ET");
        assert_eq!(doc.reading_page(1).unwrap().content, "A2B\n");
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
fn group_inherits_resources_and_blends_with_existing_backdrop() {
    let doc = resources(
        "/ExtGState << /Half << /ca 0.5 >> >> /XObject << /F 5 0 R >>",
        b"1 0 0 rg 0 0 16 8 re f /F Do",
        &[stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency /I false >>",
            b"/Half gs 0 0 1 rg 0 0 16 8 re f",
        )],
    );
    let page = doc.renderer().render(1, 16).unwrap();
    assert_eq!(page[(2, 3)].0, [128, 0, 128]);
    assert_eq!(page[(12, 3)].0, [255, 0, 0]);
}

#[test]
fn mask_without_resources_uses_parent_state() {
    let doc = resources(
        "/ExtGState << /Half << /ca 0.5 >> /G << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
        b"/G gs 0 0 0 rg 0 0 16 8 re f",
        &[stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency /I true /CS /DeviceRGB >>",
            b"/Half gs 1 g 0 0 8 8 re f",
        )],
    );
    let page = doc.renderer().render(1, 16).unwrap();
    assert!(page[(1, 3)].0[0].abs_diff(128) <= 1);
    assert_eq!(page[(14, 3)].0, [255; 3]);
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
fn the_first_error_is_the_same_with_any_number_of_threads() {
    // Con el presupuesto normal este zigzag ya se resuelve por franjas.
    let mut zigzag = String::from("0 0 m ");
    for i in 0..3000 {
        zigzag += &format!("{} {} l ", i % 16, if i % 2 == 0 { 8 } else { 0 });
    }
    let standard = format!("1 0 0 rg {zigzag} f");
    let image = page_with("", &standard, Options::default())
        .renderer()
        .render(1, 1200)
        .unwrap();
    assert!(image.as_raw().chunks_exact(3).any(|p| p[1] < 128));
    // Con 16 muestras se superan los 16 millones de cruces. Dejamos
    // espacio para los píxeles pero no para los contadores de vueltas.
    // Debe fallar el relleno antes que el operador siguiente.
    for (tail, cache_bytes) in [
        ("1 m", 0),
        ("1 m", 64 << 20),
        ("Q", 0),
        ("(a) w", 0),
        ("", 0),
    ] {
        let content = format!("1 0 0 rg {zigzag} f {tail}");
        for threads in [1, 4, 5, 12] {
            let options = Options {
                threads,
                cache_bytes,
                samples: 16,
                surface_bytes: 1200 * 600 * 16 * 3,
                ..Default::default()
            };
            let result = page_with("", &content, options).renderer().render(1, 1200);
            let error = result.err().map(|e| e.to_string());
            assert_eq!(
                error.as_deref(),
                Some("Presupuesto agotado (rasterizado)"),
                "{tail} {threads}"
            );
        }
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
fn repair_only_accepts_small_unambiguous_table_displacements() {
    let original = scene(&[PAINT], false);
    let at = original
        .windows(9)
        .rposition(|w| w == b"startxref")
        .unwrap();
    let xref = original.windows(4).position(|w| w == b"xref").unwrap();
    let damaged = |delta: usize| {
        let mut bytes = original[..at].to_vec();
        bytes.extend(format!("startxref\n{}\n%%EOF\n", xref + delta).bytes());
        bytes
    };
    assert!(Document::from_bytes(damaged(3)).is_err());
    let corrected = Document::from_misaligned_xref(damaged(3), Options::default()).unwrap();
    assert_eq!(
        corrected.renderer().render(1, 16).unwrap(),
        Document::from_bytes(original.clone())
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap()
    );
    assert!(Document::from_misaligned_xref(damaged(65), Options::default()).is_err());
    let mut extra = damaged(1);
    extra.extend_from_slice(b"startxref\n0\n%%EOF\n");
    assert!(Document::from_misaligned_xref(extra, Options::default()).is_err());
    assert!(Document::from_misaligned_xref(original, Options::default()).is_err());
}

#[cfg(feature = "fonts")]
#[test]
fn logical_arabic_and_cjk_actual_text_keep_selection_ranges() {
    let d=resources("/Font << /F 5 0 R >>",b"BT /F 4 Tf 1 2 Td /Span << /ActualText <FEFF063306440627064500204E2D6587> >> BDC (A) Tj EMC ET",&[
        b"<< /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()
    ]);
    let text = d.reading_page(1).unwrap();
    assert_eq!(text.content.trim(), "سلام 中文");
    for word in ["سلام", "中文"] {
        let found = text.find(word);
        assert_eq!(found.len(), 1);
        assert_eq!(&text.content[found[0].clone()], word);
        assert!(text.selection(found[0].clone()).next().is_some());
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

#[cfg(feature = "fonts")]
#[test]
fn tiny_labels_match_the_full_interpreter_when_the_style_changes() {
    let run = |id: &str| {
        let mut content = String::from("BT 70 Tz .12 Tc .13 Tw ET 0.1 0.4 0.2 rg ");
        for i in 0..300 {
            let code = if i == 200 { "Z" } else { "1 2" };
            content.push_str(&format!("BT /{id} .001 Tf {} 2 Td ({code}) Tj ET ", i % 14));
        }
        content.push_str(&format!(
            "BT /{id} .001 Tf 0 2200 -2200 0 7 3 Tm (1 2) Tj ET BT /{id} 2 Tf 2 3 Td (1 2) Tj ET "
        ));
        let doc = Document::from_bytes_with(
            pdf(&[
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 16 8]>>".to_vec(),
                b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 4 0 R>>>>/Contents 5 0 R>>"
                    .to_vec(),
                b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
                stream("", content.as_bytes()),
            ]),
            Options {
                cache_bytes: 0,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 121).unwrap();
        assert!(image.as_raw().iter().any(|&v| v != 255));
        (image, r.stats().operations)
    };
    assert_eq!(run("F"), run("#46"));
}

#[cfg(feature = "fonts")]
#[test]
fn label_runs_keep_text_state_and_escaped_content() {
    let source = |name: &str| {
        let mut text = format!("BT /{name} 2 Tf 2 0 Td (A) Tj ET\n");
        for _ in 0..3400 {
            text.push_str(&format!("BT /{name} 0.02 Tf 2 1 Td (ax) Tj ET BT/{name} 1 Tf .02 0 0 .02 0 1 Tm [(ab)]TJ ET\n"));
        }
        text.push_str(
            "BT /F 1 Tf 3 1 Td (a\\(b\\)) Tj ET BT /G 2 Tf 5 0 Td [(y)] TJ ET BT (z) Tj ET ",
        );
        let (a, b) = text.as_bytes().split_at(240_003);
        pdf(&[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 16 8]>>".to_vec(),
            b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 4 0 R/G 5 0 R>>>>/Contents [6 0 R 7 0 R]>>".to_vec(),
            b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
            b"<</Type/Font/Subtype/Type1/BaseFont/Courier>>".to_vec(),
            stream("",a),stream("",b),
        ])
    };
    let render = |name, threads, operations| {
        let doc = Document::from_bytes_with(
            source(name),
            Options {
                threads,
                operations,
                cache_bytes: 0,
                ..Default::default()
            },
        )?;
        let mut r = doc.renderer();
        Ok::<_, Error>((r.render(1, 60)?, r.stats().operations))
    };
    // Los nombres con escape usan siempre el intérprete general.
    let ordinary = render("#46", 1, 100_000).unwrap();
    assert_eq!(ordinary, render("F", 8, 100_000).unwrap());
    assert_eq!(ordinary, render("F", 1, 100_000).unwrap());
    assert!(matches!(render("F", 8, 4500), Err(Error::Limit(_))));
}

#[test]
fn compressed_chain_checks_cycles_and_inherited_values() {
    use std::io::Write;
    fn chain(repeat: bool, width: usize) -> Vec<u8> {
        let pages = 4200;
        let mut header = String::new();
        let mut content = String::new();
        for i in 0..pages {
            let branch = 2 + 2 * i;
            let leaf = branch + 1;
            let next = if repeat && i == 4100 { 6 } else { branch + 2 };
            let kids = if i + 1 == pages {
                format!("{leaf} 0 R")
            } else {
                format!("{leaf} 0 R {next} 0 R")
            };
            let extra = match i {
                0 => "/MediaBox [0 0 30 80]",
                4040 => "/Rotate 90",
                4170 => "/Title (optional) /MediaBox [0 0 20 70]",
                _ => "",
            };
            header.push_str(&format!("{branch} {} ", content.len()));
            content.push_str(&format!(
                "<</Type/Pages/Count {}/Kids[{kids}]{extra}>>\n",
                pages - i
            ));
            header.push_str(&format!("{leaf} {} ", content.len()));
            content.push_str(&format!("<</Type/Page/Parent {branch} 0 R>>\n"));
        }
        let block = 2 + 2 * pages;
        let table = block + 1;
        let mut doc = b"%PDF-1.7\n".to_vec();
        let catalog = doc.len();
        writeln!(doc, "1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj").unwrap();
        let start = doc.len();
        writeln!(doc,"{block} 0 obj\n<</Type/ObjStm/N {}/First {}/Length {}>>\nstream\n{header}{content}\nendstream\nendobj",2*pages,header.len(),content.len()+header.len()).unwrap();
        let pos = doc.len();
        writeln!(
            doc,
            "{table} 0 obj\n<</Type/XRef/Size {}/Root 1 0 R/W [1 {width} 2]/Length {}>>\nstream",
            table + 1,
            (table + 1) * (width + 3)
        )
        .unwrap();
        let mut entry = |kind: u8, p: usize, g: u16| {
            doc.push(kind);
            doc.extend(&(p as u64).to_be_bytes()[8 - width..]);
            doc.extend(g.to_be_bytes());
        };
        entry(0, 0, 65535);
        entry(1, catalog, 0);
        for n in 0..2 * pages {
            entry(2, block, n as u16)
        }
        entry(1, start, 0);
        entry(1, pos, 0);
        writeln!(doc, "\nendstream\nendobj\nstartxref\n{pos}\n%%EOF").unwrap();
        doc
    }
    for width in [4, 5, 6] {
        let doc = Document::from_bytes(chain(false, width)).unwrap();
        assert_eq!(doc.page_size(4130).unwrap(), [80., 30.]);
        assert_eq!(doc.page_size(12).unwrap(), [30., 80.]);
        assert_eq!(doc.page_size(4200).unwrap(), [70., 20.]);
        let bad = Document::from_bytes(chain(true, width)).unwrap();
        assert!(bad.page_size(4200).is_err());
        assert!(bad.page_size(1).is_err());
    }
}

#[test]
fn aligned_mask_reuses_pixels_before_blending_and_obeys_cache_limit() {
    let mut mesh = Vec::new();
    for y in [0u16, u16::MAX] {
        for x in [0u16, u16::MAX] {
            mesh.extend(x.to_be_bytes());
            mesh.extend(y.to_be_bytes());
            mesh.extend([(x >> 8) as u8; 3]);
        }
    }
    let bytes=pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 70 35] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /M 7 0 R >> /Shading << /T 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        stream("",b"/T sh 1 g 0 0 70 35 re f /M gs 0 g 0 0 70 35 re f"),
        stream("/ShadingType 5 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /VerticesPerRow 2 /Decode [0 70 0 35 0 1 0 1 0 1]", &mesh),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 70 35] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /Shading << /T 5 0 R >> >>",b"/T sh"),
        b"<< /Type /ExtGState /SMask << /S /Luminosity /G 6 0 R >> >>".to_vec()
    ]);
    let draw = |cache_bytes| {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                cache_bytes,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 70).unwrap();
        assert_eq!(r.stats().layer_hits, u64::from(cache_bytes > 0));
        image
    };
    let cached = draw(1 << 20);
    assert_eq!(cached, draw(0));
    for (x, _, p) in cached.enumerate_pixels() {
        let grey = 255. - ((x as f64 + 0.5) * 255. / 70.).round();
        assert!(p.0.iter().all(|v| (f64::from(*v) - grey).abs() <= 1.));
    }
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
fn memory_budget_releases_failures_cache_and_final_clone() {
    use centollo_pdf::native::MemoryBudget;
    let budget = MemoryBudget::new(66 << 20);
    let options = Options {
        objects: 256,
        pages: 10,
        surface_bytes: 1 << 20,
        cache_bytes: 1 << 19,
        ..Default::default()
    };
    let bytes = scene(&[PAINT], false);
    assert!(budget.from_bytes(vec![0; 4], options.clone()).is_err());
    assert_eq!(budget.reserved_bytes(), 0);
    let doc = budget.from_bytes(bytes.clone(), options.clone()).unwrap();
    let baseline = budget.reserved_bytes();
    assert!(matches!(
        budget.clone().from_bytes(bytes.clone(), options.clone()),
        Err(Error::Limit(_))
    ));
    assert_eq!(budget.reserved_bytes(), baseline);
    let mut r = doc.renderer();
    let mut other = doc.clone().renderer();
    drop(doc);
    assert_eq!(budget.reserved_bytes(), baseline);
    r.render(1, 16).unwrap();
    assert_eq!(budget.reserved_bytes(), baseline + (1 << 19));
    assert!(matches!(
        other.render(1, 32),
        Err(Error::Limit("memoria compartida"))
    ));
    assert_eq!(budget.reserved_bytes(), baseline + (1 << 19));
    r.trim_cache(0);
    other.render(1, 32).unwrap();
    other.clear();
    assert_eq!(budget.reserved_bytes(), baseline);
    r.render(1, 16).unwrap();
    assert_eq!(budget.reserved_bytes(), baseline + (1 << 19));
    drop((r, other));
    assert_eq!(budget.reserved_bytes(), 0);
    assert!(budget.peak_bytes() <= 66 << 20);
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), bytes).unwrap();
    let reopened = budget.open(file.path(), options).unwrap();
    assert_eq!(reopened.page_count(), 1);
    drop(reopened);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn intermediate_jump_in_large_tree_visits_only_the_required_prefix() {
    let n = 34000;
    let ids = (4..(n + 4))
        .map(|i| format!("{i} 0 R "))
        .collect::<String>();
    let mut body = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        format!("<</Type/Pages/Count {n}/Kids[3 0 R]/MediaBox[0 0 40 20]>>").into_bytes(),
        format!("<</Type/Pages/Count {n}/Kids[{ids}]/Rotate 90>>").into_bytes(),
    ];
    body.extend((0..n).map(|_| b"<</Type/Page/Parent 3 0 R>>".to_vec()));
    let doc = Document::from_bytes(pdf(&body)).unwrap();
    for p in [4128, 1, 4230, n, 4000] {
        assert_eq!(doc.page_size(p).unwrap(), [20., 40.]);
    }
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

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_preview_uses_a_bounded_level_and_checks_original_dimensions() {
    let make = |width: usize, limit| {
        let data = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 64 64] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"64 0 0 64 0 0 cm /Im Do"),
            stream(&format!("/Type /XObject /Subtype /Image /ColorSpace /DeviceGray /Width {width} /Height 521 /Filter /JPXDecode"), include_bytes!("data/bands.jp2")),
        ]);
        Document::from_bytes_for_rendering(
            data,
            Options {
                surface_bytes: 256 << 10,
                decoded_bytes: limit,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let doc = make(575, 1 << 20);
    let image = doc.renderer().render(1, 64).unwrap();
    let rgb = image.as_raw();
    assert!(rgb.iter().any(|&c| c < 64));
    assert!(rgb.iter().any(|&c| c > 192));
    // Con otras dimensiones la imagen se omite y queda anotado.
    let mut renderer = make(576, 1 << 20).renderer();
    let image = renderer.render(1, 64).unwrap();
    assert!(image.as_raw().iter().all(|&c| c == 255));
    assert_eq!(renderer.stats().recovered, 1);
    assert!(matches!(
        make(575, 4096).renderer().render(1, 64),
        Err(Error::Limit(_))
    ));
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_parallel_block_rows_match_the_lossless_samples() {
    use centollo_jpeg2000::{DecoderContext, Image};
    // Píxeles propios, Pillow 12.1.1 en gris sin pérdidas, num_resolutions=5.
    // Los tamaños impares recortan los últimos bloques de ambas dimensiones.
    let bytes = include_bytes!("data/bands.jp2");
    let image = Image::new(bytes, &Default::default()).unwrap();
    let expected: Vec<u8> = (0..521)
        .flat_map(|y| (0..575).map(move |x| (((x / 19 + y / 23) * 13) % 256) as u8))
        .collect();
    let mut context = DecoderContext::default();
    for workers in [1, 2, 3, 12, 0, usize::MAX] {
        context.set_workers(workers);
        let actual = image.decode(&mut context).unwrap().data_u8().unwrap();
        assert_eq!(actual, expected);
    }
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_odd_tiles_keep_blank_blocks_clear() {
    use centollo_jpeg2000::{DecoderContext, Image};
    // Gris sin pérdidas, Pillow 12.1.1. Origen de imagen y mosaico (1, 3),
    // teselas 51 × 37, cuatro niveles, regiones 32 × 32 y bloques 16 × 16.
    // Solo la primera tesela tiene detalle. Las siguientes reutilizan el búfer.
    let bytes = include_bytes!("data/odd-tiles.jp2");
    let image = Image::new(bytes, &Default::default()).unwrap();
    let mut context = DecoderContext::default();
    let expected: Vec<u8> = (0..77)
        .flat_map(|y| {
            (0..103).map(move |x| {
                if x < 51 && y < 37 {
                    ((3 * x + 7 * y + 5 * (x ^ y)) % 256) as u8
                } else {
                    128
                }
            })
        })
        .collect();
    for _ in 0..2 {
        let pixels = image.decode(&mut context).unwrap().data_u8().unwrap();
        assert_eq!(pixels, expected);
    }
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_reuses_workers_across_sub_bands_of_one_component() {
    use centollo_jpeg2000::{CancelHandle, DecodeSettings, DecoderContext, Image};
    use std::{
        collections::HashSet,
        sync::{Arc, Mutex},
    };
    let ids = Arc::new(Mutex::new(HashSet::new()));
    let recorded = Arc::clone(&ids);
    let settings = DecodeSettings {
        cancel: Some(CancelHandle::new(move || {
            recorded.lock().unwrap().insert(std::thread::current().id());
            false
        })),
        ..Default::default()
    };
    let image = Image::new(include_bytes!("data/bands.jp2"), &settings).unwrap();
    let mut context = DecoderContext::default();
    for workers in [1, 3, 2] {
        ids.lock().unwrap().clear();
        context.set_workers(workers);
        image.decode(&mut context).unwrap();
        assert_eq!(ids.lock().unwrap().len(), workers);
    }
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_can_cancel_in_a_worker_and_resume_with_a_clean_context() {
    use centollo_jpeg2000::{CancelHandle, DecodeError, DecodeSettings, DecoderContext, Image};
    let bytes = include_bytes!("data/bands.jp2");
    let caller = std::thread::current().id();
    let settings = DecodeSettings {
        cancel: Some(CancelHandle::new(move || {
            std::thread::current().id() != caller
        })),
        ..Default::default()
    };
    let image = Image::new(bytes, &settings).unwrap();
    let mut context = DecoderContext::default();
    context.set_workers(3);
    assert!(matches!(
        image.decode(&mut context),
        Err(DecodeError::Cancelled)
    ));
    context.set_workers(1);
    let pixels = image.decode(&mut context).unwrap().data_u8().unwrap();
    assert_eq!(pixels.len(), 575 * 521);
}

#[test]
#[cfg(feature = "icc")]
fn vector_print_colors_match_icc_samples_and_keep_overprint_local() {
    let cmyk = include_bytes!("../assets/icc/CGATS001Compat-v2-micro.icc");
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
fn streamed_rgb_matches_raw_including_the_last_partial_block() {
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let image = doc.renderer().render(1, 257).unwrap();
    let mut bytes = Vec::new();
    image.write_rgb(&mut bytes).unwrap();
    assert_eq!(
        bytes.len(),
        image.width() as usize * image.height() as usize * 3
    );
    assert_eq!(bytes, image.as_raw());
    assert!(image.write_rgb(&mut [0u8; 100][..]).is_err());
}

#[test]
fn a_shared_soft_mask_is_reused_without_sharing_the_colors() {
    let image = |gray| {
        stream(
            "/Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 7 0 R",
            &[gray, gray],
        )
    };
    let doc = resources(
        "/XObject << /A 5 0 R /B 6 0 R >>",
        b"q 8 0 0 8 0 0 cm /A Do Q q 8 0 0 8 8 0 cm /B Do Q",
        &[
            image(20),
            image(80),
            stream(
                "/Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                &[255, 0],
            ),
        ],
    );
    let mut renderer = doc.renderer();
    let pixels = renderer.render(1, 16).unwrap();
    assert_eq!(renderer.stats().image_hits, 1);
    for (x, gray) in [(1, 20), (6, 255), (9, 80), (14, 255)] {
        assert_eq!(pixels[(x, 4)].0, [gray; 3]);
    }
}

#[test]
#[cfg(feature = "fonts")]
fn consecutive_pages_reuse_font_objects_not_resource_names() {
    // En la segunda página cambia la fuente llamada F. La fuente incrustada
    // de la primera página reaparece como G, con otro tamaño y otro color.
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 80 40]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R/C 10 0 R>>>>/Contents 5 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</G 7 0 R/F 13 0 R/C 10 0 R>>>>/Contents 6 0 R>>".to_vec(),
        stream("", b"BT /F 6 Tf 5 10 Td (Ada) Tj /C 8 Tf <0001> Tj ET"),
        stream("", b"1 0 0 rg BT /F 10 Tf 3 19 Td (Ada) Tj /G 9 Tf (Ada) Tj /C 12 Tf <00010002> Tj ET"),
        b"<</Type/Font/Subtype/Type1/BaseFont/Example/Encoding/WinAnsiEncoding/FontDescriptor 8 0 R>>".to_vec(),
        b"<</Type/FontDescriptor/FontName/Example/FontFile3 9 0 R>>".to_vec(),
        stream("/Subtype /Type1C", include_bytes!("../assets/chromserif/ChromSerif.cff")),
        b"<</Subtype/Type0/Encoding/Identity-H/DescendantFonts[11 0 R]/ToUnicode 12 0 R>>".to_vec(),
        b"<</Subtype/CIDFontType2/BaseFont/Helvetica/W[1 [500 700]]>>".to_vec(),
        stream("", b"1 beginbfrange <0001> <0002> <0041> endbfrange"),
        b"<</Type/Font/Subtype/Type1/BaseFont/Courier>>".to_vec(),
    ]);
    let renderer = |cache_bytes| {
        Document::from_bytes_with(
            bytes.clone(),
            Options {
                cache_bytes,
                ..Default::default()
            },
        )
        .unwrap()
        .renderer()
    };
    let mut warm = renderer(Options::default().cache_bytes);
    let mut cold = renderer(0);
    let mut small = renderer(16 << 10);
    // Courier se conserva aunque no aparezca en la página intermedia.
    for (n, side, hits) in [(1, 320, 0), (2, 240, 2), (1, 8, 4), (2, 320, 7)] {
        let expected = cold.render(n, side).unwrap();
        assert!(warm.render(n, side).unwrap() == expected);
        assert_eq!(warm.stats().font_hits, hits);
        assert!(small.render(n, side).unwrap() == expected);
        assert!(
            small.cached_list_bytes() + small.cached_pixel_bytes() + small.cached_image_bytes()
                <= 16 << 10
        );
    }
    assert_eq!(cold.stats().font_hits, 0);
    assert_eq!(small.stats().font_hits, 0);
    assert_eq!(warm.stats().font_hits, 7);
    warm.trim_cache(0);
    assert_eq!(warm.cached_list_bytes(), 0);
    assert!(warm.render(1, 241).unwrap() == cold.render(1, 241).unwrap());
    assert_eq!(warm.stats().font_hits, 7);
    warm.clear();
    assert_eq!(warm.cached_list_bytes(), 0);
    warm.render(2, 242).unwrap();
    assert_eq!(warm.stats().font_hits, 7);
}

#[test]
#[cfg(feature = "fonts")]
fn direct_fonts_do_not_share_state_across_pages() {
    let page = |name: &str| {
        format!("<</Type/Page/Parent 2 0 R/Resources<</Font<</F <</Subtype/Type1/BaseFont/{name}>>>>>>/Contents 5 0 R>>").into_bytes()
    };
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 80 40]>>".to_vec(),
        page("Helvetica"),
        page("Courier"),
        stream("", b"BT /F 12 Tf 3 15 Td (WWii) Tj ET"),
    ]);
    let mut reader = Document::from_bytes(bytes.clone()).unwrap().renderer();
    let first = reader.render(1, 320).unwrap();
    let second = reader.render(2, 320).unwrap();
    assert!(first != second);
    assert!(
        second
            == Document::from_bytes(bytes)
                .unwrap()
                .renderer()
                .render(2, 320)
                .unwrap()
    );
    assert_eq!(reader.stats().font_hits, 0);
}

#[test]
#[cfg(feature = "fonts")]
fn shared_glyphs_keep_their_own_matrix_and_font_between_pages() {
    let page = |id| format!("<< /Type /Page /Parent 2 0 R /Contents {id} 0 R >>").into_bytes();
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 8] /Resources << /Font << /F 7 0 R /G 8 0 R >> >> >>".to_vec(),
        page(5), page(6),
        stream("", b"BT /F 3 Tf 1 4 Td (Ada) Tj ET"),
        stream("", b"BT /F 5 Tf 1 1 Td (Ada) Tj /G 2 Tf (Ada) Tj ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_vec(),
    ])).unwrap();
    let mut render = doc.renderer();
    render.render(1, 64).unwrap();
    let reused = render.render(2, 257).unwrap();
    assert!(render.cached_list_bytes() > 0);
    render.trim_cache(0);
    assert_eq!(render.cached_list_bytes(), 0);
    assert_eq!(reused, render.render(2, 257).unwrap());
}

#[test]
#[cfg(feature = "fonts")]
fn winansi_unassigned_zero_uses_space_metrics_only_without_explicit_widths() {
    let paint = |encoding: &str, metrics: &str, hex: &str| {
        let res = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding {encoding} {metrics} >> >>"
        );
        let body = format!("BT /F 4 Tf 1 2 Td <{hex}> Tj ET");
        resources(&res, body.as_bytes(), &[])
            .renderer()
            .render(1, 200)
            .unwrap()
    };
    let win = "/WinAnsiEncoding";
    let expected = paint(win, "", "20412042");
    assert_eq!(paint(win, "", "00410042"), expected);
    assert_ne!(
        paint(win, "/FirstChar 0 /LastChar 0 /Widths [700]", "00410042"),
        expected
    );
    let diff = "<< /BaseEncoding /WinAnsiEncoding /Differences [0 /A] >>";
    assert_eq!(paint(diff, "", "0042"), paint(win, "", "4142"));
}

#[test]
#[cfg(feature = "fonts")]
fn direct_font_resources_match_indirect_references() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
    let text = b"BT /My 5 Tf 1 2 Td (PDF) Tj ET";
    let direct = resources(&format!("/Font << /My {font} >>"), text, &[]);
    let indirect = resources("/Font << /My 5 0 R >>", text, &[font.as_bytes().to_vec()]);
    assert_eq!(direct.text(1).unwrap().trim(), "PDF");
    let out = direct.renderer().render(1, 64).unwrap();
    assert!(out.enumerate_pixels().any(|(_, _, p)| p.0 != [255; 3]));
    assert_eq!(out, indirect.renderer().render(1, 64).unwrap());
}

#[test]
#[cfg(feature = "fonts")]
fn shared_truetype_program_keeps_each_encoding_and_width() {
    let bytes = include_bytes!("../assets/liberation/LiberationSans-Regular.ttf");
    let draw = |second: u8| {
        let font = |file, width, encoding| {
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans
                /FontDescriptor << /Type /FontDescriptor /FontFile2 {file} 0 R >>
                /FirstChar 65 /LastChar 65 /Widths [{width}] /Encoding {encoding} >>"
            )
            .into_bytes()
        };
        let doc = resources(
            "/Font << /A 5 0 R /B 6 0 R >>",
            b"BT /A 4 Tf 0 2 Td (AA) Tj /B 4 Tf 8 0 Td (AA) Tj ET",
            &[
                font(7, 620, "/WinAnsiEncoding"),
                font(
                    second,
                    950,
                    "<< /BaseEncoding /WinAnsiEncoding /Differences [65 /W] >>",
                ),
                stream("", bytes),
                stream("", bytes),
            ],
        );
        let out = doc.renderer().render(1, 128).unwrap();
        let half = |offset: u32| {
            out.enumerate_pixels()
                .filter(|(x, _, p)| *x / 64 == offset && p.0 != [255; 3])
                .map(|(x, y, _)| (x % 64, y))
                .collect::<Vec<_>>()
        };
        assert!(!half(0).is_empty() && !half(1).is_empty());
        assert_ne!(half(0), half(1));
        out
    };
    assert_eq!(draw(7), draw(8));
}

#[test]
#[cfg(feature = "icc")]
fn cmyk_vectors_images_palettes_and_decode_agree() {
    let cmyk = include_bytes!("../assets/icc/CGATS001Compat-v2-micro.icc");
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
#[cfg(feature = "fonts")]
fn substitution_respects_family_subset_tags_and_styles() {
    let paint = |name: &str| {
        let res = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >> >>"
        );
        let doc = resources(&res, b"BT /F 5 Tf 0 2 Td (WiFi) Tj ET", &[]);
        assert_eq!(doc.text(1).unwrap().trim(), "WiFi");
        doc.renderer().render(1, 96).unwrap()
    };
    let sans = paint("Helvetica");
    let serif = paint("Times-Roman");
    let mono = paint("Courier");
    assert!(sans != serif && serif != mono && mono != sans);
    assert!(paint("ABCXYZ+ArialMT") == sans);
    assert!(paint("ABCXYZ+TimesNewRomanPSMT") == serif);
    #[cfg(feature = "font-styles")]
    {
        for family in ["Helvetica", "Courier", "Times"] {
            let faces = ["Regular", "Bold", "Italic", "BoldItalic"]
                .map(|style| paint(&format!("{family}-{style}")));
            for (i, face) in faces.iter().enumerate() {
                assert!(!faces[..i].contains(face));
            }
        }
        assert!(paint("Helvetica-BoldOblique") == paint("Arial-BoldItalicMT"));
    }
    #[cfg(not(feature = "font-styles"))]
    assert!(paint("Helvetica-BoldOblique") == sans);
}

#[test]
#[cfg(feature = "fonts")]
fn inline_fonts_with_reused_local_names_stay_distinct() {
    let font = |family: &str| format!("<< /Type /Font /Subtype /Type1 /BaseFont /{family} >>");
    let res = format!(
        "/Font << /F {} >> /XObject << /X 5 0 R >>",
        font("Times-Roman")
    );
    let form = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Resources << /Font << /F {} >> >>",
        font("Courier")
    );
    let nested = resources(
        &res,
        b"BT /F 4 Tf 0 2 Td (Wi) Tj ET /X Do BT /F 3 Tf 4 5 Td (Wi) Tj ET",
        &[stream(&form, b"BT /F 4 Tf 8 2 Td (Wi) Tj ET")],
    );
    let flat = resources(
        &format!(
            "/Font << /A {} /B {} >>",
            font("Times-Roman"),
            font("Courier")
        ),
        b"BT /A 4 Tf 0 2 Td (Wi) Tj ET BT /B 4 Tf 8 2 Td (Wi) Tj ET BT /A 3 Tf 4 5 Td (Wi) Tj ET",
        &[],
    );
    assert_eq!(nested.text(1).unwrap(), flat.text(1).unwrap());
    assert!(nested.renderer().render(1, 96).unwrap() == flat.renderer().render(1, 96).unwrap());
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
#[cfg(feature = "fonts")]
fn mac_roman_glyphs_follow_encoding_differences_and_to_unicode() {
    let paint = |encoding: &str, hex: &str, map: &str, text: &str| {
        let res = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding {encoding} {map} >> >>"
        );
        let body = format!("BT /F 5 Tf 1 2 Td <{hex}> Tj ET");
        let doc = resources(
            &res,
            body.as_bytes(),
            &[stream("", b"1 beginbfchar <80> <0058> endbfchar")],
        );
        assert_eq!(doc.text(1).unwrap().trim(), text);
        doc.renderer().render(1, 96).unwrap()
    };
    let expected = paint("/WinAnsiEncoding", "C4E9", "", "Äé");
    assert!(paint("/MacRomanEncoding", "808E", "", "Äé") == expected);
    assert!(paint("/MacRomanEncoding", "808E", "/ToUnicode 5 0 R", "Xé") == expected);
    assert!(
        paint(
            "<< /BaseEncoding /MacRomanEncoding /Differences [128 /A] >>",
            "808E",
            "",
            "Aé"
        ) == paint("/WinAnsiEncoding", "41E9", "", "Aé")
    );
}

#[test]
fn empty_annotation_appearance_preserves_page_and_link() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] /Contents 6 0 R >>".to_vec(),
        b"<< /Subtype /Link /Rect [2 1 4 3] /AP << /N 5 0 R >> /Dest [3 0 R /Fit] >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 0 0]", b"q Q"),
        stream("", b"0 1 0 rg 0 0 16 8 re f"),
    ]))
    .unwrap();
    let ann = doc.annotations(1).unwrap();
    assert_eq!(ann.len(), 1);
    assert!(ann[0].destination.is_some());
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(3, 6)].0, [0, 255, 0]);
}

#[test]
fn empty_link_border_preserves_destination_without_drawing() {
    for border in ["[]", "5 0 R", "[0]", "[0 0]"] {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
            format!("<< /Subtype /Link /Rect [2 1 4 3] /Border {border} /Dest [3 0 R /Fit] >>")
                .into_bytes(),
            b"[]".to_vec(),
        ]))
        .unwrap();
        assert!(doc.annotations(1).unwrap()[0].destination.is_some());
        let image = doc.renderer().render(1, 16);
        if matches!(border, "[]" | "5 0 R") {
            assert!(image.unwrap().as_raw().iter().all(|&b| b == 255));
        } else {
            assert!(matches!(image, Err(centollo_pdf::Error::Pdf("Border"))));
        }
    }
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
fn explicit_read_only_recovery_only_ignores_a_repeated_tail() {
    let source = |last| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Count 1 /MediaBox [0 0 64 32] /Kids [3 0 R {last} 0 R] >>")
                .into_bytes(),
            b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
        ])
    };
    assert!(
        Document::from_bytes(source(3))
            .unwrap()
            .page_size(1)
            .is_err()
    );
    let reader = Document::from_read_only_snapshot(source(3), Options::default()).unwrap();
    assert_eq!(reader.page_size(1).unwrap(), [64., 32.]);
    #[cfg(feature = "write")]
    assert!(reader.edit().is_err());
    assert!(
        Document::from_read_only_snapshot(source(4), Options::default())
            .unwrap()
            .page_size(1)
            .is_err()
    );
}

#[test]
fn text_note_without_appearance_only_draws_the_icon() {
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 32 32] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
        b"<< /Subtype /Text /Rect [2 2 18 18] /C [1 0 0] /Contents (private) >>".to_vec(),
        b"<< /Subtype /Text /Rect [19 2 30 18] /F 2 >>".to_vec(),
    ]))
    .unwrap();
    let mut r = doc.renderer();
    let image = r.render(1, 32).unwrap();
    assert_eq!(image[(3, 15)].0, [255, 0, 0]);
    assert_eq!(image[(20, 15)].0, [255; 3]);
    assert_eq!(
        r.render_region(1, 1., [3, 15, 4, 4]).unwrap()[(0, 0)].0,
        [255, 0, 0]
    );
}

#[test]
#[cfg(all(feature = "fonts", feature = "font-styles"))]
fn standard_helvetica_uses_thousandths_of_an_em_for_advances() {
    // Helvetica-Bold A=722 y B=722. La anchura explícita siempre prevalece.
    for (width, expected) in [("", 14.44), ("/FirstChar 65 /Widths [750 755]", 15.05)] {
        let doc = Document::from_bytes(pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 32 32] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"BT /F 10 Tf 0 12 Td (AB) Tj ET"),
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold {width} >>").into_bytes(),
        ])).unwrap();
        let data = doc.text_page(1).unwrap();
        assert!((data.glyphs[1].quad[1][0] - expected).abs() < 1e-6);
    }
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
fn annotation_visibility_is_part_of_each_raster_cache_key() {
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 16 8]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Annots[4 0 R]>>".to_vec(),
        b"<</Subtype/Stamp/Name/Test/Rect[0 0 8 8]/AP<</N 5 0 R>>>>".to_vec(),
        stream(
            "/Type/XObject/Subtype/Form/BBox[0 0 8 8]",
            b"1 0 0 rg 0 0 8 8 re f",
        ),
    ]))
    .unwrap();
    assert_eq!(doc.annotations(1).unwrap()[0].name.as_deref(), Some("Test"));
    let mut a = doc.renderer();
    let mut b = doc.renderer();
    let painted = a.render(1, 16).unwrap();
    assert_eq!(painted[(3, 4)].0, [255, 0, 0]);
    b.set_annotations(false);
    let clean = b.render(1, 16).unwrap();
    assert_eq!(clean[(3, 4)].0, [255; 3]);
    a.set_annotations(false);
    assert_eq!(a.render(1, 16).unwrap(), clean);
    a.set_annotations(true);
    assert_eq!(a.render(1, 16).unwrap(), painted);
    assert_eq!(b.render(1, 16).unwrap(), clean);
}

#[test]
#[cfg(all(feature = "fonts", feature = "write"))]
fn editor_resolves_page_information_fonts_and_original_objects() {
    use centollo_pdf::native::structure::{Id, Keys};
    let d = layers(b"BT /F 6 Tf 1 2 Td (ABC) Tj ET");
    let info = d.page_info(1).unwrap();
    assert_eq!(info.id, Id(3, 0));
    assert_eq!(info.size, [16., 8.]);
    let mut f = d.page_font(1, b"F").unwrap();
    let (a, w) = f.metrics(65).unwrap();
    assert_eq!(a, "A");
    assert!((0.5..0.9).contains(&w));
    assert!(f.metrics(257).is_err());
    assert!(!d.is_scan(1).unwrap());
    let objects = d.objects().unwrap();
    assert!(objects.ids().any(|id| id == info.id));
    assert_eq!(
        objects
            .get(info.id)
            .unwrap()
            .value
            .dict()
            .unwrap()
            .req("Type")
            .unwrap()
            .name()
            .unwrap(),
        b"Page"
    );
}

#[test]
fn large_image_windows_match_full_decode_with_partial_rows_and_rotation() {
    for (space, n) in [("DeviceGray", 1), ("DeviceRGB", 3)] {
        let raw: Vec<u8> = (0..257 * 256 * n)
            .map(|p| ((p / 19 + p * 7) % 255) as u8)
            .collect();
        for matrix in ["227 0 0 223 -94 -120", "0 225 -214 0 155 -87"] {
            let bytes = pdf(&[
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/MediaBox[0 0 32 32]/Count 1/Kids[3 0 R]>>".to_vec(),
                b"<</Type/Page/Parent 2 0 R/Resources<</XObject<</I 5 0 R>>>>/Contents 4 0 R>>"
                    .to_vec(),
                stream("", format!("{matrix} cm /I Do").as_bytes()),
                stream(
                    &format!(
                        "/Type/XObject/Subtype/Image/Width 257/Height 256/ColorSpace/{space}/BitsPerComponent 8"
                    ),
                    &raw,
                ),
            ]);
            let render = |surface_bytes| {
                Document::from_bytes_with(
                    bytes.clone(),
                    Options {
                        surface_bytes,
                        ..Default::default()
                    },
                )
                .unwrap()
                .renderer()
                .render(1, 32)
                .unwrap()
            };
            assert_eq!(render(64 << 10), render(1 << 20));
        }
    }
}

#[test]
fn interrupted_region_does_not_publish_partial_pixels_or_poison_the_next_draw() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut path = "0.5 w 0 0 m 16 8 l S ".repeat(600);
    path.push_str("1 0 0 rg 0 0 16 8 re f");
    let bytes = scene(&[path.as_bytes()], false);
    let doc = Document::from_bytes(bytes.clone()).unwrap();
    let mut renderer = doc.renderer();
    let area = Region {
        x: 0,
        y: 0,
        width: 16,
        height: 8,
    };
    let queries = AtomicUsize::new(0);
    let stopped = renderer.region_with_cancel(1, 1., area, move || {
        queries.fetch_add(1, Ordering::Relaxed) >= 10
    });
    assert!(matches!(stopped, Err(Error::Cancelled)));
    assert_eq!(renderer.stats().draws, 0);
    assert_eq!(renderer.cached_pixel_bytes(), 0);
    let expected = Document::from_bytes(bytes)
        .unwrap()
        .renderer()
        .region(1, 1., area)
        .unwrap();
    assert_eq!(renderer.region(1, 1., area).unwrap(), expected);
    assert_eq!(renderer.stats().draws, 1);
    assert!(matches!(
        renderer.region_with_cancel(1, 1., area, || true),
        Err(Error::Cancelled)
    ));
    assert_eq!(doc.renderer().region(1, 1., area).unwrap(), expected);
}

/// Dos sesiones piden la misma imagen. Una la dibuja y la otra espera.
#[test]
fn cancelling_either_session_leaves_the_other_with_its_image() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};
    let path = "0.5 w 0 0 m 16 8 l S ".repeat(600);
    let bytes = scene(&[path.as_bytes()], false);
    let area = Region {
        x: 0,
        y: 0,
        width: 16,
        height: 8,
    };
    let draw = |r: &mut Renderer| r.region(1, 1., area);
    let expected = draw(&mut Document::from_bytes(bytes.clone()).unwrap().renderer()).unwrap();
    let wait = |ready: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(30), "relevo perdido");
            std::thread::yield_now()
        }
    };
    for cancel_first in [true, false] {
        let doc = Document::from_bytes(bytes.clone()).unwrap();
        // Consultas de cancelación de cada sesión. Dentro de la espera se
        // repiten, así que varias indican que ya está esperando.
        let asked = [const { AtomicUsize::new(0) }; 2].map(Arc::new);
        let second_left = Arc::new(AtomicBool::new(false));
        let (first, second) = (doc.session(), doc.session());
        let (a, b) = std::thread::scope(|scope| {
            let drawing = {
                let (asked, left) = (asked.clone(), second_left.clone());
                scope.spawn(move || {
                    let mut renderer = first.renderer();
                    let result = renderer.region_with_cancel(1, 1., area, move || {
                        if asked[0].fetch_add(1, SeqCst) != 10 {
                            return cancel_first && asked[0].load(SeqCst) > 10;
                        }
                        // A mitad del dibujo, hasta que la otra espera o se va.
                        wait(&|| match cancel_first {
                            true => asked[1].load(SeqCst) > 5,
                            false => left.load(SeqCst),
                        });
                        cancel_first
                    });
                    (result, renderer.stats())
                })
            };
            wait(&|| asked[0].load(SeqCst) > 10);
            let mut renderer = second.renderer();
            let asked = asked[1].clone();
            let result = renderer.region_with_cancel(1, 1., area, move || {
                asked.fetch_add(1, SeqCst) > 5 && !cancel_first
            });
            second_left.store(true, SeqCst);
            (drawing.join().unwrap(), (result, renderer.stats()))
        });
        let (finished, stopped) = if cancel_first { (b, a) } else { (a, b) };
        assert_eq!(finished.0.unwrap(), expected);
        assert_eq!((finished.1.draws, finished.1.shared_hits), (1, 0));
        assert!(matches!(stopped.0, Err(Error::Cancelled)));
        assert_eq!((stopped.1.draws, stopped.1.shared_hits), (0, 0));
        // Una tercera recibe la terminada. Si ya no existe, dibuja la suya.
        assert_eq!(draw(&mut doc.renderer()).unwrap(), expected);
    }
}

#[test]
#[cfg(feature = "write")]
fn layout_inherits_boxes_and_defers_unrelated_streams() {
    use centollo_pdf::native::structure::Id;
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox 5 0 R/CropBox[10 10 90 60]/Rotate 90/Count 2/Kids[3 0 R 4 0 R]>>"
            .to_vec(),
        // Una referencia indefinida equivale a null en 7.3.10. Para comprobar
        // la validación diferida, apuntamos a un objeto real que no es un flujo.
        b"<</Type/Page/Parent 2 0 R/UserUnit 2/Contents 6 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Rotate 0/CropBox[0 0 42 21]>>".to_vec(),
        b"[0 0 100 80]".to_vec(),
        b"<</Length 0>>".to_vec(),
    ]))
    .unwrap();
    let first = doc.page_info(1).unwrap();
    assert_eq!(first.id, Id(3, 0));
    assert_eq!(first.size, [100., 160.]);
    assert_eq!(first.rotation, 90);
    let next = doc.page_info(2).unwrap();
    assert_eq!(next.size, [42., 21.]);
    assert_eq!(next.rotation, 0);
    assert_eq!(doc.page_info(1).unwrap().matrix, first.matrix);
    assert!(doc.renderer().render(1, 100).is_err());
    assert_eq!(doc.page_size(2).unwrap(), [42., 21.]);
    assert!(doc.page_info(0).is_err());
    assert!(doc.page_info(3).is_err());
}

#[test]
fn rendered_size_includes_inherited_crop_rotation_and_user_unit() {
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 100 80]/CropBox[10 10 90 60]/Rotate 90/Count 1/Kids[3 0 R]>>"
            .to_vec(),
        b"<</Type/Page/Parent 2 0 R/UserUnit 2/Contents 4 0 R>>".to_vec(),
        stream("", b"1 0 0 rg 10 10 30 24 re f"),
    ]))
    .unwrap();
    let mut renderer = doc.renderer();
    let expected = doc
        .renderer()
        .render_region(1, 1.5, [0, 0, 150, 240])
        .unwrap();
    for _ in 0..2 {
        let (size, image) = renderer.render_with_size(1, 240).unwrap();
        assert_eq!(size, [100., 160.]);
        assert_eq!(size, doc.page_size(1).unwrap());
        assert_eq!(image.dimensions(), (150, 240));
        assert!(image.as_raw() == expected.as_raw());
    }
}

#[test]
#[cfg(feature = "fonts")]
fn sequential_text_reader_keeps_font_ids_and_graphics_state_local() {
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 160 80]/Count 3/Kids[3 0 R 4 0 R 5 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 6 0 R>>>>/Contents 8 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R>>>>/Contents 8 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Font<</F 7 0 R>>>>/Contents 9 0 R>>".to_vec(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Courier>>".to_vec(),
        stream("", b"BT /F 10 Tf 2 12 Td (WWii) Tj ET"),
        stream("", b"BT /F 6 Tf 30 23 Td (xy) Tj ET"),
    ]))
    .unwrap();
    let mut reader = doc.text_reader();
    for n in [1, 2, 3, 1, 1, 3] {
        let (size, text) = reader.page(n).unwrap();
        let other = doc.text_page(n).unwrap();
        assert_eq!(text.content, other.content);
        assert_eq!(size, doc.page_size(n).unwrap());
        assert_eq!(text.glyphs.len(), other.glyphs.len());
        for (a, b) in text.glyphs.iter().zip(other.glyphs) {
            assert_eq!(a.quad, b.quad)
        }
    }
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
fn process_black_separation_can_overprint_without_erasing_the_background() {
    let res = "/ExtGState << /Ink << /OP true /OPM 1 >> >> /ColorSpace << /Spot [/Separation /Black /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    let im = resources(res,b"0 1 0 rg 0 0 16 8 re f /Ink gs /Spot cs 0.5 scn 0 0 8 8 re f /Spot CS 0 SCN 2 w 12 0 m 12 8 l S",&[]).renderer().render(1,16).unwrap();
    assert!((126..=129).contains(&im[(4, 4)].0[1]));
    assert_eq!(im[(12, 4)].0, [0, 255, 0]);
}

#[test]
fn isolated_knockout_replaces_coverage_even_for_zero_opacity() {
    let res = "/XObject << /F 5 0 R >> /ExtGState << /Half << /ca 0.5 >> /None << /ca 0 >> >>";
    for knockout in [false, true] {
        let d = resources(
            res,
            b"0 1 0 rg 0 0 16 8 re f /F Do",
            &[stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency /I true /K {knockout} >>"
                ),
                b"1 0 0 rg 0 0 16 8 re f /Half gs 0 0 1 rg 4 0 8 8 re f /None gs 12 0 4 8 re f",
            )],
        );
        let mut r = d.renderer();
        let im = r.render(1, 16).unwrap();
        assert_eq!(im[(2, 3)].0, [255, 0, 0]);
        let center = im[(8, 3)].0;
        assert!(center[2].abs_diff(128) <= 1);
        assert!(center[usize::from(knockout)].abs_diff(127) <= 1);
        assert_eq!(center[usize::from(!knockout)], 0);
        assert_eq!(
            im[(14, 3)].0,
            if knockout { [0, 255, 0] } else { [255, 0, 0] }
        );
        assert_eq!(
            r.render_region(1, 1., [8, 3, 1, 1]).unwrap()[(0, 0)],
            im[(8, 3)]
        );
    }
}
#[test]
fn luminosity_mask_uses_backdrop_then_transfers_samples_including_outside_bbox() {
    let doc = resources(
        "/ExtGState << /G << /SMask << /S /Luminosity /BC [1 1 1] /TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> /G 5 0 R >> >> >>",
        b"/G gs 0 g 0 0 16 8 re f",
        &[stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 12 8] /Group << /S /Transparency /I true /CS /DeviceRGB >>",
            b"0 g 0 0 4 8 re f 0.5 g 4 0 4 8 re f",
        )],
    );
    let im = doc.renderer().render(1, 16).unwrap();
    assert_eq!(im[(2, 3)].0, [0; 3]);
    assert!(im[(6, 3)].0[0].abs_diff(128) <= 1);
    assert_eq!(im[(10, 3)].0, [255; 3]);
    assert_eq!(im[(14, 3)].0, [255; 3]);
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
fn normal_nonisolated_group_applies_parent_alpha_once_after_knockout() {
    for k in [true, false] {
        let d = resources(
            "/XObject << /F 5 0 R >> /ExtGState << /Half << /ca 0.5 >> >>",
            b"0 1 0 rg 0 0 16 8 re f /Half gs /F Do",
            &[stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency /I false /K {k} >>"
                ),
                b"1 0 0 rg 0 0 16 8 re f /Half gs 0 0 1 rg 4 0 8 8 re f",
            )],
        );
        let im = d.renderer().render(1, 16).unwrap();
        let wanted = if k { [0, 191, 64] } else { [64, 128, 64] };
        assert!(
            im[(6, 2)]
                .0
                .into_iter()
                .zip(wanted)
                .all(|(v, t)| v.abs_diff(t) <= 1)
        );
        assert_eq!(im[(2, 2)].0, [128, 128, 0]);
    }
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
fn nonisolated_blend_samples_each_backdrop_and_does_not_cache_it() {
    let res = "/XObject << /F 5 0 R >> /ExtGState << /Half << /ca .5 >> >>";
    for k in [true, false] {
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Resources << /ExtGState << /M << /BM /Multiply >> >> >> /Group << /S /Transparency /I false /K {k} >>"
            ),
            b"/M gs 1 0 0 rg 0 0 8 8 re f",
        );
        let d = resources(
            res,
            b"0 1 0 rg 0 0 8 8 re f 1 1 0 rg 8 0 8 8 re f /Half gs /F Do 1 0 0 1 8 0 cm /F Do",
            &[form],
        );
        let im = d.renderer().render(1, 16).unwrap();
        assert_eq!(im[(4, 4)].0, [0, 128, 0]);
        assert_eq!(im[(12, 4)].0, [255, 128, 0]);
    }
}
#[test]
fn nested_alpha_masks_intersect_in_parent_coordinates() {
    let form =
        "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency /I true >>";
    let doc = resources(
        "/ExtGState << /A << /SMask << /S /Alpha /G 5 0 R >> >> >>",
        b"/A gs 0 g 0 0 16 8 re f",
        &[
            stream(
                &format!(
                    "{form} /Resources << /ExtGState << /B << /SMask << /S /Alpha /G 6 0 R >> >> >> >>"
                ),
                b"/B gs 0 0 12 8 re f",
            ),
            stream(form, b"4 0 12 8 re f"),
        ],
    );
    let im = doc.renderer().render(1, 16).unwrap();
    for x in [2, 14] {
        assert_eq!(im[(x, 4)].0, [255; 3]);
    }
    assert_eq!(im[(8, 4)].0, [0; 3]);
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
fn gray_group_converts_marks_before_blending_and_restores_rgb() {
    // Multiplicar rojo por verde en RGB daría negro. En gris se obtiene 0,30 × 0,59.
    let doc = resources(
        "/XObject << /F 5 0 R >>",
        b"/F Do 0 0 1 rg 12 0 4 8 re f",
        &[
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 12 8] /Group << /S /Transparency /I true /CS /DeviceGray >> /Resources << /ExtGState << /M << /BM /Multiply >> >> /XObject << /G 6 0 R >> >>",
                b"1 0 0 rg 0 0 12 8 re f /M gs /G Do",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Matrix [0 1 -1 0 12 0] /Group << /S /Transparency /I true /CS /DeviceRGB >> /Resources << >>",
                b"0 1 0 rg 0 0 8 8 re f",
            ),
        ],
    );
    let im = doc.renderer().render(1, 16).unwrap();
    assert_eq!(im[(1, 3)].0, [77; 3]);
    assert_eq!(im[(8, 3)].0, [45; 3]);
    assert_eq!(im[(14, 3)].0, [0, 0, 255]);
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
#[cfg(feature = "jpeg")]
fn cmyk_decode_controls_inversion() {
    // Un MCU de cuatro componentes, DC = -8 con cuantización 128 y AC nulas.
    // Un único código de longitud uno para DC de categoría 4 y otro para EOB.
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    jpeg.extend([128; 64]);
    jpeg.extend([0xff, 0xc0, 0, 20, 8, 0, 8, 0, 8, 4]);
    for id in b"CMYK" {
        jpeg.extend([*id, 0x11, 0]);
    }
    for (table, v) in [(0, 4), (16, 0)] {
        jpeg.extend([0xff, 0xc4, 0, 20, table, 1]);
        jpeg.extend([0; 15]);
        jpeg.push(v);
    }
    jpeg.extend([0xff, 0xda, 0, 14, 4]);
    for id in b"CMYK" {
        jpeg.extend([*id, 0]);
    }
    jpeg.extend([0, 63, 0, 0x38, 0xe3, 0x8e, 0xff, 0xd9]);
    let render = |decode: &str| {
        let doc = sample_image(
            &format!(
                "/Width 8 /Height 8 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /Filter /DCTDecode {decode}"
            ),
            &jpeg,
        );
        doc.renderer().render(1, 16).unwrap()[(6, 2)].0
    };
    assert!(render("").iter().all(|&x| x > 240));
    assert!(render("/Decode [1 0 1 0 1 0 1 0]").iter().all(|&x| x < 30));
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

#[cfg(feature = "fonts")]
#[test]
fn pattern_is_clipped_to_glyphs_and_text_advance_is_preserved() {
    let doc = resources(
        "/Font << /F 5 0 R >> /Pattern << /P 6 0 R >>",
        b"/Pattern cs /P scn BT /F 8 Tf 0 1 Td (H) Tj (H) Tj ET 0 0 1 rg 15 0 1 8 re f",
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_vec(),
            stream(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2 /Resources << >>",
                b"1 0 0 rg 0 0 2 2 re f",
            ),
        ],
    );
    let image = doc.renderer().render(1, 64).unwrap();
    for lo in [0, 24] {
        assert!((lo..lo + 22).any(|x| (4..28).any(|y| image[(x, y)].0 == [255, 0, 0])));
    }
    assert_eq!(image[(62, 16)].0, [0, 0, 255]);
    assert_eq!(image[(56, 16)].0, [255; 3]);
    assert_eq!(doc.text_page(1).unwrap().content, "HH\n");
}

#[cfg(feature = "fonts")]
#[test]
fn mixed_custom_cmap_respects_boundaries_and_rejects_truncation() {
    let make = |body: &[u8]| {
        resources("/Font << /F 5 0 R >>",body,&[
        b"<< /Subtype /Type0 /Encoding 8 0 R /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /BaseFont /Helvetica /W [1 [500 700]] >>".to_vec(),
        stream("",b"2 beginbfchar <41> <0041> <8142> <0042> endbfchar"),
        stream("",b"2 begincodespacerange <00> <7F> <8000> <FFFF> endcodespacerange 2 begincidchar <41> 1 <8142> 2 endcidchar")
    ])
    };
    let page = make(b"BT /F 4 Tf 0 2 Td <41814241> Tj ET")
        .text_page(1)
        .unwrap();
    assert_eq!(page.content, "ABA\n");
    assert_eq!(page.glyphs.len(), 3);
    assert!(make(b"BT /F 4 Tf <4181> Tj ET").text_page(1).is_err());
}

#[test]
fn image_soft_mask_overrides_graphics_mask_and_color_key_only_for_that_image() {
    let doc = resources(
        "/XObject << /I 5 0 R >> /ExtGState << /G << /SMask << /S /Alpha /G 7 0 R >> >> >>",
        b"/G gs 8 0 0 8 0 0 cm /I Do 0 0 1 rg 1 0 1 1 re f",
        &[
            stream(
                "/Subtype/Image /Width 1 /Height 1 /ColorSpace/DeviceRGB /BitsPerComponent 8 /SMask 6 0 R /Mask [255 255 0 0 0 0]",
                &[255, 0, 0],
            ),
            stream(
                "/Subtype/Image /Width 1 /Height 1 /ColorSpace/DeviceGray /BitsPerComponent 8",
                &[255],
            ),
            stream(
                "/Subtype/Form /BBox [0 0 16 8] /Group << /S /Transparency /I true >>",
                b"",
            ),
        ],
    );
    let pixels = doc.renderer().render(1, 16).unwrap();
    assert_eq!(pixels[(3, 4)].0, [255, 0, 0]);
    assert_eq!(pixels[(12, 4)].0, [255; 3]);
}

#[test]
#[cfg(feature = "icc")]
fn pdfx_overprint_uses_the_black_ink_of_the_output_profile() {
    let cmyk = include_bytes!("../assets/icc/CGATS001Compat-v2-micro.icc");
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

#[cfg(feature = "fonts")]
#[test]
fn base_times_roman_keeps_the_metrics_of_the_embedded_equivalent() {
    let resource = "/XObject << >> /Font << /F 5 0 R >>";
    let content = b"BT /F 6 Tf 1 1 Td (Rise) Tj ET";
    let fallback = resources(
        resource,
        content,
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        ],
    );
    let embedded=resources(resource,content,&[
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Example /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /Example /FontFile3 7 0 R >>".to_vec(),
        stream("/Subtype /Type1C",include_bytes!("../assets/chromserif/ChromSerif.cff"))]);
    let expected = embedded.renderer().render(1, 256).unwrap();
    assert!(expected.enumerate_pixels().any(|(_, _, p)| p.0 == [0; 3]));
    assert_eq!(fallback.renderer().render(1, 256).unwrap(), expected);
}

#[cfg(feature = "brotli")]
#[test]
fn brotli_streams_are_read_and_limited() {
    // «1 0 0 rg 0 0 16 8 re f» comprimido con Brotli.
    let mut data = vec![139, 10, 128];
    data.extend(b"1 0 0 rg 0 0 16 8 re f");
    data.push(3);
    let page = |data: &[u8]| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("/Filter /BrotliDecode", data),
        ])
    };
    let doc = Document::from_bytes(page(&data)).unwrap();
    let image = doc.renderer().render(1, 16).unwrap();
    assert_eq!(image[(7, 4)].0, [255, 0, 0]);
    let small = Options {
        decoded_bytes: 10,
        ..Default::default()
    };
    let doc = Document::from_bytes_with(page(&data), small).unwrap();
    assert!(matches!(doc.renderer().render(1, 16), Err(Error::Limit(_))));
    let doc = Document::from_bytes(page(&data[..12])).unwrap();
    assert!(doc.renderer().render(1, 16).is_err());
}
