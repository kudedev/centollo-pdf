//! Las operaciones se aplican de izquierda a derecha a la numeración actual.
use centollo_pdf::Document;
use std::{env, error::Error, ffi::OsString, str::FromStr};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "organize_pages ORIGEN DESTINO [--select 2,1 | --move N M | --duplicate N | --remove N | --rotate N GRADOS | --crop N X Y ANCHO ALTO | --blank N ANCHO ALTO | --insert N PDF | --append PDF]";

struct Args(env::ArgsOs);
impl Args {
    fn path(&mut self) -> Result<OsString> {
        self.0.next().ok_or_else(|| USAGE.into())
    }
    fn num<T: FromStr>(&mut self) -> Result<T> {
        self.path()?
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| USAGE.into())
    }
}
fn main() -> Result<()> {
    let mut args = Args(env::args_os());
    args.0.next();
    let mut pages = Document::open(args.path()?)?.organize()?;
    let output = args.path()?;
    while let Some(flag) = args.0.next() {
        match flag.to_str() {
            Some("--select") => {
                let list = args.path()?;
                let order = list
                    .to_str()
                    .ok_or(USAGE)?
                    .split(',')
                    .map(str::parse)
                    .collect::<std::result::Result<Vec<usize>, _>>()?;
                pages.select_pages(&order)?;
            }
            Some("--move") => pages.move_page(args.num()?, args.num()?)?,
            Some("--duplicate") => pages.duplicate_page(args.num()?)?,
            Some("--remove") => pages.remove_page(args.num()?)?,
            Some("--rotate") => pages.rotate_page(args.num()?, args.num()?)?,
            Some("--crop") => pages.crop_page(
                args.num()?,
                [args.num()?, args.num()?, args.num()?, args.num()?],
            )?,
            Some("--blank") => pages.insert_blank(args.num()?, args.num()?, args.num()?)?,
            Some("--insert") => {
                pages.insert_document(args.num()?, &Document::open(args.path()?)?)?
            }
            Some("--append") => pages.append_document(&Document::open(args.path()?)?)?,
            _ => return Err(USAGE.into()),
        }
    }
    pages.save_copy(output)?;
    println!("{} páginas", pages.page_count());
    Ok(())
}
