//! La lectura de un control de formulario, parte por parte: lo que recibe de
//! sus padres, sus opciones, el estado de un botón y los valores que guarda
//! (ISO 32000-2, 12.7.4 a 12.7.5).
use super::*;
use centollo_pdf::native::Options;

/// Un control de texto, o de la clase que digan sus claves.
fn widget(keys: &str) -> Vec<u8> {
    format!("<< /Subtype /Widget /Rect [0 0 60 15] {keys} >>").into_bytes()
}
fn first(doc: &Document) -> centollo_pdf::native::FormField {
    doc.form_fields(1).unwrap().remove(0)
}

#[test]
fn a_name_is_read_from_the_root_and_an_attribute_from_the_nearest_ancestor() {
    let doc = form(
        vec![
            widget("/Parent 5 0 R /T (hoja) /MaxLen 3"),
            b"<< /T (medio) /Parent 6 0 R /FT /Tx /Ff 2 /MaxLen 7 >>".to_vec(),
            b"<< /T (raiz) /FT /Btn /Ff 1 /V (arriba) >>".to_vec(),
        ],
        1,
    );
    let field = first(&doc);
    assert_eq!(field.name, "raiz.medio.hoja");
    assert_eq!(field.kind, FieldKind::Text);
    assert_eq!(field.max_length, Some(3));
    assert!(field.required && !field.read_only);
    assert_eq!(field.values, ["arriba"]);
}

/// Un control con una cadena de padres de ese largo.
fn chain(parents: usize) -> Document {
    let mut fields = vec![widget("/Parent 5 0 R")];
    for n in 1..=parents {
        let up = if n < parents {
            format!("/Parent {} 0 R", 5 + n)
        } else {
            String::new()
        };
        fields.push(format!("<< /T (p) {up} >>").into_bytes());
    }
    form(fields, 1)
}

#[test]
fn a_control_has_up_to_32_ancestors_and_none_twice() {
    assert_eq!(first(&chain(32)).name, ["p"; 32].join("."));
    assert!(matches!(
        chain(33).form_fields(1),
        Err(Error::Limit("jerarquía del formulario"))
    ));
    let looped = form(
        vec![
            widget("/Parent 5 0 R"),
            b"<< /T (a) /Parent 6 0 R >>".to_vec(),
            b"<< /T (b) /Parent 5 0 R >>".to_vec(),
        ],
        1,
    );
    assert!(matches!(
        looped.form_fields(1),
        Err(Error::Pdf("ciclo de campos"))
    ));
}

#[cfg(feature = "fonts")]
#[test]
fn a_control_without_a_name_shares_the_value_of_its_parent_and_no_other() {
    let doc = form(
        vec![
            widget("/Parent 9 0 R"),
            widget("/Parent 9 0 R"),
            widget("/Parent 10 0 R"),
            widget("/Parent 11 0 R /T (a) /FT /Tx"),
            widget("/Parent 11 0 R /T (b) /FT /Tx"),
            b"<< /T (comun) /FT /Tx /Parent 12 0 R >>".to_vec(),
            b"<< /T (otro) /FT /Tx /Parent 12 0 R >>".to_vec(),
            b"<< /T (grupo) /Parent 12 0 R >>".to_vec(),
            b"<< /T (raiz) >>".to_vec(),
        ],
        5,
    );
    let values = |doc: &Document| {
        let fields = doc.form_fields(1).unwrap();
        fields.iter().map(|f| f.values.concat()).collect::<Vec<_>>()
    };
    let view = doc.with_text_field(1, 0, "uno").unwrap();
    assert_eq!(values(&view), ["uno", "uno", "", "", ""]);
    let view = view.with_text_field(1, 3, "dos").unwrap();
    assert_eq!(values(&view), ["uno", "uno", "", "dos", ""]);
    assert_eq!(values(&doc), [""; 5]);
}

#[test]
fn a_value_kept_in_a_stream_is_decoded_up_to_16_mib() {
    let kept = |length: usize| {
        let fields = vec![
            widget("/T (largo) /FT /Tx /V 5 0 R"),
            stream("", &b"a".repeat(length)),
        ];
        let refs = "4 0 R";
        let mut objects = vec![
            format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{refs}] >> >>")
                .into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
            format!("<< /Type /Page /Parent 2 0 R /Annots [{refs}] >>").into_bytes(),
        ];
        objects.extend(fields);
        // Con sitio de sobra para las superficies, el tope es el del valor.
        let options = Options {
            surface_bytes: 64 << 20,
            ..Default::default()
        };
        Document::from_bytes_with(pdf(&objects), options)
            .unwrap()
            .form_fields(1)
    };
    assert_eq!(kept(17).unwrap()[0].values, ["a".repeat(17)]);
    // Un valor de 16 MiB se lee, y lo que no cabe es la lista de campos.
    assert!(matches!(
        kept(16 << 20),
        Err(Error::Limit("valores del formulario"))
    ));
    let over = kept((16 << 20) + 1);
    assert!(matches!(over, Err(Error::Limit(what)) if what != "valores del formulario"));
}

