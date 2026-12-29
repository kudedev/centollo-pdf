//! Organización de páginas sobre instantáneas inmutables. Al guardar se
//! reconstruye una revisión completa con los objetos alcanzables.
mod assembly;
mod forms;
mod labels;
mod navigation;
use super::super::{
    interactive::bounds,
    pages::{Page, geometry},
};
use super::*;
pub(super) use assembly::check_resource;

#[derive(Clone, Copy)]
struct Sheet {
    source: usize,
    page: usize,
    crop: Option<[f64; 4]>,
    rotation: i32,
}
impl Sheet {
    fn new(source: usize, page: usize) -> Self {
        Self {
            source,
            page,
            crop: None,
            rotation: 0,
        }
    }
    fn geometry(self, page: &Page) -> Result<(Matrix, [f64; 2])> {
        geometry(
            self.crop.unwrap_or(page.crop),
            page.rotation + self.rotation,
            page.unit,
        )
    }
}

// Cada operación se invierte sobre el mismo vector. Mover una hoja no
// requiere mantener una copia de todas las demás en cada paso.
enum Step {
    Move(usize, usize),
    Splice {
        at: usize,
        take: usize,
        other: Vec<Sheet>,
    },
}
impl Step {
    fn apply(&mut self, order: &mut Vec<Sheet>) {
        match self {
            Self::Move(from, to) => {
                let sheet = order.remove(*from);
                order.insert(*to, sheet);
                std::mem::swap(from, to);
            }
            Self::Splice { at, take, other } => {
                let len = other.len();
                *other = order
                    .splice(*at..*at + *take, std::mem::take(other))
                    .collect();
                *take = len;
            }
        }
    }
}

struct Change {
    step: Step,
    sources_before: usize,
}

/// Las posiciones empiezan en uno y siempre se refieren al orden actual.
pub struct PageEditor {
    sources: Vec<Document>,
    order: Vec<Sheet>,
    history: Vec<Change>,
    cursor: usize,
}

fn snapshot(doc: &Document) -> Result<Document> {
    revision::check_source(doc)?;
    if doc.edits.is_empty() {
        return Ok(doc.clone());
    }
    // Integrar los valores de una vista de formulario antes de copiar widgets.
    Document::from_bytes_with(doc.to_pdf_bytes(SaveMode::Full)?, doc.options().clone())
}

impl Document {
    /// Abre una sesión de organización sin rasterizar las páginas.
    pub fn organize(&self) -> Result<PageEditor> {
        Ok(PageEditor {
            sources: vec![snapshot(self)?],
            order: (1..=self.page_count()).map(|n| Sheet::new(0, n)).collect(),
            history: vec![],
            cursor: 0,
        })
    }
    /// Genera una copia independiente en el orden indicado, con posibles repeticiones.
    pub fn extract_pages(&self, pages: &[usize]) -> Result<Self> {
        let mut editor = self.organize()?;
        editor.select_pages(pages)?;
        editor.preview()
    }
}

