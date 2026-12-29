//! Edición sobre una instantánea. El guardado crea un destino nuevo, nunca
//! modifica el archivo de entrada. Las coordenadas de página están en puntos.
mod annotations;
mod attachments;
mod design;
pub use design::{Control, FieldOptions};
pub(super) mod encode;
mod fields;
#[cfg(feature = "fonts")]
mod styled;
#[cfg(feature = "fonts")]
pub use styled::RichRun;
#[cfg(feature = "fonts")]
mod glyphs;
mod graphics;
#[cfg(feature = "fonts")]
pub use glyphs::PositionedGlyph;
mod marks;
mod metadata;
pub(super) mod objects;
mod ocr;
pub use ocr::OcrWord;
#[cfg(feature = "flate")]
mod optimize;
mod organize;
pub use objects::{GraphicKind, GraphicObject, ObjectKind, PageObject};
pub use organize::PageEditor;
#[cfg(feature = "passwords")]
mod protected;
mod revision;
#[cfg(feature = "signatures")]
mod signature;
#[cfg(feature = "passwords")]
pub use protected::ProtectedEditor;
#[cfg(feature = "signatures")]
pub use signature::{Certificate, Obstacle, PendingSignature, SignatureOptions};
#[cfg(feature = "verification")]
pub use signature::{PendingDocumentTimestamp, PendingTimestamp, verify};
mod xfa;
use super::{
    Document, Error, FieldKind, Id, Keys, Matrix, Result, Value, interactive::fields::Edit,
};
use centollo_syntax::Dict;
use marks::Mark;
pub use marks::{Image, Style};
use revision::Revision;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
pub use xfa::XfaField;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SaveMode {
    /// Copia los bytes originales y añade solo los objetos modificados.
    #[default]
    Incremental,
    /// Reescribe los objetos alcanzables y genera una sola tabla de referencias.
    Full,
    /// Reescritura completa, compresión sin pérdida y recursos compartidos.
    #[cfg(feature = "flate")]
    Optimized,
}

fn number(n: usize) -> Value {
    Value::Num(n as f64)
}
fn numbers<const N: usize>(v: [f64; N]) -> Value {
    Value::Array(v.map(Value::Num).into())
}
fn name(s: &str) -> Value {
    Value::Name(s.as_bytes().to_vec())
}
fn put(d: &mut Dict, k: &str, v: Value) {
    d.insert(k.as_bytes().to_vec(), v);
}
fn dict<const N: usize>(pairs: [(&str, Value); N]) -> Dict {
    pairs
        .into_iter()
        .map(|(k, v)| (k.as_bytes().to_vec(), v))
        .collect()
}
fn string(s: &str) -> Value {
    if s.is_ascii() {
        return Value::Bytes(s.as_bytes().to_vec());
    }
    Value::Bytes(utf16_bytes(s))
}

