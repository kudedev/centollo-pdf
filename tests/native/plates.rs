//! `Document::spot_plate`: el nombre de la tinta, el lado, la página, el
//! tamaño de la plancha, la memoria que reserva y lo que no sabe separar.
use super::*;
use centollo_pdf::MAX_SIDE;
use centollo_pdf::native::RgbImage;
use drawing::at;

const GOLD: &str = "/ColorSpace << /S [/Separation /Gold /DeviceGray 5 0 R] >>";

fn tint() -> Vec<u8> {
    b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec()
}
/// Página de `size` puntos con la tinta Gold al 100 % en su mitad izquierda.
fn golden(size: [u32; 2]) -> Document {
    let content = format!("/S cs 1 scn 0 0 {} {} re f", size[0] as f64 / 2., size[1]);
    Document::from_bytes(drawing::page(size, GOLD, content.as_bytes(), &[tint()])).unwrap()
}
/// Página de 16 × 8 con esos recursos y ese contenido. La función de tinta es el objeto 5.
fn with(res: &str, content: &[u8], extra: &[Vec<u8>]) -> Result<RgbImage, Error> {
    let mut objects = vec![tint()];
    objects.extend_from_slice(extra);
    resources(res, content, &objects).spot_plate(1, 16, b"Gold")
}
fn label(result: Result<RgbImage, Error>) -> String {
    match result {
        Ok(image) => format!("{} × {}", image.width(), image.height()),
        Err(e) => format!("{e:?}"),
    }
}

#[test]
fn spot_plate_rejects_names_that_are_not_a_spot_ink() {
    let doc = golden([16, 8]);
    let long = [b'A'; 128];
    for name in [
        b"".as_slice(),
        b"All",
        b"None",
        b"Cyan",
        b"Magenta",
        b"Yellow",
        b"Black",
        &long,
    ] {
        assert_eq!(
            label(doc.spot_plate(1, 16, name)),
            "Unsupported(\"nombre de tinta directa\")",
            "{name:?}"
        );
    }
    // Lo demás es un nombre válido: si la página no lo usa, la tinta no está.
    for name in [
        b"Other".as_slice(),
        b"gold",
        b"all",
        b"CYAN",
        b"Gold ",
        b"\xff\x00",
        &long[..127],
    ] {
        assert_eq!(
            label(doc.spot_plate(1, 16, name)),
            "Unsupported(\"tinta directa ausente\")",
            "{name:?}"
        );
    }
    // El nombre más largo que se admite, cuando la página sí lo usa.
    let name = "A".repeat(127);
    let res = format!("/ColorSpace << /S [/Separation /{name} /DeviceGray 5 0 R] >>");
    let doc = resources(&res, b"/S cs 1 scn 0 0 8 8 re f", &[tint()]);
    let plate = doc.spot_plate(1, 16, name.as_bytes()).unwrap();
    assert_eq!(at(&plate, 2, 3), [0; 3]);
    assert_eq!(at(&plate, 12, 3), [255; 3]);
}

#[test]
fn spot_plate_checks_the_name_the_side_and_the_page_in_that_order() {
    let doc = golden([16, 8]);
    for side in [0, MAX_SIDE + 1, u32::MAX] {
        assert_eq!(label(doc.spot_plate(1, side, b"Gold")), "Size", "{side}");
        // El lado se mira antes que la página, y el nombre, antes que los dos.
        assert_eq!(label(doc.spot_plate(9, side, b"Gold")), "Size", "{side}");
        assert_eq!(
            label(doc.spot_plate(9, side, b"All")),
            "Unsupported(\"nombre de tinta directa\")"
        );
    }
    for page in [0, 2, usize::MAX] {
        assert_eq!(
            label(doc.spot_plate(page, 16, b"Gold")),
            label(doc.renderer().render(page, 16)),
            "{page}"
        );
        assert!(doc.spot_plate(page, 16, b"Gold").is_err(), "{page}");
        // Y la página, antes de saber si lleva la tinta.
        assert_eq!(
            label(doc.spot_plate(page, 16, b"Other")),
            label(doc.spot_plate(page, 16, b"Gold")),
            "{page}"
        );
    }
    // Los dos extremos del lado.
    assert_eq!(label(doc.spot_plate(1, 1, b"Gold")), "1 × 1");
    let largest = doc.spot_plate(1, MAX_SIDE, b"Gold").unwrap();
    assert_eq!(
        (largest.width(), largest.height()),
        (MAX_SIDE, MAX_SIDE / 2)
    );
    assert_eq!(at(&largest, MAX_SIDE / 2 - 1, 7), [0; 3]);
    assert_eq!(at(&largest, MAX_SIDE / 2, 7), [255; 3]);
}

