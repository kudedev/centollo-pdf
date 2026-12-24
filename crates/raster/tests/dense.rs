//! El mismo dibujo con pocos contornos y con más de 16 millones de cruces.
use centollo_raster::{Canvas, Color, Failure, Matrix, Path};
use std::sync::atomic::{AtomicUsize, Ordering};

fn render(path: &Path, odd: bool, jobs: usize) -> Vec<Color> {
    let mut canvas = Canvas::new(32, 128, 4, 16 << 20).unwrap();
    canvas.set_threads(jobs);
    let mut clip = Path::default();
    for (x, w) in [(0., 10.25), (10.75, 20.)] {
        clip.rect(Matrix::default(), [x, 1.5, w, 125.]).unwrap();
    }
    canvas.clip(&clip, false).unwrap();
    canvas.fill(path, [0; 3], odd).unwrap();
    canvas.finish()
}

fn compare(small: &Path, large: &Path, odd: bool) {
    let reference = render(small, odd, 1);
    let actual = render(large, odd, 1);
    assert_eq!(actual, render(large, odd, 4));
    for (i, (a, b)) in actual.iter().zip(&reference).enumerate() {
        assert!(a[0].abs_diff(b[0]) <= 2, "píxel {i}: {a:?} frente a {b:?}");
    }
}

#[test]
fn thin_pieces_share_a_fill_with_a_curve_a_bridge_and_a_hole() {
    let drawing = |pairs| {
        let mut path = Path::default();
        for _ in 0..pairs {
            for x in [2., 16.] {
                path.begin([x, 0.]).unwrap();
                path.line([x + 0.625, 0.]).unwrap();
                path.line([x, 128.]).unwrap();
                path.close().unwrap();
            }
        }
        // Contorno exterior curvo unido a la última pieza por un puente
        // de ida y vuelta. El hueco se cierra de forma implícita.
        path.line([6., 12.]).unwrap();
        path.cubic([12., 3.], [22., 3.], [28., 12.]).unwrap();
        for p in [[28., 110.], [6., 110.], [6., 12.], [16., 0.]] {
            path.line(p).unwrap();
        }
        path.begin([12., 20.]).unwrap();
        for p in [[12., 80.], [24., 80.], [24., 20.]] {
            path.line(p).unwrap();
        }
        path
    };
    let large = drawing(9_000);
    compare(&drawing(1), &large, false);
    let row = &render(&large, false, 4)[32 * 40..][..32];
    assert_eq!(row[8], [0; 3]);
    assert_eq!(row[14], [255; 3]);
    assert!((1..255).contains(&row[16][0]));
}

fn opposing_loops(pairs: usize) -> Path {
    let mut path = Path::default();
    for _ in 0..pairs {
        path.rect(Matrix::default(), [-2., -10., 25., 150.])
            .unwrap();
        path.rect(Matrix::default(), [33., -10., -19., 150.])
            .unwrap();
    }
    path
}

#[test]
fn opposite_winding_and_parity_survive_repetition_and_clipping() {
    let few = opposing_loops(1);
    let many = opposing_loops(8_001);
    for odd in [false, true] {
        compare(&few, &many, odd);
    }
    let twice = opposing_loops(8_002);
    assert!(render(&twice, true, 4).iter().all(|p| *p == [255; 3]));
    assert_eq!(render(&twice, false, 4), render(&few, false, 1));
}

#[test]
fn heavy_fill_checks_memory_before_painting_and_stops_between_bands() {
    let many = opposing_loops(8_001);
    let mut small = Canvas::new(32, 128, 4, 1 << 20).unwrap();
    assert_eq!(small.fill(&many, [0; 3], true), Err(Failure::Limit));
    assert!(small.finish().iter().all(|p| *p == [255; 3]));
    let mut canvas = Canvas::new(32, 128, 4, 16 << 20).unwrap();
    let checks = AtomicUsize::new(0);
    let result = canvas.fill_ink_with_cancel(&many, [0.; 3], true, &|| {
        checks.fetch_add(1, Ordering::Relaxed) == 1
    });
    assert_eq!(result, Err(Failure::Cancelled));
    assert_eq!(checks.into_inner(), 2);
}
