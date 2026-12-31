//! El guardado de los campos cambiados, parte por parte: qué controles se
//! rehacen, qué se escribe en el campo y en cada control, y la apariencia de
//! cada clase de cambio (ISO 32000-2, 12.5.5 y 12.7.4 a 12.7.5). Lee la copia
//! guardada objeto a objeto, con el índice, y la vuelve a abrir.
use super::*;
use centollo_pdf::RgbImage;
use centollo_pdf::write::{Editor, SaveMode};
use centollo_syntax::{Dict, Id, Index, Keys, Value};

fn decode(_: &Dict, bytes: &[u8], _: usize) -> centollo_syntax::Result<Vec<u8>> {
    Ok(bytes.into())
}
/// Una copia guardada añadiendo una revisión.
struct Saved {
    bytes: Vec<u8>,
    index: Index,
}
impl Saved {
    fn of(editor: &Editor) -> Self {
        let bytes = editor.to_bytes(SaveMode::Incremental).unwrap();
        let index = Index::open(&bytes, decode, 1 << 20).unwrap();
        Self { bytes, index }
    }
    /// El diccionario del objeto `n`.
    fn dict(&self, n: u32) -> Dict {
        let object = self.index.get(&self.bytes, Id(n, 0)).unwrap();
        object.value.dict().unwrap().clone()
    }
    fn entry(&self, n: u32, key: &str) -> Option<Value> {
        self.dict(n).opt(key).cloned()
    }
    /// Las apariencias del control `n`.
    fn looks(&self, n: u32) -> Dict {
        let looks = self.entry(n, "AP").unwrap();
        self.index
            .resolve(&self.bytes, looks)
            .unwrap()
            .dict()
            .unwrap()
            .clone()
    }
    /// La caja de la apariencia normal del control `n`, que es un flujo nuevo.
    #[cfg(feature = "fonts")]
    fn frame(&self, n: u32, before: u32) -> [f64; 4] {
        let Some(Value::Ref(id)) = self.looks(n).opt("N").cloned() else {
            panic!("la apariencia normal no es un objeto")
        };
        assert!(id.0 > before, "la apariencia normal es la de antes");
        self.dict(id.0).req("BBox").unwrap().numbers().unwrap()
    }
    fn reopened(&self) -> Document {
        Document::from_bytes(self.bytes.clone()).unwrap()
    }
}
#[cfg(feature = "fonts")]
fn text(value: &str) -> Value {
    Value::Bytes(value.as_bytes().to_vec())
}
#[cfg(feature = "fonts")]
fn list(positions: &[usize]) -> Value {
    Value::Array(positions.iter().map(|&n| Value::Num(n as f64)).collect())
}
/// Un control de 60 × 15 en la fila dada, con esas claves.
#[cfg(feature = "fonts")]
fn control(row: u32, keys: &str) -> Vec<u8> {
    let y = 20 * row;
    format!("<< /Subtype /Widget /Rect [0 {y} 60 {}] {keys} >>", y + 15).into_bytes()
}
#[cfg(feature = "fonts")]
const RED: [u8; 3] = [255, 0, 0];
#[cfg(feature = "fonts")]
const WHITE: [u8; 3] = [255; 3];

