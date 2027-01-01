//! El pintado con una celda que se repite, parte por parte: qué se lee de su
//! diccionario y qué se rechaza, qué copias se interpretan, cuándo se dibuja
//! cada una directamente y cuándo se reparte una capa (ISO 32000-2, 8.7.3).
use super::*;

/// Página cuadrada de `side` puntos con el patrón /T en el objeto 5. Los de
/// `extra` siguen desde el 6, y el 6 es además el patrón /U.
fn sheet(side: u32, content: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    page(
        [side, side],
        "/Pattern << /T 5 0 R /U 6 0 R >> /ColorSpace << /C [/Pattern /DeviceRGB] >> /ExtGState << /Half << /ca 0.5 >> >>",
        content.as_bytes(),
        extra,
    )
}
/// Lo que da dibujar la página a `pixels` píxeles de lado, con una apertura
/// estricta: los aciertos de la caché de capas, o el error.
fn drawn(bytes: &[u8], pixels: u32) -> Result<(RgbImage, u64), String> {
    let doc = Document::from_bytes(bytes.to_vec()).unwrap();
    let mut renderer = doc.renderer();
    match renderer.render(1, pixels) {
        Ok(image) => Ok((image, renderer.stats().layer_hits)),
        Err(e) => Err(format!("{e:?}")),
    }
}
fn picture(bytes: &[u8], pixels: u32) -> RgbImage {
    drawn(bytes, pixels).unwrap().0
}
fn refused(bytes: &[u8]) -> String {
    drawn(bytes, 16).unwrap_err()
}
/// Píxel del punto (x, y) de una página de 16 puntos de lado.
fn spot(image: &RgbImage, x: f64, y: f64) -> [u8; 3] {
    let scale = f64::from(image.width()) / 16.;
    at(image, (x * scale) as u32, (y * scale) as u32)
}
const FILL: &str = "/Pattern cs /T scn 0 0 16 16 re f";
/// Celda con color de 8 × 8: un triángulo rojo, que no es un mosaico de
/// rectángulos.
fn wedge(entries: &str) -> Vec<u8> {
    cell(
        &format!("/PaintType 1 {entries}"),
        "1 0 0 rg 0 0 m 8 0 l 0 8 l f",
    )
}

#[test]
fn a_thin_lattice_spanning_both_integer_limits_uses_a_layer() {
    // Un intervalo con más de 2^64 celdas no se puede recorrer copia a copia.
    let tile = cell(
        "/PaintType 1 /Matrix [1 0 0 1 8 8] /XStep 0.0000000000000000001 /YStep 1000000000000000000000000
         /BBox [0 0 0.0000000000000000001 1000000000000000000000000]",
        "1 0 0 rg 0 0 m 1 1 2 2 3 0 c f",
    );
    let page = sheet(16, FILL, &[tile]);
    assert_eq!(picture(&page, 16).width(), 16);
}

#[test]
fn a_cell_is_rejected_by_what_its_dictionary_lacks_or_gets_wrong() {
    let good = wedge("/BBox [0 0 8 8] /XStep 8 /YStep 8");
    let image = picture(&sheet(16, FILL, &[good]), 16);
    assert_eq!([at(&image, 1, 1), at(&image, 6, 6)], [RED, WHITE]);
    for (entries, message) in [
        ("/XStep 8 /YStep 8", "Pdf(\"clave obligatoria\")"),
        (
            "/BBox [0 0 8 8] /XStep 0 /YStep 8",
            "Pdf(\"celda de patrón\")",
        ),
        (
            "/BBox [0 0 8 8] /XStep 8 /YStep 0",
            "Pdf(\"celda de patrón\")",
        ),
        (
            "/BBox [0 0 8 8] /XStep 8 /YStep 8 /Matrix [1 0 2 0 0 0]",
            "Pdf(\"matriz de patrón\")",
        ),
    ] {
        assert_eq!(
            refused(&sheet(16, FILL, &[wedge(entries)])),
            message,
            "{entries}"
        );
    }
    // Lo mismo en una celda sin color, que no pasa por el mosaico vectorial.
    let flat = cell(
        "/PaintType 2 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Matrix [1 0 2 0 0 0]",
        "0 0 m 8 0 l 0 8 l f",
    );
    let content = "/C cs 1 0 0 /U scn 0 0 16 16 re f";
    assert_eq!(
        refused(&sheet(16, content, &[b"null".to_vec(), flat])),
        "Pdf(\"matriz de patrón\")"
    );
    // Solo se repiten las celdas, y con el tipo de pintura que pide el color.
    for (entries, select) in [
        (
            "/PatternType 3 /PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
            "/Pattern cs /T scn",
        ),
        (
            "/PatternType 1 /PaintType 2 /BBox [0 0 8 8] /XStep 8 /YStep 8",
            "/Pattern cs /T scn",
        ),
    ] {
        let other = stream(&format!("/Resources << >> {entries}"), b"0 0 8 8 re f");
        let content = format!("{select} 0 0 16 16 re f");
        assert_eq!(
            refused(&sheet(16, &content, &[other])),
            "Unsupported(\"tipo de patrón\")",
            "{entries}"
        );
    }
    // Una celda es un flujo: un diccionario directo no trae contenido.
    let direct = page(
        [16, 16],
        "/Pattern << /T << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Resources << >> >> >>",
        FILL.as_bytes(),
        &[],
    );
    assert_eq!(refused(&direct), "Pdf(\"patrón directo\")");
}

#[test]
fn cells_overlap_up_to_1024_copies() {
    // Una celda de 32 × 32 pasos se solapa con 1.024 copias; con una fila más
    // de pasos ya son 1.056.
    let tile = |width: u32| {
        cell(
            &format!("/PaintType 1 /BBox [0 0 {width} 32] /XStep 1 /YStep 1"),
            "1 0 0 rg 0 0 m 1 0 l 0 1 l f",
        )
    };
    let image = picture(&sheet(16, FILL, &[tile(32)]), 16);
    assert_ne!(at(&image, 8, 8), WHITE);
    assert_eq!(
        refused(&sheet(16, FILL, &[tile(33)])),
        "Limit(\"celdas solapadas\")"
    );
}

