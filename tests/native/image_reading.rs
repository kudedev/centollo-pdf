//! La lectura de una imagen: lo que rechaza de su diccionario, en qué orden,
//! lo que carga a cada presupuesto y lo que solo admite para mostrarla.
use super::*;
use centollo_pdf::native::RgbImage;
use drawing::at;

/// Pinta la imagen en toda la página, de 16 × 8.
const SHOW: &str = "16 0 0 8 0 0 cm /I Do";
/// Cuatro muestras de gris de ocho bits.
const GRAY: &str = "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray";

/// Página de 16 × 8 con la imagen en el objeto 5. Los de `extra` empiezan en el 6.
fn page(content: &str, dict: &str, data: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    let image = format!("/Type /XObject /Subtype /Image {dict}");
    let mut objects = vec![stream(&image, data)];
    objects.extend_from_slice(extra);
    drawing::page(
        [16, 8],
        "/XObject << /I 5 0 R >>",
        content.as_bytes(),
        &objects,
    )
}
/// La misma imagen escrita en el contenido. Con su longitud, el diccionario
/// llega a la lectura sin que nadie lo mire antes.
fn inline(dict: &str, data: &[u8]) -> String {
    let mut content = format!("16 0 0 8 0 0 cm BI {dict} /L {} ID ", data.len()).into_bytes();
    content.extend_from_slice(data);
    content.extend_from_slice(b" EI");
    drawn(
        drawing::page([16, 8], "", &content, &[]),
        Options::default(),
    )
}
fn label(result: Result<RgbImage, Error>) -> String {
    match result {
        Ok(image) => format!("{} × {}", image.width(), image.height()),
        Err(e) => format!("{e:?}"),
    }
}
/// El resultado de dibujar la página con una apertura estricta.
fn drawn(bytes: Vec<u8>, options: Options) -> String {
    label(
        Document::from_bytes_with(bytes, options)
            .unwrap()
            .renderer()
            .render(1, 16),
    )
}
fn shown(dict: &str, data: &[u8]) -> String {
    drawn(page(SHOW, dict, data, &[]), Options::default())
}
/// Lo que el dibujo de la página carga a los bytes decodificados y a los cálculos.
fn charged(bytes: Vec<u8>) -> [u64; 2] {
    let mut renderer = Document::from_bytes(bytes).unwrap().renderer();
    renderer.render(1, 16).unwrap();
    let stats = renderer.stats();
    [stats.bytes_decoded, stats.calculations]
}

#[test]
fn image_reading_names_what_it_rejects() {
    let none: &[u8] = &[];
    let four = [0, 85, 170, 255];
    for (dict, data, expected) in [
        // El tamaño: de 1 a 262.144 por lado.
        (
            "/Width 0 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            none,
            "Limit(\"dimensiones de imagen\")",
        ),
        (
            "/Width 2 /Height 0 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            none,
            "Limit(\"dimensiones de imagen\")",
        ),
        (
            "/Width 262145 /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray",
            none,
            "Limit(\"dimensiones de imagen\")",
        ),
        (
            "/Width 1 /Height 262145 /BitsPerComponent 1 /ColorSpace /DeviceGray",
            none,
            "Limit(\"dimensiones de imagen\")",
        ),
        (
            "/Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"clave obligatoria\")",
        ),
        (
            "/Width 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"clave obligatoria\")",
        ),
        (
            "/Width 2.5 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"entero\")",
        ),
        (
            "/Width 2 /Height -2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"entero\")",
        ),
        // La profundidad: 1, 2, 4, 8 o 16 bits.
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"clave obligatoria\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 0 /ColorSpace /DeviceGray",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 3 /ColorSpace /DeviceGray",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 12 /ColorSpace /DeviceGray",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 32 /ColorSpace /DeviceGray",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        // El espacio de color.
        (
            "/Width 2 /Height 2 /BitsPerComponent 8",
            &four,
            "Pdf(\"ColorSpace\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace []",
            &four,
            "Pdf(\"espacio de color vacío\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceN",
            &four,
            "Unsupported(\"color de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /Pattern",
            &four,
            "Unsupported(\"color de imagen\")",
        ),
        // El color transparente: un mínimo y un máximo por componente.
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0]",
            &four,
            "Pdf(\"rango de máscara\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0 1 2 3]",
            &four,
            "Pdf(\"rango de máscara\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask []",
            &four,
            "Pdf(\"rango de máscara\")",
        ),
        // Decode: dos números por componente.
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Decode [0]",
            &four,
            "Pdf(\"Decode\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Decode [0 1 0 1]",
            &four,
            "Pdf(\"Decode\")",
        ),
        // Sin filtro, los datos miden lo que dice el diccionario.
        (GRAY, &four[..3], "Pdf(\"longitud de imagen\")"),
        (GRAY, none, "Pdf(\"longitud de imagen\")"),
        (GRAY, &[0; 5], "Pdf(\"longitud de imagen\")"),
        // Y lo que sí vale, con sus valores frontera.
        (GRAY, &four, "16 × 8"),
        (
            "/Width 2 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray",
            &four[..2],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 2 /ColorSpace /DeviceGray",
            &four[..2],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 4 /ColorSpace /DeviceGray",
            &four[..2],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 16 /ColorSpace /DeviceGray",
            &[0; 8],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
            &[0; 12],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
            &[0; 16],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0 1]",
            &four,
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Mask [0 1 0 1 0 1]",
            &[0; 12],
            "16 × 8",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Decode [1 0]",
            &four,
            "16 × 8",
        ),
    ] {
        assert_eq!(shown(dict, data), expected, "{dict}");
        // Un nombre de espacio que no es de dispositivo se busca en los
        // recursos, y aquí no los hay.
        if !dict.contains("/Pattern") && !dict.contains("/DeviceN") {
            assert_eq!(inline(dict, data), expected, "en el contenido: {dict}");
        }
    }
    // El lado mayor que se admite, con una fila de un bit por muestra.
    let widest = "/Width 262144 /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray";
    assert_eq!(shown(widest, &[0; 32768]), "16 × 8");
    let tallest = "/Width 1 /Height 262144 /BitsPerComponent 1 /ColorSpace /DeviceGray";
    assert_eq!(shown(tallest, &[0; 262144]), "16 × 8");
}

