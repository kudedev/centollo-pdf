//! Caminos que reparten una página entre hilos. El número de hilos no puede
//! cambiar ni un píxel, y el resultado se compara con un cálculo aparte.
use centollo_pdf::native::{Document, Options, RgbImage};
use std::fmt::Write;
#[allow(dead_code)]
mod support;
use support::{pdf, stored, stream};

/// Los perfiles sin el filtro solo leen el contenido sin comprimir.
const FLATE: bool = cfg!(feature = "flate");
const THREADS: [usize; 5] = [1, 2, 3, 8, 16];

/// Documento de una página. Los objetos adicionales empiezan en el 5.
fn page([w, h]: [u32; 2], resources: &str, content: Vec<u8>, extra: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 {w} {h}] >>").into_bytes(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << {resources} >> >>")
            .into_bytes(),
        content,
    ];
    objects.extend(extra);
    pdf(&objects)
}
fn render_with(threads: usize, bytes: &[u8], side: u32) -> RgbImage {
    let options = Options {
        threads,
        ..Options::default()
    };
    let doc = Document::from_bytes_with(bytes.to_vec(), options).unwrap();
    doc.renderer().render(1, side).unwrap()
}
/// Imagen común a todos los repartos.
fn render(bytes: &[u8], side: u32) -> RgbImage {
    let first = render_with(THREADS[0], bytes, side);
    for threads in &THREADS[1..] {
        assert!(
            render_with(*threads, bytes, side) == first,
            "{threads} hilos"
        );
    }
    first
}
/// Diferencia media por canal con una imagen que es `n` veces mayor.
fn distance(image: &RgbImage, large: &RgbImage, n: u32) -> f64 {
    let (w, h) = image.dimensions();
    assert_eq!((w * n, h * n), large.dimensions());
    let mut total = 0;
    for (x, y, pixel) in image.enumerate_pixels() {
        let mut sums = [0; 3];
        for (i, j) in (0..n * n).map(|k| (k % n, k / n)) {
            let part = large[(x * n + i, y * n + j)].0;
            for (sum, value) in sums.iter_mut().zip(part) {
                *sum += u32::from(value);
            }
        }
        for (value, sum) in pixel.0.iter().zip(sums) {
            total += u32::from(*value).abs_diff((sum + n * n / 2) / (n * n));
        }
    }
    f64::from(total) / f64::from(3 * w * h)
}
/// Generador congruencial: no hace falta más.
struct Random(u32);
impl Random {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) % n
    }
}

/// Pasos de `z² + c` con su contador, y una condición que expulsa la órbita.
fn orbits(steps: usize, trap: bool) -> String {
    let mut code = String::from("{ 0 0 0 ");
    for _ in 0..steps {
        code.push_str("2 copy dup mul exch dup mul add 4 lt { 2 copy mul 2 mul 3 1 roll dup mul exch dup mul exch sub 4 index add exch 3 index add 3 2 roll 1 add 3 1 roll } if ");
        if trap {
            code.push_str(
                "2 copy 0.3 sub dup mul exch 0.2 add dup mul add 0.01 lt { pop 100 } if ",
            );
        }
    }
    write!(code, "pop pop 3 1 roll pop pop {steps} div }}").unwrap();
    code
}
/// La misma cuenta, paso a paso.
fn escape([a, b]: [f64; 2], steps: usize, trap: bool) -> f64 {
    let (mut x, mut y, mut count) = (0f64, 0f64, 0.);
    for _ in 0..steps {
        if x * x + y * y < 4. {
            (x, y) = (x * x - y * y + a, x * y * 2. + b);
            count += 1.;
        }
        if trap && (x + 0.2) * (x + 0.2) + (y - 0.3) * (y - 0.3) < 0.01 {
            y = 100.;
        }
    }
    count / steps as f64
}