#[test]
fn options_are_read_only_in_lists_and_drop_downs_and_up_to_16384() {
    let options = |kind: &str, opt: &str| {
        form(vec![widget(&format!("/T (c) {kind} /Opt [{opt}]"))], 1).form_fields(1)
    };
    let pairs = |kind: &str, opt: &str| {
        let field = options(kind, opt).unwrap().remove(0);
        let pairs = field.choices.into_iter().map(|c| (c.value, c.label));
        pairs.collect::<Vec<_>>()
    };
    let both = |value: &str, label: &str| (value.to_string(), label.to_string());
    for kind in ["/FT /Ch", "/FT /Ch /Ff 131072"] {
        assert_eq!(
            pairs(kind, "[(v) (Etiqueta)] (solo)"),
            [both("v", "Etiqueta"), both("solo", "solo")]
        );
    }
    // Las de un botón son sus valores de exportación, no una lista que elegir.
    for kind in ["/FT /Tx", "/FT /Btn", "/FT /Btn /Ff 32768", "/FT /Sig", ""] {
        assert_eq!(pairs(kind, "[(v) (Etiqueta)] (solo)"), []);
    }
    // Una opción es un texto o un par: ni uno ni tres.
    for wrong in ["[(a) (b) (c)]", "[(a)]", "[]"] {
        assert!(
            matches!(options("/FT /Ch", wrong), Err(Error::Pdf("cadena"))),
            "{wrong}"
        );
    }
    assert_eq!(pairs("/FT /Ch", &"(a)".repeat(16384)).len(), 16384);
    assert!(matches!(
        options("/FT /Ch", &"(a)".repeat(16385)),
        Err(Error::Limit("opciones del formulario"))
    ));
}

#[test]
fn stored_values_are_read_up_to_16384_and_never_those_of_a_password() {
    let values = |keys: &str| form(vec![widget(keys)], 1).form_fields(1);
    let read = |keys: &str| values(keys).unwrap().remove(0).values;
    assert_eq!(read("/FT /Tx /V (uno)"), ["uno"]);
    assert_eq!(read("/FT /Ch /V [(a) (b)]"), ["a", "b"]);
    assert_eq!(read("/FT /Tx /V null"), [""; 0]);
    assert_eq!(read("/FT /Tx"), [""; 0]);
    assert_eq!(
        read(&format!("/FT /Ch /V [{}]", "(a)".repeat(16384))).len(),
        16384
    );
    assert!(matches!(
        values(&format!("/FT /Ch /V [{}]", "(a)".repeat(16385))),
        Err(Error::Limit("valores del formulario"))
    ));
    // El bit de contraseña solo cuenta en un campo de texto.
    let secret = first(&form(vec![widget("/FT /Tx /Ff 8192 /V (clave)")], 1));
    assert!(secret.password && secret.values.is_empty());
    let list = first(&form(vec![widget("/FT /Ch /Ff 8192 /V (clave)")], 1));
    assert!(!list.password);
    assert_eq!(list.values, ["clave"]);
    // Su valor ni se lee: uno que no es un texto no estorba.
    assert_eq!(read("/FT /Tx /Ff 8192 /V 7"), [""; 0]);
    assert!(matches!(values("/FT /Tx /V 7"), Err(Error::Pdf("cadena"))));
}

#[test]
fn flags_count_only_in_the_kind_of_field_they_belong_to() {
    let field = |keys: &str| first(&form(vec![widget(keys)], 1));
    // Bits 13 (varias líneas), 22 (selección múltiple) y 26 (texto enriquecido).
    let all = (1 << 12) | (1 << 21) | (1 << 25);
    let text = field(&format!("/FT /Tx /Ff {all}"));
    assert!(text.multiline && text.rich_text && !text.multi_select);
    let list = field(&format!("/FT /Ch /Ff {all}"));
    assert!(!list.multiline && !list.rich_text && list.multi_select);
    let drop_down = field(&format!("/FT /Ch /Ff {}", all | (1 << 17)));
    assert!(!drop_down.multiline && !drop_down.rich_text && !drop_down.multi_select);
    // Solo lectura es el bit 1 y obligatorio, el 2.
    let flags = |ff: usize| {
        let field = field(&format!("/FT /Tx /Ff {ff}"));
        (field.read_only, field.required)
    };
    assert_eq!(
        [flags(0), flags(1), flags(2), flags(4)],
        [(false, false), (true, false), (false, true), (false, false)]
    );
    // Un texto con estado de apariencia no queda marcado.
    let named = field("/FT /Tx /AS /Yes");
    assert!(!named.checked);
}

