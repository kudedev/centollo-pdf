//! Copia posicional directa sobre ventanas privadas del memfd de destino.
use std::{fs::File, io, os::fd::AsRawFd};

pub(super) fn direct(source: &File, copy: &File, mut start: u64, end: u64) -> io::Result<()> {
    // Amortizar las llamadas al sistema en copias largas. En tramos
    // menores conviene mantener una ventana de trabajo más pequeña.
    let window_size = if end - start >= 64 << 20 {
        8 << 20
    } else {
        4 << 20
    };
    while start < end {
        let n = (end - start).min(window_size) as usize;
        let window = memmap2::MmapOptions::new()
            .offset(start)
            .len(n)
            .map_raw(copy)?;
        // SAFETY: el descriptor fuente permanece abierto y la ventana escribible
        // de n bytes sigue viva durante pread64. Cada trabajador recibe un rango
        // disjunto. El destino tiene tamaño sellado. No se crean referencias a
        // sus bytes hasta cerrar todas las ventanas y sellar las escrituras.
        #[allow(unsafe_code)]
        let done = unsafe {
            libc::pread64(
                source.as_raw_fd(),
                window.as_mut_ptr().cast(),
                n,
                start as libc::off64_t,
            )
        };
        if done == -1 {
            return Err(io::Error::last_os_error());
        }
        if done == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        start += done as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
    use std::os::unix::fs::FileExt;
    #[test]
    fn unaligned_multi_window_copy_and_short_source() -> io::Result<()> {
        let src = tempfile::tempfile()?;
        let dst = File::from(memfd_create(
            "direct-test",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )?);
        let len = (8 << 20) + 73;
        let values: Vec<_> = (0..len).map(|i| (i % 251) as u8).collect();
        src.write_all_at(&values, 0)?;
        dst.set_len(len as u64)?;
        fcntl_add_seals(&dst, SealFlags::SHRINK | SealFlags::GROW)?;
        direct(&src, &dst, 13, len as u64 - 1)?;
        let mut result = vec![0; len];
        dst.read_exact_at(&mut result, 0)?;
        assert_eq!(&result[..13], &[0; 13]);
        assert_eq!(&result[13..len - 1], &values[13..len - 1]);
        assert_eq!(result[len - 1], 0);
        src.set_len(32)?;
        assert_eq!(
            direct(&src, &dst, 13, 64).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        fcntl_add_seals(&dst, SealFlags::WRITE | SealFlags::SEAL)?;
        assert!(dst.write_at(&[1], 0).is_err());
        Ok(())
    }
}