fn utf16_bytes(s: &str) -> Vec<u8> {
    std::iter::once(0xfeff)
        .chain(s.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect()
}

impl Document {
    /// Crea un PDF de una página, con dimensiones en puntos.
    pub fn blank(width: f64, height: f64) -> Result<Self> {
        Self::from_bytes(encode::blank(width, height)?)
    }
    /// Inicia una edición conservando las modificaciones de formulario de la vista.
    pub fn edit(&self) -> Result<Editor> {
        let field_count = revision::check_source(self)?;
        Ok(Editor {
            view: self.clone(),
            field_count,
            history: Vec::new(),
            cursor: 0,
        })
    }
    /// Guarda una copia incremental, incluidos los valores de formulario de la vista.
    pub fn save_copy(&self, path: impl AsRef<Path>) -> Result<()> {
        self.edit()?.save_copy(path, SaveMode::Incremental)
    }
    pub fn to_pdf_bytes(&self, mode: SaveMode) -> Result<Vec<u8>> {
        self.edit()?.to_bytes(mode)
    }
}

enum Change {
    Metadata(String, Option<String>),
    Design(design::Design),
    Attachment(attachments::AttachmentEdit),
    Page(usize, Mark),
    SharedImage(Id, Image),
    Form {
        key: Id,
        before: Option<Edit>,
        after: Edit,
    },
}

/// Transacción en memoria. Al descartarla se conserva intacta la instantánea inicial.
pub struct Editor {
    view: Document,
    field_count: usize,
    history: Vec<Change>,
    cursor: usize,
}
impl Editor {
    fn room(&self) -> Result<()> {
        if self.cursor >= 4096 {
            return Err(Error::Limit("operaciones de edición"));
        }
        Ok(())
    }
    fn push(&mut self, change: Change) {
        self.history.truncate(self.cursor);
        self.history.push(change);
        self.cursor += 1;
    }
    fn page_change(&mut self, n: usize, mark: Mark) -> Result<()> {
        self.room()?;
        self.view.page(n)?;
        self.push(Change::Page(n, mark));
        Ok(())
    }
    fn record_form(&mut self, n: usize, index: usize, after: Document) -> Result<()> {
        self.room()?;
        let page = self.view.page(n)?;
        let item = page.annotations.get(index).ok_or(Error::Pdf("anotación"))?;
        let v = self.view.resolve(item)?;
        let key = self
            .view
            .widget(&page, index, v.dict()?)?
            .key
            .ok_or(Error::Pdf("campo sin identificador"))?;
        self.check_active_field(key)?;
        self.push(Change::Form {
            key,
            before: self.view.edits.get(&key).cloned(),
            after: after
                .edits
                .get(&key)
                .ok_or(Error::Pdf("cambio de campo"))?
                .clone(),
        });
        self.view = after;
        Ok(())
    }
    pub fn set_button(&mut self, page: usize, annotation: usize, checked: bool) -> Result<()> {
        self.record_form(
            page,
            annotation,
            self.view.with_button(page, annotation, checked)?,
        )
    }
    #[cfg(feature = "fonts")]
    pub fn set_text(&mut self, page: usize, annotation: usize, text: &str) -> Result<()> {
        self.record_form(
            page,
            annotation,
            self.view.with_text_field(page, annotation, text)?,
        )
    }
    #[cfg(feature = "fonts")]
    pub fn set_choice(&mut self, page: usize, annotation: usize, value: &str) -> Result<()> {
        self.record_form(
            page,
            annotation,
            self.view.with_choice(page, annotation, value)?,
        )
    }
    pub fn undo(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        if let Change::Form { key, before, .. } = &self.history[self.cursor] {
            let fields = Arc::make_mut(&mut self.view.edits);
            if let Some(old) = before {
                fields.insert(*key, old.clone());
            } else {
                fields.remove(key);
            }
            self.view.shared = Default::default();
        }
        true
    }
    pub fn redo(&mut self) -> bool {
        if self.cursor == self.history.len() {
            return false;
        }
        if let Change::Form { key, after, .. } = &self.history[self.cursor] {
            Arc::make_mut(&mut self.view.edits).insert(*key, after.clone());
            self.view.shared = Default::default();
        }
        self.cursor += 1;
        true
    }
    fn prepare(&self, cancel: &dyn Fn() -> bool) -> Result<Revision<'_>> {
        let mut rev = Revision::new(&self.view)?;
        rev.metadata(&self.history[..self.cursor])?;
        rev.fields(cancel)?;
        let embedded = rev.attachments(&self.history[..self.cursor], cancel)?;
        let mut pages = BTreeMap::<usize, Vec<&Mark>>::new();
        let mut images = BTreeMap::new();
        for change in &self.history[..self.cursor] {
            if let Change::SharedImage(id, image) = change {
                images.insert(*id, image);
            }
            if let Change::Page(n, mark) = change {
                pages.entry(*n).or_default().push(mark);
            }
        }
        for (id, image) in images {
            rev.replace_picture(id, image, cancel)?;
        }
        for (page, marks) in pages {
            if cancel() {
                return Err(Error::Cancelled);
            }
            rev.page_edits(page, &marks, cancel)?;
        }
        rev.design(&self.history[..self.cursor], cancel)?;
        // UF requiere PDF 1.7. Las apariencias transparentes requieren 1.4.
        let minimum = if embedded { "1.7" } else { "1.4" };
        if !rev.objects.is_empty()
            && encode::header_version(&self.view).is_some_and(|v| v < minimum.as_bytes())
        {
            let catalog = rev.update(self.view.index().root)?;
            if catalog
                .opt("Version")
                .is_none_or(|v| matches!(v,Value::Name(n) if n.as_slice() < minimum.as_bytes()))
            {
                put(catalog, "Version", name(minimum));
            }
        }
        Ok(rev)
    }
    /// Crea una copia en memoria y valida su estructura antes de devolverla.
    pub fn to_bytes(&self, mode: SaveMode) -> Result<Vec<u8>> {
        let revision = self.prepare(&|| false)?;
        revision.bytes(mode)
    }
    /// Permite comprobar la apariencia con el mismo lector que abrirá el archivo.
    pub fn preview(&self) -> Result<Document> {
        Document::from_bytes_with(
            self.to_bytes(SaveMode::Incremental)?,
            self.view.options().clone(),
        )
    }
    pub fn save_copy(&self, path: impl AsRef<Path>, mode: SaveMode) -> Result<()> {
        self.save_copy_with_cancel(path, mode, || false)
    }
    /// Solo publica si la copia completa ocupa menos que el documento original.
    /// Si devuelve false no se guardó ningún cambio y se descarta el temporal.
    #[cfg(feature = "flate")]
    pub fn save_if_smaller(&self, path: impl AsRef<Path>) -> Result<bool> {
        publish_if(
            path,
            SaveMode::Optimized,
            || false,
            |stop| self.prepare(stop),
            Some(self.view.source_len()),
        )
    }
    /// Escribe en un temporal del mismo directorio. La devolución de true
    /// solicita cancelar antes de publicar la copia validada.
    pub fn save_copy_with_cancel(
        &self,
        path: impl AsRef<Path>,
        mode: SaveMode,
        cancel: impl Fn() -> bool,
    ) -> Result<()> {
        publish(path, mode, cancel, |stop| self.prepare(stop))
    }
}