impl PageEditor {
    pub fn page_count(&self) -> usize {
        self.order.len()
    }
    fn index(&self, n: usize) -> Result<usize> {
        if n == 0 || n > self.page_count() {
            Err(Error::Page(n))
        } else {
            Ok(n - 1)
        }
    }
    fn insertion(&self, n: usize, count: usize) -> Result<usize> {
        if n == 0 || n > self.order.len() + 1 {
            return Err(Error::Page(n));
        }
        self.check_count(self.order.len().saturating_add(count))?;
        Ok(n - 1)
    }
    fn check_count(&self, count: usize) -> Result<()> {
        if count == 0 || count > self.sources[0].options().pages.min(crate::MAX_PAGES) {
            return Err(Error::Limit("número de páginas de salida"));
        }
        Ok(())
    }
    // Las fuentes de las acciones deshechas se conservan solo mientras
    // se pueda rehacer su inserción. Una edición nueva descarta esa rama.
    fn active_sources(&self) -> usize {
        self.history
            .get(self.cursor)
            .map_or(self.sources.len(), |c| c.sources_before)
    }
    fn push(&mut self, mut step: Step) -> Result<()> {
        if self.cursor >= 4096 {
            return Err(Error::Limit("operaciones de organización"));
        }
        let sources_before = self.active_sources();
        self.sources.truncate(sources_before);
        self.history.truncate(self.cursor);
        step.apply(&mut self.order);
        self.history.push(Change {
            step,
            sources_before,
        });
        self.cursor += 1;
        Ok(())
    }
    fn splice(&mut self, at: usize, take: usize, other: Vec<Sheet>) -> Result<()> {
        self.push(Step::Splice { at, take, other })
    }
    pub fn undo(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        self.history[self.cursor].step.apply(&mut self.order);
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(change) = self.history.get_mut(self.cursor) else {
            return false;
        };
        change.step.apply(&mut self.order);
        self.cursor += 1;
        true
    }
    /// Dimensiones visibles tras los giros y recortes pendientes.
    pub fn page_size(&self, n: usize) -> Result<[f64; 2]> {
        let s = self.order[self.index(n)?];
        Ok(s.geometry(&self.sources[s.source].page(s.page)?)?.1)
    }
    pub fn move_page(&mut self, from: usize, to: usize) -> Result<()> {
        let (a, b) = (self.index(from)?, self.index(to)?);
        if a == b {
            return Ok(());
        }
        self.push(Step::Move(a, b))
    }
    pub fn remove_page(&mut self, n: usize) -> Result<()> {
        let at = self.index(n)?;
        self.check_count(self.order.len() - 1)?;
        self.splice(at, 1, vec![])
    }
    /// Duplica una hoja justo después de la posición indicada.
    pub fn duplicate_page(&mut self, n: usize) -> Result<()> {
        let index = self.index(n)?;
        self.insertion(n + 1, 1)?;
        self.splice(n, 0, vec![self.order[index]])
    }
    pub fn insert_blank(&mut self, at: usize, width: f64, height: f64) -> Result<()> {
        self.insert_document(at, &Document::blank(width, height)?)
    }
    pub fn append_document(&mut self, doc: &Document) -> Result<()> {
        self.insert_document(self.order.len() + 1, doc)
    }
    /// Inserta antes de la posición indicada. Se admite cantidad de páginas + 1.
    pub fn insert_document(&mut self, at: usize, doc: &Document) -> Result<()> {
        let index = self.insertion(at, doc.page_count())?;
        self.insert(index, doc, 1..=doc.page_count())
    }
    pub fn insert_pages(&mut self, at: usize, doc: &Document, pages: &[usize]) -> Result<()> {
        let index = self.insertion(at, pages.len())?;
        if pages.is_empty() {
            return Err(Error::Pdf("selección vacía"));
        }
        self.insert(index, doc, pages.iter().copied())
    }
    fn insert(
        &mut self,
        index: usize,
        doc: &Document,
        pages: impl Iterator<Item = usize>,
    ) -> Result<()> {
        let source = self.active_sources();
        if source >= 4096 {
            return Err(Error::Limit("documentos de entrada"));
        }
        let mut added = vec![];
        for n in pages {
            if n == 0 || n > doc.page_count() {
                return Err(Error::Page(n));
            }
            added.push(Sheet::new(source, n));
        }
        let doc = snapshot(doc)?;
        self.splice(index, 0, added)?;
        self.sources.push(doc);
        Ok(())
    }
    /// Selecciona páginas en el orden solicitado, incluidas las repeticiones.
    pub fn select_pages(&mut self, pages: &[usize]) -> Result<()> {
        self.check_count(pages.len())?;
        let mut selected = Vec::with_capacity(pages.len());
        for &n in pages {
            selected.push(self.order[self.index(n)?]);
        }
        self.splice(0, self.order.len(), selected)
    }
    /// Exige una permutación completa sin omisiones ni repeticiones.
    pub fn reorder_pages(&mut self, pages: &[usize]) -> Result<()> {
        if pages.len() != self.order.len() {
            return Err(Error::Pdf("permutación incompleta"));
        }
        let mut seen = vec![false; pages.len()];
        for &n in pages {
            if std::mem::replace(&mut seen[self.index(n)?], true) {
                return Err(Error::Pdf("página repetida"));
            }
        }
        self.select_pages(pages)
    }
    pub fn rotate_page(&mut self, n: usize, degrees: i32) -> Result<()> {
        let i = self.index(n)?;
        if degrees % 90 != 0 {
            return Err(Error::Size);
        }
        let mut s = self.order[i];
        s.rotation = (s.rotation + degrees.rem_euclid(360)) % 360;
        self.splice(i, 1, vec![s])
    }
    /// Caja [izquierda, arriba, ancho, alto] en puntos de la vista actual.
    pub fn crop_page(&mut self, n: usize, [x, y, w, h]: [f64; 4]) -> Result<()> {
        let i = self.index(n)?;
        let mut s = self.order[i];
        let page = self.sources[s.source].page(s.page)?;
        let (matrix, [width, height]) = s.geometry(&page)?;
        if !(x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= width && y + h <= height) {
            return Err(Error::Size);
        }
        s.crop = Some(bounds(
            matrix.inverse().ok_or(Error::Size)?,
            [x, y, x + w, y + h],
        ));
        s.geometry(&page)?;
        self.splice(i, 1, vec![s])
    }
    /// Recupera el recorte original sin deshacer otras operaciones.
    pub fn reset_crop(&mut self, n: usize) -> Result<()> {
        let i = self.index(n)?;
        let mut s = self.order[i];
        s.crop = None;
        self.splice(i, 1, vec![s])
    }
    /// Guarda una copia completa con compresión sin pérdida.
    #[cfg(feature = "flate")]
    pub fn save_optimized(&self, path: impl AsRef<Path>) -> Result<()> {
        publish(
            path,
            SaveMode::Optimized,
            || false,
            |stop| self.prepare(stop),
        )
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.prepare(&|| false)?.bytes(SaveMode::Full)
    }
    pub fn preview(&self) -> Result<Document> {
        Document::from_bytes_with(self.to_bytes()?, self.sources[0].options().clone())
    }
    pub fn save_copy(&self, path: impl AsRef<Path>) -> Result<()> {
        self.save_copy_with_cancel(path, || false)
    }
    pub fn save_copy_with_cancel(
        &self,
        path: impl AsRef<Path>,
        cancel: impl Fn() -> bool,
    ) -> Result<()> {
        publish(path, SaveMode::Full, cancel, |stop| self.prepare(stop))
    }
}
