//! Edición incremental sobre la sesión ya autenticada. Los permisos se
//! comprueban por operación y solo se devuelve la revisión protegida.
use super::*;

pub struct ProtectedEditor {
    inner: Editor,
    access: centollo_syntax::Access,
}

impl Document {
    /// Abre una transacción de edición que conserva las contraseñas y la
    /// política de permisos. No admite documentos firmados, XFA o reparados.
    pub fn edit_protected(&self) -> Result<ProtectedEditor> {
        let access = self
            .access()
            .ok_or(Error::Unsupported("se requiere un PDF protegido"))?;
        if !(access.modify || access.annotate || access.fill_forms) {
            return Err(Error::CopyRestricted);
        }
        self.index().encryption_reference()?;
        let field_count = revision::check_structure(self, false)?;
        if !self.edits.is_empty() && !access.fill_forms {
            return Err(Error::CopyRestricted);
        }
        let inner = Editor {
            view: self.clone(),
            field_count,
            history: Vec::new(),
            cursor: 0,
        };
        Ok(ProtectedEditor { inner, access })
    }
}
impl ProtectedEditor {
    fn require(allowed: bool) -> Result<()> {
        if allowed {
            Ok(())
        } else {
            Err(Error::CopyRestricted)
        }
    }
    pub fn note(&mut self, page: usize, rect: [f64; 4], text: &str, style: Style) -> Result<()> {
        Self::require(self.access.annotate)?;
        self.inner.note(page, rect, text, style)
    }
    pub fn highlight(&mut self, page: usize, rect: [f64; 4], style: Style) -> Result<()> {
        Self::require(self.access.annotate)?;
        self.inner.highlight(page, rect, style)
    }
    pub fn ink(
        &mut self,
        page: usize,
        points: &[[f64; 2]],
        width: f64,
        style: Style,
    ) -> Result<()> {
        Self::require(self.access.annotate)?;
        self.inner.ink(page, points, width, style)
    }
    pub fn image(&mut self, page: usize, rect: [f64; 4], image: Image, degrees: f64) -> Result<()> {
        Self::require(self.access.modify)?;
        self.inner.image(page, rect, image, degrees)
    }
    #[cfg(feature = "fonts")]
    pub fn draw_text(
        &mut self,
        page: usize,
        baseline: [f64; 2],
        text: &str,
        size: f64,
        color: [u8; 3],
    ) -> Result<()> {
        Self::require(self.access.modify)?;
        self.inner.draw_text(page, baseline, text, size, color)
    }
    #[cfg(feature = "fonts")]
    pub fn set_text(&mut self, page: usize, field: usize, text: &str) -> Result<()> {
        Self::require(self.access.fill_forms)?;
        self.inner.set_text(page, field, text)
    }
    #[cfg(feature = "fonts")]
    pub fn set_choice(&mut self, page: usize, field: usize, value: &str) -> Result<()> {
        Self::require(self.access.fill_forms)?;
        self.inner.set_choice(page, field, value)
    }
    #[cfg(feature = "fonts")]
    pub fn set_rich_text(&mut self, page: usize, field: usize, runs: &[RichRun]) -> Result<()> {
        Self::require(self.access.fill_forms)?;
        self.inner.set_rich_text(page, field, runs)
    }
    pub fn set_button(&mut self, page: usize, field: usize, on: bool) -> Result<()> {
        Self::require(self.access.fill_forms)?;
        self.inner.set_button(page, field, on)
    }
    /// Las operaciones sobre objetos ya presentes exigen también permiso
    /// de extracción. El editor verifica que la selección sea de esta revisión.
    fn require_selection(&self) -> Result<()> {
        Self::require(self.access.copy && self.access.modify)
    }
    #[cfg(feature = "fonts")]
    pub fn replace_text(&mut self, obj: &PageObject, value: &str) -> Result<()> {
        self.require_selection()?;
        self.inner.replace_text(obj, value)
    }
    pub fn replace_image(&mut self, obj: &PageObject, image: Image) -> Result<()> {
        self.require_selection()?;
        self.inner.replace_image(obj, image)
    }
    pub fn transform_image(
        &mut self,
        obj: &PageObject,
        offset: [f64; 2],
        scale: [f64; 2],
        degrees: f64,
    ) -> Result<()> {
        self.require_selection()?;
        self.inner.transform_image(obj, offset, scale, degrees)
    }
    pub fn transform_graphic(
        &mut self,
        obj: &GraphicObject,
        offset: [f64; 2],
        scale: [f64; 2],
        degrees: f64,
    ) -> Result<()> {
        self.require_selection()?;
        self.inner.transform_graphic(obj, offset, scale, degrees)
    }
    /// Quita la aparición de la vista actual. Una revisión incremental
    /// conserva los datos anteriores y no sirve como censura irreversible.
    pub fn remove_object<K>(&mut self, obj: &PageObject<K>) -> Result<()> {
        self.require_selection()?;
        self.inner.remove_object(obj)
    }
    pub fn undo(&mut self) -> bool {
        self.inner.undo()
    }
    pub fn redo(&mut self) -> bool {
        self.inner.redo()
    }
    /// La contraseña se utiliza solo para reabrir y validar la copia.
    /// El documento de origen y su historial se conservan íntegros.
    pub fn to_bytes(&self, password: &str) -> Result<Vec<u8>> {
        let revision = self.inner.prepare(&|| false)?;
        let mut bytes = Vec::new();
        revision.write(&mut bytes, SaveMode::Incremental, &|| false)?;
        let owned = Arc::new(bytes);
        let reopened = Document::from_snapshot_with_password(
            SharedBytes(owned.clone()),
            password,
            revision.document.options().clone(),
        )?;
        if reopened.access() != Some(self.access) {
            return Err(Error::CopyRestricted);
        }
        revision.validate(&reopened, &|| false)?;
        drop(reopened);
        Arc::try_unwrap(owned).map_err(|_| Error::Render)
    }
}
