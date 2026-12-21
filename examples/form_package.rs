//! Ejemplo de diseño, rellenado y gestión de archivos del catálogo.
use centollo_pdf::{
    Document, Error,
    native::Choice,
    write::{Control, FieldOptions, Image, SaveMode, Style},
};
use std::{env, fs, io::Write, path::Path};

const USAGE: &str = "form_package demo PDF | fill PDF DESTINO | list PDF | extract PDF CLAVE DESTINO | attach PDF DESTINO ARCHIVO | replace PDF DESTINO CLAVE ARCHIVO | remove PDF DESTINO CLAVE";

fn demo(out: &Path) -> Result<(), Error> {
    let mut e = Document::blank(440., 495.)?.edit()?;
    let navy = [20, 39, 65];
    let grey = [66, 88, 112];
    let orange = [237, 93, 33];
    let line = [212, 224, 233];
    for (rect, color) in [
        ([0., 0., 440., 87.], navy),
        ([0., 87., 440., 4.], orange),
        ([28., 226., 384., 1.], line),
        ([28., 345., 384., 1.], line),
        ([28., 427., 384., 1.], line),
    ] {
        e.image(1, rect, Image::rgb(1, 1, color.to_vec())?, 0.)?;
    }
    for (x, y, size, color, text) in [
        (
            28.,
            19.,
            10.,
            [255, 181, 113],
            "CENTOLLO     /     INSCRIPCIÓN",
        ),
        (28., 40., 23., [255; 3], "Taller de documentos PDF"),
        (28., 116., 11., grey, "Nombre y apellidos"),
        (28., 170., 11., grey, "Idioma"),
        (28., 249., 11., grey, "Temas del taller"),
        (28., 273., 9., grey, "Elige un tema"),
        (28., 370., 11., grey, "Modalidad"),
        (199., 370., 11., navy, "Presencial"),
        (326., 370., 11., navy, "En línea"),
        (
            58.,
            399.,
            11.,
            navy,
            "Quiero recibir el material del taller por correo",
        ),
        (28., 448., 11., navy, "Programa del taller"),
        (
            28.,
            466.,
            9.,
            grey,
            "El programa está disponible en el archivo adjunto guía.txt.",
        ),
    ] {
        e.text(
            1,
            [x, y, 420. - x, size * 1.35],
            text,
            size,
            Style {
                color,
                ..Default::default()
            },
        )?;
    }
    let mut info = FieldOptions::new("Nombre");
    info.required = true;
    info.tooltip = Some("Nombre y apellidos".into());
    e.add_field(
        1,
        info,
        Control::Text {
            rect: [170., 109., 242., 26.],
            value: String::new(),
            max_length: Some(48),
        },
    )?;
    for (key, rect, items, dropdown) in [
        (
            "Idioma",
            [170., 163., 242., 26.],
            vec![("es", "Español"), ("en", "Inglés")],
            true,
        ),
        (
            "Tema",
            [170., 242., 242., 84.],
            vec![
                ("pages", "Organización de páginas"),
                ("forms", "Formularios"),
                ("files", "Archivos adjuntos"),
            ],
            false,
        ),
    ] {
        let choices = items
            .into_iter()
            .map(|(value, label)| Choice {
                value: value.into(),
                label: label.into(),
            })
            .collect();
        e.add_field(
            1,
            FieldOptions::new(key),
            Control::Choice {
                rect,
                choices,
                selected: 0,
                dropdown,
            },
        )?;
    }
    e.add_field(
        1,
        FieldOptions::new("Modalidad"),
        Control::Radio {
            buttons: vec![
                ([170., 366., 18., 18.], "sala".into()),
                ([298., 366., 18., 18.], "web".into()),
            ],
            selected: Some(0),
        },
    )?;
    e.add_field(
        1,
        FieldOptions::new("Material"),
        Control::Checkbox {
            rect: [28., 395., 18., 18.],
            checked: false,
        },
    )?;
    e.add_attachment("guía.txt","Taller de documentos PDF\n\n1. Organización de páginas\n2. Formularios\n3. Archivos adjuntos\n".as_bytes().to_vec(),Some("text/plain"),Some("Programa del taller"))?;
    e.save_copy(out, SaveMode::Full)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let command = args.next().ok_or(USAGE)?;
    let paths: Vec<_> = args.map(std::path::PathBuf::from).collect();
    let text = |i: usize| paths[i].to_str().ok_or(USAGE);
    match (command.to_str(), paths.as_slice()) {
        (Some("demo"), [out]) => demo(out)?,
        (Some("list"), [input]) => {
            for file in Document::open(input)?.attachments()? {
                println!("{file:?}");
            }
        }
        (Some("extract"), [input, _, out]) => {
            let data = Document::open(input)?.attachment_bytes(text(1)?)?;
            fs::File::create_new(out)?.write_all(&data)?;
        }
        (Some("fill"), [input, out]) => {
            let doc = Document::open(input)?;
            let mut e = doc.edit()?;
            for field in doc.form_fields(1)? {
                let i = field.annotation;
                match field.name.as_str() {
                    "Nombre" => e.set_text(1, i, "María Pérez")?,
                    "Idioma" => e.set_choice(1, i, "en")?,
                    "Tema" => e.set_choice(1, i, "forms")?,
                    "Modalidad" | "Material" => e.set_button(1, i, true)?,
                    _ => {}
                }
            }
            e.save_copy(out, SaveMode::Incremental)?;
        }
        (Some("attach"), [input, out, file]) => {
            let mut e = Document::open(input)?.edit()?;
            let key = file.file_name().and_then(|n| n.to_str()).ok_or(USAGE)?;
            e.add_attachment(key, fs::read(file)?, None, None)?;
            e.save_copy(out, SaveMode::Full)?;
        }
        (Some("replace"), [input, out, _, file]) => {
            let mut e = Document::open(input)?.edit()?;
            e.replace_attachment(text(2)?, fs::read(file)?)?;
            e.save_copy(out, SaveMode::Full)?;
        }
        (Some("remove"), [input, out, _]) => {
            let mut e = Document::open(input)?.edit()?;
            e.remove_attachment(text(2)?)?;
            e.save_copy(out, SaveMode::Full)?;
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
