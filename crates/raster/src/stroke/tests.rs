use super::*;

#[test]
fn prepared_faint_edges_match_the_scan_across_bands() {
    // Bordes invertidos, inclinados, fuera de página y en centros de muestra.
    for matrix in [
        Matrix([1., 0., 0., 1., 0., 0.]),
        Matrix([0.3, -1.2, 0.5, 0.3, -3., 19.]),
        Matrix([-1., 0.3, 0.25, 1., 17., -2.]),
        Matrix([1., 0., 1., 0., 0., 0.]),
    ] {
        let mut path = Path::default();
        path.rect(matrix, [1.125, -2.875, 14.25, 29.]).unwrap();
        let prepared = FaintQuad::new(&path, 4, 19 * 4).unwrap();
        for start in (0..19 * 4).step_by(8) {
            let band = start..(start + 8).min(19 * 4);
            let fresh = || Vec::from_iter((0..band.len()).map(|_| Crossings::default()));
            let (mut direct, mut cached) = (fresh(), fresh());
            batch::scan(
                &path,
                4,
                4,
                band.end / 4,
                &band,
                start,
                batch::CROSSINGS,
                &mut direct,
            )
            .unwrap();
            let active = prepared.scan(&band, &mut cached);
            for (y, (mut a, mut b)) in band.zip(direct.into_iter().zip(cached)) {
                if a.len > 0 {
                    assert!(active.contains(&y));
                }
                let clip = Row::Many(vec![[0.25, 5.75], [6.25, 19.]]);
                assert!(a.intersect(&clip, false) == b.intersect(&clip, false));
            }
        }
        path.rect(matrix, [1., 1., 5., 12.]).unwrap();
        assert!(FaintQuad::new(&path, 4, 19 * 4).is_none());
    }
}

#[test]
fn adjacent_faint_stripes_share_a_pixel_without_leaking_paper() {
    let run = |workers| {
        let mut canvas = Canvas::new(20, 67, 4, 1 << 20).unwrap();
        canvas.set_threads(workers);
        let stripes = (0..20)
            .map(|i| {
                let mut outline = Path::default();
                outline
                    .rect(Matrix::default(), [i as f64 + 0.25, 0., 1., 67.])
                    .unwrap();
                Faint {
                    outline,
                    ink: if i % 2 == 0 {
                        [0., 0., 0.]
                    } else {
                        [200., 0., 0.]
                    },
                    alpha: 1.,
                }
            })
            .collect::<Vec<_>>();
        canvas.paint_faint(&stripes).unwrap();
        canvas.finish()
    };
    let pixels = run(1);
    for row in pixels.chunks_exact(20) {
        assert_eq!(row[1], [150, 0, 0]);
        assert_eq!(row[2], [50, 0, 0]);
    }
    assert_eq!(pixels, run(4));
}

#[test]
fn repeated_faint_ink_preserves_each_rounding_step() {
    let background = [
        [255.; 3],
        [255.; 3],
        [0., 255., 0.],
        [0., 255., 0.],
        [7.25, 99., 128.],
    ];
    for (alpha, copies) in [(0., 2), (1., 5), (0.003, 71), (0.5, 2048)] {
        let line = Faint {
            outline: Path::default(),
            ink: [0., 12.75, 255.],
            alpha,
        };
        let mut expected = background;
        for _ in 0..copies {
            for pixel in &mut expected {
                for (value, ink) in pixel.iter_mut().zip(line.ink) {
                    *value += (ink - *value) * alpha;
                }
            }
        }
        let mut actual = background;
        line.paint(&mut actual, copies);
        assert_eq!(actual, expected);
    }
}