#[test]
fn an_empty_box_paints_nothing_and_negative_steps_count_as_positive() {
    let after = "/Pattern cs /T scn 0 0 8 8 re f 0 0 1 rg 0 0 16 16 re f";
    for bbox in ["[4 0 4 8]", "[0 4 8 4]"] {
        let empty = wedge(&format!("/BBox {bbox} /XStep 8 /YStep 8"));
        let image = picture(&sheet(16, FILL, std::slice::from_ref(&empty)), 16);
        assert_eq!([at(&image, 1, 1), at(&image, 9, 9)], [WHITE; 2], "{bbox}");
        // Y lo que se pinta después no queda recortado al trazado del patrón.
        let image = picture(&sheet(16, after, &[empty]), 16);
        assert_eq!([at(&image, 1, 1), at(&image, 12, 12)], [BLUE; 2], "{bbox}");
    }
    // Tanto si la celda va a una capa como si se interpreta sobre la página.
    for pixels in [16, 1600] {
        let plain = picture(
            &sheet(16, FILL, &[wedge("/BBox [0 0 8 8] /XStep 8 /YStep 8")]),
            pixels,
        );
        assert_eq!([spot(&plain, 9., 1.), spot(&plain, 15., 7.)], [RED, WHITE]);
        for steps in [
            "/XStep -8 /YStep 8",
            "/XStep 8 /YStep -8",
            "/XStep -8 /YStep -8",
        ] {
            let tile = wedge(&format!("/BBox [0 0 8 8] {steps}"));
            assert!(
                picture(&sheet(16, FILL, &[tile]), pixels) == plain,
                "{steps} a {pixels}"
            );
        }
    }
}

#[test]
fn a_cell_of_rectangles_needs_no_layer_unless_it_has_no_color_of_its_own() {
    // Un mosaico de rectángulos que cubre su caja se pinta sin capa: la
    // segunda vez no hay ninguna que encontrar. Con un triángulo, sí.
    let bands = "/BBox [0 0 8 8] /XStep 8 /YStep 8";
    let colored = cell(
        &format!("/PaintType 1 {bands}"),
        "1 0 0 rg 0 0 4 8 re f 0 0 1 rg 4 0 4 8 re f",
    );
    let (image, found) = drawn(&sheet(16, TWICE, &[colored]), 64).unwrap();
    assert_eq!(found, 0);
    assert_eq!([spot(&image, 1., 1.), spot(&image, 5., 1.)], [RED, BLUE]);
    assert_eq!(hits(&sheet(16, TWICE, &[wedge(bands)]), 64), 1);
    // La celda sin color toma el del objeto, y va siempre a una capa.
    let plain = cell(&format!("/PaintType 2 {bands}"), "0 0 4 8 re f");
    let content = "/C cs 1 0 0 /U scn 0 0 16 16 re f 0 0 16 16 re f";
    let (image, found) = drawn(&sheet(16, content, &[b"null".to_vec(), plain]), 64).unwrap();
    assert_eq!(found, 1);
    assert_eq!([spot(&image, 1., 1.), spot(&image, 5., 1.)], [RED, WHITE]);
}

#[test]
fn a_box_that_matches_its_step_but_for_rounding_is_a_single_copy() {
    // 0,4 − 0,1 no da 0,3 exacto: sin holgura serían dos copias solapadas, y
    // la celda, que cubre la página con algo de sobra, no contaría como sola.
    let tile = cell(
        "/PaintType 1 /BBox [0.1 0 0.4 0.3] /XStep 0.3 /YStep 0.3 /Matrix [53.4 0 0 53.4 -5.34 0]",
        "1 0 0 rg 0.1 0 m 0.4 0 l 0.1 0.3 l f",
    );
    let (image, found) = drawn(&sheet(16, TWICE, &[tile]), 256).unwrap();
    assert_eq!(found, 0);
    assert_eq!([spot(&image, 1., 1.), spot(&image, 15., 15.)], [RED, WHITE]);
}

#[test]
fn direct_cells_nest_up_to_64_deep() {
    // Cada celda pinta media página con la siguiente, y la última, con un
    // color.
    let chain = |length: usize| {
        let mut cells = Vec::new();
        for n in 0..length {
            let entries =
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 16 16] /XStep 16 /YStep 16";
            cells.push(if n + 1 < length {
                stream(
                    &format!("{entries} /Resources << /Pattern << /N {} 0 R >> >>", 6 + n),
                    b"/Pattern cs /N scn 0 0 m 16 0 l 16 16 l f",
                )
            } else {
                stream(
                    &format!("{entries} /Resources << >>"),
                    b"1 0 0 rg 0 0 m 16 0 l 16 16 l f",
                )
            });
        }
        drawn(&sheet(16, FILL, &cells), 128)
    };
    let image = chain(64).unwrap().0;
    assert_eq!([spot(&image, 12., 4.), spot(&image, 4., 12.)], [RED, WHITE]);
    assert_eq!(chain(65).unwrap_err(), "Limit(\"patrones\")");
}

/// Con 1.600 píxeles de lado, una celda de 8 puntos mide 800: más de 640,
/// así que cada copia se interpreta sobre la página, sin capa.
const LARGE: u32 = 1600;
const BLACK: [u8; 3] = [0; 3];
/// Dos veces el mismo relleno: la segunda encuentra la capa, si la hubo.
const TWICE: &str = "/Pattern cs /T scn 0 0 16 16 re f 0 0 16 16 re f";
fn hits(bytes: &[u8], pixels: u32) -> u64 {
    drawn(bytes, pixels).unwrap().1
}

