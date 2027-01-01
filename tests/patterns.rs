//! Patrones como color de relleno, de trazo y de máscaras, y cajas de los
//! sombreados (ISO 32000-2, 8.4.3.6, 8.7.2, 8.7.3 y 8.7.4).
use centollo_pdf::native::{Document, RgbImage};
#[allow(dead_code)]
mod support;
use support::stream;
#[allow(dead_code)]
#[path = "support/drawing.rs"]
mod drawing;
use drawing::{at, page};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];
// Mitad izquierda roja y derecha verde.
const HALVES: &str = "<< /ShadingType 2 /Coords [0 0 16 0] /ColorSpace /DeviceRGB /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 0 0] /C1 [1 0 0] >> << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 1 0] /C1 [0 1 0] >>] >> >>";

fn render(resources: &str, content: &str, extra: &[Vec<u8>]) -> RgbImage {
    let doc = Document::from_bytes(page([16, 16], resources, content.as_bytes(), extra)).unwrap();
    doc.renderer().render(1, 16).unwrap()
}
fn cell(entries: &str, content: &str) -> Vec<u8> {
    let entries = format!("/PatternType 1 /TilingType 1 /Resources << >> {entries}");
    stream(&entries, content.as_bytes())
}
fn gradient(more: &str) -> String {
    format!("<< /PatternType 2 /Shading {HALVES} {more} >>")
}

#[test]
fn strokes_take_tiling_shading_and_uncolored_patterns() {
    let two = cell(
        "/PaintType 1 /BBox [0 0 16 16] /XStep 16 /YStep 16",
        "1 0 0 rg 0 0 8 16 re f 0 1 0 rg 8 0 8 16 re f",
    );
    let plain = cell(
        "/PaintType 2 /BBox [0 0 2 2] /XStep 2 /YStep 2",
        "0 0 2 2 re f",
    );
    let resources = format!(
        "/Pattern << /T 5 0 R /U 6 0 R /S {} >> /ColorSpace << /C [/Pattern /DeviceRGB] >>",
        gradient("")
    );
    // El relleno va de azul para distinguirlo del trazo.
    for (select, left, right) in [
        ("/Pattern CS /T SCN", RED, GREEN),
        ("/Pattern CS /S SCN", RED, GREEN),
        ("/C CS 1 0 0 /U SCN", RED, RED),
    ] {
        let content = format!("0 0 1 rg {select} 4 w 4 4 8 8 re B");
        let image = render(&resources, &content, &[two.clone(), plain.clone()]);
        assert_eq!(at(&image, 3, 8), left, "{select}");
        assert_eq!(at(&image, 12, 8), right, "{select}");
        assert_eq!(at(&image, 8, 8), BLUE, "{select}");
        assert_eq!(at(&image, 0, 0), WHITE, "{select}");
        // Un color corriente retira el patrón.
        let content = format!("{select} 0 0 1 RG 4 w 4 4 8 8 re S");
        let image = render(&resources, &content, &[two.clone(), plain.clone()]);
        assert_eq!(at(&image, 3, 8), BLUE, "{select}");
    }
    // El trazo usa CA y no ca.
    let states = format!("{resources} /ExtGState << /G << /CA 0.5 /ca 0 >> >>");
    let content = "/G gs /Pattern CS /S SCN 4 w 4 4 8 8 re S";
    let image = render(&states, content, &[two, plain]);
    assert!(at(&image, 3, 8)[1].abs_diff(128) <= 1);
}

#[test]
fn image_masks_are_painted_through_the_pattern() {
    let mask = stream(
        "/Subtype /Image /ImageMask true /Width 1 /Height 2 /BitsPerComponent 1",
        &[0x00, 0x80],
    );
    let resources = format!(
        "/XObject << /M 5 0 R >> /Pattern << /S {} >> /ColorSpace << /N [/Separation /None /DeviceGray << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 [0] >>] >>",
        gradient("")
    );
    let paint = "16 0 0 16 0 0 cm /M Do";
    let extra = [mask];
    let image = render(&resources, &format!("/Pattern cs /S scn {paint}"), &extra);
    // La fila de arriba pinta y la de abajo tapa.
    assert_eq!([at(&image, 2, 12), at(&image, 13, 12)], [RED, GREEN]);
    assert_eq!([at(&image, 2, 3), at(&image, 13, 3)], [WHITE; 2]);
    // También dentro de una imagen en línea.
    let inline = "/Pattern cs /S scn 16 0 0 16 0 0 cm BI /W 1 /H 1 /IM true /F /AHx ID 00> EI";
    assert_eq!(at(&render(&resources, inline, &extra), 13, 3), GREEN);
    let none = render(&resources, &format!("/N cs 1 scn {paint}"), &extra);
    assert_eq!(at(&none, 2, 12), WHITE);
}

