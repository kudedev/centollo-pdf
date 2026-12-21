//! Mide exclusivamente la resolución de páginas con el índice del documento.
use centollo_pdf::{Document, Error};
use std::time::Instant;

fn main() -> Result<(), Error> {
    let file = std::env::args_os().nth(1).expect("PDF");
    let start = Instant::now();
    let doc = Document::open(file)?;
    let count = doc.page_count();
    println!("page,width,height,elapsed_us");
    println!("open,,,{}", start.elapsed().as_micros());
    let pages = [1, 982335, 999999, count];
    let mut previous = std::collections::BTreeMap::new();
    for page in pages
        .into_iter()
        .chain(pages.into_iter().rev())
        .filter(|p| *p <= count)
    {
        let start = Instant::now();
        let size = doc.page_size(page)?;
        let elapsed = start.elapsed().as_micros();
        if let Some(first) = previous.insert(page, size) {
            assert_eq!(size, first);
        }
        println!("{page},{},{},{elapsed}", size[0], size[1]);
    }
    Ok(())
}