#[test]
fn spot_plate_has_the_size_of_the_rendered_page() {
    for size in [
        [16, 8],
        [8, 16],
        [16, 16],
        [3, 2],
        [1000, 1],
        [1, 1000],
        [612, 792],
        [7, 5],
    ] {
        let doc = golden(size);
        for side in [1, 2, 3, 7, 16, 100, 333] {
            let plate = doc.spot_plate(1, side, b"Gold").unwrap();
            let page = doc.renderer().render(1, side).unwrap();
            let found = (plate.width(), plate.height());
            assert_eq!(found, (page.width(), page.height()), "{size:?} {side}");
            // El lado mayor mide lo pedido y el menor, al menos un píxel.
            assert_eq!(found.0.max(found.1), side, "{size:?} {side}");
            assert!(found.0.min(found.1) >= 1, "{size:?} {side}");
        }
    }
    // El tamaño, dicho aquí y no solo comparado con el del dibujo: el lado
    // mayor mide lo pedido y el menor se redondea, sin bajar de un píxel.
    for (size, side, expected) in [
        ([3, 2], 7, (7, 5)),
        ([7, 5], 16, (16, 11)),
        ([612, 792], 100, (77, 100)),
        ([8, 16], 3, (2, 3)),
        ([1000, 1], 16, (16, 1)),
        ([1, 1000], 333, (1, 333)),
        ([16, 8], 1, (1, 1)),
    ] {
        let plate = golden(size).spot_plate(1, side, b"Gold").unwrap();
        assert_eq!((plate.width(), plate.height()), expected, "{size:?} {side}");
    }
    // Una página girada y con otra unidad: la plancha sigue a la página visible.
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 30 10] /Rotate 90 /UserUnit 2 \
                /Resources << /ColorSpace << /S [/Separation /Gold /DeviceGray 5 0 R] >> >> /Contents 4 0 R >>";
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        page.as_bytes().to_vec(),
        stream("", b"/S cs 1 scn 0 0 15 5 re f"),
        tint(),
    ]))
    .unwrap();
    let plate = doc.spot_plate(1, 60, b"Gold").unwrap();
    let image = doc.renderer().render(1, 60).unwrap();
    assert_eq!((plate.width(), plate.height()), (20, 60));
    assert_eq!(
        (plate.width(), plate.height()),
        (image.width(), image.height())
    );
    // El cuarto de abajo a la izquierda del contenido queda arriba a la
    // izquierda al girar la página.
    assert_eq!(plate[(5, 15)].0, [0; 3]);
    assert_eq!(plate[(15, 15)].0, [255; 3]);
    assert_eq!(plate[(5, 45)].0, [255; 3]);
    assert_eq!(plate[(15, 45)].0, [255; 3]);
    // Sin giro y con el origen de la página en otro punto: abajo a la
    // izquierda en la página es abajo a la izquierda en la plancha.
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [100 200 116 208] \
                /Resources << /ColorSpace << /S [/Separation /Gold /DeviceGray 5 0 R] >> >> /Contents 4 0 R >>";
    let doc = Document::from_bytes(pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        page.as_bytes().to_vec(),
        stream("", b"/S cs 1 scn 100 200 8 4 re f"),
        tint(),
    ]))
    .unwrap();
    let plate = doc.spot_plate(1, 16, b"Gold").unwrap();
    assert_eq!((plate.width(), plate.height()), (16, 8));
    assert_eq!(at(&plate, 2, 1), [0; 3]);
    assert_eq!(at(&plate, 2, 6), [255; 3]);
    assert_eq!(at(&plate, 12, 1), [255; 3]);
    assert_eq!(at(&plate, 12, 6), [255; 3]);
}