#[test]
fn orbits_give_the_same_count_as_one_step_at_a_time() {
    const STEPS: usize = 300;
    for trap in [false, true] {
        let shading = b"<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [-2 1 -1 1] /Matrix [50 0 0 50 100 50] /Function 6 0 R >>".to_vec();
        let function = stream(
            "/FunctionType 4 /Domain [-2 1 -1 1] /Range [0 1]",
            orbits(STEPS, trap).as_bytes(),
        );
        let bytes = page(
            [150, 100],
            "/Shading << /S 5 0 R >>",
            stream("", b"/S sh"),
            vec![shading, function],
        );
        let image = render(&bytes, 150);
        assert_eq!(image.dimensions(), (150, 100));
        let mut wrong = 0;
        for (x, y, pixel) in image.enumerate_pixels() {
            let c = [
                (f64::from(x) + 0.5 - 100.) / 50.,
                (100. - f64::from(y) - 0.5 - 50.) / 50.,
            ];
            let expected = (escape(c, STEPS, trap) * 255.).round() as u8;
            wrong += u32::from(pixel.0.iter().any(|v| v.abs_diff(expected) > 1));
        }
        // Junto al borde del conjunto el redondeo de `c` puede cambiar la cuenta.
        assert!(wrong <= 30, "{wrong} píxeles, condición: {trap}");
    }
}

/// Rejilla ondulada de `n × n` vértices de 16 bits.
fn lattice(n: u32, bits: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let [u, v] = [i, j].map(|k| f64::from(k) / f64::from(n - 1));
            let x = u + 0.03 * (9. * v).sin();
            let y = v + 0.03 * (7. * u).sin();
            for place in [x, y] {
                let place = ((place + 0.1) / 1.2 * 65535.).round() as u16;
                data.extend(place.to_be_bytes());
            }
            for color in [u, v, 1. - u] {
                let color = (color * 255.).round() as u8;
                data.push(color);
                // Con 16 bits, el mismo valor de otra forma.
                if bits == 16 {
                    data.push(color);
                }
            }
        }
    }
    data
}

#[test]
fn a_dense_lattice_matches_the_general_mesh() {
    const N: u32 = 400;
    let mesh = |bits: u32, flate: bool| {
        let data = lattice(N, bits);
        assert!(data.len() > 1 << 20);
        let data = if flate { stored(&data) } else { data };
        let filter = if flate { "/Filter /FlateDecode" } else { "" };
        let shading = stream(
            &format!(
                "/ShadingType 5 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent {bits} /VerticesPerRow {N} /Decode [-10 110 -10 110 0 1 0 1 0 1] {filter}"
            ),
            &data,
        );
        let bytes = page(
            [100, 100],
            "/Shading << /S 5 0 R >>",
            stream("", b"q 1.4 .2 -.1 1.3 -8 -20 cm /S sh Q"),
            vec![shading],
        );
        render(&bytes, 200)
    };
    let dense = mesh(8, false);
    if FLATE {
        assert!(dense == mesh(8, true));
    }
    let distance = distance(&dense, &mesh(16, false), 1);
    assert!(distance < 0.5, "{distance}");
}

/// Puntos, segmentos que casi no se notan y cuadraditos, bastantes para
/// repartirlos.
fn marks(count: u32) -> String {
    let mut random = Random(7);
    let mut text = String::from("0 .2 .6 rg 0 .2 .6 RG 1 J .5 w\n");
    for i in 0..count {
        // Deja una zona vacía y otra con muy pocas marcas.
        let x = f64::from(random.below(9000)) / 100. + if i % 97 == 0 { 9. } else { 0. };
        let y = f64::from(random.below(9900)) / 100.;
        match i % 3 {
            0 => writeln!(text, "{x:.2} {y} m {x:.2} {y} l S"),
            1 => writeln!(text, "{x:.2} {y} m {:.2} {y} l S", x + 0.01),
            _ => writeln!(text, "{x:.2} {y} .3 .3 re f"),
        }
        .unwrap();
    }
    text
}

#[test]
fn tiny_marks_do_not_depend_on_their_order_or_the_filter() {
    // Más de 1 MiB: los contenidos menores se graban y van por otro camino.
    let text = marks(45_000);
    assert!(text.len() > 1 << 20);
    let show = |content| render(&page([100, 100], "", content, vec![]), 300);
    let image = show(stream("", text.as_bytes()));
    if FLATE {
        let flate = show(stream("/Filter /FlateDecode", &stored(text.as_bytes())));
        assert!(image == flate);
    }
    let mut lines: Vec<_> = text.lines().collect();
    // La serie empieza tras la primera marca.
    lines[2..].reverse();
    let reversed = lines.join("\n") + "\n";
    let other = show(stream("", reversed.as_bytes()));
    assert!(image == other);
    // Cuatro veces mayor cada marca ocupa muchos píxeles.
    let bytes = page([100, 100], "", stream("", text.as_bytes()), vec![]);
    let large = render_with(8, &bytes, 1200);
    let distance = distance(&image, &large, 4);
    assert!(distance < 3., "{distance}");
}