#[test]
fn a_cell_is_drawn_directly_only_above_640_pixels_and_in_a_few_copies() {
    let tile = |width: f64, height: f64| {
        cell(
            &format!("/PaintType 1 /BBox [0 0 {width} {height}] /XStep {width} /YStep {height}"),
            "1 0 0 rg 0 0 m 1 0 l 0 1 l f",
        )
    };
    let square = sheet(16, TWICE, &[tile(8., 8.)]);
    // 640 píxeles no bastan; 650 sí.
    assert_eq!([hits(&square, 1280), hits(&square, 1300)], [1, 0]);
    // Cuenta el lado mayor, mientras no se vean más de tres copias de más en
    // cada eje.
    for (width, height) in [(8., 1.), (1., 8.)] {
        let wide = |area: &str| {
            let content = format!("/Pattern cs /T scn {area} re f {area} re f");
            hits(&sheet(16, &content, &[tile(width, height)]), LARGE)
        };
        assert_eq!(wide("0 0 16 16"), 1, "{width} × {height}");
        assert_eq!(wide("0 0 3.5 3.5"), 0, "{width} × {height}");
        assert_eq!(wide("0 0 4.5 4.5"), 1, "{width} × {height}");
    }
    // Con opacidad, mezcla o máscara la celda se compone entera: va a una capa.
    let faded = TWICE.replacen("/Pattern", "/Half gs /Pattern", 1);
    assert_eq!(hits(&sheet(16, &faded, &[tile(8., 8.)]), LARGE), 1);
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg 0 0 m 6 0 l 0 6 l f 2 2 m 6 2 l 2 6 l f",
    );
    let once = faded.replacen(" 0 0 16 16 re f", "", 1);
    let image = picture(&sheet(16, &once, &[tile]), LARGE);
    assert_eq!(spot(&image, 1., 1.), spot(&image, 2.5, 2.5));
    assert_ne!(spot(&image, 1., 1.), WHITE);
}

#[test]
fn each_direct_copy_starts_from_the_state_of_the_painted_object() {
    // El cuadro usa el color heredado; el triángulo, el suyo. Y una línea,
    // con el trazo por omisión aunque el objeto traiga otro.
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "0 0 2 2 re f 0 4 m 8 4 l S 1 0 0 rg 0 1 0 RG 5 5 m 7 5 l 5 7 l f",
    );
    let content = "6 w [1 2] 0 d 2 J /Pattern cs /T scn 0 0 16 16 re f";
    let (image, hits) = drawn(&sheet(16, content, &[tile]), LARGE).unwrap();
    assert_eq!(hits, 0);
    for (x, y) in [(0., 0.), (8., 0.), (0., 8.), (8., 8.)] {
        let found = [(1., 1.), (5.5, 5.5), (3., 4.), (3., 4.8), (6.5, 6.5)]
            .map(|(dx, dy)| spot(&image, x + dx, y + dy));
        assert_eq!(found, [BLACK, RED, BLACK, WHITE, WHITE], "{x} {y}");
    }
}

#[test]
fn a_direct_copy_is_clipped_to_its_box_and_earlier_copies_show_where_they_overlap() {
    // La celda pinta fuera de su caja: lo que sobra no se ve.
    let wide = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg 6 0 m 12 0 l 6 6 l f",
    );
    let image = picture(&sheet(16, FILL, &[wide]), LARGE);
    assert_eq!(
        [(7., 0.5), (8.5, 0.5), (15., 0.5)].map(|(x, y)| spot(&image, x, y)),
        [RED, WHITE, RED]
    );
    // Una caja mayor que el paso sí llega a las copias siguientes.
    let over = cell(
        "/PaintType 1 /BBox [0 0 16 16] /XStep 8 /YStep 8",
        "0 0 1 rg 10 10 m 14 10 l 10 14 l f",
    );
    let (image, hits) = drawn(&sheet(16, FILL, &[over]), LARGE).unwrap();
    assert_eq!(hits, 0);
    for (x, y) in [(3., 3.), (11., 3.), (3., 11.), (11., 11.)] {
        assert_eq!(spot(&image, x, y), BLUE, "{x} {y}");
        assert_eq!(spot(&image, x + 2.5, y + 2.5), WHITE, "{x} {y}");
    }
}

#[test]
fn only_the_copies_that_touch_the_painted_area_are_drawn() {
    // El relleno empieza a media celda: la primera copia también cuenta.
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg 0 0 m 8 0 l 8 8 l f",
    );
    let content = "/Pattern cs /T scn 5 5 11 11 re f";
    let image = picture(&sheet(16, content, std::slice::from_ref(&tile)), LARGE);
    assert_eq!(
        [(6.5, 5.5), (4.5, 3.5), (14.5, 13.5), (13.5, 14.5)].map(|(x, y)| spot(&image, x, y)),
        [RED, WHITE, RED, WHITE]
    );
    // Una celda girada necesita las cuatro esquinas del área para saber cuáles.
    let turned = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Matrix [0.6 0.8 -0.8 0.6 0 0]",
        "1 0 0 rg 0 0 m 8 0 l 8 8 l f",
    );
    let (image, hits) = drawn(&sheet(16, FILL, &[turned]), LARGE).unwrap();
    assert_eq!(hits, 0);
    // El punto (x, y) cae en la celda en (0,6x + 0,8y, 0,6y − 0,8x), y es
    // rojo donde la segunda coordenada, quitados los pasos, es la menor.
    for (x, y, color) in [
        (1., 2., RED),
        (2., 1., WHITE),
        (12., 3., RED),
        (11., 15.5, RED),
        (3., 14., WHITE),
    ] {
        assert_eq!(spot(&image, x, y), color, "{x} {y}");
    }
}