impl Revision<'_> {
    fn for_output(self, mode: SaveMode, _cancel: &dyn Fn() -> bool) -> Result<(Self, SaveMode)> {
        #[cfg(feature = "flate")]
        if mode == SaveMode::Optimized {
            let mut revision = self;
            revision.optimize(_cancel)?;
            return Ok((revision, SaveMode::Full));
        }
        Ok((self, mode))
    }

    fn bytes(self, mode: SaveMode) -> Result<Vec<u8>> {
        let (revision, mode) = self.for_output(mode, &|| false)?;
        let mut bytes = Vec::new();
        revision.write(&mut bytes, mode, &|| false)?;
        let owned = Arc::new(bytes);
        let reopened = Document::from_snapshot(
            SharedBytes(owned.clone()),
            revision.document.options().clone(),
        )?;
        revision.validate(&reopened, &|| false)?;
        drop(reopened);
        Arc::try_unwrap(owned).map_err(|_| Error::Render)
    }
}

fn publish<'a>(
    path: impl AsRef<Path>,
    mode: SaveMode,
    cancel: impl Fn() -> bool,
    prepare: impl FnOnce(&dyn Fn() -> bool) -> Result<Revision<'a>>,
) -> Result<()> {
    publish_if(path, mode, cancel, prepare, None).map(|_| ())
}

fn publish_if<'a>(
    path: impl AsRef<Path>,
    mode: SaveMode,
    cancel: impl Fn() -> bool,
    prepare: impl FnOnce(&dyn Fn() -> bool) -> Result<Revision<'a>>,
    smaller_than: Option<u64>,
) -> Result<bool> {
    let path = path.as_ref();
    if cancel() {
        return Err(Error::Cancelled);
    }
    if std::fs::exists(path)? {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (revision, mode) = prepare(&cancel)?.for_output(mode, &cancel)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".centollo-")
        .tempfile_in(parent)?;
    revision.write(
        std::io::BufWriter::with_capacity(128 << 10, &mut temp),
        mode,
        &cancel,
    )?;
    if cancel() {
        return Err(Error::Cancelled);
    }
    if let Some(size) = smaller_than
        && temp.as_file().metadata()?.len() >= size
    {
        return Ok(false);
    }
    temp.as_file().sync_all()?;
    let tmp = temp.into_temp_path();
    if cancel() {
        return Err(Error::Cancelled);
    }
    let reopened = Document::open_with(&tmp, revision.document.options().clone())?;
    revision.validate(&reopened, &cancel)?;
    drop(reopened);
    if cancel() {
        return Err(Error::Cancelled);
    }
    tmp.persist_noclobber(path)
        .map_err(|e| Error::Io(e.error))?;
    Ok(true)
}

struct SharedBytes(Arc<Vec<u8>>);
impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

pub use encode::RasterPdf;
#[cfg(feature = "flate")]
pub use encode::Redaction;