#[cfg(feature = "fonts")]
#[test]
fn a_new_value_goes_to_the_field_and_to_each_control_that_keeps_its_own() {
    let doc = form(
        vec![
            control(
                0,
                "/Parent 6 0 R /V (viejo) /AP << /N 7 0 R /D 8 0 R /R 8 0 R >>",
            ),
            control(1, "/Parent 6 0 R /AP << /N 7 0 R >>"),
            b"<< /T (campo) /FT /Tx /V (viejo) /Kids [4 0 R 5 0 R] >>".to_vec(),
            ap("1 0 0"),
            ap("0 1 0"),
        ],
        2,
    );
    let mut editor = doc.edit().unwrap();
    editor.set_text(1, 1, "nuevo").unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(saved.entry(6, "V"), Some(text("nuevo")));
    assert_eq!(saved.entry(4, "V"), Some(text("nuevo")));
    assert_eq!(saved.entry(5, "V"), None);
    // Los dos controles del campo estrenan apariencia normal, y el primero
    // conserva las de pulsación y de paso del puntero.
    assert_eq!(saved.frame(4, 8), [0., 0., 60., 15.]);
    assert_eq!(saved.frame(5, 8), [0., 0., 60., 15.]);
    let looks = saved.looks(4);
    assert_eq!(looks.opt("D"), Some(&Value::Ref(Id(8, 0))));
    assert_eq!(looks.opt("R"), Some(&Value::Ref(Id(8, 0))));
    let copy = saved.reopened();
    let fields = copy.form_fields(1).unwrap();
    assert_eq!([&fields[0].values, &fields[1].values], [&["nuevo"]; 2]);
    let before = doc.renderer().render(1, 160).unwrap();
    let after = copy.renderer().render(1, 160).unwrap();
    for y in [52, 32] {
        assert_eq!(before[(58, y)].0, RED, "{y}");
        assert_eq!(after[(58, y)].0, WHITE, "{y}");
    }
}

/// Lo que da guardar tras escribir «x» en el primer control de un campo de
/// texto cuyo segundo hijo es el objeto dado.
#[cfg(feature = "fonts")]
fn with_sibling(sibling: &str) -> Result<(), String> {
    let doc = form(
        vec![
            control(0, "/Parent 6 0 R"),
            sibling.as_bytes().to_vec(),
            b"<< /T (campo) /FT /Tx /Kids [4 0 R 5 0 R] >>".to_vec(),
        ],
        1,
    );
    let mut editor = doc.edit().unwrap();
    editor.set_text(1, 0, "x").unwrap();
    let saved = editor.to_bytes(SaveMode::Incremental);
    saved.map(|_| ()).map_err(|e| format!("{e:?}"))
}

#[cfg(feature = "fonts")]
#[test]
fn every_child_of_the_field_has_to_be_a_control_of_its_own_that_can_be_written() {
    let shared = Err("Unsupported(\"campo compartido incompatible\")".to_string());
    let empty = Err("Pdf(\"rectángulo del control\")".to_string());
    for (sibling, expected) in [
        (
            "<< /Subtype /Widget /Rect [0 20 60 35] /Parent 6 0 R >>",
            Ok(()),
        ),
        (
            "<< /Subtype /Link /Rect [0 20 60 35] /Parent 6 0 R >>",
            Err("Unsupported(\"hijo de campo sin control\")".to_string()),
        ),
        // Con nombre propio es otro campo, y de solo lectura no se escribe.
        (
            "<< /Subtype /Widget /Rect [0 20 60 35] /Parent 6 0 R /T (otro) >>",
            shared.clone(),
        ),
        (
            "<< /Subtype /Widget /Rect [0 20 60 35] /Parent 6 0 R /Ff 1 >>",
            shared,
        ),
        // Sin ancho o sin alto no hay dónde dibujar.
        (
            "<< /Subtype /Widget /Rect [10 20 10 35] /Parent 6 0 R >>",
            empty.clone(),
        ),
        (
            "<< /Subtype /Widget /Rect [0 20 60 20] /Parent 6 0 R >>",
            empty,
        ),
    ] {
        assert_eq!(with_sibling(sibling), expected, "{sibling}");
    }
}

#[cfg(feature = "fonts")]
#[test]
fn a_field_has_up_to_65536_controls() {
    let saved = |kids: usize| {
        let field = format!("<< /T (campo) /FT /Tx /Kids [{}] >>", "4 0 R ".repeat(kids));
        let doc = form(vec![control(0, "/Parent 5 0 R"), field.into_bytes()], 1);
        let mut editor = doc.edit().unwrap();
        editor.set_text(1, 0, "x").unwrap();
        let saved = editor.to_bytes(SaveMode::Incremental);
        saved.map(|_| ()).map_err(|e| format!("{e:?}"))
    };
    assert_eq!(saved(65536), Ok(()));
    assert_eq!(
        saved(65537),
        Err("Limit(\"controles de campo\")".to_string())
    );
}

