//! Lectura de documentos PDF y rasterización en CPU.
//!
//! Los números de página empiezan en 1. Un renderizador conserva su caché
//! durante toda la sesión y nunca la comparte entre documentos.
//!
//! ```no_run
//! use centollo_pdf::Document;
//! let document = Document::open("ejemplo.pdf")?;
//! let mut renderer = document.renderer();
//! let image = renderer.render(1, 1000)?;
//! println!("{} × {} px", image.width(), image.height());
//! # Ok::<(), centollo_pdf::Error>(())
//! ```
#![forbid(unsafe_code)]

mod render;

use hayro::hayro_interpret::parallel;
use hayro::hayro_syntax::{
    Catalog, LoadPdfError, Pdf,
    page::{Page, PageIndex},
};
use std::{fs::File, io::Read, path::Path};

pub use image::RgbImage;
pub use render::{MAX_SIDE, Renderer};

const MAX_PAGES: usize = 1_000_000;
const INDEX_FROM: usize = 4096;
const MAX_FILE: u64 = 2816 * 1024 * 1024;

/// Fallo de apertura o de renderizado.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// El sistema no pudo leer el archivo.
    #[error("Error de lectura: {0}")]
    Io(#[from] std::io::Error),
    /// El PDF está dañado, excede el presupuesto de páginas o requiere contraseña.
    #[error("No se pudo abrir el PDF: {0}")]
    Pdf(#[from] LoadPdfError),
    /// El archivo excede la capacidad admitida.
    #[error("El documento supera los 2816 MiB o la capacidad de esta plataforma")]
    TooLarge,
    /// El árbol de páginas no contiene la hoja solicitada.
    #[error("Página inexistente: {0}")]
    Page(usize),
    /// Las dimensiones del PDF o de la imagen son inválidas.
    #[error("Dimensiones, escala o región fuera de los límites")]
    Size,
    /// No se pudo descomprimir o componer la imagen.
    #[error("Se produjo un error al dibujar la página")]
    Render,
}

// El índice conserva referencias al catálogo. self_cell mantiene fijo al
// propietario y garantiza que se destruye después del índice.
self_cell::self_cell! {
    struct Indexed {
        owner: Catalog,
        #[not_covariant]
        dependent: PageIndex,
    }
}

enum Pages {
    Full(Pdf),
    Sparse(Indexed),
}

/// Documento en memoria, con recorrido diferido de los árboles de páginas grandes.
pub struct Document {
    pages: Pages,
}

impl Document {
    /// Lee una instantánea completa del archivo. El descriptor se cierra al terminar.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        if size > MAX_FILE || size > isize::MAX as u64 {
            return Err(Error::TooLarge);
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size as usize)
            .map_err(|_| Error::TooLarge)?;
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        Self::from_bytes(bytes)
    }

    /// Abre un PDF ya cargado en memoria y toma posesión de sus bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.len() as u64 > MAX_FILE {
            return Err(Error::TooLarge);
        }
        parallel::prepare(24);
        let catalog = Catalog::open(bytes, "")?;
        let pages = match Indexed::try_new_or_recover(catalog, |c| {
            c.index(INDEX_FROM, MAX_PAGES)
                .map_err(Some)?
                .ok_or(None::<LoadPdfError>)
        }) {
            Ok(index) => Pages::Sparse(index),
            Err((_, Some(error))) => return Err(error.into()),
            Err((catalog, None)) => Pages::Full(catalog.finish(MAX_PAGES, &mut |_| {})?),
        };
        Ok(Self { pages })
    }

    /// Número de páginas. En documentos con índice diferido se comprueba
    /// el recuento declarado a medida que se resuelven las hojas.
    pub fn page_count(&self) -> usize {
        match &self.pages {
            Pages::Full(pdf) => pdf.pages().len(),
            Pages::Sparse(index) => index.with_dependent(|_, p| p.declared_count()),
        }
    }

    fn page(&self, number: usize) -> Result<&Page<'_>, Error> {
        let i = number.checked_sub(1).ok_or(Error::Page(number))?;
        match &self.pages {
            Pages::Full(pdf) => pdf.pages().get(i),
            Pages::Sparse(index) => index.with_dependent(|_, p| p.get(i)),
        }
        .ok_or(Error::Page(number))
    }

    /// Ancho y alto en puntos PDF, con el recorte y la rotación aplicados.
    pub fn page_size(&self, number: usize) -> Result<[f32; 2], Error> {
        let (w, h) = self.page(number)?.render_dimensions();
        if ![w, h]
            .into_iter()
            .all(|n| n.is_finite() && n > 0. && n <= 1e8)
        {
            return Err(Error::Size);
        }
        Ok([w, h])
    }

    /// Crea un renderizador vinculado a este documento.
    pub fn renderer(&self) -> Renderer<'_> {
        Renderer::new(self)
    }
}
