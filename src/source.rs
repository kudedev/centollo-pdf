//! El lector conserva referencias a los bytes del PDF durante toda la sesión.
//! Solo se mapean instantáneas privadas, nunca el archivo mutable del usuario.
use crate::{Error, MAX_FILE};
use hayro::hayro_syntax::PdfData;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAP_FROM: u64 = 32 * 1024 * 1024;

pub(super) fn read(path: &Path) -> Result<PdfData, Error> {
    let mut source = File::open(path)?;
    let before = source.metadata()?;
    let size = before.len();
    if !before.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Se requiere un archivo regular",
        )
        .into());
    }
    if size > MAX_FILE || size > isize::MAX as u64 {
        return Err(Error::TooLarge);
    }

    let data = snapshot(&mut source, size)?;
    let after = source.metadata()?;
    if data.as_ref().len() as u64 != size
        || after.len() != size
        || before.modified().ok() != after.modified().ok()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "El archivo cambió durante la apertura",
        )
        .into());
    }
    Ok(data)
}

fn snapshot(source: &mut File, size: u64) -> Result<PdfData, Error> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if size >= MAP_FROM {
        #[cfg(target_os = "macos")]
        let mapped = crate::macos::clone_map(source, size);
        #[cfg(target_os = "linux")]
        let mapped = sealed_map(source, size);
        match mapped {
            Ok(view) => return Ok(std::sync::Arc::new(view).into()),
            Err(_) => {
                // P. ej. un volumen distinto del temporal o un sistema sin memfd.
                std::io::Seek::rewind(source)?;
            }
        }
    }

    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size as usize)
        .map_err(|_| Error::TooLarge)?;
    source.take(size).read_to_end(&mut bytes)?;
    Ok(bytes.into())
}

#[cfg(target_os = "linux")]
fn sealed_map(source: &File, size: u64) -> io::Result<memmap2::Mmap> {
    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
    // Un descriptor ya sellado se puede compartir directamente.
    if let Ok(view) = memmap2::Mmap::map_if_safe(source) {
        return Ok(view);
    }
    let mut copy = File::from(memfd_create(
        "centollo-pdf",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?);
    if io::copy(&mut source.take(size), &mut copy)? != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    fcntl_add_seals(
        &copy,
        SealFlags::WRITE | SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL,
    )?;
    memmap2::Mmap::map_if_safe(&copy).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use std::io::{Seek, SeekFrom};

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn private_mapping_survives_overwrite_and_truncation() -> io::Result<()> {
        let mut original = tempfile::NamedTempFile::new()?;
        original.seek(SeekFrom::Start(MAP_FROM - 3))?;
        original.write_all(b"PDF")?;
        original.rewind()?;
        // Ejercitar el mapa directamente. Una copia en memoria como alternativa
        // ocultaría una regresión de fclonefileat en los ejecutores APFS.
        #[cfg(target_os = "macos")]
        let mapped = crate::macos::clone_map(original.as_file(), MAP_FROM)?;
        #[cfg(target_os = "linux")]
        let mapped = sealed_map(original.as_file(), MAP_FROM)?;
        original.seek(SeekFrom::Start(MAP_FROM - 3))?;
        original.write_all(b"xxx")?;
        original.as_file().set_len(0)?;
        original.close()?;
        assert_eq!(&mapped[MAP_FROM as usize - 3..], b"PDF");
        Ok(())
    }

    #[test]
    fn small_input_is_independent_of_original() {
        let mut original = tempfile::NamedTempFile::new().unwrap();
        original.write_all(b"abc").unwrap();
        let data = read(original.path()).unwrap();
        original.as_file().set_len(0).unwrap();
        assert_eq!(data.as_ref(), b"abc");
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn oversized_input_is_rejected_before_copying() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_FILE + 1).unwrap();
        assert!(matches!(read(file.path()), Err(Error::TooLarge)));
    }
}
