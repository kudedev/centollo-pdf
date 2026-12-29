//! Transparencia: grupos, máscaras suaves, exclusión y modos de fusión.
use super::*;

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