/// Manchas curvas de varios colores que se tapan, con operadores sueltos.
fn blots(count: u32, breaks: u32) -> String {
    let mut random = Random(11);
    let mut text = String::new();
    for i in 0..count {
        let [x, y] = [0, 0].map(|_| f64::from(random.below(1000)) / 10.);
        let [r, g, b] = [0, 0, 0].map(|_| f64::from(random.below(10)) / 10.);
        writeln!(text, "{r} {g} {b} rg {x} {y} m").unwrap();
        for _ in 0..6 {
            let p: [f64; 6] = [0; 6].map(|_| f64::from(random.below(160)) / 10. - 8.);
            writeln!(
                text,
                "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
                x + p[0],
                y + p[1],
                x + p[2],
                y + p[3],
                x + p[4],
                y + p[5]
            )
            .unwrap();
        }
        text.push_str(if i % 5 == 0 { "f*\n" } else { "h f\n" });
        if i % breaks == breaks - 1 {
            text.push_str("q 1 0 0 1 3 0 cm 0 0 2 2 re f Q\n");
        }
    }
    text
}

#[test]
fn long_series_of_fills_keep_their_order() {
    // Los bloques que se adelantan se descartan cuando la serie se corta.
    for breaks in [u32::MAX, 700, 3] {
        let text = blots(20_000, breaks);
        assert!(text.len() > 3 << 20);
        let show = |content: Vec<u8>| render(&page([100, 100], "", content, vec![]), 160);
        let image = show(stream("", text.as_bytes()));
        if FLATE {
            let flate = show(stream("/Filter /FlateDecode", &stored(text.as_bytes())));
            assert!(image == flate, "{breaks}");
        }
        // En cada mancha, un grupo de estado que no cambia nada.
        let single = text.replace(" rg ", " rg q Q ");
        let distance = distance(&image, &show(stream("", single.as_bytes())), 1);
        assert!(distance < 0.05, "{breaks}: {distance}");
    }
}

/// Cadena de grupos girados. Cada uno coloca dos veces el siguiente.
fn nested(levels: usize, mode: &str) -> Vec<u8> {
    let group = "/Group << /S /Transparency /I true /CS /DeviceRGB >>";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100]";
    let mut extra = Vec::new();
    for level in 0..levels {
        let resources = format!(
            "/Resources << /XObject << /X {} 0 R >> /ExtGState << /G << /ca .8 /BM /{mode} >> >> >>",
            6 + level
        );
        extra.push(stream(
            &format!("{form} {group} {resources}"),
            b"q /G gs .9 .2 -.2 .9 10 -4 cm /X Do Q q /G gs .5 -.3 .3 .5 20 40 cm /X Do Q",
        ));
    }
    extra.push(stream(
        &format!("{form} {group} /Resources << >>"),
        b".9 .3 .2 rg 10 10 60 50 re f .1 .5 .9 rg 40 30 50 60 re f",
    ));
    page(
        [100, 100],
        "/XObject << /X 5 0 R >>",
        stream("", b".9 .95 1 rg 0 0 100 100 re f /X Do"),
        extra,
    )
}

#[test]
fn nested_rotated_groups_do_not_depend_on_threads() {
    for mode in ["Normal", "Multiply", "Difference", "Luminosity"] {
        let small = render(&nested(4, mode), 128);
        let large = render(&nested(4, mode), 256);
        // El detalle no cambia el color medio de cada zona.
        let distance = distance(&small, &large, 2);
        assert!(distance < 2., "{mode}: {distance}");
    }
}