#[test]
fn image_reading_checks_its_dictionary_in_order() {
    // Cada diccionario tiene dos defectos, y gana el que se mira antes: el
    // ancho, el alto, el tamaño, la profundidad, el espacio de color, el
    // color transparente, Decode y la longitud de los datos.
    let four = [0, 85, 170, 255];
    for (dict, data, expected) in [
        (
            "/Width 2.5 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four[..],
            "Pdf(\"entero\")",
        ),
        (
            "/Height 2.5 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"clave obligatoria\")",
        ),
        (
            "/Width 0 /Height 2.5 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &four,
            "Pdf(\"entero\")",
        ),
        (
            "/Width 0 /Height 2 /BitsPerComponent 3 /ColorSpace /DeviceGray",
            &four,
            "Limit(\"dimensiones de imagen\")",
        ),
        (
            "/Width 0 /Height 2 /ColorSpace /DeviceGray",
            &four,
            "Limit(\"dimensiones de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 3",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 3 /ColorSpace /Pattern",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /Mask [0]",
            &four,
            "Pdf(\"ColorSpace\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace [] /Mask [0]",
            &four,
            "Pdf(\"espacio de color vacío\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /Pattern /Mask [0]",
            &four,
            "Unsupported(\"color de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0] /Decode [0]",
            &four,
            "Pdf(\"rango de máscara\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Decode [0]",
            &four[..3],
            "Pdf(\"Decode\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0]",
            &four[..3],
            "Pdf(\"rango de máscara\")",
        ),
        // El predictor, entre la profundidad y el espacio de color.
        (
            "/Width 2 /Height 2 /BitsPerComponent 3 /Filter /FlateDecode /DecodeParms << /Predictor 3 >>",
            &four,
            "Unsupported(\"profundidad de imagen\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms << /Predictor 3 >>",
            &four,
            "Unsupported(\"predictor\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms << /Predictor 12 /Colors 0 >>",
            &four,
            "Pdf(\"predictor\")",
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace [] /Filter [/FlateDecode] /DecodeParms [<< /Predictor 12 /Columns 0 >>]",
            &four,
            "Pdf(\"predictor\")",
        ),
    ] {
        assert_eq!(shown(dict, data), expected, "{dict}");
        if !dict.contains("/Pattern") {
            assert_eq!(inline(dict, data), expected, "en el contenido: {dict}");
        }
    }
}

#[test]
fn image_reading_loads_a_palette_with_the_color_space() {
    // La paleta se carga con el espacio de color, y con ella su Decode: antes
    // que el color transparente, al revés que en las demás imágenes.
    let table = "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceRGB";
    for (rest, expected) in [
        (" 1 <000000ffffff>]", "16 × 8"),
        (" 1 <000000ffffff>] /Mask [0 0]", "16 × 8"),
        (" 1 <000000ffffff>] /Decode [1 0]", "16 × 8"),
        (" 1]", "Unsupported(\"espacio de color de imagen\")"),
        (
            " 1 <000000ffffff> 0]",
            "Unsupported(\"espacio de color de imagen\")",
        ),
        (" 256 <000000ffffff>]", "Pdf(\"límite de paleta\")"),
        (" 1 7]", "Pdf(\"datos de paleta\")"),
        (" 1 <000000ffff>]", "Pdf(\"paleta incompleta\")"),
        (" 1 <000000ffff>] /Mask [0]", "Pdf(\"paleta incompleta\")"),
        (" 1 <000000ffffff>] /Mask [0]", "Pdf(\"rango de máscara\")"),
        (
            " 1 <000000ffffff>] /Mask [0 0 0 0 0 0]",
            "Pdf(\"rango de máscara\")",
        ),
    ] {
        let dict = format!("{table}{rest}");
        assert_eq!(shown(&dict, &[0, 1, 1, 0]), expected, "{dict}");
        assert_eq!(inline(&dict, &[0, 1, 1, 0]), expected, "{dict}");
    }
    // Su Decode tiene dos números, y uno de más ya es un error de la paleta.
    let wrong = format!("{table} 1 <000000ffffff>] /Decode [0 1 0 1]");
    let first = shown(&wrong, &[0, 1, 1, 0]);
    assert!(first.starts_with("Pdf("), "{first}");
    assert_ne!(first, "Pdf(\"Decode\")");
    assert_eq!(shown(&format!("{wrong} /Mask [0]"), &[0, 1, 1, 0]), first);
    // Con 16 bits no hay paleta.
    let deep = "/Width 2 /Height 2 /BitsPerComponent 16 \
                /ColorSpace [/Indexed /DeviceRGB 1 <000000ffffff>]";
    assert_eq!(
        shown(deep, &[0; 8]),
        "Unsupported(\"espacio de color de imagen\")"
    );
}

#[test]
fn image_reading_asks_an_inline_image_for_its_size() {
    // A una imagen del contenido no la mira nadie antes de leerla. El orden
    // es el mismo: el ancho, el alto, el tamaño y la profundidad.
    let four = [0, 85, 170, 255];
    for (dict, expected) in [
        ("/H 2 /BPC 8 /CS /G", "Pdf(\"clave obligatoria\")"),
        ("/W 2 /BPC 8 /CS /G", "Pdf(\"clave obligatoria\")"),
        ("/W 2.5 /BPC 8 /CS /G", "Pdf(\"entero\")"),
        ("/H 2.5 /BPC 8 /CS /G", "Pdf(\"clave obligatoria\")"),
        ("/W 0 /H 2.5 /BPC 8 /CS /G", "Pdf(\"entero\")"),
        ("/W 2.5 /H 0 /BPC 8 /CS /G", "Pdf(\"entero\")"),
        ("/W 0 /H 2 /CS /G", "Limit(\"dimensiones de imagen\")"),
        ("/W 2 /H 2 /CS /G", "Pdf(\"clave obligatoria\")"),
        ("/W 2 /H 2 /BPC 8.5 /CS /G", "Pdf(\"entero\")"),
        ("/W 2 /H 2 /BPC 8", "Pdf(\"ColorSpace\")"),
        ("/W 2 /H 2 /BPC 8 /CS /G", "16 × 8"),
        ("/W 2 /H 2 /BPC 8 /CS /G /IM false", "16 × 8"),
    ] {
        assert_eq!(inline(dict, &four), expected, "{dict}");
    }
}