#[test]
fn cells_larger_than_their_step_overlap() {
    // Una marca de 2 × 2 en la esquina superior derecha de una celda de 8,
    // que se repite cada 4: cada copia cae en la siguiente.
    let tile = cell(
        "/PaintType 1 /BBox [0 0 8 8] /XStep 4 /YStep 4",
        "1 0 0 rg 6 6 2 2 re f",
    );
    let image = render(
        "/Pattern << /T 5 0 R >>",
        "/Pattern cs /T scn 0 0 16 16 re f",
        &[tile],
    );
    for y in 0..16 {
        for x in 0..16 {
            let mark = x % 4 >= 2 && y % 4 >= 2;
            assert_eq!(at(&image, x, y), if mark { RED } else { WHITE }, "{x} {y}");
        }
    }
}

#[test]
fn shading_boxes_and_states_apply_only_while_painting() {
    let boxed = HALVES.replacen("<<", "<< /BBox [4 4 12 12]", 1);
    let shading = format!("/Shading << /S {boxed} >>");
    let image = render(&shading, "/S sh 0 0 1 rg 0 0 2 2 re f", &[]);
    assert_eq!([at(&image, 5, 8), at(&image, 10, 8)], [RED, GREEN]);
    assert_eq!([at(&image, 2, 8), at(&image, 8, 13)], [WHITE; 2]);
    // El recorte termina con el sombreado.
    assert_eq!(at(&image, 1, 1), BLUE);

    // El fondo del patrón no se limita a la caja.
    let filled = boxed.replacen("<<", "<< /Background [0 0 1]", 1);
    let resources = format!("/Pattern << /S << /PatternType 2 /Shading {filled} >> >>");
    let image = render(&resources, "/Pattern cs /S scn 0 0 16 16 re f", &[]);
    assert_eq!([at(&image, 5, 8), at(&image, 2, 8)], [RED, BLUE]);

    // La opacidad del patrón se multiplica por la del objeto.
    let resources = format!(
        "/Pattern << /S {} >> /ExtGState << /G << /ca 0.5 >> >>",
        gradient("/ExtGState << /ca 0.5 /LW 3 >>")
    );
    let paint = "/Pattern cs /S scn 0 0 16 8 re f 0 0 1 rg 0 8 16 8 re f";
    let image = render(&resources, paint, &[]);
    assert!(at(&image, 2, 2)[1].abs_diff(128) <= 1);
    assert_eq!(at(&image, 2, 12), BLUE);
    let image = render(&resources, &format!("/G gs {paint}"), &[]);
    assert!(at(&image, 2, 2)[1].abs_diff(191) <= 1);
}

#[test]
fn an_inherited_pattern_keeps_the_space_that_defined_it() {
    // El formulario reduce su contenido a la mitad, pero el patrón es de la página.
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 32 32] /Matrix [0.5 0 0 0.5 0 0] /Resources << >>",
        b"0 0 32 32 re f",
    );
    let resources = format!("/XObject << /X 5 0 R >> /Pattern << /S {} >>", gradient(""));
    let image = render(&resources, "/Pattern cs /S scn /X Do", &[form]);
    assert_eq!([at(&image, 6, 8), at(&image, 9, 8)], [RED, GREEN]);
}

#[test]
fn dashes_join_their_corners() {
    // Un guion dobla la esquina. La unión en inglete la cubre entera.
    let paint = |join: u8| {
        let content = format!("{join} j 4 w [20 4] 0 d 4 12 m 12 12 l 12 2 l S");
        render("", &content, &[])
    };
    assert_eq!(at(&paint(0), 13, 13), [0; 3]);
    assert_ne!(at(&paint(2), 13, 13), [0; 3]);
    // Un guion de longitud nula con remate cuadrado es un cuadrado.
    let image = render("", "2 J 4 w [0 8] 0 d 4 8 m 16 8 l S", &[]);
    let row: Vec<_> = (0..16).map(|x| at(&image, x, 9) == [0; 3]).collect();
    let expected: Vec<_> = (0..16)
        .map(|x| (2..6).contains(&x) || (10..14).contains(&x))
        .collect();
    assert_eq!(row, expected);
}

#[test]
fn a_colored_pattern_can_be_selected_through_a_named_color_space() {
    let resources = format!(
        "/Pattern << /S {} >> /ColorSpace << /C 5 0 R >>",
        gradient("")
    );
    let expected = render(&resources, "/Pattern cs /S scn 0 0 16 16 re f", &[]);
    for space in ["/Pattern", "[/Pattern]", "[6 0 R]"] {
        let image = render(
            &resources,
            "/C cs /S scn 0 0 16 16 re f",
            &[space.as_bytes().to_vec(), b"/Pattern".to_vec()],
        );
        assert_eq!(image, expected, "{space}");
    }
}