#[test]
fn a_long_chain_of_pages_keeps_its_order() {
    // Cada rama contiene una hoja y la rama siguiente.
    const PAGES: u32 = 70_000;
    let mut objects = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()];
    for i in 0..PAGES {
        let (leaf, next) = (3 + 2 * i, 4 + 2 * i);
        let left = PAGES - i;
        let kids = if left > 1 {
            format!("{leaf} 0 R {next} 0 R")
        } else {
            format!("{leaf} 0 R")
        };
        let parent = match i {
            0 => String::new(),
            _ => format!("/Parent {} 0 R", 2 * i),
        };
        objects
            .push(format!("<< /Type /Pages {parent} /Count {left} /Kids [{kids}] >>").into_bytes());
        objects.push(
            format!(
                "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 {} {}] >>",
                2 + 2 * i,
                10 + i % 1000,
                10 + i / 1000
            )
            .into_bytes(),
        );
    }
    let bytes = pdf(&objects);
    for threads in [1, 2, 8] {
        let options = Options {
            threads,
            ..Options::default()
        };
        let doc = Document::from_bytes_with(bytes.clone(), options).unwrap();
        assert_eq!(doc.page_count(), PAGES as usize);
        for i in [PAGES - 1, 0, 1, 999, 1000, 32_768, 34_567, 65_535, 69_998] {
            let size = doc.page_size(i as usize + 1).unwrap();
            let expected = [10 + i % 1000, 10 + i / 1000].map(|v| v as f32);
            assert_eq!(size, expected, "página {i}, {threads} hilos");
        }
    }
}

#[test]
fn gradients_match_their_formula_in_every_pixel() {
    // Dos tramos: uno exponencial y otro lineal, con un salto entre ellos.
    let function = "<< /FunctionType 3 /Domain [0 1] /Bounds [.4] /Encode [0 1 1 0] /Functions [<< /FunctionType 2 /Domain [0 1] /N 2.5 /C0 [.1 .9 0] /C1 [1 .2 .3] >> << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 1] /C1 [.7 .8 .1] >>] >>";
    let color = |t: f64| {
        let mix = |a: [f64; 3], b: [f64; 3], t: f64| [0, 1, 2].map(|k| a[k] + t * (b[k] - a[k]));
        match t < 0.4 {
            true => mix([0.1, 0.9, 0.], [1., 0.2, 0.3], (t / 0.4).powf(2.5)),
            false => mix([0., 0., 1.], [0.7, 0.8, 0.1], 1. - (t - 0.4) / 0.6),
        }
    };
    let (w, h) = (200, 120);
    let show = |shading: &str| {
        let resources = format!(
            "/Shading << /S << {shading} /ColorSpace /DeviceRGB /Function {function} /Extend [true true] >> >>"
        );
        render(&page([w, h], &resources, stream("", b"/S sh"), vec![]), w)
    };
    let check = |image: RgbImage, at: &dyn Fn(f64, f64) -> f64| {
        for (x, y, pixel) in image.enumerate_pixels() {
            let t = at(f64::from(x) + 0.5, f64::from(h - y) - 0.5);
            // Justo en el salto decide el redondeo.
            if (t - 0.4).abs() < 1e-6 {
                continue;
            }
            for (value, expected) in pixel.0.iter().zip(color(t.clamp(0., 1.))) {
                let expected = expected * 255.;
                assert!(
                    (f64::from(*value) - expected).abs() <= 0.52,
                    "{x}, {y}: {pixel:?}, {expected}"
                );
            }
        }
    };
    check(show("/ShadingType 2 /Coords [20 10 170 95]"), &|x, y| {
        ((x - 20.) * 150. + (y - 10.) * 85.) / (150f64.powi(2) + 85f64.powi(2))
    });
    check(
        show("/ShadingType 3 /Coords [90 60 5 90 60 100]"),
        &|x, y| ((x - 90.).hypot(y - 60.) - 5.) / 95.,
    );
}

/// La misma página, comprimida o no y con una pausa entre operadores.
fn steady(text: &str, resources: &str, side: u32) -> RgbImage {
    let show = |content| render(&page([100, 100], resources, content, vec![]), side);
    let image = show(stream("", text.as_bytes()));
    if FLATE {
        let flate = show(stream("/Filter /FlateDecode", &stored(text.as_bytes())));
        assert!(image == flate);
    }
    image
}

#[cfg(feature = "fonts")]
#[test]
fn tiny_label_runs_keep_visible_changes_of_scale() {
    let fonts = "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    // Cargar los glifos antes de repartir las etiquetas entre los hilos.
    let mut text = String::from("BT /F .001 Tf (W i) Tj ET q Q\n");
    for i in 0..18_000 {
        let x = i % 90;
        if i % 101 == 0 {
            writeln!(text, "BT /F .001 Tf 0 300 -300 0 {x} 20 Tm (W i) Tj ET").unwrap();
        } else if i % 137 == 0 {
            writeln!(text, "BT /F .3 Tf {x} 30 Td (W i) Tj ET").unwrap();
        } else {
            writeln!(text, "BT /F .001 Tf {x} 10 Td (W i) Tj ET").unwrap();
        }
    }
    let show = |s: &str, threads| {
        let bytes = page([100, 100], fonts, stream("", s.as_bytes()), vec![]);
        render_with(threads, &bytes, 200)
    };
    let reference = show(&text.replace("/F ", "/#46 "), 1);
    assert!(reference.as_raw().iter().any(|&v| v < 255));
    assert!(show(&text, 8) == reference);
}