#[test]
fn image_reading_skips_what_does_not_apply() {
    // Una máscara de un bit no tiene espacio de color ni profundidad propia.
    let bits = [0xa0, 0x40];
    for (dict, expected) in [
        ("/Width 3 /Height 2 /ImageMask true", "16 × 8"),
        (
            "/Width 3 /Height 2 /ImageMask true /BitsPerComponent 3",
            "16 × 8",
        ),
        (
            "/Width 3 /Height 2 /ImageMask true /ColorSpace /Pattern",
            "16 × 8",
        ),
        (
            "/Width 3 /Height 2 /ImageMask true /ColorSpace []",
            "16 × 8",
        ),
        ("/Width 3 /Height 2 /ImageMask true /Decode [1 0]", "16 × 8"),
        // Pero su Decode y su tamaño sí se miran.
        (
            "/Width 3 /Height 2 /ImageMask true /Decode [1 0 1 0]",
            "Pdf(\"Decode\")",
        ),
        (
            "/Width 3 /Height 0 /ImageMask true",
            "Limit(\"dimensiones de imagen\")",
        ),
        // Con `false` es una imagen como las demás.
        (
            "/Width 3 /Height 2 /ImageMask false",
            "Pdf(\"clave obligatoria\")",
        ),
    ] {
        assert_eq!(shown(dict, &bits), expected, "{dict}");
    }
    // Con una máscara suave, el color transparente no se mira.
    let soft = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[255],
    );
    let masked = |mask: &str| {
        drawn(
            page(
                SHOW,
                &format!("{GRAY} {mask}"),
                &[0, 85, 170, 255],
                std::slice::from_ref(&soft),
            ),
            Options::default(),
        )
    };
    assert_eq!(masked("/SMask 6 0 R /Mask [0]"), "16 × 8");
    assert_eq!(masked("/Mask [0]"), "Pdf(\"rango de máscara\")");
    // Ni cuando la máscara es otra imagen, y no un rango.
    assert_eq!(masked("/Mask 6 0 R"), "16 × 8");
}

#[test]
fn image_reading_charges_the_samples_or_the_data_whichever_is_larger() {
    // Al presupuesto de bytes decodificados va el contenido de la página y,
    // por cada imagen, lo mayor entre una muestra por byte y los datos.
    let content = SHOW.len() as u64;
    for (dict, data, expected) in [
        (GRAY, &[0u8; 16][..4], 4),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
            &[0; 16][..12],
            12,
        ),
        (
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
            &[0; 16],
            16,
        ),
        // Las dos mitades de cada muestra de 16 bits.
        (
            "/Width 2 /Height 2 /BitsPerComponent 16 /ColorSpace /DeviceGray",
            &[0; 16][..8],
            8,
        ),
        // Con menos de ocho bits, una muestra por byte.
        (
            "/Width 3 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray",
            &[0; 16][..2],
            6,
        ),
        ("/Width 3 /Height 2 /ImageMask true", &[0; 16][..2], 6),
        (
            "/Width 5 /Height 2 /BitsPerComponent 4 /ColorSpace /DeviceGray",
            &[0; 16][..6],
            10,
        ),
    ] {
        let bytes = page(SHOW, dict, data, &[]);
        assert_eq!(charged(bytes.clone())[0], content + expected, "{dict}");
        // Con ese presupuesto cabe, y con un byte menos no.
        for (spare, result) in [(0, "16 × 8"), (1, "Limit(\"imagen decodificada\")")] {
            let options = Options {
                decoded_bytes: content + expected - spare,
                ..Default::default()
            };
            assert_eq!(drawn(bytes.clone(), options), result, "{dict}");
        }
    }
    // El cargo va antes de mirar la longitud de los datos, y después de Decode.
    let tight = Options {
        decoded_bytes: content + 3,
        ..Default::default()
    };
    assert_eq!(
        drawn(page(SHOW, GRAY, &[0; 3], &[]), tight.clone()),
        "Limit(\"imagen decodificada\")"
    );
    let decode = format!("{GRAY} /Decode [0]");
    assert_eq!(
        drawn(page(SHOW, &decode, &[0; 4], &[]), tight),
        "Pdf(\"Decode\")"
    );
}

#[cfg(feature = "flate")]
#[test]
fn image_reading_counts_the_rows_of_a_predictor() {
    // Cada fila de PNG lleva un byte más, que dice cómo se predijo, y se carga
    // con los datos.
    let dict = format!("{GRAY} /Filter /FlateDecode /DecodeParms << /Predictor 15 /Columns 2 >>");
    let rows = stored(&[0, 10, 20, 0, 30, 40]);
    let bytes = page(SHOW, &dict, &rows, &[]);
    assert_eq!(charged(bytes.clone())[0], SHOW.len() as u64 + 6);
    for (spare, result) in [(0, "16 × 8"), (1, "Limit(\"imagen decodificada\")")] {
        let options = Options {
            decoded_bytes: SHOW.len() as u64 + 6 - spare,
            ..Default::default()
        };
        assert_eq!(drawn(bytes.clone(), options), result);
    }
    // Las dos filas que el predictor tiene a mano, de 101 bytes, se descuentan
    // de la superficie: caben 100 × 100 celdas de cuatro bytes y ellas.
    let dict = "/Width 100 /Height 100 /BitsPerComponent 8 /ColorSpace /DeviceGray \
                /Filter /FlateDecode /DecodeParms << /Predictor 15 /Columns 100 >>";
    let bytes = page(
        "100 0 0 100 0 0 cm /I Do",
        dict,
        &stored(&[0; 101 * 100]),
        &[],
    );
    for (surface_bytes, result) in [
        (40_202, "16 × 8"),
        (40_201, "Limit(\"superficie de imagen\")"),
    ] {
        let options = Options {
            surface_bytes,
            ..Default::default()
        };
        assert_eq!(drawn(bytes.clone(), options), result, "{surface_bytes}");
    }
}