#[test]
fn direct_copies_give_back_the_state_the_path_and_the_pending_clip() {
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg 0 0 m 8 0 l 0 8 l f",
    );
    // B rellena con el patrón y después traza el mismo trazado.
    let content = "/Pattern cs /T scn 0 0 1 RG 2 w 4 4 8 8 re B";
    let image = picture(&sheet(16, content, std::slice::from_ref(&tile)), LARGE);
    assert_eq!(
        [(9., 5.5), (4., 8.), (12., 8.), (1., 1.)].map(|(x, y)| spot(&image, x, y)),
        [RED, BLUE, BLUE, WHITE]
    );
    // W recorta después de pintar, y lo siguiente se dibuja donde toca.
    let content = "/Pattern cs /T scn 0 0 8 8 re W f 0 0 1 rg 6 6 4 4 re f";
    let image = picture(&sheet(16, content, std::slice::from_ref(&tile)), LARGE);
    assert_eq!(
        [(1., 1.), (7., 7.), (9., 9.), (9., 7.)].map(|(x, y)| spot(&image, x, y)),
        [RED, BLUE, WHITE, WHITE]
    );
    // La misma celda sirve otra vez, y dentro de sí misma no.
    let content = "/Pattern cs /T scn 0 0 8 8 re f 8 8 8 8 re f";
    let image = picture(&sheet(16, content, &[tile]), LARGE);
    assert_eq!([spot(&image, 1., 1.), spot(&image, 9., 9.)], [RED; 2]);
    let own = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Resources << /Pattern << /T 5 0 R >> >>",
        b"/Pattern cs /T scn 0 0 m 8 0 l 0 8 l f",
    );
    assert_eq!(
        drawn(&sheet(16, FILL, &[own]), LARGE).unwrap_err(),
        "Limit(\"patrones\")"
    );
}

#[test]
fn a_cell_seen_once_is_drawn_directly_from_128_pixels() {
    // Una sola copia a la vista: sin capa desde 128 × 128 píxeles.
    let whole = wedge("/BBox [0 0 16 16] /XStep 16 /YStep 16");
    let once = sheet(16, TWICE, &[whole]);
    assert_eq!([hits(&once, 127), hits(&once, 128)], [1, 0]);
    let image = picture(&once, 128);
    assert_eq!([spot(&image, 1., 1.), spot(&image, 6., 6.)], [RED, WHITE]);
    // Con cuatro a la vista va a una capa, y se ven las cuatro.
    let four = sheet(16, TWICE, &[wedge("/BBox [0 0 8 8] /XStep 8 /YStep 8")]);
    let (image, found) = drawn(&four, 400).unwrap();
    assert_eq!(found, 1);
    for (x, y) in [(0., 0.), (8., 0.), (0., 8.), (8., 8.)] {
        let found = [spot(&image, x + 1., y + 1.), spot(&image, x + 6., y + 6.)];
        assert_eq!(found, [RED, WHITE], "{x} {y}");
    }
    // Una celda que se solapa con las vecinas no cuenta como sola, aunque en
    // el área pintada solo se vea una.
    let over = wedge("/BBox [0 0 24 24] /XStep 16 /YStep 16");
    let content = "/Pattern cs /T scn 9 9 6 6 re f 9 9 6 6 re f";
    assert_eq!(hits(&sheet(16, content, &[over]), 320), 1);
}

#[test]
fn the_rule_of_the_path_and_an_empty_clip_decide_before_the_cell_is_read() {
    let tile = wedge("/BBox [0 0 8 8] /XStep 8 /YStep 8");
    let ring = |paint: &str| {
        let content = format!("/Pattern cs /T scn 0 0 16 16 re 8 8 8 8 re {paint}");
        picture(&sheet(16, &content, std::slice::from_ref(&tile)), 16)
    };
    assert_eq!([at(&ring("f"), 1, 1), at(&ring("f"), 9, 9)], [RED; 2]);
    assert_eq!([at(&ring("f*"), 1, 1), at(&ring("f*"), 9, 9)], [RED, WHITE]);
    // Donde el recorte no deja nada, ni siquiera se lee la celda.
    let other = stream(
        "/Resources << >> /PatternType 3 /PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        b"0 0 8 8 re f",
    );
    let hidden = "0 0 4 4 re W n /Pattern cs /T scn 8 8 4 4 re f";
    assert!(drawn(&sheet(16, hidden, std::slice::from_ref(&other)), 16).is_ok());
    let shown = "0 0 12 12 re W n /Pattern cs /T scn 8 8 4 4 re f";
    assert_eq!(
        refused(&sheet(16, shown, &[other])),
        "Unsupported(\"tipo de patrón\")"
    );
}

#[test]
fn an_unfinished_cell_is_skipped_only_for_viewing() {
    // Sin paso no hay malla: para mostrar la página se deja sin pintar, sin
    // contarlo como algo perdido y sin recortar lo que sigue.
    let content = "/Pattern cs /T scn 0 0 8 8 re f 0 0 1 rg 8 8 8 8 re f";
    for entries in ["/BBox [0 0 8 8] /XStep 8", "/BBox [0 0 8 8] /YStep 8"] {
        let bytes = sheet(16, content, &[wedge(entries)]);
        assert_eq!(refused(&bytes), "Pdf(\"clave obligatoria\")", "{entries}");
        let doc = Document::from_bytes_for_rendering(bytes, Default::default()).unwrap();
        let mut renderer = doc.renderer();
        let image = renderer.render(1, 16).unwrap();
        assert_eq!(
            [at(&image, 1, 1), at(&image, 9, 9)],
            [WHITE, BLUE],
            "{entries}"
        );
        assert_eq!(renderer.stats().recovered, 0, "{entries}");
    }
    // Una celda sin color tampoco se pinta a medias en una apertura estricta.
    let plain = cell(
        "/PaintType 2 /BBox [0 0 8 8] /XStep 8",
        "0 0 m 8 0 l 0 8 l f",
    );
    let content = "/C cs 1 0 0 /U scn 0 0 16 16 re f";
    let bytes = sheet(16, content, &[b"null".to_vec(), plain]);
    assert_eq!(refused(&bytes), "Pdf(\"clave obligatoria\")");
}