#[test]
fn consecutive_faint_strokes_respect_order_clips_and_sampling() {
    let draw = |separate: bool, samples, budget, threads| {
        let mut canvas = Canvas::new(19, 35, samples, budget).unwrap();
        canvas.set_threads(threads);
        let mut clip = Path::default();
        clip.rect(Matrix::default(), [1.25, 1.5, 16., 33.]).unwrap();
        canvas.clip(&clip, false).unwrap();
        let mut list = Vec::new();
        for (copies, y, ink, alpha) in [
            (512, 10.25, [0., 0., 255.], 0.003),
            (3, 10.25, [255., 17., 32.], 0.003),
            (2, 10.25, [255., 17., 32.], 0.25),
            (1, 21.75, [255., 17., 32.], 0.25),
            (5, 10.25, [0., 0., 255.], 0.003),
        ] {
            let path = line(&[[-3., y], [21., y + 6.]]);
            let (outline, _) = canvas.outline(&path, &stroke(14., 0, 0)).unwrap().unwrap();
            for _ in 0..copies {
                list.push(Faint {
                    outline: outline.clone(),
                    ink,
                    alpha,
                });
                if separate {
                    // Un trazo sin tinta separa las copias sin alterar el fondo
                    // ni promediar las submuestras antes de terminar el lote.
                    list.push(Faint {
                        outline: outline.clone(),
                        ink,
                        alpha: 0.,
                    });
                }
            }
        }
        canvas.paint_faint(&list).unwrap();
        canvas.finish()
    };
    for (samples, limit) in [(1, 1 << 20), (4, 1 << 20), (4, 32 << 10)] {
        let expected = draw(true, samples, limit, 1);
        assert_eq!(expected[0], [255; 3]);
        assert_ne!(expected[13 * 19 + 8], [255; 3]);
        assert_eq!(draw(false, samples, limit, 4), expected);
    }
}

#[test]
fn closed_miters_match_the_union_of_segments_and_joins() {
    let m = Matrix([1.12, -0.07, 0.13, 1.24, 4.1, 7.3]);
    let inverse = m.inverse().unwrap();
    for (radius, limit) in [(0.8, 10.), (4.1, 1.1), (12., 3.)] {
        let mut style = stroke(radius * 2., 0, 0);
        style.matrix = m;
        style.miter = limit;
        let mut path = Path::default();
        for n in [12, 49, 80] {
            for i in 0..n {
                let angle = std::f64::consts::TAU * f64::from(i) / f64::from(n);
                let r = if n == 49 || i % 2 == 0 { 44. } else { 23. };
                let p = m.map([77. + r * angle.cos(), 61. + r * angle.sin()]);
                if i == 0 {
                    path.begin(p).unwrap()
                } else {
                    path.line(p).unwrap()
                }
                if i == 3 {
                    path.line(p).unwrap();
                }
            }
            path.close().unwrap();
            let mut reference = Path::default();
            let points = path.contours().next().unwrap();
            continuous(
                &mut reference,
                points.iter().map(|&p| inverse.map(p)),
                true,
                m,
                radius,
                &style,
            )
            .unwrap();
            let canvas = || Canvas::new(192, 180, 4, 4 << 20).unwrap();
            let (ring, _) = canvas().outline(&path, &style).unwrap().unwrap();
            assert_eq!(ring.starts.len(), 2);
            let render = |p| {
                let mut c = canvas();
                c.fill(p, [0; 3], false).unwrap();
                c.finish()
            };
            let (a, b) = (render(&ring), render(&reference));
            assert_eq!(
                a.iter().zip(b).filter(|(x, y)| **x != *y).count(),
                0,
                "{n} {radius}"
            );
            path.clear();
        }
    }
}
fn stroke(width: f64, cap: u8, join: u8) -> Stroke<'static> {
    Stroke {
        matrix: Matrix::default(),
        width,
        cap,
        join,
        miter: 10.,
        dash: &[],
        phase: 0.,
    }
}
fn line(points: &[Point]) -> Path {
    let mut path = Path::default();
    path.begin(points[0]).unwrap();
    for p in &points[1..] {
        path.line(*p).unwrap();
    }
    path
}
fn draw(path: &Path, s: &Stroke<'_>) -> Vec<Color> {
    let mut c = Canvas::new(16, 16, 4, 1 << 20).unwrap();
    c.stroke(path, [0.; 3], s).unwrap();
    c.finish()
}

#[test]
fn horizontal_ink_is_independent_of_sample_phase() {
    for y in [4.1, 4.25, 4.5, 4.75, 5.] {
        for cap in 0..=2 {
            let pixels = draw(&line(&[[14., y], [2., y]]), &stroke(0.1, cap, 0));
            for x in 3..13 {
                let ink =
                    (255 - pixels[4 * 16 + x][0]) as usize + (255 - pixels[5 * 16 + x][0]) as usize;
                assert!((25..=26).contains(&ink), "{ink} y={y}");
            }
        }
    }
}

