//! Recuperación de lectura. Las rutas de edición conservan la apertura estricta.
use super::{Bytes, Document, Error, Index, Opening, Options, Result, filters, source};
use crate::limits;
use std::{path::Path, sync::Arc};

impl Document {
    /// Abre para visualizar. Si la estructura está dañada, el archivo se recorre
    /// entero y se muestra lo que se pueda leer de él. `Stats::recovered` indica
    /// si a una página le puede faltar algo.
    /// Para editar el archivo se debe abrir con `open_with`.
    pub fn open_for_rendering(path: impl AsRef<Path>, options: Options) -> Result<Self> {
        let bytes = source::read_with(path.as_ref(), options.file_bytes, options.threads)?;
        Self::view(bytes, options)
    }

    /// Equivalente a `open_for_rendering` para datos en memoria.
    pub fn from_bytes_for_rendering(bytes: Vec<u8>, options: Options) -> Result<Self> {
        if bytes.len() as u64 > options.file_bytes.min(crate::MAX_FILE) {
            return Err(Error::TooLarge);
        }
        Self::view(Arc::new(Bytes::Owned(bytes)), options)
    }

    fn view(bytes: Arc<Bytes>, options: Options) -> Result<Self> {
        let mut doc = match Self::open_source(bytes.clone(), options.clone(), None, "", true) {
            Ok(doc) => doc,
            // Una tabla dañada también puede declarar más objetos de los que
            // caben. Al recorrer el archivo se aplica el mismo límite.
            Err(
                error @ (Error::Pdf(_)
                | Error::Limit("referencias" | "referencias indirectas" | "páginas")),
            ) => {
                let classic = Index::recover_classic(&bytes, filters::decode, options.objects);
                if let Ok(index) = classic
                    && let Ok(doc) = Self::reconstructed(bytes.clone(), index, options.clone())
                    && doc.page(1).is_ok()
                {
                    return Ok(doc);
                }
                return Self::rebuild(bytes, options, error);
            }
            Err(error) => return Err(error),
        };
        let inner = Arc::get_mut(&mut doc.inner).ok_or(Error::Render)?;
        inner
            .index
            .allow_stream_recovery(inner.bytes.len(), options.objects);
        inner.preview = true;
        #[cfg(feature = "write")]
        {
            inner.repaired = true;
        }
        // La tabla puede leerse y aun así no llevar a las páginas.
        if let Err(error @ Error::Pdf(_)) = doc.page(1)
            && let Ok(whole) = Self::rebuild(bytes, options, error)
            && whole.page(1).is_ok()
        {
            return Ok(whole);
        }
        Ok(doc)
    }

    fn rebuild(bytes: Arc<Bytes>, options: Options, error: Error) -> Result<Self> {
        match Index::rebuild(&bytes, filters::decode_view, options.objects, "") {
            Ok(index) => Self::reconstructed(bytes, index, options),
            // Contar por qué no se pudo abrir, no por qué no se pudo reparar.
            Err(centollo_syntax::Error::Invalid(_)) => Err(error),
            Err(e) => Err(e.into()),
        }
    }
    fn reconstructed(bytes: Arc<Bytes>, index: Index, options: Options) -> Result<Self> {
        let mut doc = Self::from_index(bytes, index, options, None, Opening::Reconstructed)?;
        let count = doc
            .inner
            .tree
            .lock()
            .map_err(|_| Error::Render)?
            .survey(&doc)?;
        Arc::get_mut(&mut doc.inner).ok_or(Error::Render)?.count = count;
        Ok(doc)
    }

    /// Corrige una desviación de hasta 64 bytes en el último startxref
    /// de un archivo con una única revisión y tabla clásica inequívoca.
    /// La instantánea resultante tiene el número corregido. No se toca
    /// el archivo de origen. Se rechazan las cadenas incrementales.
    pub fn from_misaligned_xref(bytes: Vec<u8>, options: Options) -> Result<Self> {
        Self::correct_xref(bytes, options, Some(64))
    }

    /// Recupera solo para lectura un archivo pequeño con una tabla única
    /// clásica o en un flujo final. No sigue cadenas incrementales ni híbridas.
    pub fn from_unique_xref(bytes: Vec<u8>, options: Options) -> Result<Self> {
        if bytes.len() > limits::REPAIR {
            return Err(Error::TooLarge);
        }
        Self::correct_xref(bytes, options, None)
    }

    fn correct_xref(mut bytes: Vec<u8>, options: Options, radius: Option<usize>) -> Result<Self> {
        if bytes.len() as u64 > options.file_bytes.min(crate::MAX_FILE) {
            return Err(Error::TooLarge);
        }
        let invalid = || Error::Pdf("referencias no reparables");
        let tail = bytes
            .trim_ascii_end()
            .strip_suffix(b"%%EOF")
            .ok_or_else(invalid)?
            .trim_ascii_end();
        let marker = tail
            .windows(9)
            .rposition(|w| w == b"startxref")
            .ok_or_else(invalid)?;
        let number = tail[marker + 9..].trim_ascii();
        if number.is_empty()
            || number.len() > 10
            || !number.iter().all(u8::is_ascii_digit)
            || tail[..marker].windows(9).any(|w| w == b"startxref")
            || tail[..marker].windows(5).any(|w| w == b"/Prev")
            || tail[..marker].windows(8).any(|w| w == b"/XRefStm")
        {
            return Err(invalid());
        }
        let offset = std::str::from_utf8(number)
            .ok()
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(invalid)?;
        let (start, end) = match radius {
            Some(n) => (
                offset.saturating_sub(n),
                offset.saturating_add(n + 5).min(marker),
            ),
            None => (0, marker),
        };
        let mut positions = tail
            .get(start..end)
            .ok_or_else(invalid)?
            .windows(5)
            .enumerate()
            .filter(|(i, w)| {
                w.starts_with(b"xref")
                    && w[4].is_ascii_whitespace()
                    && start + i > 0
                    && matches!(tail[start + i - 1], b'\r' | b'\n')
            })
            .map(|(i, _)| i + start);
        let corrected = match positions.next() {
            Some(pos)
                if positions.next().is_none()
                    && tail[pos..marker].windows(7).any(|w| w == b"trailer")
                    && !tail[..marker].windows(5).any(|w| w == b"/XRef") =>
            {
                pos
            }
            None if radius.is_none() => Self::final_xref_stream(&tail[..marker])?,
            _ => return Err(invalid()),
        };
        if corrected == offset {
            return Err(invalid());
        }
        let digits = corrected.to_string();
        let range = tail.len() - number.len()..tail.len();
        if (bytes.len() - number.len() + digits.len()) as u64
            > options.file_bytes.min(crate::MAX_FILE)
        {
            return Err(Error::TooLarge);
        }
        bytes.splice(range, digits.bytes());
        Self::repaired_snapshot(bytes, options)
    }