#[test]
fn a_cell_smaller_than_a_pixel_is_painted_with_its_mean_color() {
    // Un tercio de cada paso es rojo: la página queda de un rosa uniforme.
    let dust = cell(
        "/PaintType 1 /BBox [0 0 0.1 0.3] /XStep 0.3 /YStep 0.3",
        "1 0 0 rg 0 0 0.1 0.3 re f",
    );
    let image = picture(&sheet(16, FILL, &[dust]), 16);
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(at(&image, x, y), [255, 170, 170], "{x} {y}");
        }
    }
    // Media celda de un color sobre un fondo negro, que es un triángulo para
    // que la celda no sea un mosaico de rectángulos: cada componente del
    // color medio se redondea, no se trunca.
    let half = cell(
        "/PaintType 1 /BBox [0 0 0.3 0.3] /XStep 0.3 /YStep 0.3",
        "0 g -1 -1 m 2 -1 l -1 2 l f 1 0.2 0.6 rg 0 0 0.15 0.3 re f",
    );
    let image = picture(&sheet(16, FILL, &[half]), 16);
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(at(&image, x, y), [128, 26, 77], "{x} {y}");
        }
    }
    // Dentro de otra celda, desde menos de ocho muestras de la capa.
    let inner = cell(
        "/PaintType 1 /BBox [0 0 0.75 1.5] /XStep 1.5 /YStep 1.5",
        "1 0 0 rg 0 0 0.75 1.5 re f",
    );
    let outer = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 16 16] /XStep 16 /YStep 16 /Resources << /Pattern << /U 6 0 R >> >>",
        b"/Pattern cs /U scn 0 0 m 16 0 l 16 16 l f",
    );
    let image = picture(&sheet(16, FILL, &[outer, inner.clone()]), 16);
    for x in 6..16 {
        assert_eq!(at(&image, x, 2), [255, 127, 127], "{x}");
    }
    // Directamente sobre la página, esa misma celda se ve.
    let content = "/Pattern cs /U scn 0 0 16 16 re f";
    let image = picture(&sheet(16, content, &[b"null".to_vec(), inner]), 64);
    assert_eq!([spot(&image, 0.25, 8.), spot(&image, 1., 8.)], [RED, WHITE]);
}

#[test]
fn a_cell_that_shows_the_background_does_not_darken_its_edges() {
    // Una barra de color sin nada pintado al lado, sobre una página blanca.
    // Donde la barra cubre parte del píxel, el rojo se mezcla con el blanco y
    // no pasa por el negro: la componente roja es siempre 255.
    let bar = |entries: &str, width: f64, height: f64| {
        cell(
            &format!("/PaintType 1 {entries}"),
            &format!("1 0 0 rg 0 0 m {width} 0 l {width} {height} l 0 {height} l f"),
        )
    };
    let tiny = bar("/BBox [0 0 0.3 0.3] /XStep 0.3 /YStep 0.3", 0.15, 0.3);
    let image = picture(&sheet(16, FILL, &[tiny]), 16);
    for (x, y) in (0..16).flat_map(|x| (0..16).map(move |y| (x, y))) {
        assert_eq!(at(&image, x, y), [255, 127, 127], "{x} {y}");
    }
    let plain = bar("/BBox [0 0 4 4] /XStep 4 /YStep 4", 1.5, 4.);
    let overlapped = bar("/BBox [0 0 6 4] /XStep 4 /YStep 4", 1.5, 4.);
    // Una caja más estrecha que el paso: fuera de ella tampoco hay color.
    let spaced = bar("/BBox [0 0 1.5 4] /XStep 4 /YStep 4", 1.5, 4.);
    for tile in [plain, overlapped, spaced] {
        let image = picture(&sheet(16, FILL, &[tile]), 16);
        for x in 0..16 {
            let color = [RED, [255, 127, 127], WHITE, WHITE][x as usize % 4];
            assert_eq!(at(&image, x, 7), color, "{x}");
        }
    }
    // Girada, también si las copias se solapan: dos repartos distintos.
    for width in [4, 6] {
        let turned = bar(
            &format!("/BBox [0 0 {width} 4] /XStep 4 /YStep 4 /Matrix [0.8 0.6 -0.6 0.8 0 0]"),
            1.5,
            4.,
        );
        let image = picture(&sheet(16, FILL, &[turned]), 16);
        let mut mixed = 0;
        for (x, y) in (0..16).flat_map(|x| (0..16).map(move |y| (x, y))) {
            let [r, g, b] = at(&image, x, y);
            assert_eq!((r, g), (255, b), "{width} {x} {y}");
            mixed += usize::from(g != 0 && g != 255);
        }
        assert!(mixed > 64, "{width} {mixed}");
    }
    // Dos colores en un píxel, uno a medio cubrir: pesa lo que se ve de cada uno.
    let pair = cell(
        "/PaintType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2",
        "1 0 0 rg 0 0 m 0.5 0 l 0.5 2 l 0 2 l f 0 0 1 rg 0.5 0 m 0.75 0 l 0.75 2 l 0.5 2 l f",
    );
    let image = picture(&sheet(16, FILL, &[pair]), 16);
    let [r, g, b] = at(&image, 0, 7);
    assert!(
        r.abs_diff(191) <= 1 && g.abs_diff(64) <= 1 && b.abs_diff(128) <= 1,
        "{r} {g} {b}"
    );
}