#[test]
fn horizontal_caps_and_clip_preserve_area() {
    for (cap, extra) in [(0, 0.), (1, std::f64::consts::FRAC_PI_4), (2, 1.)] {
        let pixels = draw(&line(&[[2., 4.5], [10., 4.5]]), &stroke(1., cap, 0));
        let ink: f64 = pixels.iter().map(|p| f64::from(255 - p[0]) / 255.).sum();
        assert!((ink - 8. - extra).abs() < 0.01);
    }
    let mut c = Canvas::new(16, 16, 4, 1 << 20).unwrap();
    let mut rect = Path::default();
    rect.rect(Matrix::default(), [5.5, 1., 2., 9.]).unwrap();
    c.clip(&rect, false).unwrap();
    let mut s = stroke(0.25, 0, 0);
    s.matrix = Matrix([0., 2., -3., 0., 0., 0.]);
    c.stroke(&line(&[[-100., 4.5], [100., 4.5]]), [0.; 3], &s)
        .unwrap();
    let p = c.finish();
    assert_eq!(
        p[4 * 16 + 4..4 * 16 + 9]
            .iter()
            .map(|c| c[0])
            .collect::<Vec<_>>(),
        [255, 192, 128, 192, 255]
    );
}

#[test]
fn joins_are_independent_of_caps_and_repeated_points() {
    let plain = line(&[[2., 10.], [10., 10.], [10., 2.]]);
    let repeated = line(&[
        [2., 10.],
        [2., 10.],
        [10., 10.],
        [10., 10.],
        [10., 2.],
        [10., 2.],
    ]);
    for cap in 0..=2 {
        for join in 0..=2 {
            let s = stroke(6., cap, join);
            let pixels = draw(&plain, &s);
            assert_eq!(pixels, draw(&repeated, &s));
            let corner = pixels[12 * 16 + 12][0];
            match join {
                0 => assert_eq!(corner, 0),
                1 => assert!((1..255).contains(&corner)),
                _ => assert_eq!(corner, 255),
            }
        }
    }
    let mut closed = plain;
    closed.line([2., 2.]).unwrap();
    closed.close().unwrap();
    for join in 0..=2 {
        assert_eq!(
            draw(&closed, &stroke(6., 1, join)),
            draw(&closed, &stroke(6., 0, join))
        );
    }
}

#[test]
fn discarding_offscreen_contours_preserves_crossings_and_wide_joins() {
    let mut s = stroke(2., 0, 2);
    s.matrix = Matrix([5., 0., 2., 1., 0., 0.]);
    let wide = line(&[[-3., 0.], [-3., 15.]]);
    assert!(draw(&wide, &s)[8 * 16][0] < 255);
    let edge = line(&[[-16., 10.], [-3., 8.], [-16., 6.]]);
    let ink = draw(&edge, &stroke(2., 0, 0));
    assert!(ink[8 * 16][0] < 255);
    let crossing = line(&[[-12., -12.], [30., 30.]]);
    let mut both = crossing.clone();
    both.begin([-20., 1.]).unwrap();
    both.line([-21., 7.]).unwrap();
    let s = stroke(0., 2, 1);
    assert_eq!(draw(&crossing, &s), draw(&both, &s));
    assert!(draw(&crossing, &s)[7 * 16 + 7][0] < 255);
    let mut dash = stroke(1., 0, 0);
    dash.dash = &[0., 0.];
    assert!(
        Canvas::new(2, 2, 4, 4096)
            .unwrap()
            .stroke(&wide, [0.; 3], &dash)
            .is_err()
    );
}

#[test]
fn dense_strokes_over_an_opaque_image_keep_every_row_of_the_backdrop() {
    for samples in [1, 2, 3, 4, 8] {
        let run = |expand| {
            let mut canvas = Canvas::new(16, 16, samples, 1 << 20).unwrap();
            let bg = [[240, 220, 200, 255]];
            assert!(canvas.blit_nearest(&bg, 1, Matrix([1. / 16., 0., 0., 1. / 16., 0., 0.])));
            if expand {
                canvas.flush();
            }
            let mut style = stroke(2., 0, 0);
            style.dash = &[0.0001, 0.0001];
            for y in [4., 11.] {
                canvas
                    .stroke(&line(&[[2., y], [14., y]]), [0.; 3], &style)
                    .unwrap();
            }
            if expand {
                canvas.flush();
            }
            canvas.finish()
        };
        let pixels = run(false);
        assert_eq!(pixels, run(true));
        assert_eq!(pixels[11 * 16 + 8], [120, 110, 100]);
        assert_eq!(pixels[15 * 16 + 8], [240, 220, 200]);
    }
}

