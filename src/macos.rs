//! Operaciones específicas de macOS. El mapa pertenece a una copia APFS
//! independiente del nombre, los permisos y la vida del archivo de origen.
use memmap2::Mmap;
use rustix::fs::{AtFlags, CloneFlags, Mode, OFlags, fclonefileat, openat, unlinkat};
use std::{
    fs::{File, Permissions},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

pub(super) fn clone_map(source: &File, size: u64) -> io::Result<Mmap> {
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
        Mmap::map(&copy)
    }
}

/// Aproximación de la RAM recuperable. Las páginas inactivas pueden contener
/// datos que aún se usan. El presupuesto también se acota por la RAM física.
#[allow(unsafe_code)]
pub(super) fn memory_mib() -> Option<(u64, u64)> {
    use mach2::{
        host_info::HOST_VM_INFO64_COUNT, mach_host::host_statistics64, mach_init::mach_host_self,
        mach_port::mach_port_deallocate, traps::mach_task_self, vm_statistics::vm_statistics64,
    };
    // SAFETY: vm_statistics64 solo contiene enteros. El tamaño se expresa
    // en palabras Mach. Se devuelve el derecho obtenido con mach_host_self
    // incluso si falla la consulta. No se retienen punteros al salir.
    unsafe {
        let pages = u64::try_from(libc::sysconf(libc::_SC_PHYS_PAGES)).ok()?;
        let page_size = u64::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
        let mut stats = vm_statistics64::default();
        let mut count = HOST_VM_INFO64_COUNT;
        let host = mach_host_self();
        let status = host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&raw mut stats).cast(),
            &mut count,
        );
        mach_port_deallocate(mach_task_self(), host);
        // Las versiones antiguas de macOS devuelven menos campos.
        if status != libc::KERN_SUCCESS || count < 3 || page_size == 0 || pages == 0 {
            return None;
        }
        let reclaimable = u64::from(stats.free_count) + u64::from(stats.inactive_count);
        Some((
            pages.checked_mul(page_size)? >> 20,
            reclaimable.checked_mul(page_size)? >> 20,
        ))
    }
}