#[test]
fn image_reading_keeps_within_the_surface_budget() {
    // Una imagen de cuatro bits se lee entera, al tamaño al que se pinta:
    // 100 × 100 celdas de cuatro bytes, aunque la página sea de 16 × 8.
    let dict = "/Width 100 /Height 100 /BitsPerComponent 4 /ColorSpace /DeviceGray";
    let data = vec![0; 50 * 100];
    let render = |content: &str, data: &[u8], surface_bytes| {
        let options = Options {
            surface_bytes,
            ..Default::default()
        };
        drawn(page(content, dict, data, &[]), options)
    };
    let large = "100 0 0 100 0 0 cm /I Do";
    assert_eq!(render(large, &data, 40_000), "16 × 8");
    assert_eq!(
        render(large, &data, 39_999),
        "Limit(\"superficie de imagen\")"
    );
    // Pintada más pequeña ocupa menos, y cabe.
    assert_eq!(render("50 0 0 50 0 0 cm /I Do", &data, 10_000), "16 × 8");
    assert_eq!(
        render("50 0 0 50 0 0 cm /I Do", &data, 9_999),
        "Limit(\"superficie de imagen\")"
    );
    // La longitud de los datos se mira antes que la superficie.
    assert_eq!(
        render(large, &data[..4999], 39_999),
        "Pdf(\"longitud de imagen\")"
    );
}

#[test]
fn image_reading_charges_the_colors_it_has_to_calculate() {
    // Un espacio con función de tinta se calcula: una vez al cargarlo y, con
    // un solo componente, sus 256 valores, sea cual sea el tamaño de la imagen.
    let tint = b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec();
    let gold = "/BitsPerComponent 8 /ColorSpace [/Separation /Gold /DeviceGray 6 0 R]";
    let spot = |width: usize| {
        let dict = format!("/Width {width} /Height 2 {gold}");
        page(
            SHOW,
            &dict,
            &vec![0; width * 2],
            std::slice::from_ref(&tint),
        )
    };
    let [_, one] = charged(spot(1));
    let load = one / 257;
    assert!(load > 0);
    assert_eq!(one, 257 * load);
    assert_eq!(charged(spot(4))[1], one);
    assert_eq!(charged(spot(16))[1], one);
    // El espacio se carga con el diccionario, antes de mirar el color
    // transparente. La tabla se calcula al final, después de la longitud de
    // los datos y de la superficie.
    let large = Options::default().surface_bytes;
    for (extra, length, calculations, surface_bytes, expected) in [
        (
            "/Mask [0]",
            10_000,
            load - 1,
            large,
            "Limit(\"cálculos de tinta\")",
        ),
        (
            "/Mask [0]",
            10_000,
            load,
            large,
            "Pdf(\"rango de máscara\")",
        ),
        ("", 9_999, load, large, "Pdf(\"longitud de imagen\")"),
        ("", 10_000, load, 39_999, "Limit(\"superficie de imagen\")"),
        ("", 10_000, load, 40_000, "Limit(\"cálculos de tinta\")"),
        ("", 10_000, one - 1, 40_000, "Limit(\"cálculos de tinta\")"),
        ("", 10_000, one, 40_000, "16 × 8"),
    ] {
        let dict = format!("/Width 100 /Height 100 {gold} {extra}");
        let bytes = page(
            "100 0 0 100 0 0 cm /I Do",
            &dict,
            &vec![0; length],
            std::slice::from_ref(&tint),
        );
        let options = Options {
            calculations,
            surface_bytes,
            ..Default::default()
        };
        assert_eq!(
            drawn(bytes, options),
            expected,
            "{extra} {length} {calculations} {surface_bytes}"
        );
    }
    // Con varios componentes se calcula cada celda que se lee: las muestras de
    // la imagen, o los píxeles que ocupa si son menos.
    let mix = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
        b"{ add 2 div }",
    );
    let inks = |width: usize, height: usize| {
        let dict = format!(
            "/Width {width} /Height {height} /BitsPerComponent 8 \
             /ColorSpace [/DeviceN [/Gold /Blue] /DeviceGray 6 0 R]"
        );
        let data = vec![128; width * height * 2];
        page(SHOW, &dict, &data, std::slice::from_ref(&mix))
    };
    let cells = |width, height| charged(inks(width, height))[1];
    let cell = (cells(2, 2) - cells(1, 2)) / 2;
    assert!(cell > 0);
    for (width, height, expected) in [
        (1, 2, 2),
        (2, 2, 4),
        (4, 2, 8),
        (16, 8, 128),
        (32, 8, 128),
        (16, 24, 128),
    ] {
        assert_eq!(
            cells(width, height),
            (1 + expected) * cell,
            "{width} × {height}"
        );
    }
    for (spare, result) in [(0, "16 × 8"), (1, "Limit(\"cálculos de tinta\")")] {
        let options = Options {
            calculations: 5 * cell - spare,
            ..Default::default()
        };
        assert_eq!(drawn(inks(2, 2), options), result);
    }
    // Un espacio calibrado no tiene función: no carga nada.
    let lab = "/Width 2 /Height 2 /BitsPerComponent 8 \
               /ColorSpace [/Lab << /WhitePoint [0.9505 1 1.089] >>]";
    assert_eq!(charged(page(SHOW, lab, &[128; 12], &[]))[1], 0);
}