/// Un botón de 40 × 40 con esas claves, y lo que queda de él al marcarlo y
/// guardar: la copia y cómo se ve.
fn pressed(keys: &str, more: Vec<Vec<u8>>) -> (Saved, RgbImage) {
    let button = format!("<< /Subtype /Widget /Rect [0 0 40 40] /T (b) /FT /Btn {keys} >>");
    let mut fields = vec![button.into_bytes()];
    fields.extend(more);
    let doc = form(fields, 1);
    let mut editor = doc.edit().unwrap();
    editor.set_button(1, 0, true).unwrap();
    let saved = Saved::of(&editor);
    let image = saved.reopened().renderer().render(1, 160).unwrap();
    (saved, image)
}
fn states(saved: &Saved) -> Vec<(String, Value)> {
    let normal = saved.looks(4).req("N").unwrap().dict().unwrap().clone();
    let named = normal
        .into_iter()
        .map(|(name, value)| (String::from_utf8(name).unwrap(), value));
    named.collect()
}
fn dark(image: &RgbImage, x: u32, y: u32) -> bool {
    image[(x, y)].0[0] < 128
}

#[test]
fn a_button_gets_the_states_it_lacks_and_keeps_the_ones_it_has() {
    // Sin apariencias: se dibujan las dos, y el control queda en la elegida.
    let (saved, image) = pressed("", vec![]);
    let names = states(&saved);
    assert_eq!(
        names
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["Off", "Yes"]
    );
    assert!(
        names
            .iter()
            .all(|(_, look)| matches!(look, Value::Ref(id) if id.0 > 4))
    );
    assert_eq!(saved.entry(4, "AS"), Some(Value::Name(b"Yes".to_vec())));
    assert_eq!(saved.entry(4, "V"), Some(Value::Name(b"Yes".to_vec())));
    // Una casilla: el marco llega a la esquina, y la marca, al centro.
    assert!(dark(&image, 2, 40) && dark(&image, 2, 57) && dark(&image, 16, 49));
    // Un botón de opción es un círculo con un punto, sin esquinas.
    let (_, image) = pressed("/Ff 32768", vec![]);
    assert!(dark(&image, 2, 40) && !dark(&image, 2, 57) && dark(&image, 20, 40));
    assert!(!dark(&image, 16, 49) || dark(&image, 24, 36));
    // Con las dos, se quedan como estaban.
    let own = "/AP << /N << /Si 5 0 R /Off 6 0 R >> >> /AS /Off";
    let (saved, image) = pressed(own, vec![ap("0 1 0"), ap("1 0 0")]);
    assert_eq!(
        states(&saved),
        [
            ("Off".to_string(), Value::Ref(Id(6, 0))),
            ("Si".to_string(), Value::Ref(Id(5, 0)))
        ]
    );
    assert_eq!(saved.entry(4, "AS"), Some(Value::Name(b"Si".to_vec())));
    assert_eq!(image[(20, 40)].0, [0, 255, 0]);
    // Con una sola, se añade la que falta.
    let (saved, _) = pressed("/AP << /N << /Si 5 0 R >> >>", vec![ap("0 1 0")]);
    let names = states(&saved);
    assert_eq!(names[1], ("Si".to_string(), Value::Ref(Id(5, 0))));
    assert!(matches!(&names[0], (name, Value::Ref(id)) if name == "Off" && id.0 > 5));
    // Un flujo único no trae estados: se hacen los dos, y nada más.
    let (saved, _) = pressed("/AP << /N 5 0 R >>", vec![ap("0 1 0")]);
    let names = states(&saved);
    assert_eq!(
        names
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["Off", "Yes"]
    );
    assert!(
        names
            .iter()
            .all(|(_, look)| matches!(look, Value::Ref(id) if id.0 > 5))
    );
}

#[test]
fn an_unmarked_button_is_drawn_without_its_mark() {
    let doc = form(
        vec![b"<< /Subtype /Widget /Rect [0 0 40 40] /T (b) /FT /Btn /V /Yes >>".to_vec()],
        1,
    );
    let mut editor = doc.edit().unwrap();
    editor.set_button(1, 0, false).unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(saved.entry(4, "AS"), Some(Value::Name(b"Off".to_vec())));
    assert_eq!(saved.entry(4, "V"), Some(Value::Name(b"Off".to_vec())));
    let image = saved.reopened().renderer().render(1, 160).unwrap();
    assert!(dark(&image, 2, 40) && !dark(&image, 16, 49));
}