#[test]
fn separate_discs_keep_the_slope_of_every_edge() {
    // Sin solapes, un error en una arista de varias subfilas queda visible.
    for (sx, sy) in [(4., 4.), (-4., 3.1), (2.3, -3.7), (-1.1, -1.9)] {
        for samples in [1, 3, 4] {
            let mut s = stroke(2., 1, 1);
            s.matrix = Matrix([sx, 0., 0., sy, 60.13, 41.21]);
            let points: Vec<_> = (-2..=2)
                .flat_map(|j| (-3..=3).map(move |i| [i, j]))
                .map(|[i, j]| [f64::from(i) * 9.37 / sx, f64::from(j) * 9.11 / sy])
                .collect();
            let make = || Canvas::new(120, 80, samples, 8 << 20).unwrap();
            let ink = [20., 37., 210.];
            let mut plain = make();
            for &p in &points {
                let mut path = Path::default();
                path.begin(p).unwrap();
                path.line(p).unwrap();
                plain.stroke(&path, ink, &s).unwrap();
            }
            let mut fast = make();
            assert!(fast.stroke_dots(&points, ink, &s));
            assert!(fast.finish() == plain.finish(), "{sx} {sy} {samples}");
        }
    }
}

#[test]
fn batched_round_caps_match_the_polygon_at_sample_edges() {
    // Desde una subfila por disco hasta el diámetro máximo del lote.
    for (cap, sx, sy) in [
        (0, 0.1, -0.125),
        (1, -0.098, -0.125),
        (1, 0.1, -0.125),
        (1, 0.1, -0.1251),
        (1, -0.098, 0.13),
        (1, 0.31, -0.37),
        (1, 1.3, 0.71),
        (1, -4., 4.),
        (2, 0.1, -0.9),
    ] {
        // La serie larga ocupa varios bloques de centros en cada ordenada.
        for (samples, columns) in [(1, 37), (3, 37), (4, 37), (4, 150)] {
            let mut s = stroke(2., cap, 1);
            s.matrix = Matrix([sx, 0., 0., sy, 7.25, 8.75]);
            let step = 17.02 / f64::from(columns);
            let points: Vec<_> = (0..11 * columns)
                .map(|i| {
                    [
                        f64::from(i % columns) * step,
                        f64::from(i / columns) * 0.875,
                    ]
                })
                .collect();
            let make = || {
                let mut c = Canvas::new(16, 12, samples, 8 << 20).unwrap();
                let mut clip = Path::default();
                clip.rect(Matrix::default(), [1.2, 0.13, 13.2, 9.3])
                    .unwrap();
                c.clip(&clip, false).unwrap();
                c
            };
            let mut plain = make();
            let ink = [20., 37., 210.];
            for &p in &points {
                let mut path = Path::default();
                path.begin(p).unwrap();
                path.line(p).unwrap();
                plain.stroke(&path, ink, &s).unwrap();
            }
            let mut fast = make();
            assert!(fast.stroke_dots(&points, ink, &s));
            assert!(
                fast.finish() == plain.finish(),
                "{cap} {sx} {sy} {samples} {columns}"
            );
        }
    }
    let c = Canvas::new(16, 12, 4, 8 << 20).unwrap();
    assert!(!c.can_stroke_dots(Matrix([1., 0., 0., 4.1, 0., 0.]), 2., 1));
}

