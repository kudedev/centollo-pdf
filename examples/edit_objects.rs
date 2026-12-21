//! Ejecutar con un archivo y una página para obtener los índices originales.
//! Las operaciones de una invocación se aplican a esos mismos índices.
use centollo_pdf::{
    Document,
    write::{Image, SaveMode},
};
use std::{env, error::Error, fs::File, io::Read};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "edit_objects PDF PÁGINA [DESTINO incremental|full OPERACIONES…]";

struct Args(std::env::ArgsOs);
impl Args {
    fn next<T: std::str::FromStr>(&mut self) -> Result<T> {
        self.0
            .next()
            .and_then(|v| v.to_str()?.parse().ok())
            .ok_or_else(|| USAGE.into())
    }
    fn pair(&mut self) -> Result<[f64; 2]> {
        Ok([self.next()?, self.next()?])
    }
    fn image(&mut self) -> Result<Image> {
        let width: usize = self.next()?;
        let height: usize = self.next()?;
        let len = width
            .checked_mul(height)
            .and_then(|v| v.checked_mul(4))
            .filter(|&v| v <= 256 << 20)
            .ok_or("Imagen demasiado grande")?;
        let file = File::open(self.0.next().ok_or(USAGE)?)?;
        let mut pixels = Vec::new();
        file.take(len as u64 + 1).read_to_end(&mut pixels)?;
        Ok(Image::rgba(width, height, pixels)?)
    }
}
fn main() -> Result<()> {
    let mut args = Args(env::args_os());
    args.0.next();
    let doc = Document::open(args.0.next().ok_or(USAGE)?)?;
    let n: usize = args.next()?;
    let objects = doc.page_objects(n)?;
    let Some(path) = args.0.next() else {
        for (i, obj) in objects.iter().enumerate() {
            println!("{i} {:?} {:?}", obj.bounds(), obj.kind());
        }
        for (i, note) in doc.annotations(n)?.iter().enumerate() {
            println!("A{i} {:?} {} {:?}", note.bounds, note.kind, note.contents);
        }
        return Ok(());
    };
    let mode = match args.next::<String>()?.as_str() {
        "incremental" => SaveMode::Incremental,
        "full" => SaveMode::Full,
        _ => return Err(USAGE.into()),
    };
    let mut editor = doc.edit()?;
    while let Some(flag) = args.0.next() {
        let i: usize = args.next()?;
        let obj = || objects.get(i).ok_or("Índice de objeto desconocido");
        match flag.to_str() {
            Some("--transform") => {
                editor.transform_image(obj()?, args.pair()?, args.pair()?, args.next()?)?
            }
            Some("--rgba") => editor.replace_image(obj()?, args.image()?)?,
            Some("--shared-rgba") => editor.replace_image_everywhere(obj()?, args.image()?)?,
            Some("--text") => editor.replace_text(obj()?, &args.next::<String>()?)?,
            Some("--remove") => editor.remove_object(obj()?)?,
            Some("--note") => editor.set_note(n, i, &args.next::<String>()?)?,
            Some("--move-annotation") => editor.move_annotation(n, i, args.pair()?)?,
            Some("--remove-annotation") => editor.remove_annotation(n, i)?,
            _ => return Err(USAGE.into()),
        }
    }
    editor.save_copy(path, mode)?;
    Ok(())
}