#[cfg(feature = "fonts")]
#[test]
fn labels_shared_among_threads_keep_their_order() {
    let mut random = Random(23);
    let mut text = String::new();
    for i in 0..30_000 {
        let [x, y] = [0, 0].map(|_| f64::from(random.below(1000)) / 10.);
        let [r, g] = [0, 0].map(|_| f64::from(random.below(10)) / 10.);
        let size = 3 + random.below(9);
        writeln!(
            text,
            "BT {r} {g} .5 rg /F {size} Tf {x:.1} {y:.1} Td (N{i}) Tj ET"
        )
        .unwrap();
    }
    assert!(text.len() > 1 << 20);
    let fonts = "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let image = steady(&text, fonts, 220);
    let single = text.replace("BT ", "q Q BT ");
    let distance = distance(&image, &steady(&single, fonts, 220), 1);
    assert!(distance < 0.05, "{distance}");
}

#[test]
fn long_strokes_match_a_larger_drawing() {
    for (width, joins, limit) in [("0.05", "", 5.), ("0.6", "1 j 1 J", 2.), ("3", "2 j", 1.)] {
        let mut random = Random(31);
        let mut text = format!("{width} w {joins} .1 .3 .7 RG\n");
        for _ in 0..12 {
            // Un paseo largo que no se sale de la página.
            let [mut x, mut y] = [0, 0].map(|_| f64::from(20 + random.below(60)));
            writeln!(text, "{x} {y} m").unwrap();
            for _ in 0..8_000 {
                x = (x + f64::from(random.below(300)) / 100. - 1.495).clamp(0., 100.);
                y = (y + f64::from(random.below(300)) / 100. - 1.495).clamp(0., 100.);
                writeln!(text, "{x:.3} {y:.3} l").unwrap();
            }
            text.push_str("S\n");
        }
        assert!(text.len() > 1 << 20);
        let image = steady(&text, "", 200);
        let bytes = page([100, 100], "", stream("", text.as_bytes()), vec![]);
        let large = render_with(8, &bytes, 800);
        let distance = distance(&image, &large, 4);
        assert!(distance < limit, "{width}: {distance}");
    }
}

#[test]
fn chains_of_clips_reach_the_same_colors() {
    // Cada tramo encoge el recorte anterior y pinta la página entera.
    let mut random = Random(43);
    let mut text = String::new();
    for i in 0..600 {
        text.push_str("q\n");
        let [cx, cy] = [0, 0].map(|_| f64::from(20 + random.below(60)));
        for depth in 0..20 {
            let radius = 34. - 1.5 * f64::from(depth);
            for k in 0..10 {
                let turn = f64::from(k) * std::f64::consts::TAU / 10. + f64::from(i + depth);
                // Unas veces es una estrella y otras un polígono convexo.
                let reach = if i % 2 == 0 && k % 2 == 0 {
                    radius * 0.6
                } else {
                    radius
                };
                let (x, y) = (cx + reach * turn.cos(), cy + reach * turn.sin());
                writeln!(text, "{x:.3} {y:.3} {}", if k == 0 { "m" } else { "l" }).unwrap();
            }
            let [r, g, b] = [0, 0, 0].map(|_| f64::from(random.below(100)) / 100.);
            text.push_str(if depth % 3 == 0 {
                "h W* n\n"
            } else {
                "h W n\n"
            });
            writeln!(text, "{r} {g} {b} rg 0 0 100 100 re f").unwrap();
        }
        text.push_str("Q\n");
    }
    assert!(text.len() > 1 << 20);
    let image = steady(&text, "", 150);
    let single = text.replace(" rg 0 0 100", " rg q Q 0 0 100");
    let distance = distance(&image, &steady(&single, "", 150), 1);
    assert!(distance < 0.3, "{distance}");
}