#[test]
fn dots_beyond_the_surface_do_not_settle_the_background() {
    // La superficie mayor conserva intervalos diferidos.
    for (size, deferred) in [(40, false), (300, true)] {
        let side = size as f64;
        let mid = side / 2.;
        let mut cover = Path::default();
        cover.rect(Matrix::default(), [0., 0., side, side]).unwrap();
        let mut round = Path::default();
        disk(
            &mut round,
            Matrix::default(),
            [mid - 1.7, mid + 1.6],
            side * 0.38,
        )
        .unwrap();
        // El inglete aleja el límite aunque un punto no tenga uniones. Con cada
        // tipo hay casos a los dos lados.
        for (join, miter) in [(0, 10.), (0, 1.), (1, 10.), (2, 3.)] {
            let mut s = stroke(3., 1, join);
            s.miter = miter;
            for at in [
                [-40., mid],
                [-8., mid],
                [-1.4, mid],
                [mid, side + 4.],
                [mid, side + 21.],
                [mid, mid],
            ] {
                let run = |fast: bool| {
                    let mut c = Canvas::new(size, size, 4, 8 << 20).unwrap();
                    assert_eq!(c.runs.is_some(), deferred);
                    c.fill_ink(&cover, [251.4, 230.2, 40.7], false).unwrap();
                    if fast {
                        assert!(c.stroke_dots(&[at, at], [9.; 3], &s));
                    } else {
                        for _ in 0..2 {
                            c.stroke(&line(&[at, at]), [9.; 3], &s).unwrap();
                        }
                    }
                    c.clip(&round, false).unwrap();
                    c.fill_ink(&cover, [20.6, 31.3, 199.5], false).unwrap();
                    c.finish()
                };
                assert!(run(true) == run(false), "{size} {join} {miter} {at:?}");
            }
        }
    }
}

#[test]
fn compacted_rotated_rectangles_keep_open_tail_and_reject_dashes() {
    let m = Matrix([0.8, 0.6, -0.6, 0.8, 7., 1.]);
    let mut path = Path::default();
    for x in [0., 4.] {
        path.begin(m.map([x, 1.])).unwrap();
        for p in [[x + 2., 1.], [x + 3., 1.], [x + 3., 4.], [x, 4.]] {
            path.line(m.map(p)).unwrap();
        }
        path.close().unwrap();
    }
    path.begin([2., 12.]).unwrap();
    path.compact_rotated().unwrap();
    assert_eq!(path.boxes.len(), 2);
    assert_eq!(path.current().unwrap(), [2., 12.]);
    path.line([13., 13.]).unwrap();
    let mut s = stroke(0.24, 1, 1);
    let pixels = draw(&path, &s);
    assert!(pixels[..16 * 10].iter().any(|&p| p != [255; 3]));
    assert!(pixels[16 * 12..].iter().any(|&p| p != [255; 3]));
    s.dash = &[2., 2.];
    let mut canvas = Canvas::new(16, 16, 4, 1 << 20).unwrap();
    assert!(matches!(canvas.stroke(&path, [0.; 3], &s), Err(Limit)));
    path.clear();
    assert!(path.box_axis.is_none());
    path.rect(m, [1., 1., 2., 3.]).unwrap();
    path.begin([0., 0.]).unwrap();
    for p in [[4., 0.], [5., 3.], [1., 3.], [0., 0.]] {
        path.line(p).unwrap();
    }
    path.begin([2., 12.]).unwrap();
    let before = path.points.clone();
    assert!(path.compact_rotated().is_err());
    assert_eq!(path.points, before);
}

#[test]
fn external_curve_restores_length_before_dashed_stroke() {
    let canvas = Canvas::new(16, 16, 4, 1 << 20).unwrap();
    let mut exact = line(&[[-20., 4.]]);
    let mut clipped = exact.clone();
    let [a, b, z] = [[-18000., -80.], [-17000., 20.], [-8., 6.]];
    exact.cubic(a, b, z).unwrap();
    clipped.cubic_in(&canvas, a, b, z).unwrap();
    assert_eq!(clipped.weight(), 2);
    assert!(exact.weight() > 100);
    for path in [&mut exact, &mut clipped] {
        path.line([18., 6.]).unwrap();
        path.begin([1., 10.]).unwrap();
        path.line([10., 14.]).unwrap();
    }
    assert_eq!(clipped.expanded().unwrap().points, exact.points);
    let mut s = stroke(1., 0, 0);
    s.dash = &[500., 200.];
    assert_eq!(draw(&clipped, &s), draw(&exact, &s));
    clipped.clear();
    assert!(clipped.deferred.is_empty());
    clipped.begin([2., 5.]).unwrap();
    clipped.cubic_in(&canvas, a, b, z).unwrap();
    assert!(clipped.deferred.is_empty());
}

