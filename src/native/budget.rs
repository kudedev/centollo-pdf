//! Admisión por reservas. Varias ventanas pueden compartir un presupuesto
//! sin bloquearse entre sí ni cambiar los límites de un documento abierto.
use super::{Arc, AtomicU64, Bytes, Document, Error, Options, Ordering, Path, Result, source};
use crate::limits;
struct State {
    limit: u64,
    live: AtomicU64,
    peak: AtomicU64,
}
/// Límite compartido por los documentos abiertos con este objeto.
/// Cuenta reservas de archivos, índices, cachés y superficies, no el RSS.
#[derive(Clone)]
pub struct MemoryBudget(Arc<State>);
pub(super) struct Reservation {
    pool: MemoryBudget,
    bytes: u64,
}
impl Reservation {
    pub(super) fn reduce(&mut self, bytes: usize) {
        let keep = self.bytes.min(bytes as u64);
        self.pool
            .0
            .live
            .fetch_sub(self.bytes - keep, Ordering::Relaxed);
        self.bytes = keep;
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.reduce(0);
    }
}
impl MemoryBudget {
    pub fn new(limit: u64) -> Self {
        Self(Arc::new(State {
            limit,
            live: AtomicU64::new(0),
            peak: AtomicU64::new(0),
        }))
    }
    pub fn reserved_bytes(&self) -> u64 {
        self.0.live.load(Ordering::Relaxed)
    }
    pub fn peak_bytes(&self) -> u64 {
        self.0.peak.load(Ordering::Relaxed)
    }
    fn charge(&self, bytes: u64) -> Result<Reservation> {
        let before = self
            .0
            .live
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(bytes).filter(|v| *v <= self.0.limit)
            })
            .map_err(|_| Error::Limit("memoria compartida"))?;
        self.0.peak.fetch_max(before + bytes, Ordering::Relaxed);
        Ok(Reservation {
            pool: self.clone(),
            bytes,
        })
    }
    fn document(&self, file: u64, options: &Options) -> Result<Reservation> {
        // Tabla y mapa compacto, identidad y rangos heredados por hoja,
        // y caché de flujos de objetos. Reservar antes de copiar o indexar.
        let index = (options.objects as u64)
            .checked_mul(16)
            .and_then(|v| v.checked_add(24 * options.pages.min(super::MAX_PAGES) as u64))
            .and_then(|v| v.checked_add(limits::OBJECTS))
            .and_then(|v| v.checked_add(file))
            .ok_or(Error::Limit("memoria compartida"))?;
        self.charge(index)
    }
    pub fn open(&self, path: impl AsRef<Path>, options: Options) -> Result<Document> {
        self.open_with_password(path, "", options)
    }
    pub fn open_with_password(
        &self,
        path: impl AsRef<Path>,
        password: &str,
        options: Options,
    ) -> Result<Document> {
        let path = path.as_ref();
        let size = std::fs::metadata(path)?.len();
        if size > options.file_bytes.min(super::MAX_FILE) {
            return Err(Error::TooLarge);
        }
        let reservation = self.document(size, &options)?;
        let bytes = source::read_with(path, size, options.threads)?;
        Document::funded(bytes, options, Some(reservation), password)
    }
    pub fn from_bytes(&self, bytes: Vec<u8>, options: Options) -> Result<Document> {
        self.from_bytes_with_password(bytes, "", options)
    }
    pub fn from_bytes_with_password(
        &self,
        bytes: Vec<u8>,
        password: &str,
        options: Options,
    ) -> Result<Document> {
        if bytes.len() as u64 > options.file_bytes.min(super::MAX_FILE) {
            return Err(Error::TooLarge);
        }
        let reservation = self.document(bytes.capacity() as u64, &options)?;
        Document::funded(
            Arc::new(Bytes::Owned(bytes)),
            options,
            Some(reservation),
            password,
        )
    }
}
impl Document {
    pub(super) fn reserve(&self, bytes: usize) -> Result<Option<Reservation>> {
        self.inner
            .allocation
            .as_ref()
            .map(|funds| funds.pool.charge(bytes as u64))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_charge_cannot_exceed_capacity() {
        let pool = MemoryBudget::new(28);
        let gate = std::sync::Barrier::new(12);
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    let hold = pool.charge(7);
                    gate.wait();
                    assert_eq!(pool.reserved_bytes(), 28);
                    gate.wait();
                    drop(hold);
                });
            }
        });
        assert_eq!(pool.reserved_bytes(), 0);
        assert!(pool.charge(u64::MAX).is_err());
    }
}