#[test]
fn image_reading_takes_decode_in_the_units_of_the_color_space() {
    // En Lab la claridad va de 0 a 100 y los otros dos componentes, de −100 a
    // 100. Decode se escribe en esas unidades, no de 0 a 1.
    let lab = "/Width 2 /Height 1 /BitsPerComponent 8 \
               /ColorSpace [/Lab << /WhitePoint [0.9505 1 1.089] >>]";
    let sides = |decode: &str| {
        let bytes = page(
            SHOW,
            &format!("{lab} {decode}"),
            &[255, 128, 128, 0, 128, 128],
            &[],
        );
        let image = Document::from_bytes(bytes)
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap();
        [at(&image, 3, 4), at(&image, 12, 4)]
    };
    let [light, dark] = sides("");
    assert!(light.iter().all(|&v| v > 240), "{light:?}");
    assert!(dark.iter().all(|&v| v < 15), "{dark:?}");
    // Con sus intervalos de siempre no cambia nada, y con la claridad al revés
    // se cambian los dos lados.
    assert_eq!(sides("/Decode [0 100 -100 100 -100 100]"), [light, dark]);
    assert_eq!(sides("/Decode [100 0 -100 100 -100 100]"), [dark, light]);
    // Con la mitad de la claridad, el lado claro se queda en un gris.
    let [half, black] = sides("/Decode [0 50 -100 100 -100 100]");
    assert_eq!(black, dark);
    assert!(half.iter().all(|&v| (100..140).contains(&v)), "{half:?}");
    // Con un solo componente, Decode va en la tabla de sus 256 colores.
    let tint = b"<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_vec();
    let spot = |decode: &str| {
        let dict = format!(
            "/Width 2 /Height 1 /BitsPerComponent 8 \
             /ColorSpace [/Separation /Gold /DeviceGray 6 0 R] {decode}"
        );
        let bytes = page(SHOW, &dict, &[0, 255], std::slice::from_ref(&tint));
        let image = Document::from_bytes(bytes)
            .unwrap()
            .renderer()
            .render(1, 16)
            .unwrap();
        [at(&image, 3, 4), at(&image, 12, 4)]
    };
    assert_eq!(spot(""), [[0; 3], [255; 3]]);
    assert_eq!(spot("/Decode [0 1]"), [[0; 3], [255; 3]]);
    assert_eq!(spot("/Decode [1 0]"), [[255; 3], [0; 3]]);
}

#[test]
fn image_reading_recovers_short_and_long_data_only_for_viewing() {
    // Con una apertura estricta, los datos que no miden lo que dice el
    // diccionario son un error. Para mostrar la página se pinta lo que hay,
    // las muestras que faltan valen 255 y la página lo anota.
    let view = |dict: &str, data: &[u8]| {
        let bytes = page(SHOW, dict, data, &[]);
        assert_eq!(
            drawn(bytes.clone(), Options::default()),
            "Pdf(\"longitud de imagen\")"
        );
        let mut renderer = Document::from_bytes_for_rendering(bytes, Options::default())
            .unwrap()
            .renderer();
        let image = renderer.render(1, 16).unwrap();
        let found = [(2, 6), (12, 6), (2, 1), (12, 1)].map(|(x, y)| at(&image, x, y)[0]);
        (found, renderer.stats().recovered)
    };
    // Falta la fila de abajo, falta la última muestra y sobra un byte.
    assert_eq!(view(GRAY, &[0, 0]), ([0, 0, 255, 255], 1));
    assert_eq!(view(GRAY, &[0, 0, 0]), ([0, 0, 0, 255], 1));
    assert_eq!(view(GRAY, &[0, 0, 0, 0, 255]), ([0, 0, 0, 0], 1));
    // Con Decode invertido, lo que falta queda en negro. Sin ningún dato no
    // hay nada que mostrar: la imagen se omite, y también se anota.
    let inverted = format!("{GRAY} /Decode [1 0]");
    assert_eq!(view(&inverted, &[255, 255]), ([0, 0, 0, 0], 1));
    assert_eq!(view(&inverted, &[]), ([255, 255, 255, 255], 1));
    // Con los datos justos no hay nada que anotar.
    let bytes = page(SHOW, GRAY, &[0; 4], &[]);
    let mut renderer = Document::from_bytes_for_rendering(bytes, Options::default())
        .unwrap()
        .renderer();
    renderer.render(1, 16).unwrap();
    assert_eq!(renderer.stats().recovered, 0);
    // Lo que se rellena no puede pasar de la superficie.
    let large = "/Width 100 /Height 100 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let bytes = page(SHOW, large, &[0; 9_999], &[]);
    for (surface_bytes, expected) in [
        (10_000, "16 × 8"),
        (9_999, "Limit(\"imagen decodificada\")"),
    ] {
        let options = Options {
            surface_bytes,
            ..Default::default()
        };
        let result = Document::from_bytes_for_rendering(bytes.clone(), options)
            .unwrap()
            .renderer()
            .render(1, 16);
        assert_eq!(label(result), expected);
    }
}

