//! Reparación explícita de un desplazamiento erróneo de la tabla clásica.
//! No reconstruye objetos ni omite revisiones o validaciones del lector.
use super::{Document, Error, Options, Result};

impl Document {
    /// Corrige una desviación de hasta 64 bytes en el último startxref
    /// de un archivo con una única revisión y tabla clásica inequívoca.
    /// La instantánea resultante tiene el número corregido. No se toca
    /// el archivo de origen. Se rechazan las cadenas incrementales.
    pub fn from_misaligned_xref(mut bytes: Vec<u8>, options: Options) -> Result<Self> {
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
        {
            return Err(invalid());
        }
        let offset = std::str::from_utf8(number)
            .ok()
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(invalid)?;
        let start = offset.saturating_sub(64);
        let end = offset.saturating_add(69).min(marker);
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
        let corrected = positions.next().ok_or_else(invalid)?;
        if corrected == offset
            || positions.next().is_some()
            || !tail[corrected..marker].windows(7).any(|w| w == b"trailer")
        {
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
        Self::from_bytes_with(bytes, options)
    }
}
