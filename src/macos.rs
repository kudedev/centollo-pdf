//! Operaciones específicas de macOS. El mapa pertenece a una copia APFS
//! independiente del nombre, los permisos y la vida del archivo de origen.
use memmap2::Mmap;
use rustix::fs::{AtFlags, CloneFlags, Mode, OFlags, fclonefileat, openat, unlinkat};
use std::{
    fs::{File, Permissions},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

pub(super) fn clone_map(source: &File, size: u64) -> io::Result<(Mmap, File)> {
    let private = tempfile::Builder::new()
        .prefix("centollo-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let dir = File::open(private.path())?;
    // La copia comparte bloques hasta la primera escritura en el original.
    // Una ruta de origen sustituida no cambia el descriptor que clonamos.
    fclonefileat(source, &dir, "snapshot", CloneFlags::NOOWNERCOPY)?;
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let copy = File::from(openat(&dir, "snapshot", flags, Mode::empty())?);
    unlinkat(&dir, "snapshot", AtFlags::empty())?;
    let meta = copy.metadata()?;
    if !meta.is_file() || meta.nlink() != 0 || meta.len() != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: el clon nació en un directorio privado, ya no tiene enlaces y
    // solo hemos abierto su descriptor de lectura. Nadie recibe una ruta
    // ni un descriptor de escritura. El mapa mantiene vivo el clon.
    #[allow(unsafe_code)]
    unsafe {
        Mmap::map(&copy).map(|view| (view, copy))
    }
}