#[test]
fn a_cell_on_a_layer_keeps_its_origin_its_turn_and_its_overlaps() {
    // La marca de la esquina de arriba de una caja que no empieza en el
    // origen cae en las tres copias siguientes.
    let over = cell(
        "/PaintType 1 /BBox [1 1 9 9] /XStep 4 /YStep 4",
        "1 0 0 rg 7 7 2 2 re f",
    );
    let image = picture(&sheet(16, FILL, &[over]), 16);
    for y in 0..16 {
        for x in 0..16 {
            let mark = [x % 4, y % 4].iter().all(|n| [3, 0].contains(n));
            assert_eq!(at(&image, x, y), if mark { RED } else { WHITE }, "{x} {y}");
        }
    }
    // Y sin solaparse: la marca del final de la caja cae al principio de
    // cada paso.
    let shifted = cell(
        "/PaintType 1 /BBox [2 2 10 10] /XStep 8 /YStep 8",
        "1 0 0 rg 8 8 m 10 8 l 8 10 l f",
    );
    let (image, found) = drawn(&sheet(16, TWICE, &[shifted]), 16).unwrap();
    assert_eq!(found, 1);
    for (x, y) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
        assert_eq!(at(&image, x, y), RED, "{x} {y}");
        assert_eq!(at(&image, x + 4, y + 4), WHITE, "{x} {y}");
    }
    // Un cuarto de vuelta: el tamaño de la celda en píxeles no se pierde.
    let quarter = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Matrix [0 1 -1 0 0 0]",
        "1 0 0 rg 0 0 m 8 0 l 8 8 l f",
    );
    let image = picture(&sheet(16, FILL, &[quarter]), 16);
    assert_eq!([at(&image, 2, 6), at(&image, 1, 1)], [RED, WHITE]);
    // Y girada de otro modo, cada punto sale de su copia.
    let turned = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Matrix [0.6 0.8 -0.8 0.6 0 0]",
        "1 0 0 rg 0 0 m 8 0 l 8 8 l f",
    );
    let image = picture(&sheet(16, FILL, &[turned]), 64);
    for (x, y, color) in [
        (1., 2., RED),
        (2., 1., WHITE),
        (12., 3., RED),
        (11., 15.5, RED),
        (3., 14., WHITE),
    ] {
        assert_eq!(spot(&image, x, y), color, "{x} {y}");
    }
}

#[test]
fn a_box_away_from_the_origin_clips_its_copy_on_a_layer_and_directly() {
    // La celda pinta mucho más que su caja, que deja sin pintar una franja
    // al principio de cada paso.
    let tile = cell(
        "/PaintType 1 /BBox [1 1 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg -20 -20 m 60 -20 l -20 60 l f",
    );
    let bytes = sheet(16, TWICE, &[tile]);
    for (pixels, layer) in [(16, 1), (LARGE, 0)] {
        let (image, found) = drawn(&bytes, pixels).unwrap();
        assert_eq!(found, layer, "{pixels}");
        for (x, y) in [(0., 0.), (8., 0.), (0., 8.), (8., 8.)] {
            let seen = [(0.5, 0.5), (4.5, 0.5), (0.5, 4.5), (4.5, 4.5)]
                .map(|(dx, dy)| spot(&image, x + dx, y + dy));
            assert_eq!(seen, [WHITE, WHITE, WHITE, RED], "{pixels} {x} {y}");
        }
    }
}

/// Grupo de 16 × 16 que deja ver solo el rectángulo dado, para una máscara
/// de luminosidad.
fn window(area: &str) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency /CS /DeviceGray >>",
        format!("1 g {area} re f").as_bytes(),
    )
}
/// Página con el patrón de sombreado /S, de mitades roja y verde, y el
/// estado /G del objeto. El objeto 5 deja ver la mitad izquierda y el 6, la
/// de arriba.
fn shaded(pattern: &str, state: &str, content: &str) -> RgbImage {
    let resources = format!(
        "/Pattern << /S {} >> /ExtGState << /G << {state} >> >>",
        gradient(pattern)
    );
    let extra = [window("0 0 8 16"), window("0 8 16 8")];
    let doc = Document::from_bytes(page([16, 16], &resources, content.as_bytes(), &extra)).unwrap();
    doc.renderer().render(1, 16).unwrap()
}
const INVERT: &str = "/TR << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 [0] >>";
const DARKEN: &str = "/TR << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [0] >>";
const SHADE: &str = "/Pattern cs /S scn 0 0 16 16 re f";
const CYAN: [u8; 3] = [0, 255, 255];

#[test]
fn a_shading_pattern_adds_its_mask_and_its_transfer_to_those_of_the_object() {
    // Las dos máscaras se multiplican: queda el cuarto de arriba a la izquierda.
    let image = shaded(
        "/ExtGState << /SMask << /S /Luminosity /G 6 0 R >> >>",
        "/SMask << /S /Luminosity /G 5 0 R >>",
        &format!("/G gs {SHADE}"),
    );
    assert_eq!(
        [(2, 12), (12, 12), (2, 2), (12, 2)].map(|(x, y)| at(&image, x, y)),
        [RED, WHITE, WHITE, WHITE]
    );
    // La máscara del patrón se coloca con su matriz.
    let image = shaded(
        "/Matrix [1 0 0 1 8 0] /ExtGState << /SMask << /S /Luminosity /G 5 0 R >> >>",
        "",
        SHADE,
    );
    assert_eq!([at(&image, 2, 8), at(&image, 12, 8)], [WHITE, RED]);
    // La función de transferencia del patrón gana a la del objeto.
    let own = format!("/ExtGState << {INVERT} >>");
    let image = shaded(&own, "", SHADE);
    assert_eq!(at(&image, 2, 8), CYAN);
    let image = shaded(&own, DARKEN, &format!("/G gs {SHADE}"));
    assert_eq!(at(&image, 2, 8), CYAN);
    let image = shaded("", DARKEN, &format!("/G gs {SHADE}"));
    assert_eq!(at(&image, 2, 8), BLACK);
}

#[test]
fn a_shading_pattern_is_placed_from_the_space_that_defines_it() {
    // Desplazado 4 puntos, el cambio de color cae en el punto 12, sea cual
    // sea el tamaño al que se dibuje la página.
    let resources = format!("/Pattern << /S {} >>", gradient("/Matrix [1 0 0 1 4 0]"));
    let bytes = page([16, 16], &resources, SHADE.as_bytes(), &[]);
    for pixels in [16, 48] {
        let image = picture(&bytes, pixels);
        assert_eq!(
            [spot(&image, 10.5, 8.), spot(&image, 13.5, 8.)],
            [RED, GREEN],
            "{pixels}"
        );
    }
}