    // Exigir un único flujo de referencias como último objeto completo.
    // La apertura normal validará además sus entradas y el catálogo.
    fn final_xref_stream(bytes: &[u8]) -> Result<usize> {
        use centollo_syntax::{Cursor, Keys};
        let invalid = || Error::Pdf("flujo de referencias ambiguo");
        if bytes.windows(5).filter(|s| *s == b"/XRef").count() != 1 {
            return Err(invalid());
        }
        let before = bytes
            .trim_ascii_end()
            .strip_suffix(b"endobj")
            .ok_or_else(invalid)?;
        let end = before
            .windows(6)
            .rposition(|w| w == b"endobj")
            .ok_or_else(invalid)?
            + 6;
        let object = before[end..].trim_ascii_start();
        let mut cur = Cursor::new(object);
        cur.uint()?;
        cur.uint()?;
        cur.expect(b"obj")?;
        let value = cur.value()?;
        let d = value.dict()?;
        if d.req("Type")?.name()? != b"XRef"
            || d.opt("Prev").is_some()
            || d.opt("XRefStm").is_some()
        {
            return Err(invalid());
        }
        cur.expect(b"stream")?;
        let rest = cur.rest();
        let body = rest
            .strip_prefix(b"\r\n")
            .or_else(|| rest.strip_prefix(b"\n"))
            .ok_or_else(invalid)?;
        if body.get(d.req("Length")?.uint()?..).map(<[u8]>::trim_ascii) != Some(b"endstream") {
            return Err(invalid());
        }
        Ok(before.len() - object.len())
    }

    /// Solo para archivos truncados inmediatamente después del desplazamiento
    /// de una tabla clásica o un flujo final único de un archivo pequeño.
    pub fn from_missing_eof(mut bytes: Vec<u8>, options: Options) -> Result<Self> {
        if bytes.len().saturating_add(7) as u64 > options.file_bytes.min(crate::MAX_FILE) {
            return Err(Error::TooLarge);
        }
        let invalid = || Error::Pdf("falta un cierre recuperable");
        let tail = bytes.trim_ascii_end();
        let marker = tail
            .windows(9)
            .rposition(|w| w == b"startxref")
            .ok_or_else(invalid)?;
        let n = tail[marker + 9..].trim_ascii();
        if n.is_empty()
            || n.len() > 10
            || !n.iter().all(u8::is_ascii_digit)
            || tail[..marker].windows(9).any(|w| w == b"startxref")
            || tail[..marker]
                .windows(5)
                .any(|w| w == b"%%EOF" || w == b"/Prev")
        {
            return Err(invalid());
        }
        let off = std::str::from_utf8(n)
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(invalid)?;
        let table = tail.get(off..marker).ok_or_else(invalid)?;
        let classic = table.starts_with(b"xref")
            && table.get(4).is_some_and(u8::is_ascii_whitespace)
            && table.windows(7).any(|s| s == b"trailer");
        if !classic
            && (bytes.len() > limits::REPAIR || Self::final_xref_stream(&tail[..marker])? != off)
        {
            return Err(invalid());
        }
        if tail[..marker].windows(8).any(|w| w == b"/XRefStm") {
            return Err(invalid());
        }
        bytes.extend_from_slice(b"\n%%EOF\n");
        Self::repaired_snapshot(bytes, options)
    }

    fn repaired_snapshot(bytes: Vec<u8>, options: Options) -> Result<Self> {
        let doc = Self::from_bytes_with(bytes, options)?;
        #[cfg(feature = "write")]
        let doc = {
            let mut doc = doc;
            std::sync::Arc::get_mut(&mut doc.inner)
                .ok_or(Error::Render)?
                .repaired = true;
            doc
        };
        Ok(doc)
    }
}

impl Document {
    /// Modo explícito de solo lectura para árboles con enlaces finales repetidos.
    /// No se acepta una hoja nueva más allá del recuento ni se omiten ramas.
    pub fn from_read_only_snapshot(
        data: impl AsRef<[u8]> + Send + Sync + 'static,
        options: Options,
    ) -> Result<Self> {
        let mut doc = Self::from_snapshot(data, options)?;
        let inner = std::sync::Arc::get_mut(&mut doc.inner).ok_or(Error::Render)?;
        inner
            .tree
            .get_mut()
            .map_err(|_| Error::Render)?
            .allow_repeated_tail = true;
        #[cfg(feature = "write")]
        {
            inner.repaired = true;
        }
        Ok(doc)
    }
}
