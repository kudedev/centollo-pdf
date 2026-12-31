//! Lo que el dibujo de una página pide a las fuentes, y la extracción del texto,
//! que es un dibujo sin superficie. Sin la opción `fonts`, `draw` trae un módulo
//! con los mismos nombres que no hace nada: lo que se añada aquí para el
//! intérprete tiene que estar también allí.
use super::super::text::{self, FontKey};
use super::*;
use std::collections::HashMap;
pub(super) use text::{Fonts, Text};

/// El contenido puede traer texto.
pub(super) const TEXT: bool = true;
/// Nombres de fuente ya resueltos en los recursos de un flujo.
pub(super) type Names = Option<HashMap<Vec<u8>, FontKey>>;

impl Text {
    pub(super) fn spacing(&self) -> f64 {
        self.spacing
    }
}
impl Fonts {
    /// Si se extrae el texto en vez de dibujar.
    pub(super) fn extracting(&self) -> bool {
        self.extracted.is_some()
    }
    /// Recupera las fuentes de la página anterior, guardadas con los formularios.
    pub(super) fn recall(&mut self, forms: &mut forms::Forms) {
        self.previous = std::mem::take(&mut forms.fonts);
        forms.bytes -= self.previous.bytes;
    }
    /// Anota lo que han dado las fuentes y, si la página está `whole`, las guarda
    /// para la siguiente.
    pub(super) fn retire(
        &mut self,
        doc: &Document,
        stats: &mut Stats,
        forms: &mut forms::Forms,
        whole: bool,
    ) {
        stats.recovered += self.replaced;
        stats.font_hits += self.hits;
        // Los formularios tienen prioridad en su cuota. No guardar datos
        // de una página cancelada o con sustituciones por daños.
        if whole && self.replaced == 0 {
            let spare = doc.options().form_capacity().saturating_sub(forms.bytes);
            forms.fonts = self.keep_fonts(spare);
            forms.bytes += forms.fonts.bytes;
        }
    }
    /// Empieza una tabla de nombres y devuelve la de quien llamó.
    pub(super) fn enter(&mut self) -> Names {
        self.local.replace(Default::default())
    }
    pub(super) fn leave(&mut self, names: Names) {
        self.local = names;
    }
}

pub(in crate::native) fn extract(
    doc: &Document,
    page: &Page,
    reading: bool,
) -> Result<text::TextPage> {
    Ok(extract_with_images(doc, page, reading)?.0)
}
pub(in crate::native) fn extract_with_images(
    doc: &Document,
    page: &Page,
    reading: bool,
) -> Result<(text::TextPage, f64)> {
    extract_cached(doc, page, reading, None)
}
pub(in crate::native) fn extract_cached(
    doc: &Document,
    page: &Page,
    reading: bool,
    mut cache: Option<&mut text::Reuse>,
) -> Result<(text::TextPage, f64)> {
    if doc.access().is_some_and(|p| !p.copy) {
        return Err(Error::CopyRestricted);
    }
    let mut canvas = Canvas::new(1, 1, 1, 1024)?;
    let mut stats = Stats::default();
    let never: crate::native::Cancel = std::sync::Arc::new(|| false);
    let memory = Memory::default();
    let mut draw = setup(doc, page.matrix, &mut canvas, &never, &mut stats, &memory);
    if let Some(cache) = cache.as_deref_mut() {
        draw.fonts.reuse = std::mem::take(cache);
    }
    draw.fonts.extracted = Some(Default::default());
    draw.execute(&page.contents, &page.resources)?;
    let text = draw.fonts.extracted.take().ok_or(Error::Render)?;
    let ordered = if reading {
        text.ordered(&draw.fonts.vertical_positions)
    } else {
        Ok(text)
    }?;
    if let Some(cache) = cache {
        draw.fonts.retain_simple(cache);
    }
    Ok((ordered, draw.fonts.image_area))
}