#[test]
fn spot_plate_keeps_within_the_surface_budget() {
    let bytes = drawing::page([16, 8], GOLD, b"/S cs 1 scn 0 0 8 8 re f", &[tint()]);
    let limited = |surface_bytes| {
        Document::from_bytes_with(
            bytes.clone(),
            Options {
                surface_bytes,
                ..Options::default()
            },
        )
        .unwrap()
    };
    // Con el presupuesto de una página pequeña no cabe una grande, y el error es el del dibujo.
    let doc = limited(64 << 10);
    assert_eq!(label(doc.spot_plate(1, 16, b"Gold")), "16 × 8");
    let large = label(doc.spot_plate(1, 2048, b"Gold"));
    assert!(large.starts_with("Limit("), "{large}");
    assert_eq!(large, label(doc.renderer().render(1, 2048)));
    // Sin presupuesto no se dibuja nada, pero el nombre y el lado se miran antes.
    let doc = limited(0);
    assert!(label(doc.spot_plate(1, 16, b"Gold")).starts_with("Limit("));
    assert_eq!(
        label(doc.spot_plate(1, 16, b"All")),
        "Unsupported(\"nombre de tinta directa\")"
    );
    assert_eq!(label(doc.spot_plate(1, 0, b"Gold")), "Size");
    // Una imagen que no cabe en el presupuesto, por sus píxeles o por sus datos.
    let picture = |space: &str, side: u32, bits: u32| {
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} \
                 /ColorSpace {space} /BitsPerComponent {bits}"
            ),
            &[0; 16],
        );
        let page = drawing::page(
            [16, 8],
            &format!("{GOLD} /XObject << /I 6 0 R >>"),
            b"16 0 0 8 0 0 cm /I Do",
            &[tint(), image],
        );
        let options = Options {
            surface_bytes: 64 << 10,
            ..Options::default()
        };
        let doc = Document::from_bytes_with(page, options).unwrap();
        label(doc.spot_plate(1, 16, b"Gold"))
    };
    let four = "[/DeviceN [/Gold /A /B /C] /DeviceGray 5 0 R]";
    assert_eq!(picture("/S", 200, 8), "Limit(\"imagen de plancha\")");
    assert_eq!(picture(four, 100, 16), "Limit(\"imagen de plancha\")");
    assert_eq!(picture("/S", 0, 8), "Limit(\"imagen de plancha\")");
    // Los píxeles tienen su propio tope, un quinto de la superficie, aunque
    // los datos quepan: con un bit por píxel ocupan ocho veces menos.
    assert_eq!(picture("/S", 150, 1), "Limit(\"imagen de plancha\")");
    assert_eq!(picture("/S", 115, 1), "Limit(\"imagen de plancha\")");
    assert_eq!(picture("/S", 114, 1), "Pdf(\"longitud de plancha\")");
    // La que cabe se lee, y ahí se ve que le faltan datos.
    assert_eq!(picture("/S", 100, 8), "Pdf(\"longitud de plancha\")");
    assert_eq!(picture(four, 100, 8), "Pdf(\"longitud de plancha\")");
}

