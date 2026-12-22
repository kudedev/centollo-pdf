//! Solo para los documentos sintéticos generados por checks/revisions.py.
use centollo_pdf::{
    Document, Error,
    write::{RichRun, Style},
};
use std::{env, fs};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [source, target] = args.as_slice() else {
        return Err("entrada y salida".into());
    };
    let reader = Document::open_with_password(source, "reader-demo")?;
    assert!(matches!(
        reader.page_selections(1),
        Err(Error::CopyRestricted)
    ));
    let mut edit = reader.edit_protected()?;
    assert!(matches!(
        edit.note(1, [2., 2., 20., 20.], "Nota", Style::default()),
        Err(Error::CopyRestricted)
    ));
    assert!(matches!(
        edit.draw_text(1, [20., 35.], "Texto", 10., [0; 3]),
        Err(Error::CopyRestricted)
    ));
    edit.set_rich_text(
        1,
        0,
        &[
            RichRun {
                text: "Uno <&>\n".into(),
                bold: true,
                color: [255, 0, 0],
                ..Default::default()
            },
            RichRun {
                text: "Dos".into(),
                italic: true,
                color: [0, 0, 255],
                ..Default::default()
            },
        ],
    )?;
    let revision = edit.to_bytes("reader-demo")?;
    let owner = Document::from_bytes_with_password(revision.clone(), "owner-demo")?;
    let mut edit = owner.edit_protected()?;
    let (_, graphics) = owner.page_selections(1)?;
    edit.transform_graphic(&graphics[0], [12., 0.], [1., 1.], 0.)?;
    edit.note(1, [160., 60., 177., 77.], "Nota privada", Style::default())?;
    edit.draw_text(1, [20., 110.], "Cambio", 12., [0; 3])?;
    let result = edit.to_bytes("owner-demo")?;
    assert!(result.starts_with(&revision));
    fs::write(target, result)?;
    Ok(())
}