#[test]
fn the_state_of_a_shading_pattern_ends_with_its_painting() {
    // La opacidad del patrón no pasa al trazo del mismo operador.
    let content = "/Pattern cs /S scn 0 0 1 RG 4 w 4 4 8 8 re B";
    let image = shaded("/ExtGState << /ca 0.5 >>", "", content);
    assert_eq!(at(&image, 4, 8), BLUE);
    assert!(at(&image, 7, 8)[1].abs_diff(128) <= 1);
    // El grosor del patrón no pasa al trazo del objeto.
    let content = "/Pattern cs /S scn 0 0 1 RG 4 4 8 8 re B";
    let image = shaded("/ExtGState << /LW 6 >>", "", content);
    assert_eq!(
        [(2, 8), (6, 8), (13, 8)].map(|(x, y)| at(&image, x, y)),
        [WHITE, RED, WHITE]
    );
    // Y la opacidad del objeto cuenta una vez, traiga o no la suya el patrón.
    let image = shaded(
        "/ExtGState << /LW 6 >>",
        "/ca 0.5",
        &format!("/G gs {SHADE}"),
    );
    assert!(at(&image, 2, 8)[1].abs_diff(128) <= 1);
    let image = shaded("", "/ca 0.5", &format!("/G gs {SHADE}"));
    assert!(at(&image, 2, 8)[1].abs_diff(128) <= 1);
}

/// Plancha de la tinta Gold de una página de 16 × 16. La función de tinta es
/// el objeto 5 y la celda /T, que pinta con esa tinta, el 6.
fn plate(tile: &str, content: &str, pixels: u32) -> Result<RgbImage, String> {
    plate_of(tile, "/S cs 1 scn 0 0 4 8 re f", content, pixels)
}
/// Lo mismo, con lo que pinta la celda.
fn plate_of(tile: &str, paint: &str, content: &str, pixels: u32) -> Result<RgbImage, String> {
    const GOLD: &str = "/ColorSpace << /S [/Separation /Gold /DeviceGray 5 0 R] >>";
    let resources = format!("{GOLD} /Pattern << /T 6 0 R /P {} >>", gradient(""));
    let tile = stream(
        &format!("/PatternType 1 /PaintType 1 /TilingType 1 /Resources << {GOLD} >> {tile}"),
        paint.as_bytes(),
    );
    let extra = [b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec(), tile];
    let doc = Document::from_bytes(page([16, 16], &resources, content.as_bytes(), &extra)).unwrap();
    doc.spot_plate(1, pixels, b"Gold")
        .map_err(|e| format!("{e:?}"))
}

#[test]
fn a_plate_takes_the_ink_of_a_cell_and_refuses_a_shading_pattern() {
    let content = "/Pattern cs /T scn 0 0 16 16 re f";
    // La mitad izquierda de cada celda lleva la tinta, a cualquier tamaño.
    for pixels in [16, LARGE] {
        let image = plate("/BBox [0 0 8 8] /XStep 8 /YStep 8", content, pixels).unwrap();
        let found = [(1., 1.), (5., 1.), (9., 9.), (13., 9.)].map(|(x, y)| spot(&image, x, y));
        assert_eq!(found, [BLACK, WHITE, BLACK, WHITE], "{pixels}");
    }
    // Un mosaico de rectángulos con colores de proceso no deja tinta.
    let bands = "1 0 0 rg 0 0 4 8 re f 0 0 1 rg 4 0 4 8 re f";
    let under = "/S cs 1 scn 0 0 16 16 re f /Pattern cs /T scn 0 4 16 12 re f";
    let image = plate_of("/BBox [0 0 8 8] /XStep 8 /YStep 8", bands, under, 16).unwrap();
    assert_eq!(at(&image, 1, 1), BLACK);
    for (x, y) in [(1, 5), (5, 5), (9, 9), (13, 9)] {
        assert_eq!(at(&image, x, y), WHITE, "{x} {y}");
    }
    assert_eq!(
        plate(
            "/BBox [0 0 8 8] /XStep 8 /YStep 8",
            "/S cs 1 scn 0 0 4 4 re f /Pattern cs /P scn 8 8 8 8 re f",
            16
        )
        .unwrap_err(),
        "Unsupported(\"patrón sombreado en plancha\")"
    );
}

const TURNED: &str = "/Matrix [0.70710678 0.70710678 -0.70710678 0.70710678 0 0]";
/// Lo que da dibujar la página a `pixels` píxeles con esa memoria para
/// superficies.
fn within(bytes: &[u8], pixels: u32, surface_bytes: usize) -> Result<RgbImage, String> {
    let options = centollo_pdf::native::Options {
        surface_bytes,
        ..Default::default()
    };
    let doc = Document::from_bytes_with(bytes.to_vec(), options).unwrap();
    doc.renderer()
        .render(1, pixels)
        .map_err(|e| format!("{e:?}"))
}

