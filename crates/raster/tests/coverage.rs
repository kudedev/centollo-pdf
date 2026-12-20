//! Referencia independiente de baja velocidad para escenas pequeñas.
use centollo_raster::{Canvas, Path, Point};

fn contains(polygons: &[&[Point]], x: f64, y: f64, even_odd: bool) -> bool {
    let mut winding = 0i32;
    for points in polygons {
        let mut prev = points[points.len() - 1];
        for &p in *points {
            let cross = (p[0] - prev[0]) * (y - prev[1]) - (p[1] - prev[1]) * (x - prev[0]);
            if prev[1] <= y && p[1] > y && cross > 0. {
                winding += 1
            }
            if prev[1] > y && p[1] <= y && cross < 0. {
                winding -= 1
            }
            prev = p
        }
    }
    if even_odd {
        winding % 2 != 0
    } else {
        winding != 0
    }
}
#[test]
fn independent_grid_covers_shared_edges_holes_and_intersections() {
    let outer = [[0.2, 0.3], [6.9, 0.6], [6.1, 7.8], [-1.3, 5.2]];
    let inset = [[1.1, 1.3], [4., 5.], [5.3, 2.1]];
    let bow = [[2., 2.], [7., 7.], [7., 2.], [2., 7.]];
    for polygons in [&[&outer[..], &inset[..]], &[&outer[..], &bow[..]]] {
        let mut path = Path::default();
        for p in polygons {
            path.begin(p[0]).unwrap();
            for &pt in &p[1..] {
                path.line(pt).unwrap()
            }
        }
        for odd in [false, true] {
            let mut canvas = Canvas::new(8, 8, 64, 1 << 20).unwrap();
            canvas.fill(&path, [0; 3], odd).unwrap();
            let rgb = canvas.finish();
            for (i, pixel) in rgb.iter().enumerate() {
                let mut samples = 0;
                for j in 0..128 {
                    for k in 0..128 {
                        let x = (i % 8) as f64 + (k as f64 + 0.5) / 128.;
                        let y = (i / 8) as f64 + (j as f64 + 0.5) / 128.;
                        samples += contains(polygons, x, y, odd) as u32;
                    }
                }
                let expected = 255. - samples as f64 * 255. / 16384.;
                assert!(
                    (expected - pixel[0] as f64).abs() < 4.,
                    "{i}: {expected} {pixel:?}"
                );
            }
        }
    }
}
#[test]
fn inversion_rejects_nonfinite_or_singular_geometry() {
    use centollo_raster::Matrix;
    for invalid in [
        [1., 2., 3., 6., 0., 0.],
        [f64::MAX, 0., 0., f64::MAX, 0., 0.],
        [f64::NAN, 0., 0., 1., 0., 0.],
        [1., 0., 0., 1., f64::INFINITY, 0.],
    ] {
        assert!(Matrix(invalid).inverse().is_none());
    }
    let scale = Matrix([1024., 0., 0., 1024., -4_000_000_000., -5_000_000_000.]);
    let rotate = Matrix([0., -1., 1., 0., 500., 800.]);
    let transform = scale.concat(rotate);
    let point = [100.125, 120.75];
    assert_eq!(transform.map(point), scale.map(rotate.map(point)));
    assert_eq!(
        transform.inverse().unwrap().map(transform.map(point)),
        point
    );
    let mut path = Path::default();
    assert!(path.begin([f64::NAN, 0.]).is_err());
    assert!(path.current().is_err());
    path.close().unwrap();
}