/// Una lista de selección múltiple con tres opciones y dos controles, y otro
/// objeto como tercer hijo si se da.
#[cfg(feature = "fonts")]
fn chooser(first: &str, third: Option<&str>) -> Document {
    let mut fields = vec![
        format!("<< /Subtype /Widget /Rect [0 0 60 30] /Parent 7 0 R {first} >>").into_bytes(),
        b"<< /Subtype /Widget /Rect [80 0 140 30] /Parent 7 0 R /I [1] >>".to_vec(),
    ];
    fields.push(third.unwrap_or("null").as_bytes().to_vec());
    let kids = if third.is_some() {
        "4 0 R 5 0 R 6 0 R"
    } else {
        "4 0 R 5 0 R"
    };
    fields.push(
        format!("<< /T (lista) /FT /Ch /Ff 2097152 /Opt [(a) (b) (c)] /Kids [{kids}] >>")
            .into_bytes(),
    );
    form(fields, 2)
}

#[cfg(feature = "fonts")]
#[test]
fn several_choices_leave_their_positions_and_a_list_that_shows_them() {
    let doc = chooser("", None);
    let mut editor = doc.edit().unwrap();
    editor.set_choices(1, 0, &["c", "a"]).unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(
        saved.entry(7, "V"),
        Some(Value::Array(vec![text("a"), text("c")]))
    );
    assert_eq!(saved.entry(7, "I"), Some(list(&[0, 2])));
    // Solo el control que guardaba las suyas las actualiza.
    assert_eq!(saved.entry(4, "I"), None);
    assert_eq!(saved.entry(5, "I"), Some(list(&[0, 2])));
    assert_eq!(saved.frame(4, 7), [0., 0., 60., 30.]);
    assert_eq!(saved.frame(5, 7), [0., 0., 60., 30.]);
    // Tres filas de 10: la primera y la última, resaltadas.
    let image = saved.reopened().renderer().render(1, 160).unwrap();
    let rows = [35, 45, 55].map(|y| image[(55, y)].0);
    assert_eq!(rows[1], WHITE);
    assert!(
        rows[0] == rows[2] && rows[0] != WHITE && rows[0][2] == 255,
        "{rows:?}"
    );
    // Girado un cuarto de vuelta, la lista se compone con el ancho y el alto
    // cambiados.
    let doc = chooser("/MK << /R 90 >>", None);
    let mut editor = doc.edit().unwrap();
    editor.set_choices(1, 0, &["b"]).unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(saved.frame(4, 7), [0., 0., 30., 60.]);
    assert_eq!(saved.frame(5, 7), [0., 0., 60., 30.]);
}

#[cfg(feature = "fonts")]
#[test]
fn several_choices_are_refused_by_a_control_that_cannot_show_them() {
    let saved = |third: &str| {
        let doc = chooser("", Some(third));
        let mut editor = doc.edit().unwrap();
        editor.set_choices(1, 0, &["c", "a"]).unwrap();
        let saved = editor.to_bytes(SaveMode::Incremental);
        saved.map(|_| ()).map_err(|e| format!("{e:?}"))
    };
    let own =
        |keys: &str| format!("<< /Subtype /Widget /Rect [0 40 60 55] /Parent 7 0 R {keys} >>");
    let refused = Err("Unsupported(\"opciones incompatibles\")".to_string());
    assert_eq!(saved(&own("")), Ok(()));
    // Un desplegable, una lista de una sola opción y otra con otras opciones.
    assert_eq!(saved(&own("/Ff 2228224")), refused);
    assert_eq!(saved(&own("/Ff 0")), refused);
    assert_eq!(saved(&own("/Opt [(a) (b) (x)]")), refused);
    assert_eq!(saved(&own("/Opt [(a)]")), refused);
}

