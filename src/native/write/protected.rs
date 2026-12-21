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
        self.0.index.encryption_reference()?;
        let field_count = revision::check_structure(self, false)?;
        if !self.3.is_empty() && !access.fill_forms {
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
            revision.document.0.options.clone(),
        )?;
        if reopened.access() != Some(self.access) {
            return Err(Error::CopyRestricted);
        }
        revision.validate(&reopened, &|| false)?;
        drop(reopened);
        Arc::try_unwrap(owned).map_err(|_| Error::Render)
    }
}