#[test]
fn image_reading_charges_the_samples_it_keeps_only_once() {
    // Una imagen que se reduce queda alineada a los píxeles, y de una pequeña
    // se guardan las muestras. Pintada en otra posición se vuelve a reducir,
    // pero de las muestras guardadas: no carga nada más.
    let dict = "/Width 16 /Height 16 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let image = |data: &[u8]| stream(&format!("/Type /XObject /Subtype /Image {dict}"), data);
    let drawn = |content: &str| {
        let objects = [image(&[7; 256]), image(&[9; 256])];
        let bytes = drawing::page(
            [16, 8],
            "/XObject << /I 5 0 R /J 6 0 R >>",
            content.as_bytes(),
            &objects,
        );
        let mut renderer = Document::from_bytes(bytes).unwrap().renderer();
        renderer.render(1, 16).unwrap();
        let stats = renderer.stats();
        (stats.bytes_decoded - content.len() as u64, stats.image_hits)
    };
    assert_eq!(drawn("q 8 0 0 8 0 0 cm /I Do Q"), (256, 0));
    // Un cuarto de píxel más allá es otra posición.
    assert_eq!(
        drawn("q 8 0 0 8 0 0 cm /I Do Q q 8 0 0 8 8.25 0 cm /I Do Q"),
        (256, 0)
    );
    // En la misma posición, aunque sea en otro sitio, la imagen ya reducida
    // sale entera de la caché, sin leerse.
    assert_eq!(
        drawn("q 8 0 0 8 0 0 cm /I Do Q q 8 0 0 8 8 0 cm /I Do Q"),
        (256, 1)
    );
    // Dos imágenes distintas cargan cada una lo suyo.
    assert_eq!(
        drawn("q 8 0 0 8 0 0 cm /I Do Q q 8 0 0 8 8.25 0 cm /J Do Q"),
        (512, 0)
    );
}

#[cfg(feature = "jpeg2000")]
#[test]
fn image_reading_takes_color_and_depth_from_jpeg2000() {
    // Una imagen de 4 × 3 en color. El flujo dice sus componentes y su
    // profundidad: el diccionario no tiene que repetirlos, y su profundidad
    // no cuenta. Sin espacio de color en el diccionario, Decode tampoco.
    let data = include_bytes!("../data/rgb.jp2").as_slice();
    for (dict, data, expected) in [
        ("/Width 4 /Height 3", data, "16 × 8"),
        ("/Width 4 /Height 3 /BitsPerComponent 3", data, "16 × 8"),
        ("/Width 4 /Height 3 /ColorSpace /DeviceRGB", data, "16 × 8"),
        ("/Width 4 /Height 3 /Decode [0]", data, "16 × 8"),
        (
            "/Width 4 /Height 3 /ColorSpace /DeviceRGB /Decode [0]",
            data,
            "Pdf(\"Decode\")",
        ),
        (
            "/Width 4 /Height 3 /Mask [0]",
            data,
            "Pdf(\"rango de máscara\")",
        ),
        (
            "/Width 4 /Height 3 /Mask [0] /Decode [0]",
            data,
            "Pdf(\"rango de máscara\")",
        ),
        // El tamaño del diccionario se mira antes de abrir el flujo, y después
        // se compara con el suyo.
        (
            "/Width 0 /Height 3",
            &data[..8],
            "Limit(\"dimensiones de imagen\")",
        ),
        ("/Width 4 /Height 3", &data[..8], "Pdf(\"JPEG 2000\")"),
        ("/Width 5 /Height 3", data, "Pdf(\"dimensiones JPEG 2000\")"),
        ("/Width 4 /Height 4", data, "Pdf(\"dimensiones JPEG 2000\")"),
        // Y el flujo, antes que el color transparente.
        (
            "/Width 4 /Height 3 /Mask [0]",
            &data[..8],
            "Pdf(\"JPEG 2000\")",
        ),
    ] {
        let dict = format!("{dict} /Filter /JPXDecode");
        assert_eq!(shown(&dict, data), expected, "{dict}");
    }
}

/// Los píxeles de la página, de arriba abajo.
#[cfg(any(feature = "flate", feature = "jpeg"))]
fn pixels(bytes: Vec<u8>) -> Vec<u8> {
    let image = Document::from_bytes(bytes)
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    image.as_raw().to_vec()
}

#[cfg(feature = "flate")]
#[test]
fn image_reading_reduces_rgb_with_a_predictor_a_color_key_or_decode() {
    // Cuatro cuadrantes de 16 × 8 muestras, que quedan en 8 × 4 píxeles cada
    // uno. Un color transparente que no tiene ninguna muestra y un Decode que
    // no cambia nada dejan los mismos píxeles, con predictor de PNG o sin él.
    // Una imagen así de 64 MiB o más se reduce por otro camino, sin celdas,
    // al que una prueba pequeña no llega: aquí se lee siempre por ellas. Ese
    // camino lo comprueba la prueba siguiente.
    let colors = [[200, 20, 20], [20, 200, 20], [20, 20, 200], [200, 200, 20]];
    let color = |x: usize, y: usize| colors[usize::from(x >= 16) + 2 * usize::from(y >= 8)];
    let plain: Vec<u8> = (0..16)
        .flat_map(|y| (0..32).flat_map(move |x| color(x, y)))
        .collect();
    // Con predictor de PNG, cada fila empieza por un cero: sin predicción.
    let rows: Vec<u8> = plain
        .chunks(96)
        .flat_map(|row| std::iter::once(0).chain(row.iter().copied()))
        .collect();
    let dict =
        "/Width 32 /Height 16 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /FlateDecode";
    let predicted = format!("{dict} /DecodeParms << /Predictor 15 /Colors 3 /Columns 32 >>");
    let mut expected = Vec::new();
    for y in 0..8 {
        for x in 0..16 {
            expected.extend(color(2 * x, 2 * y));
        }
    }
    // Se cargan las muestras, o las filas con su byte de más.
    for (dict, data) in [(dict, &plain), (&predicted, &rows)] {
        for route in ["", "/Mask [1 1 1 1 1 1]", "/Decode [0 1 0 1 0 1]"] {
            let bytes = page(SHOW, &format!("{dict} {route}"), &stored(data), &[]);
            assert_eq!(pixels(bytes.clone()), expected, "{dict} {route}");
            assert_eq!(
                charged(bytes)[0],
                (SHOW.len() + data.len()) as u64,
                "{dict} {route}"
            );
        }
    }
    // Decode al revés da el color contrario.
    let shown = |dict: &str, data: &[u8]| pixels(page(SHOW, dict, &stored(data), &[]));
    let inverted: Vec<u8> = expected.iter().map(|v| 255 - v).collect();
    assert_eq!(
        shown(&format!("{dict} /Decode [1 0 1 0 1 0]"), &plain),
        inverted
    );
    // El color del primer cuadrante es el transparente, y deja ver el papel.
    let mut keyed = expected.clone();
    for y in 0..4 {
        keyed[y * 48..][..24].fill(255);
    }
    assert_eq!(
        shown(&format!("{dict} /Mask [200 200 20 20 20 20]"), &plain),
        keyed
    );
    // Con 16 bits cuenta la mitad alta de cada muestra.
    let deep: Vec<u8> = plain.iter().flat_map(|&v| [v, 0]).collect();
    let dict16 = dict.replace("/BitsPerComponent 8", "/BitsPerComponent 16");
    assert_eq!(shown(&dict16, &deep), expected);
    // Y un gris no es un color de tres componentes.
    let gray: Vec<u8> = plain.iter().step_by(3).copied().collect();
    let grays: Vec<u8> = expected.chunks(3).flat_map(|color| [color[0]; 3]).collect();
    assert_eq!(
        shown(&dict.replace("DeviceRGB", "DeviceGray"), &gray),
        grays
    );
}