#[test]
fn closing_a_moveto_marks_only_the_round_cap() {
    let mut point = line(&[[8., 8.]]);
    assert!(
        draw(&point, &stroke(4., 1, 0))
            .iter()
            .all(|p| *p == [255; 3])
    );
    point.close().unwrap();
    for cap in 0..=2 {
        let pixels = draw(&point, &stroke(4., cap, 0));
        assert_eq!(pixels[8 * 16 + 8], if cap == 1 { [0; 3] } else { [255; 3] });
    }
}

#[test]
fn combined_stroke_knocks_out_fill_before_blending() {
    let mut path = Path::default();
    path.rect(Matrix::default(), [3., 3., 10., 10.]).unwrap();
    for opacity in [0., 0.5, 1.] {
        let mut canvas = Canvas::new(16, 16, 4, 1 << 20).unwrap();
        canvas
            .fill_stroke(
                &path,
                [255., 0., 0.],
                false,
                [0., 0., 255.],
                opacity,
                &stroke(4., 0, 0),
            )
            .unwrap();
        let pixels = canvas.finish();
        assert_eq!(pixels[8 * 16 + 8], [255, 0, 0]);
        assert_eq!(pixels[8 * 16 + 3], pixels[8 * 16 + 2]);
        assert_eq!(pixels[8 * 16 + 3][2], 255);
        assert!(pixels[8 * 16 + 3][0].abs_diff(((1. - opacity) * 255.).round() as u8) <= 1);
    }
}

#[test]
fn mixed_short_strokes_match_individual_paths() {
    let marks = [
        [[3., 6.], [3., 6.]],
        [[1., 7.25], [8., 7.25]],
        [[8.5, 7.25], [2., 7.25]],
        [[-2., 7.25], [3., 7.25]],
        [[7., 7.25], [7., 7.25]],
        [[-2., 1.], [-2., 7.]],
        [[3.5, 1.], [3.5, 7.]],
        [[4., 1.], [4., 7.]],
        [[8., 13.], [8., 9.]],
    ];
    for samples in [1, 4] {
        let mut batch = Canvas::new(16, 16, samples, 1 << 20).unwrap();
        let mut single = Canvas::new(16, 16, samples, 1 << 20).unwrap();
        let s = stroke(1.25, 1, 0);
        assert!(batch.stroke_marks(&marks, [0.; 3], &s));
        for pair in marks {
            single.stroke(&line(&pair), [0.; 3], &s).unwrap();
        }
        assert_eq!(batch.finish(), single.finish());
    }
}

#[test]
fn short_strokes_keep_holes_in_the_clip_and_subpixel_edges() {
    let mut clip = Path::default();
    for x in [0.25, 4.875, 9.5] {
        clip.rect(Matrix::default(), [x, 0.5, 3.75, 15.]).unwrap();
    }
    let marks = [
        [[5., 8.], [5., 8.]],
        [[3.5, 7.], [3.5, 7.]],
        [[6., 8.], [1., 8.]],
        [[11., 8.], [6., 8.]],
        [[1., 7.25], [8., 7.25]],
        [[4., 7.25], [4., 2.75]],
        [[9.5, 7.25], [9.5, 2.75]],
        [[10., 4.], [10., 4.125]],
        [[10., 4.], [10.125, 4.]],
    ];
    for samples in [1, 2, 4, 8] {
        for width in [0.25, 1., 1.75] {
            let paint = |batch| {
                let mut canvas = Canvas::new(16, 16, samples, 1 << 20).unwrap();
                canvas.clip(&clip, false).unwrap();
                assert!(!canvas.clip.2);
                let style = stroke(width, 1, 1);
                if batch {
                    assert!(canvas.stroke_marks(&marks, [0.; 3], &style));
                } else {
                    for points in marks {
                        canvas.stroke(&line(&points), [0.; 3], &style).unwrap();
                    }
                }
                canvas.finish()
            };
            assert_eq!(paint(true), paint(false), "{samples} {width}");
        }
    }
}

#[test]
fn small_rectangles_preserve_clipping_and_winding() {
    let mut batch = Canvas::new(16, 16, 4, 1 << 20).unwrap();
    let mut single = Canvas::new(16, 16, 4, 1 << 20).unwrap();
    for [x, y, w, h] in [
        [7.5, 3.2, -4., 6.],
        [-1., 4.75, 3., 2.],
        [12., 16.25, 8., -6.],
    ] {
        let mut path = Path::default();
        path.rect(Matrix::default(), [x, y, w, h]).unwrap();
        single.fill_ink(&path, [0.; 3], false).unwrap();
        assert!(batch.fill_small_rect([x, y, x + w, y + h], [0.; 3]));
    }
    assert_eq!(batch.finish(), single.finish());
}