#[cfg(feature = "fonts")]
#[test]
fn rich_text_leaves_its_markup_and_an_appearance_of_its_own() {
    use centollo_pdf::write::RichRun;
    let runs = [RichRun {
        text: "Hola".into(),
        bold: true,
        ..Default::default()
    }];
    let field = |first: &str| {
        form(
            vec![
                format!("<< /Subtype /Widget /Rect [0 0 60 30] /Parent 6 0 R {first} >>")
                    .into_bytes(),
                b"<< /Subtype /Widget /Rect [80 0 140 30] /Parent 6 0 R /RV (antes) >>".to_vec(),
                b"<< /T (texto) /FT /Tx /Ff 33554432 /Kids [4 0 R 5 0 R] >>".to_vec(),
            ],
            2,
        )
    };
    let doc = field("");
    let mut editor = doc.edit().unwrap();
    editor.set_rich_text(1, 0, &runs).unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(saved.entry(6, "V"), Some(text("Hola")));
    let Some(Value::Bytes(markup)) = saved.entry(6, "RV") else {
        panic!("el campo no lleva RV")
    };
    let markup = String::from_utf8(markup).unwrap();
    assert!(
        markup.contains("Hola") && markup.contains("<body"),
        "{markup}"
    );
    // Solo el control que guardaba el suyo lo actualiza.
    assert_eq!(saved.entry(4, "RV"), None);
    assert_eq!(saved.entry(5, "RV"), Some(text(&markup)));
    assert_eq!(saved.frame(4, 6), [0., 0., 60., 30.]);
    assert_eq!(saved.frame(5, 6), [0., 0., 60., 30.]);
    let doc = field("/MK << /R 270 >>");
    let mut editor = doc.edit().unwrap();
    editor.set_rich_text(1, 0, &runs).unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(saved.frame(4, 6), [0., 0., 30., 60.]);
    assert_eq!(saved.frame(5, 6), [0., 0., 60., 30.]);
}

#[cfg(feature = "fonts")]
#[test]
fn a_text_is_refused_by_a_control_that_hides_it_or_has_a_single_line() {
    // El primer control admite varias líneas; el segundo trae sus marcas.
    let saved = |second: &str, value: &str| {
        let doc = form(
            vec![
                control(0, "/Parent 6 0 R /Ff 4096"),
                control(1, &format!("/Parent 6 0 R {second}")),
                b"<< /T (campo) /FT /Tx /Kids [4 0 R 5 0 R] >>".to_vec(),
            ],
            2,
        );
        let mut editor = doc.edit().unwrap();
        editor.set_text(1, 0, value).unwrap();
        let saved = editor.to_bytes(SaveMode::Incremental);
        saved.map(|_| ()).map_err(|e| format!("{e:?}"))
    };
    let refused = Err("Unsupported(\"apariencia de campo\")".to_string());
    assert_eq!(saved("/Ff 4096", "una\ndos"), Ok(()));
    assert_eq!(saved("", "una"), Ok(()));
    assert_eq!(saved("", "una\ndos"), refused);
    assert_eq!(saved("/Ff 8192", "una"), refused);
    assert_eq!(saved("/Ff 12288", "una\ndos"), refused);
}

/// Lo que queda al elegir «b» en un selector con esas marcas y guardar.
#[cfg(feature = "fonts")]
fn chosen(flags: usize, more: &str) -> (Saved, RgbImage) {
    let field = format!(
        "<< /Subtype /Widget /Rect [0 0 60 30] /T (color) /FT /Ch /Ff {flags} /V (a) /Opt [[(a) (Azul)] [(b) (Verde)]] {more} >>"
    );
    let doc = form(vec![field.into_bytes()], 1);
    let mut editor = doc.edit().unwrap();
    editor.set_choice(1, 0, "b").unwrap();
    let saved = Saved::of(&editor);
    let image = saved.reopened().renderer().render(1, 160).unwrap();
    (saved, image)
}

