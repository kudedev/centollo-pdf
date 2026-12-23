//! El lector conserva referencias a los bytes del PDF durante toda la sesión.
//! Solo se mapean instantáneas privadas, nunca el archivo mutable del usuario.
use crate::{Error, MAX_FILE};
use std::sync::Arc;
pub(crate) enum Bytes {
    Owned(Vec<u8>),
    Shared(Box<dyn AsRef<[u8]> + Send + Sync>),
    #[cfg(all(feature = "mapped", any(target_os = "macos", target_os = "linux")))]
    Mapped(memmap2::Mmap, File),
}
impl Bytes {
    pub(crate) fn read_exact_at(&self, out: &mut [u8], offset: u64) -> io::Result<()> {
        let end = offset
            .checked_add(out.len() as u64)
            .filter(|&n| n <= self.len() as u64)
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        match self {
            Self::Owned(_) | Self::Shared(_) => {
                out.copy_from_slice(&self.as_ref()[offset as usize..end as usize]);
                Ok(())
            }
            #[cfg(all(feature = "mapped", any(target_os = "linux", target_os = "macos")))]
            Self::Mapped(_, file) => {
                use std::os::unix::fs::FileExt;
                file.read_exact_at(out, offset)
            }
        }
    }
}
impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            Self::Shared(v) => (**v).as_ref(),
            #[cfg(all(feature = "mapped", any(target_os = "macos", target_os = "linux")))]
            Self::Mapped(v, _) => v,
        }
    }
}
impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_ref()
    }
}

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

#[cfg(all(feature = "mapped", any(target_os = "linux", target_os = "macos")))]
const MAP_FROM: u64 = if cfg!(target_os = "linux") {
    16 << 20
} else {
    32 << 20
};