#[test]
fn indirect_stitching_arrays_skip_empty_segments_including_the_endpoint() {
    let source = "/Shading << /Sh << /ShadingType 2 /Coords [0 0 8 0] /Extend [true true] /ColorSpace [/DeviceRGB] /Function << /FunctionType 3 /Domain [0 1] /Bounds 5 0 R /Encode 6 0 R /Functions 7 0 R >> >> >>";
    let image = render(
        source,
        "/Sh sh",
        &[
            b"[0 1]".to_vec(),
            b"[0 1 0 1 0 1]".to_vec(),
            b"[8 0 R 9 0 R 8 0 R]".to_vec(),
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 0 0] /C1 [1 0 0] >>".to_vec(),
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 1 0] /C1 [0 1 0] >>".to_vec(),
        ],
    );
    for x in 0..16 {
        assert_eq!(at(&image, x, 8), GREEN);
    }
}

#[test]
fn overlapping_cells_keep_the_same_order_at_both_rendering_scales() {
    // La esquina roja de la copia siguiente tapa la azul de la anterior.
    for scale in [1, 200] {
        let tile = cell(
            &format!(
                "/PaintType 1 /BBox [0 0 16 16] /XStep 8 /YStep 8 /Matrix [{scale} 0 0 {scale} 0 0]"
            ),
            "1 0 0 rg 0 0 8 8 re f 0 0 1 rg 8 8 8 8 re f",
        );
        let image = render(
            "/Pattern << /T 5 0 R >>",
            "/Pattern cs /T scn 0 0 16 16 re f",
            &[tile],
        );
        assert_eq!(at(&image, 2, 2), RED);
        assert_eq!(at(&image, 11, 11), RED);
    }
}

#[test]
fn a_tile_starts_with_default_stroke_parameters() {
    let paint = |style: &str| {
        let tile = cell(
            "/PaintType 1 /BBox [0 0 16 16] /XStep 16 /YStep 16",
            "0 0 1 RG 0 8 m 16 8 l S",
        );
        render(
            "/Pattern << /T 5 0 R >> /ExtGState << /G << /CA .3 >> >>",
            &format!("/Pattern cs /T scn {style} 0 0 16 16 re f"),
            &[tile],
        )
    };
    let plain = paint("");
    assert_ne!(at(&plain, 8, 8), WHITE);
    assert_eq!(plain, paint("6 w [1 2] 0 d 2 J 2 j /G gs"));
}

// PaintType 1 trae sus colores. El espacio que acompaña a Pattern no se usa.
#[test]
fn a_colored_tile_ignores_the_underlying_color_space() {
    let tile = cell(
        "/PaintType 1 /BBox [0 0 16 16] /XStep 90000 /YStep 90000",
        "1 0 0 rg 0 0 8 16 re f 0 1 0 rg 8 0 8 16 re f",
    );
    let resources = "/Pattern << /T 5 0 R >> /ColorSpace << /C [/Pattern /DeviceRGB] >>";
    let image = render(resources, "/C cs /T scn 0 0 16 16 re f", &[tile]);
    assert_eq!((at(&image, 4, 8), at(&image, 12, 8)), (RED, GREEN));
}

#[path = "patterns/tiles.rs"]
mod tiles;

#[test]
fn repeated_nested_tiles_apply_the_limit_only_when_the_child_is_repainted() {
    use centollo_pdf::native::{Error, Options};
    let draw = |depth: usize, leaf: &str, operations| {
        let repeats = "/Pattern cs /P scn 0 0 16 16 re f /P scn 0 0 16 16 re f";
        let entries =
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 16 16] /XStep 16 /YStep 16";
        let mut tiles = Vec::new();
        for i in 0..depth {
            tiles.push(stream(
                &format!("{entries} /Resources << /Pattern << /P {} 0 R >> >>", 6 + i),
                repeats.as_bytes(),
            ));
        }
        tiles.push(stream(
            &format!("{entries} /Resources << >>"),
            leaf.as_bytes(),
        ));
        let bytes = page(
            [16, 16],
            "/Pattern << /P 5 0 R >>",
            repeats.as_bytes(),
            &tiles,
        );
        let doc = Document::from_bytes_with(
            bytes,
            Options {
                operations,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let image = r.render(1, 672)?;
        Ok::<_, Error>((image, r.stats().operations))
    };
    let part = "1 0 0 rg 0 0 8 16 re f";
    let (a, n) = draw(3, part, 10_000).unwrap();
    let (b, _) = draw(3, part, n).unwrap();
    assert_eq!(a, b);
    assert_eq!(at(&a, 100, 100), RED);
    assert_eq!(at(&a, 600, 100), WHITE);
    assert!(matches!(
        draw(24, part, 100_000),
        Err(Error::Limit("operaciones"))
    ));
    // La vía rectangular resuelve la misma cadena sin repetir las visitas.
    assert!(draw(24, "1 0 0 rg 0 0 16 16 re f", 100_000).is_ok());
}