#[cfg(feature = "fonts")]
#[test]
fn a_choice_leaves_its_position_and_shows_its_label() {
    // Un desplegable muestra la etiqueta de la opción, como un texto.
    let (saved, image) = chosen(1 << 17, "");
    assert_eq!(saved.entry(4, "V"), Some(text("b")));
    assert_eq!(saved.entry(4, "I"), Some(list(&[1])));
    assert_eq!(saved.frame(4, 4), [0., 0., 60., 30.]);
    let written = |value: &str| {
        let field = b"<< /Subtype /Widget /Rect [0 0 60 30] /T (color) /FT /Tx >>".to_vec();
        let mut editor = form(vec![field], 1).edit().unwrap();
        editor.set_text(1, 0, value).unwrap();
        let saved = Saved::of(&editor);
        saved.reopened().renderer().render(1, 160).unwrap()
    };
    assert!(image == written("Verde"));
    assert!(image != written("b"));
    // Una lista muestra todas, con la elegida resaltada.
    let (saved, list_image) = chosen(0, "");
    assert_eq!(saved.entry(4, "I"), Some(list(&[1])));
    assert!(list_image != image);
    let rows = [37, 52].map(|y| list_image[(55, y)].0);
    assert!(
        rows[0] == WHITE && rows[1] != WHITE && rows[1][2] == 255,
        "{rows:?}"
    );
    assert_eq!([image[(55, 37)].0, image[(55, 52)].0], [WHITE; 2]);
    // Girado un cuarto de vuelta, se compone con el ancho y el alto
    // cambiados; con media vuelta, no.
    let (saved, _) = chosen(1 << 17, "/MK << /R 90 >>");
    assert_eq!(saved.frame(4, 4), [0., 0., 30., 60.]);
    let (saved, _) = chosen(1 << 17, "/MK << /R 180 >>");
    assert_eq!(saved.frame(4, 4), [0., 0., 60., 30.]);
}

/// Documento con dos casillas, la segunda con apariencias o sin ellas, y lo
/// que el catálogo da como formulario.
fn pending(acroform: &str, second: &str) -> Document {
    let objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm {acroform} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
        b"<< /Subtype /Widget /Rect [0 0 40 40] /T (a) /FT /Btn >>".to_vec(),
        format!("<< /Subtype /Widget /Rect [50 0 90 40] /T (b) /FT /Btn {second} >>").into_bytes(),
        ap("0 1 0"),
        b"<< /Fields [4 0 R 5 0 R] /NeedAppearances true >>".to_vec(),
    ];
    Document::from_bytes(pdf(&objects)).unwrap()
}
const DIRECT: &str = "<< /Fields [4 0 R 5 0 R] /NeedAppearances true >>";
const DRAWN: &str = "/AP << /N << /Yes 6 0 R /Off 6 0 R >> >>";

#[test]
fn need_appearances_is_turned_off_once_every_field_has_one() {
    let need = |form: Value| form.dict().unwrap().opt("NeedAppearances").cloned();
    let marked = |doc: &Document| {
        let mut editor = doc.edit().unwrap();
        editor.set_button(1, 0, true).unwrap();
        Saved::of(&editor)
    };
    // Con el formulario dentro del catálogo.
    let saved = marked(&pending(DIRECT, DRAWN));
    assert_eq!(
        need(saved.entry(1, "AcroForm").unwrap()),
        Some(Value::Bool(false))
    );
    // Si a otro campo le falta la suya, se queda pedida.
    let saved = marked(&pending(DIRECT, ""));
    assert_eq!(
        need(saved.entry(1, "AcroForm").unwrap()),
        Some(Value::Bool(true))
    );
    // Con el formulario en un objeto, se cambia el objeto y no el catálogo.
    let saved = marked(&pending("7 0 R", DRAWN));
    assert_eq!(saved.entry(1, "AcroForm"), Some(Value::Ref(Id(7, 0))));
    assert_eq!(saved.entry(7, "NeedAppearances"), Some(Value::Bool(false)));
    let saved = marked(&pending("7 0 R", ""));
    assert_eq!(saved.entry(7, "NeedAppearances"), Some(Value::Bool(true)));
    // Sin ningún campo cambiado no se toca, aunque no falte ninguna.
    let complete = "/AP << /N << /Yes 6 0 R /Off 6 0 R >> >>";
    let objects = |first: &str| {
        vec![
            format!("<< /Type /Catalog /Pages 2 0 R /AcroForm {DIRECT} >>").into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>".to_vec(),
            format!("<< /Subtype /Widget /Rect [0 0 40 40] /T (a) /FT /Btn {first} >>")
                .into_bytes(),
            format!("<< /Subtype /Widget /Rect [50 0 90 40] /T (b) /FT /Btn {complete} >>")
                .into_bytes(),
            ap("0 1 0"),
        ]
    };
    let doc = Document::from_bytes(pdf(&objects(complete))).unwrap();
    let mut editor = doc.edit().unwrap();
    editor.set_metadata("Title", "otro").unwrap();
    let saved = Saved::of(&editor);
    assert_eq!(
        need(saved.entry(1, "AcroForm").unwrap()),
        Some(Value::Bool(true))
    );
}