#[cfg(test)]
pub(super) fn read(path: &Path, limit: u64) -> Result<Arc<Bytes>, Error> {
    read_with(path, limit, 8)
}
pub(super) fn read_with(path: &Path, limit: u64, threads: usize) -> Result<Arc<Bytes>, Error> {
    let _stage = crate::trace::stage(crate::trace::Stage::Open);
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
    if size > limit.min(MAX_FILE) || size > isize::MAX as u64 {
        return Err(Error::TooLarge);
    }

    let data = snapshot(&mut source, size, threads)?;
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

fn snapshot(source: &mut File, size: u64, _threads: usize) -> Result<Arc<Bytes>, Error> {
    #[cfg(all(feature = "mapped", any(target_os = "macos", target_os = "linux")))]
    if size >= MAP_FROM {
        #[cfg(target_os = "macos")]
        let mapped = crate::macos::clone_map(source, size);
        #[cfg(all(feature = "mapped", target_os = "linux"))]
        let mapped = sealed_map(source, size, _threads);
        match mapped {
            Ok((view, file)) => return Ok(Arc::new(Bytes::Mapped(view, file))),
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
    Ok(Arc::new(Bytes::Owned(bytes)))
}

#[cfg(all(feature = "mapped", target_os = "linux"))]
fn sealed_map(source: &File, size: u64, threads: usize) -> io::Result<(memmap2::Mmap, File)> {
    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
    // Un descriptor ya sellado se puede compartir directamente.
    if let Ok(view) = memmap2::Mmap::map_if_safe(source) {
        return Ok((view, source.try_clone()?));
    }
    let copy = File::from(memfd_create(
        "centollo-pdf",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?);
    // Lectura posicional sobre descriptores privados. Cada tarea tiene una
    // zona de destino disjunta. El sello solo se aplica al terminar todas.
    // Las escrituras sobre el mismo inode compiten por sus páginas.
    // Acotar las ventanas simultáneas a 56 MiB incluso en equipos grandes.
    let tasks = threads.min(7).min(size.div_ceil(8 << 20) as usize);
    let quota = crate::workers::Workers::reserve(tasks);
    let tasks = quota.0;
    copy.set_len(size)?;
    fcntl_add_seals(&copy, SealFlags::SHRINK | SealFlags::GROW)?;
    use std::os::unix::fs::MetadataExt;
    let sparse = source.metadata()?.blocks().saturating_mul(512) < size;
    // Evitar que dos ventanas toquen la misma página de destino. El
    // último tramo conserva los bytes de la cola sin redondear el archivo.
    let boundary = |i: usize| {
        (size * i as u64 / tasks as u64)
            .next_multiple_of(2 << 20)
            .min(size)
    };
    std::thread::scope(|scope| -> io::Result<()> {
        let mut jobs = Vec::new();
        let dst = &copy;
        for i in 1..tasks {
            let start = boundary(i);
            let end = boundary(i + 1);
            jobs.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || copy_extent(source, dst, start, end, sparse))?,
            );
        }
        copy_extent(source, dst, 0, boundary(1), sparse)?;
        for job in jobs {
            job.join()
                .map_err(|_| io::Error::other("Error al copiar el documento"))??;
        }
        Ok(())
    })?;
    fcntl_add_seals(&copy, SealFlags::WRITE | SealFlags::SEAL)?;
    memmap2::Mmap::map_if_safe(&copy)
        .map(|view| (view, copy))
        .map_err(io::Error::other)
}

#[cfg(all(feature = "mapped", target_os = "linux"))]
fn copy_extent(
    source: &File,
    copy: &File,
    mut offset: u64,
    end: u64,
    sparse: bool,
) -> io::Result<()> {
    // El memfd recién creado ya devuelve cero en los huecos. Las
    // consultas de extensión usan posiciones absolutas y la copia es
    // posicional. Si el volumen no lo soporta se copia el tramo restante.
    use rustix::fs::{SeekFrom, seek};
    while sparse && offset < end {
        let start = match seek(source, SeekFrom::Data(offset)) {
            Ok(n) if n >= end => return Ok(()),
            Ok(n) if n >= offset => n,
            Err(rustix::io::Errno::NXIO) => return Ok(()),
            _ => break,
        };
        let Ok(next) = seek(source, SeekFrom::Hole(start)) else {
            break;
        };
        if next <= start {
            break;
        }
        offset = next.min(end);
        copy_range(source, copy, start, offset)?;
    }
    copy_range(source, copy, offset, end)
}

#[cfg(all(feature = "mapped", target_os = "linux"))]
fn copy_range(source: &File, copy: &File, mut offset: u64, end: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    // Las escrituras sobre un mismo memfd pueden serializarse. En tramos
    // grandes leemos directamente a ventanas disjuntas de la copia.
    // Una lectura parcial fallida se sobrescribe desde el principio.
    if end - offset >= 1 << 20 && crate::linux::direct(source, copy, offset, end).is_ok() {
        return Ok(());
    }
    let mut dest = offset;
    while offset < end {
        let n = (end - offset).min(16 << 20) as usize;
        match rustix::fs::copy_file_range(source, Some(&mut offset), copy, Some(&mut dest), n) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    if offset == end {
        return Ok(());
    }
    let mut buf = vec![0; 512 * 1024];
    while offset < end {
        let len = buf.len().min((end - offset) as usize);
        source.read_exact_at(&mut buf[..len], offset)?;
        copy.write_all_at(&buf[..len], offset)?;
        offset += len as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[cfg(all(feature = "mapped", any(target_os = "linux", target_os = "macos")))]
    use std::io::{Seek, SeekFrom};

    #[cfg(all(feature = "mapped", any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn private_mapping_survives_overwrite_and_truncation() -> io::Result<()> {
        let mut original = tempfile::NamedTempFile::new()?;
        original.seek(SeekFrom::Start(MAP_FROM - 3))?;
        original.write_all(b"PDF")?;
        original.rewind()?;
        // Ejercitar el mapa directamente. Una copia en memoria como alternativa
        // ocultaría una regresión de fclonefileat en los ejecutores APFS.
        #[cfg(target_os = "macos")]
        let (mapped, file) = crate::macos::clone_map(original.as_file(), MAP_FROM)?;
        #[cfg(all(feature = "mapped", target_os = "linux"))]
        let (mapped, file) = sealed_map(original.as_file(), MAP_FROM, 8)?;
        original.seek(SeekFrom::Start(MAP_FROM - 3))?;
        original.write_all(b"xxx")?;
        original.as_file().set_len(0)?;
        original.close()?;
        assert_eq!(&mapped[MAP_FROM as usize - 3..], b"PDF");
        verify_ranges(&Bytes::Mapped(mapped, file), MAP_FROM, b"PDF");
        Ok(())
    }

    #[cfg(all(feature = "mapped", target_os = "linux"))]
    #[test]
    fn aligned_ranges_preserve_dense_input_with_an_odd_tail() -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new()?;
        let mut bytes = vec![0u8; MAP_FROM as usize + 123];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i ^ (i >> 17)) as u8;
        }
        file.write_all(&bytes)?;
        let (view, _) = sealed_map(file.as_file(), bytes.len() as u64, 3)?;
        file.as_file().set_len(0)?;
        assert!(view[..] == bytes);
        Ok(())
    }

    #[cfg(all(feature = "mapped", target_os = "linux"))]
    #[test]
    fn parallel_copy_keeps_boundaries_and_partial_tail() -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new()?;
        let size = 2 * MAP_FROM + 37;
        file.as_file().set_len(size)?;
        let positions = [0, (512 << 10) - 1, size / 2 - 1, size - 2];
        for &pos in &positions {
            file.seek(SeekFrom::Start(pos))?;
            file.write_all(&[25, 81])?;
        }
        let (view, _) = sealed_map(file.as_file(), size, 8)?;
        file.as_file().set_len(0)?;
        for pos in positions {
            assert_eq!(&view[pos as usize..][..2], &[25, 81]);
        }
        Ok(())
    }

    fn verify_ranges(bytes: &Bytes, len: u64, tail: &[u8; 3]) {
        let mut out = [0; 3];
        bytes.read_exact_at(&mut out, len - 3).unwrap();
        assert_eq!(&out, tail);
        bytes.read_exact_at(&mut [], len).unwrap();
        for offset in [len - 2, len + 1, u64::MAX] {
            assert_eq!(
                bytes.read_exact_at(&mut out, offset).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
            assert_eq!(&out, tail);
        }
    }
    #[test]
    fn small_input_is_independent_of_original() {
        let mut original = tempfile::NamedTempFile::new().unwrap();
        original.write_all(b"abc").unwrap();
        let data = read(original.path(), MAX_FILE).unwrap();
        original.as_file().set_len(0).unwrap();
        assert_eq!(&data[..], b"abc");
        verify_ranges(&data, 3, b"abc");
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn oversized_input_is_rejected_before_copying() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_FILE + 1).unwrap();
        assert!(matches!(read(file.path(), MAX_FILE), Err(Error::TooLarge)));
    }
}