#[test]
fn spot_plate_reserves_its_surface_in_the_shared_budget() {
    use centollo_pdf::native::MemoryBudget;
    let bytes = drawing::page([16, 8], GOLD, b"/S cs 1 scn 0 0 8 8 re f", &[tint()]);
    let options = Options {
        objects: 256,
        pages: 10,
        surface_bytes: 1 << 20,
        cache_bytes: 1 << 19,
        ..Default::default()
    };
    let budget = MemoryBudget::new(66 << 20);
    let doc = budget.from_bytes(bytes.clone(), options.clone()).unwrap();
    let held = budget.reserved_bytes();
    assert_eq!(budget.peak_bytes(), held);
    // Lo que se rechaza por el nombre, el lado o la página no reserva nada.
    assert!(doc.spot_plate(1, 16, b"All").is_err());
    assert!(doc.spot_plate(1, 0, b"Gold").is_err());
    assert!(doc.spot_plate(2, 16, b"Gold").is_err());
    assert_eq!(budget.peak_bytes(), held);
    // La plancha reserva su superficie mientras se dibuja y la devuelve al acabar.
    assert_eq!(label(doc.spot_plate(1, 16, b"Gold")), "16 × 8");
    assert_eq!(budget.reserved_bytes(), held);
    assert_eq!(budget.peak_bytes(), held + (1 << 20));
    // También cuando falla.
    assert_eq!(
        label(doc.spot_plate(1, 16, b"Other")),
        "Unsupported(\"tinta directa ausente\")"
    );
    assert_eq!(budget.reserved_bytes(), held);
    // Si no queda sitio para la superficie, no se dibuja.
    let tight = MemoryBudget::new(held + (1 << 20) - 1);
    let doc = tight.from_bytes(bytes.clone(), options).unwrap();
    assert_eq!(tight.reserved_bytes(), held);
    assert_eq!(
        label(doc.spot_plate(1, 16, b"Gold")),
        "Limit(\"memoria compartida\")"
    );
    assert_eq!(tight.reserved_bytes(), held);
    assert!(tight.peak_bytes() < held + (1 << 20));
}

#[test]
fn spot_plate_keeps_its_surface_reserved_while_it_draws() {
    use centollo_pdf::native::MemoryBudget;
    // Un grupo de transparencia aislado se dibuja en una capa propia, que
    // pide su memoria al presupuesto compartido mientras la plancha tiene
    // reservada la suya.
    let group = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 8] \
             /Group << /S /Transparency /I true >> /Resources << {GOLD} >>"
        ),
        b"/S cs 1 scn 0 0 8 8 re f",
    );
    let bytes = drawing::page(
        [16, 8],
        &format!("{GOLD} /XObject << /F 6 0 R >>"),
        b"/F Do",
        &[tint(), group],
    );
    let options = Options {
        objects: 256,
        pages: 10,
        surface_bytes: 1 << 20,
        cache_bytes: 1 << 19,
        ..Default::default()
    };
    let budget = MemoryBudget::new(66 << 20);
    let doc = budget.from_bytes(bytes.clone(), options.clone()).unwrap();
    let held = budget.reserved_bytes();
    assert_eq!(label(doc.spot_plate(1, 16, b"Gold")), "16 × 8");
    assert_eq!(budget.reserved_bytes(), held);
    // El máximo es la superficie más la capa: las dos reservas han convivido.
    let layer = budget.peak_bytes() - held - (1 << 20);
    assert!(layer > 0 && layer < 1 << 20, "{layer}");
    // Con sitio para la superficie y no para la capa, la plancha no se
    // dibuja. Si la superficie se devolviera antes de dibujar, la capa
    // cabría de sobra en su sitio.
    for (spare, expected) in [
        (0, "Limit(\"memoria compartida\")"),
        (layer - 1, "Limit(\"memoria compartida\")"),
        (layer, "16 × 8"),
    ] {
        let tight = MemoryBudget::new(held + (1 << 20) + spare);
        let doc = tight.from_bytes(bytes.clone(), options.clone()).unwrap();
        assert_eq!(label(doc.spot_plate(1, 16, b"Gold")), expected, "{spare}");
        assert_eq!(tight.reserved_bytes(), held, "{spare}");
    }
}

#[test]
fn spot_plate_leaves_out_what_does_not_carry_the_ink() {
    // De izquierda a derecha: un relleno y un trazo sin elegir color, la tinta
    // al 100 % y al 50 %, y un gris de proceso. La página dibujada pinta la
    // tinta con su espacio alternativo, donde el 100 % es blanco.
    let doc = resources(
        GOLD,
        b"0 0 3 8 re f 2 w 4 0 m 4 8 l S /S cs 1 scn 6 0 3 8 re f \
          0.5 scn 9 0 3 8 re f 0 g 12 0 4 8 re f",
        &[tint()],
    );
    let plate = doc.spot_plate(1, 16, b"Gold").unwrap();
    let page = doc.renderer().render(1, 16).unwrap();
    for (x, ink, drawn) in [
        (1, 255, 0),
        (4, 255, 0),
        (7, 0, 255),
        (10, 127, 127),
        (14, 255, 0),
    ] {
        let found = at(&plate, x, 4);
        assert!(found[0].abs_diff(ink) <= 1 && found[1] == found[0], "{x}");
        assert_eq!(found[2], found[0], "{x}");
        // La página dibujada es otra cosa: ahí cuenta el color, no la tinta.
        assert!(at(&page, x, 4)[0].abs_diff(drawn) <= 1, "{x}");
    }
}