/// Flujo de zlib con un solo bloque de códigos fijos (RFC 1951, 3.2.6),
/// escrito por tramos de un mismo byte: el primero va literal y los demás son
/// copias del anterior. Deja en 2 MiB una imagen de 259.
#[cfg(feature = "flate")]
struct Runs {
    data: Vec<u8>,
    /// Bits que aún no completan un byte, y cuántos son.
    pending: (u32, u32),
    /// Las dos sumas de Adler-32.
    sums: [u64; 2],
}
#[cfg(feature = "flate")]
impl Runs {
    fn new() -> Self {
        let mut runs = Self {
            data: vec![0x78, 0x01],
            pending: (0, 0),
            sums: [1, 0],
        };
        // Último bloque, con códigos fijos.
        runs.bits(0b011, 3);
        runs
    }
    /// Los campos van del bit menos significativo al más.
    fn bits(&mut self, value: u32, count: u32) {
        let (held, filled) = &mut self.pending;
        *held |= value << *filled;
        *filled += count;
        while *filled >= 8 {
            self.data.push(*held as u8);
            *held >>= 8;
            *filled -= 8;
        }
    }
    /// Un literal, una longitud o el fin del bloque. Los códigos van al revés
    /// que los demás campos.
    fn symbol(&mut self, symbol: u32) {
        let (code, count) = match symbol {
            0..=143 => (0x30 + symbol, 8),
            144..=255 => (0x190 + symbol - 144, 9),
            256..=279 => (symbol - 256, 7),
            _ => (0xC0 + symbol - 280, 8),
        };
        self.bits(code.reverse_bits() >> (32 - count), count);
    }
    fn run(&mut self, byte: u8, count: usize) {
        let [a, b] = self.sums;
        let (n, v) = (count as u64, u64::from(byte));
        self.sums = [
            (a + n * v) % 65521,
            (b + n * a + v * n * (n + 1) / 2) % 65521,
        ];
        self.symbol(u32::from(byte));
        let mut left = count - 1;
        while left > 0 {
            // Las longitudes de 3 a 10 y la de 258 no llevan bits de más.
            let length = match left {
                258.. => 258,
                10..=257 => 10,
                3..=9 => left,
                _ => {
                    self.symbol(u32::from(byte));
                    left -= 1;
                    continue;
                }
            };
            self.symbol(if length == 258 {
                285
            } else {
                254 + length as u32
            });
            // A distancia 1: el byte anterior.
            self.bits(0, 5);
            left -= length;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        self.symbol(256);
        // Lo que falte para completar el último byte.
        self.bits(0, 7);
        let [a, b] = self.sums;
        self.data.extend((((b << 16) | a) as u32).to_be_bytes());
        self.data
    }
}

#[cfg(feature = "flate")]
#[test]
// Optimizada tarda medio segundo. Sin optimizar, veinte.
#[cfg_attr(
    debug_assertions,
    ignore = "Lee cinco veces una imagen de 259 MiB. Ejecutar en release."
)]
fn image_reading_reduces_a_huge_rgb_image_directly_unless_it_needs_cells() {
    // Una imagen RGB de ocho bits con predictor de PNG, recta en la página y
    // de 256 MiB o más con los selectores de sus filas, se reduce mientras se
    // descomprime, sin pasar por las celdas. Son 9.600 × 9.435 muestras en
    // una página de 96 × 74: a cada píxel le tocan 100 columnas y 127,5 filas.
    //
    // Cuatro cuadrantes de un color y, cada 255 filas, una blanca, a caballo
    // entre dos píxeles. La reducción directa le da media a cada uno, y lo
    // que no tiene color queda en 255 × ½ ÷ 127,5 = 1. Por celdas la fila
    // blanca va entera al píxel de abajo, que tiene 128 filas, y queda en
    // 255 ÷ 128 = 2; el de arriba, con 127, se queda sin ella.
    const WIDTH: usize = 9600;
    const HEIGHT: usize = 9435;
    let colors: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
    let mut rows = Runs::new();
    for y in 0..HEIGHT {
        if y % 255 == 127 {
            // La blanca, sin predicción.
            rows.run(0, 1);
            rows.run(255, 3 * WIDTH);
        } else if y == 0 || y % 255 == 128 {
            // La primera de cada franja, con la diferencia entre un píxel y el
            // anterior: el primer color y, a media fila, lo que va al segundo.
            let [left, right] = [0, 1].map(|x| colors[x + 2 * usize::from(y > HEIGHT / 2)]);
            let step = [0, 1, 2].map(|k| right[k].wrapping_sub(left[k]));
            rows.run(1, 1);
            for pixel in [left, step] {
                for value in pixel {
                    rows.run(value, 1);
                }
                rows.run(0, 3 * (WIDTH / 2 - 1));
            }
        } else {
            // Las demás repiten la de arriba.
            rows.run(2, 1);
            rows.run(0, 3 * WIDTH);
        }
    }
    let data = rows.finish();
    let content = "96 0 0 74 0 0 cm /I Do";
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {WIDTH} /Height {HEIGHT} /ColorSpace /DeviceRGB \
         /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 3 /Columns {WIDTH} >>"
    );
    // Los píxeles de la página y lo que carga a los bytes decodificados, o el error.
    let view = |entries: &str| {
        let object = stream(&format!("{dict} {entries}"), &data);
        let bytes = drawing::page(
            [96, 74],
            "/XObject << /I 5 0 R >>",
            content.as_bytes(),
            &[object],
        );
        let mut renderer = Document::from_bytes(bytes).unwrap().renderer();
        let image = renderer.render(1, 96).map_err(|e| format!("{e:?}"))?;
        Ok::<_, String>((image.as_raw().to_vec(), renderer.stats().bytes_decoded))
    };
    // Lo que queda donde el cuadrante no tiene color, en los píxeles pares y en los impares.
    let picture = |blank: [u8; 2]| -> Vec<u8> {
        let pixel = |x: usize, y: usize| {
            colors[usize::from(x >= 48) + 2 * usize::from(y >= 37)].map(|v| v.max(blank[y % 2]))
        };
        (0..74)
            .flat_map(|y| (0..96).flat_map(move |x| pixel(x, y)))
            .collect()
    };
    let same = |entries: &str, expected: &[u8]| {
        let (found, charged) = view(entries).unwrap();
        let first = found.iter().zip(expected).position(|(a, b)| a != b);
        let place = first.map(|at| (at / 3 % 96, at / 288, found[at], expected[at]));
        assert_eq!((found.len(), place), (expected.len(), None), "{entries}");
        // Se cargan las filas con el byte de su selector.
        let lines = (3 * WIDTH + 1) * HEIGHT;
        assert_eq!(charged, (content.len() + lines) as u64, "{entries}");
    };
    let direct = picture([1, 1]);
    let by_cells = picture([0, 2]);
    same("/BitsPerComponent 8", &direct);
    // Un Decode que no cambia nada la deja en el mismo camino.
    same("/BitsPerComponent 8 /Decode [0 1 0 1 0 1]", &direct);
    // Con un color transparente, aunque no lo tenga ninguna muestra, o con un
    // Decode que sí cambia los colores, se lee por celdas.
    same("/BitsPerComponent 8 /Mask [1 1 1 1 1 1]", &by_cells);
    let inverted: Vec<u8> = by_cells.iter().map(|v| 255 - v).collect();
    same("/BitsPerComponent 8 /Decode [1 0 1 0 1 0]", &inverted);
    // Con 16 bits a estos datos les falta la mitad, y tampoco se reduce.
    assert_eq!(
        view("/BitsPerComponent 16").unwrap_err(),
        "Pdf(\"datos de imagen incompletos\")"
    );
}