#[test]
fn a_control_is_hidden_by_its_flags_or_by_its_layer() {
    let shown = |keys: &str| {
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> /OCProperties << /OCGs [5 0 R 6 0 R] /D << /OFF [6 0 R] >> >> >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
            widget(&format!("/T (c) /FT /Tx {keys}")),
        ];
        for name in ["vista", "apagada"] {
            objects.push(format!("<< /Type /OCG /Name ({name}) >>").into_bytes());
        }
        first(&Document::from_bytes(pdf(&objects)).unwrap()).visible
    };
    assert!(shown(""));
    assert!(shown("/OC 5 0 R"));
    assert!(!shown("/OC 6 0 R"));
    // Hidden (2) y NoView (32) lo ocultan. Invisible (1) no cuenta en un control.
    assert!(!shown("/F 2") && !shown("/F 32") && shown("/F 1") && shown("/F 4"));
}

/// Dos apariencias, verde la encendida y roja la apagada, en los objetos que
/// siguen a los controles.
fn looks() -> [Vec<u8>; 2] {
    [ap("0 1 0"), ap("1 0 0")]
}
const GREEN: [u8; 3] = [0, 255, 0];
const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255; 3];

#[test]
fn a_button_takes_its_state_from_its_appearance_state_and_then_from_the_value() {
    let button = |keys: &str| {
        let [on, off] = looks();
        let control = format!(
            "<< /Subtype /Widget /Rect [0 0 20 20] /T (b) /FT /Btn /AP << /N << /Si 5 0 R /Off 6 0 R >> >> {keys} >>"
        );
        let doc = form(vec![control.into_bytes(), on, off], 1);
        let image = doc.renderer().render(1, 160).unwrap();
        (first(&doc).checked, image[(10, 50)].0)
    };
    // El estado de apariencia gana al valor del campo.
    assert_eq!(button("/AS /Si"), (true, GREEN));
    assert_eq!(button("/AS /Si /V /Off"), (true, GREEN));
    assert_eq!(button("/AS /Off /V /Si"), (false, RED));
    // Sin él, decide el valor: marcado si es el nombre de encendido.
    assert_eq!(button("/V /Si"), (true, GREEN));
    assert_eq!(button("/V /Otro"), (false, RED));
    assert_eq!(button("/V /Off"), (false, RED));
    // Sin ninguno de los dos, queda apagado y se pinta así.
    assert_eq!(button(""), (false, RED));
}

#[test]
fn a_button_without_appearances_is_on_by_the_name_of_its_value() {
    let button = |keys: &str| {
        let control = format!("<< /Subtype /Widget /Rect [0 0 20 20] /T (b) /FT /Btn {keys} >>");
        let doc = form(vec![control.into_bytes()], 1);
        let field = first(&doc);
        (field.checked, field.values)
    };
    // Sin apariencias, el nombre de encendido es el del valor, salvo Off.
    assert_eq!(button("/V /Elegido"), (true, vec!["Elegido".to_string()]));
    assert_eq!(button("/V /Off"), (false, vec!["Off".to_string()]));
    assert_eq!(button(""), (false, vec![]));
    // Apagado y sin apariencias, se enciende con Yes.
    let control = b"<< /Subtype /Widget /Rect [0 0 20 20] /T (b) /FT /Btn /V /Off >>";
    let doc = form(vec![control.to_vec()], 1);
    let marked = first(&doc.with_button(1, 0, true).unwrap());
    assert_eq!(
        (marked.checked, marked.values),
        (true, vec!["Yes".to_string()])
    );
    // Con apariencias, el de encendido es el de ellas y otro valor no marca.
    let [on, off] = looks();
    let control = b"<< /Subtype /Widget /Rect [0 0 20 20] /T (b) /FT /Btn /V /Elegido /AP << /N << /Si 5 0 R /Off 6 0 R >> >> >>";
    let doc = form(vec![control.to_vec(), on, off], 1);
    assert!(!first(&doc).checked);
    let marked = doc.with_button(1, 0, true).unwrap();
    assert_eq!(first(&marked).values, ["Si"]);
    assert!(first(&marked).checked);
}