/// Un documento con esos objetos a partir del 4 y esas anotaciones en su
/// única página.
#[cfg(feature = "fonts")]
fn sheet(objects: &[&str], annotations: &str) -> Document {
    let mut all = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{annotations}] >> >>")
            .into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Annots [{annotations}] >>").into_bytes(),
    ];
    all.extend(objects.iter().map(|object| object.as_bytes().to_vec()));
    Document::from_bytes(pdf(&all)).unwrap()
}

#[cfg(feature = "fonts")]
#[test]
fn saving_asks_whether_to_stop_before_each_field_and_before_each_control() {
    use std::cell::Cell;
    const LINK: &str = "/Subtype /Link /Rect [0 40 60 55]";
    const TEXT: &str = "/Subtype /Widget /Rect [0 0 60 15]";
    // Cuántas veces pregunta el guardado si hay que parar antes de dar con un
    // hijo que no es un control. Si a la última se le dice que sí, se cancela.
    let asked = |doc: Document, edited: &[usize]| {
        let mut editor = doc.edit().unwrap();
        for &annotation in edited {
            editor.set_text(1, annotation, "x").unwrap();
        }
        let name = format!("centollo-campos-{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(name);
        let calls = Cell::new(0usize);
        let result = editor.save_copy_with_cancel(&path, SaveMode::Incremental, || {
            calls.set(calls.get() + 1);
            false
        });
        assert!(
            matches!(result, Err(Error::Unsupported("hijo de campo sin control"))),
            "{result:?}"
        );
        let total = calls.replace(0);
        let result = editor.save_copy_with_cancel(&path, SaveMode::Incremental, || {
            calls.set(calls.get() + 1);
            calls.get() == total
        });
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(!path.exists());
        total
    };
    // Un campo con dos hijos: el que no es un control va el primero o el
    // segundo.
    let field = |first: &str, second: &str| {
        sheet(
            &[
                "<< /T (campo) /FT /Tx /Kids [5 0 R 6 0 R] >>",
                &format!("<< {first} /Parent 4 0 R >>"),
                &format!("<< {second} /Parent 4 0 R >>"),
            ],
            "5 0 R 6 0 R",
        )
    };
    let first = asked(field(LINK, TEXT), &[1]);
    assert_eq!(asked(field(TEXT, LINK), &[0]), first + 1);
    // Dos campos: el que falla se guarda el primero o el segundo.
    let before = sheet(
        &[
            "<< /T (b) /FT /Tx /Kids [5 0 R 6 0 R] >>",
            &format!("<< {LINK} /Parent 4 0 R >>"),
            &format!("<< {TEXT} /Parent 4 0 R >>"),
            &format!("<< {TEXT} /T (a) /FT /Tx >>"),
        ],
        "5 0 R 6 0 R 7 0 R",
    );
    let after = sheet(
        &[
            &format!("<< {TEXT} /T (a) /FT /Tx >>"),
            "<< /T (b) /FT /Tx /Kids [6 0 R 7 0 R] >>",
            &format!("<< {LINK} /Parent 5 0 R >>"),
            &format!("<< {TEXT} /Parent 5 0 R >>"),
        ],
        "4 0 R 6 0 R 7 0 R",
    );
    assert_eq!(asked(after, &[0, 2]), asked(before, &[1, 2]) + 2);
}
