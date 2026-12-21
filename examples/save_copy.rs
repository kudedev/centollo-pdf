//! Copia un documento o crea una página en blanco con «-» como origen.
//! Los índices de formulario son los de las anotaciones de la primera página.
use centollo_pdf::{
    Document,
    write::{Editor, Image, SaveMode, Style},
};
use std::{env, error::Error};

fn demo(editor: &mut Editor) -> Result<(), Box<dyn Error>> {
    let image = Image::rgba(
        2,
        2,
        vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255],
    )?;
    editor.image(1, [10., 30., 40., 40.], image, 0.)?;
    let style = Style {
        author: "Centollo".into(),
        ..Style::default()
    };
    editor.highlight(1, [10., 8., 80., 12.], style.clone())?;
    editor.note(1, [70., 40., 18., 18.], "Revisión (1) 文", style.clone())?;
    editor.ink(1, &[[10., 90.], [55., 90.], [65., 80.]], 4., style)?;
    editor.text(
        1,
        [10., 110., 90., 22.],
        "Copia (PDF)",
        11.,
        Style {
            color: [0, 0, 0],
            ..Style::default()
        },
    )?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let usage = "save_copy ORIGEN DESTINO incremental|full [--demo] [--check N] [--text N TEXTO] [--choice N VALOR]";
    let input = args.next().ok_or(usage)?;
    let output = args.next().ok_or(usage)?;
    let mode = match args.next().as_deref().and_then(|v| v.to_str()) {
        Some("incremental") => SaveMode::Incremental,
        Some("full") => SaveMode::Full,
        _ => return Err(usage.into()),
    };
    let source = if input == "-" {
        Document::blank(220., 160.)?
    } else {
        Document::open(input)?
    };
    let mut edit = source.edit()?;
    while let Some(flag) = args.next() {
        let mut next = || args.next().and_then(|a| a.into_string().ok()).ok_or(usage);
        match flag.to_str() {
            Some("--demo") => demo(&mut edit)?,
            Some("--check") => edit.set_button(1, next()?.parse()?, true)?,
            Some("--text") => edit.set_text(1, next()?.parse()?, &next()?)?,
            Some("--choice") => edit.set_choice(1, next()?.parse()?, &next()?)?,
            _ => return Err(usage.into()),
        }
    }
    edit.save_copy(output, mode)?;
    Ok(())
}