/// Tres controles del mismo campo: dos con el mismo nombre de encendido y
/// otro con uno distinto.
fn trio(flags: usize) -> Document {
    let [on, off] = looks();
    let control = |x: usize, name: &str| {
        format!(
            "<< /Subtype /Widget /Rect [{x} 0 {} 20] /Parent 7 0 R /AP << /N << /{name} 8 0 R /Off 9 0 R >> >> >>",
            x + 20
        )
        .into_bytes()
    };
    form(
        vec![
            control(0, "Uno"),
            control(25, "Uno"),
            control(50, "Dos"),
            format!("<< /FT /Btn /Ff {flags} /T (plan) /Kids [4 0 R 5 0 R 6 0 R] >>").into_bytes(),
            on,
            off,
        ],
        3,
    )
}
fn marks(doc: &Document) -> [bool; 3] {
    let fields = doc.form_fields(1).unwrap();
    [fields[0].checked, fields[1].checked, fields[2].checked]
}

#[test]
fn buttons_with_the_same_name_are_marked_together_except_plain_radio_buttons() {
    // Casillas: las dos del mismo nombre van juntas.
    let boxes = trio(0).with_button(1, 0, true).unwrap();
    assert_eq!(marks(&boxes), [true, true, false]);
    assert_eq!(boxes.form_fields(1).unwrap()[2].values, ["Uno"]);
    // Botones de opción: solo el pulsado, salvo que vayan al unísono (bit 26).
    let radio = 1 << 15;
    let alone = trio(radio).with_button(1, 1, true).unwrap();
    assert_eq!(marks(&alone), [false, true, false]);
    let unison = trio(radio | (1 << 25)).with_button(1, 1, true).unwrap();
    assert_eq!(marks(&unison), [true, true, false]);
    // Y el pulsado, solo si su nombre es el elegido: al desmarcar no queda ninguno.
    let none = boxes.with_button(1, 0, false).unwrap();
    assert_eq!(marks(&none), [false; 3]);
    let image = alone.renderer().render(1, 160).unwrap();
    assert_eq!(
        [
            image[(10, 50)].0,
            image[(35, 50)].0,
            image[(60, 50)].0,
            image[(90, 50)].0
        ],
        [RED, GREEN, RED, WHITE]
    );
}

#[cfg(all(feature = "passwords", feature = "write"))]
#[test]
fn a_reader_sees_values_and_choices_only_with_leave_to_copy_and_fills_in_only_with_leave() {
    let doc = form(
        vec![
            b"<< /Subtype /Widget /Rect [0 0 60 15] /T (lista) /FT /Ch /V (b) /Opt [(a) (b)] >>"
                .to_vec(),
            b"<< /Subtype /Widget /Rect [0 20 60 35] /T (texto) /FT /Tx /V (hola) >>".to_vec(),
        ],
        2,
    );
    let (owner, reader) = ("owner-example", "reader-example");
    // Lo que se lee de los dos campos con esa contraseña: los valores,
    // cuántas opciones y si están cerrados.
    let read = |copy: bool, password: &str| {
        let bytes = doc.protected_copy(owner, reader, true, copy).unwrap();
        let opened = Document::from_bytes_with_password(bytes, password).unwrap();
        let fields = opened.form_fields(1).unwrap();
        fields
            .into_iter()
            .map(|f| (f.values.join(" "), f.choices.len(), f.read_only))
            .collect::<Vec<_>>()
    };
    // El lector de una copia protegida no puede rellenar. Sin permiso de
    // copia tampoco ve lo que hay escrito ni lo que se puede elegir.
    assert_eq!(
        read(false, reader),
        [(String::new(), 0, true), (String::new(), 0, true)]
    );
    assert_eq!(
        read(true, reader),
        [("b".to_string(), 2, true), ("hola".to_string(), 0, true)]
    );
    // El dueño lo ve todo y puede rellenar.
    assert_eq!(
        read(false, owner),
        [("b".to_string(), 2, false), ("hola".to_string(), 0, false)]
    );
}

#[cfg(feature = "fonts")]
#[test]
fn a_password_control_hides_what_was_written_in_another_control_of_its_field() {
    let doc = form(
        vec![
            b"<< /Subtype /Widget /Rect [0 0 60 15] /Parent 6 0 R >>".to_vec(),
            b"<< /Subtype /Widget /Rect [0 20 60 35] /Parent 6 0 R /Ff 8192 >>".to_vec(),
            b"<< /T (campo) /FT /Tx /Kids [4 0 R 5 0 R] >>".to_vec(),
        ],
        2,
    );
    // Los dos controles comparten el valor, pero el segundo es una contraseña.
    let changed = doc.with_text_field(1, 0, "secreto").unwrap();
    let fields = changed.form_fields(1).unwrap();
    assert_eq!(fields[0].values, ["secreto"]);
    assert!(fields[1].password && fields[1].values.is_empty());
}