#[test]
fn spot_plate_reports_what_it_cannot_separate() {
    let image = |dict: &str, data: &[u8]| {
        with(
            "/ColorSpace << /S [/Separation /Gold /DeviceGray 5 0 R] >> /XObject << /I 6 0 R >>",
            b"16 0 0 8 0 0 cm /I Do",
            &[stream(
                &format!("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /S {dict}"),
                data,
            )],
        )
    };
    let many = (0..33).map(|n| format!("/I{n} ")).collect::<String>();
    for (result, expected) in [
        // El contenido se interpreta entero antes de decir que la tinta no está.
        (with(GOLD, b"/S cs 1 scn 0 0 8 8 re f", &[]), "16 × 8"),
        (
            with("", b"0 g 0 0 8 8 re f", &[]),
            "Unsupported(\"tinta directa ausente\")",
        ),
        (
            with(GOLD, b"/S cs 1 scn /Sh sh", &[]),
            "Unsupported(\"sombreado en plancha\")",
        ),
        (
            with("", b"/Sh sh", &[]),
            "Unsupported(\"sombreado en plancha\")",
        ),
        (
            with(GOLD, b"/S CS /P SCN", &[]),
            "Unsupported(\"patrón de trazo en plancha\")",
        ),
        (
            with(GOLD, b"/S cs 1 1 scn", &[]),
            "Pdf(\"componentes de tinta\")",
        ),
        (with(GOLD, b"/Otro cs", &[]), "Pdf(\"espacio de tinta\")"),
        (
            with(
                "/ColorSpace << /S [/Indexed /DeviceGray 1 <00FF>] >>",
                b"/S cs",
                &[],
            ),
            "Unsupported(\"espacio de plancha\")",
        ),
        (
            with("/ColorSpace << /S [/Separation /Gold] >>", b"/S cs", &[]),
            "Unsupported(\"espacio de plancha\")",
        ),
        (
            with(
                "/ColorSpace << /S [/DeviceN [/Gold /Gold] /DeviceGray 5 0 R] >>",
                b"/S cs",
                &[],
            ),
            "Pdf(\"canal de tinta repetido\")",
        ),
        (
            with(
                &format!("/ColorSpace << /S [/DeviceN [{many}] /DeviceGray 5 0 R] >>"),
                b"/S cs",
                &[],
            ),
            "Limit(\"tintas de plancha\")",
        ),
        (
            with(
                &format!("{GOLD} /ExtGState << /G << /BM /Multiply >> >>"),
                b"/G gs",
                &[],
            ),
            "Unsupported(\"estado de plancha\")",
        ),
        (
            with(
                &format!("{GOLD} /ExtGState << /G << /ca 0.5 >> >>"),
                b"/Otro gs",
                &[],
            ),
            "Pdf(\"estado de plancha\")",
        ),
        (
            with(GOLD, b"/S cs 1 scn Q 0 0 8 8 re f", &[]),
            "Pdf(\"pila de plancha\")",
        ),
        (image("/BitsPerComponent 8", &[0, 255]), "16 × 8"),
        (
            image("/BitsPerComponent 8 /Mask [0 0]", &[0, 255]),
            "Unsupported(\"máscara cromática en plancha\")",
        ),
        (
            image("/BitsPerComponent 3", &[0, 255]),
            "Unsupported(\"profundidad de plancha\")",
        ),
        (
            image("/BitsPerComponent 8 /Decode [0 1 0 1]", &[0, 255]),
            "Pdf(\"Decode de plancha\")",
        ),
        (
            image("/BitsPerComponent 8", &[0]),
            "Pdf(\"longitud de plancha\")",
        ),
    ] {
        assert_eq!(label(result), expected);
    }
}