#[cfg(feature = "jpeg")]
#[test]
fn image_reading_reads_a_large_jpeg_the_same_by_rows_or_at_once() {
    // Un JPEG de más de 4 MiB de muestras se decodifica por filas, sin tenerlas
    // nunca todas. Con parámetros de decodificación se lee de una vez. Por
    // los dos caminos da los mismos píxeles, carga lo mismo y tiene los
    // mismos topes. Son 2.304 × 1.824 muestras en cuatro cuadrantes.
    let data = include_bytes!("../data/large-gray.jpg");
    let samples = 2304 * 1824;
    let dict = "/Width 2304 /Height 1824 /BitsPerComponent 8 /ColorSpace /DeviceGray \
                /Filter /DCTDecode";
    let mut expected = Vec::new();
    for y in 0..8 {
        for x in 0..16 {
            let light = (x < 8) == (y < 4);
            expected.extend([if light { 231 } else { 26 }; 3]);
        }
    }
    for route in ["", "/DecodeParms << >>"] {
        let bytes = page(SHOW, &format!("{dict} {route}"), data, &[]);
        assert_eq!(pixels(bytes.clone()), expected, "{route}");
        assert_eq!(
            charged(bytes.clone())[0],
            SHOW.len() as u64 + samples,
            "{route}"
        );
        for (spare, result) in [(0, "16 × 8"), (1, "Limit(\"imagen decodificada\")")] {
            let options = Options {
                decoded_bytes: SHOW.len() as u64 + samples - spare,
                ..Default::default()
            };
            assert_eq!(drawn(bytes.clone(), options), result, "{route}");
        }
        for (spare, result) in [(0, "16 × 8"), (1, "Limit(\"códec de imagen\")")] {
            let options = Options {
                surface_bytes: samples as usize - spare,
                ..Default::default()
            };
            assert_eq!(drawn(bytes.clone(), options), result, "{route}");
        }
    }
}

#[test]
fn image_reading_recovers_a_broken_stream_only_for_viewing() {
    // Con un filtro, que faltan datos solo se sabe al leerlos. Con una
    // apertura estricta es un error. Para mostrar la página se pinta lo que
    // hay, las muestras que faltan valen 255 y la página lo anota.
    let dict = format!("{GRAY} /Filter /ASCIIHexDecode");
    let view = |data: &[u8]| {
        let bytes = page(SHOW, &dict, data, &[]);
        let strict = drawn(bytes.clone(), Options::default());
        let mut renderer = Document::from_bytes_for_rendering(bytes, Options::default())
            .unwrap()
            .renderer();
        let image = renderer.render(1, 16).unwrap();
        let found = [(2, 6), (12, 6), (2, 1), (12, 1)].map(|(x, y)| at(&image, x, y)[0]);
        (strict, found, renderer.stats().recovered)
    };
    assert_eq!(
        view(b"00 00>"),
        (
            "Pdf(\"datos de imagen incompletos\")".to_string(),
            [0, 0, 255, 255],
            1
        )
    );
    // Con todos sus datos no hay nada que anotar.
    assert_eq!(
        view(b"00 00 00 00>"),
        ("16 × 8".to_string(), [0, 0, 0, 0], 0)
    );
}