#[test]
fn a_turned_cell_gets_a_finer_layer_if_it_fits_in_half_the_memory_left() {
    let turned = wedge(&format!("/BBox [0 0 8 8] /XStep 8 /YStep 8 {TURNED}"));
    let bytes = sheet(16, FILL, &[turned]);
    let whole = within(&bytes, 160, 256 << 20).unwrap();
    // A 160 píxeles la celda mide 80. Afinada son 480 × 480 píxeles de 4
    // bytes, con 4 muestras y 2 superficies más: 5.529.600 bytes.
    assert!(within(&bytes, 160, 2 * 5_529_600).unwrap() == whole);
    let coarse = within(&bytes, 160, 2 * 5_529_600 - 1).unwrap();
    assert!(coarse != whole);
    // Sin afinar son 320 × 320, con una superficie más: 2.048.000 bytes.
    assert!(within(&bytes, 160, 2_048_000).unwrap() == coarse);
    assert_eq!(
        within(&bytes, 160, 2_047_999).unwrap_err(),
        "Limit(\"capas\")"
    );
    // Una celda recta no se afina.
    let bytes = sheet(16, FILL, &[wedge("/BBox [0 0 8 8] /XStep 8 /YStep 8")]);
    let whole = within(&bytes, 160, 256 << 20).unwrap();
    assert!(within(&bytes, 160, 2_048_000).unwrap() == whole);
    // Ni la que está dentro de otra: la de fuera, recta, ocupa 2.048.000
    // bytes, y la de dentro, girada, otros tantos sin afinar.
    let outer = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Resources << /Pattern << /N 6 0 R >> >>",
        b"/Pattern cs /N scn 0 0 8 8 re f",
    );
    let inner = cell(
        &format!("/PaintType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2 {TURNED}"),
        "1 0 0 rg 0 0 m 2 0 l 0 2 l f",
    );
    let bytes = sheet(16, FILL, &[outer, inner]);
    let whole = within(&bytes, 160, 256 << 20).unwrap();
    assert!(at(&whole, 80, 80) != WHITE || at(&whole, 84, 84) != WHITE);
    assert!(within(&bytes, 160, 6_000_000).unwrap() == whole);
}

#[test]
fn the_layer_of_a_tiny_cell_is_64_pixels_wide() {
    // A 16 píxeles, una celda de 2 puntos mide 2. Su capa son 64 × 64 píxeles
    // de 4 bytes, con 4 muestras y una superficie más: 81.920 bytes.
    let tiny = cell(
        "/PaintType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2",
        "1 0 0 rg 0 0 m 2 0 l 0 2 l f",
    );
    let bytes = sheet(16, FILL, &[tiny]);
    assert!(within(&bytes, 16, 81_920).is_ok());
    assert_eq!(within(&bytes, 16, 81_919).unwrap_err(), "Limit(\"capas\")");
}

/// Operadores que ejecuta dibujar la página a 1.600 píxeles.
fn work(bytes: &[u8]) -> u64 {
    let doc = Document::from_bytes(bytes.to_vec()).unwrap();
    let mut renderer = doc.renderer();
    renderer.render(1, LARGE).unwrap();
    renderer.stats().operations
}

#[test]
fn a_copy_that_the_painted_area_does_not_touch_is_not_interpreted() {
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg 0 0 m 8 0 l 8 8 l f",
    );
    let painting = |squares: &str| {
        let content = format!("/Pattern cs /T scn {squares} f");
        work(&sheet(16, &content, std::slice::from_ref(&tile)))
    };
    // Dos cuadrados en la misma fila tocan dos copias. En esquinas opuestas,
    // la caja que los contiene abarca las cuatro, pero siguen tocando dos.
    let row = painting("1 1 2 2 re 13 1 2 2 re");
    assert_eq!(painting("1 1 2 2 re 13 13 2 2 re"), row);
    // En la misma copia tocan una, y con otro en una tercera esquina, tres.
    assert!(painting("1 1 2 2 re 5 1 2 2 re") < row);
    assert!(painting("1 1 2 2 re 13 13 2 2 re 1 13 2 2 re") > row + 1);
}

#[test]
fn each_direct_copy_has_its_own_stack_of_states_and_the_page_gets_its_own_back() {
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "1 0 0 rg 0 0 m 8 0 l 8 8 l f",
    );
    // El Q de la página recupera lo que guardó su q antes del patrón.
    let content = "0 0 1 rg q /Pattern cs /T scn 0 0 16 16 re f Q 1 5 2 2 re f";
    let image = picture(&sheet(16, content, &[tile]), LARGE);
    assert_eq!([spot(&image, 6., 2.), spot(&image, 2., 6.)], [RED, BLUE]);
    // Una copia que deja un estado guardado no se lo pasa a la siguiente: el
    // Q de más con el que empieza cada una no recupera nada.
    let loose = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8",
        "Q 1 0 0 rg 0 0 m 8 0 l 8 8 l f q",
    );
    let bytes = sheet(16, FILL, &[loose]);
    assert_eq!(drawn(&bytes, LARGE).unwrap_err(), "Pdf(\"Q sin q\")");
    let doc = Document::from_bytes_for_rendering(bytes, Default::default()).unwrap();
    let image = doc.renderer().render(1, LARGE).unwrap();
    for (x, y) in [(6., 2.), (14., 2.), (6., 10.), (14., 10.)] {
        assert_eq!(spot(&image, x, y), RED, "{x} {y}");
        assert_eq!(spot(&image, y, x), WHITE, "{y} {x}");
    }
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

#[test]
fn a_turned_cell_on_a_layer_stays_close_to_the_cell_drawn_ten_times_larger() {
    // A 1.600 píxeles cada copia se interpreta sobre la página; a 160 se
    // reparte una capa, que cruza sus píxeles con los de la página. Cuánto
    // se aparta depende de las muestras que se tomen por píxel y de cómo.
    for (matrix, content, most) in [
        (
            "0.995 0.0995 -0.0995 0.995 0 0",
            "0 0 m 8 0 l 0 8 l f".to_string(),
            0.43,
        ),
        (
            "0.9396926 0.3420201 -0.3420201 0.9396926 0 0",
            (0..8)
                .map(|n| format!("{n} {n} 0.5 0.5 re "))
                .collect::<String>()
                + "f",
            0.32,
        ),
        (
            "0.70710678 0.70710678 -0.70710678 0.70710678 0 0",
            (0..8)
                .map(|n| format!("{n} 0 0.25 8 re "))
                .collect::<String>()
                + "f",
            2.9,
        ),
    ] {
        let entries = format!("/PaintType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Matrix [{matrix}]");
        let bytes = sheet(16, FILL, &[cell(&entries, &format!("1 0 0 rg {content}"))]);
        let (large, hits) = drawn(&bytes, LARGE).unwrap();
        assert_eq!(hits, 0);
        let apart = distance(&picture(&bytes, 160), &large, 10);
        assert!(apart < most, "{matrix}: {apart}");
    }
}