#[test]
fn fill_and_line_share_subpixel_coverage_in_an_isolated_group() {
    let mut path = Path::default();
    path.rect(Matrix::default(), [3., 3., 10., 10.]).unwrap();
    let mut canvas = Canvas::isolated(16, 16, 4, 1 << 20).unwrap();
    canvas
        .fill_stroke(
            &path,
            [255., 0., 0.],
            false,
            [0., 0., 255.],
            0.5,
            &stroke(1., 0, 0),
        )
        .unwrap();
    let pixels = canvas.rgba();
    let [red, green, blue, alpha] = pixels[8 * 16 + 3];
    assert!(red.abs_diff(170) <= 1 && green == 0 && blue.abs_diff(85) <= 1);
    assert!(alpha.abs_diff(191) <= 1);
}
#[test]
fn round_joins_paint_the_same_as_whole_disks() {
    let style = stroke(12., 0, 1);
    let paint = |outline: &Path| {
        let mut canvas = Canvas::new(80, 80, 4, 1 << 24).unwrap();
        canvas.fill_ink(outline, [0.; 3], false).unwrap();
        canvas.finish()
    };
    let b = [40., 40.];
    let turns = [
        0f64, 1., 10., 45., 90., 135., 179., 180., 181., 250., 300., 359.,
    ];
    // Un tramo más corto que el radio, como el resto de un guion, no tapa la
    // parte del círculo que queda fuera del sector.
    let short = [45., 135., 180., 250., 300.];
    let cases = turns.map(|degrees| (degrees, 25., 25.)).into_iter();
    let cases = cases
        .chain(short.map(|degrees| (degrees, 25., 0.5)))
        .chain(short.map(|degrees| (degrees, 3., 25.)));
    for (degrees, before, after) in cases {
        let reach = |angle: f64, length: f64| {
            let (sin, cos) = angle.to_radians().sin_cos();
            shift(b, [cos, sin], length)
        };
        let (a, c) = (reach(20., -before), reach(20. + degrees, after));
        let mut whole = Path::default();
        let mut sector = Path::default();
        for path in [&mut whole, &mut sector] {
            for (p, q) in [(a, b), (b, c)] {
                segment(path, style.matrix, p, q, 6., [0; 2]).unwrap();
            }
        }
        disk(&mut whole, style.matrix, b, 6.).unwrap();
        connect(&mut sector, style.matrix, [a, b, c], 6., &style).unwrap();
        assert!(sector.points.len() <= whole.points.len());
        for (x, y) in paint(&whole).iter().zip(paint(&sector)) {
            // Los dos polígonos inscritos empiezan en vértices distintos.
            assert!(x[0].abs_diff(y[0]) <= 12, "{degrees}, {before}, {after}");
        }
    }
}
#[test]
fn thin_strokes_keep_the_surface_below_them() {
    for (width, height) in [(64, 48), (320, 256)] {
        let mut ring = Path::default();
        for i in 0..=2000 {
            let (y, x) = (f64::from(i) * 0.02).sin_cos();
            let r = 20. + f64::from(i % 7) * 0.3;
            let p = [32. + r * x, 24. + r * y];
            if i == 0 {
                ring.begin(p).unwrap()
            } else {
                ring.line(p).unwrap()
            }
        }
        let style = stroke(0.2, 1, 1);
        let draw = |flush: bool| {
            let mut canvas = Canvas::new(width, height, 4, 16 << 20).unwrap();
            let mut page = Path::default();
            page.rect(Matrix::default(), [0., 0., width as f64, height as f64])
                .unwrap();
            canvas.fill(&page, [200, 30, 60], false).unwrap();
            if flush {
                canvas.flush();
            }
            canvas.stroke(&ring, [0.; 3], &style).unwrap();
            canvas.finish()
        };
        let expected = draw(true);
        assert!(expected.iter().any(|p| p[0] < 190));
        assert!(draw(false) == expected);
    }
}
