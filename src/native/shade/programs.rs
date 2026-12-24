//! Funciones ya analizadas por un renderizador. Al ampliar o desplazar una
//! página se dibujan muchas regiones con el mismo programa, y analizarlo puede
//! costar más que evaluarlo. Solo se guarda lo que hace falta para evaluar, que
//! son las constantes y el final del programa.
use super::{Batch, Curve, Function};
use crate::native::offload::Link;
use centollo_syntax::Id;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Un programa más corto se analiza en unas decenas de microsegundos.
const LENGTH: usize = 1024;

/// Una función preparada para evaluar muchas muestras.
pub(super) struct Ready {
    pub function: Function,
    pub batch: Option<Batch>,
}
impl Ready {
    pub fn new(function: Function) -> Self {
        let batch = match &function.curve {
            Curve::Code(program, _) if function.range.len() <= 4 => {
                Batch::compile(program, &function.domain)
            }
            _ => None,
        };
        Self { function, batch }
    }
    /// Descarta la parte del programa que ya está en las constantes o en los
    /// bloques. Si una muestra la necesitara, su evaluación fallaría.
    fn reduce(&mut self) {
        if let Curve::Code(program, repeated) = &mut self.function.curve {
            if let Some(batch) = &mut self.batch {
                batch.reduce();
                *repeated = None;
                program.discard(batch.end())
            } else if let Some(repeated) = repeated {
                program.discard(repeated.end())
            }
        }
    }
    /// Memoria que ocupa, si conviene conservarla.
    fn bytes(&self) -> Option<usize> {
        let Curve::Code(program, repeated) = &self.function.curve else {
            return None;
        };
        let blocks = repeated.as_ref().map_or(0, |r| r.bytes());
        let batch = self.batch.as_ref().map_or(0, Batch::bytes);
        (program.len() >= LENGTH).then(|| program.bytes() + blocks + batch)
    }
}

/// Función, entradas y componentes de color.
pub(super) type Key = (Id, usize, usize);
/// Lo que un renderizador recuerda entre dos dibujos con funciones. El
/// documento de un renderizador no cambia, y su caché tampoco se comparte.
#[derive(Default)]
pub(in crate::native) struct Memory {
    pub(in crate::native) link: Link,
    /// Del más antiguo al más reciente, con su tamaño.
    programs: Mutex<Vec<(Key, Arc<Ready>, usize)>>,
    hits: AtomicU64,
    /// Objetos que una vista tolerante no pudo dibujar. No se reintentan.
    broken: Mutex<std::collections::BTreeSet<Id>>,
    damaged: AtomicBool,
    /// Una mezcla de la página distingue el papel de lo pintado.
    isolate: AtomicBool,
}
impl Memory {
    /// Dibujos que no tuvieron que volver a analizar su función.
    pub(in crate::native) fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }
    pub(super) fn hit(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
    }
    pub(in crate::native) fn is_broken(&self, id: Id) -> bool {
        self.damaged.load(Ordering::Relaxed)
            && self.broken.lock().is_ok_and(|list| list.contains(&id))
    }
    pub(in crate::native) fn mark_broken(&self, id: Id) {
        if let Ok(mut list) = self.broken.lock() {
            list.insert(id);
            self.damaged.store(true, Ordering::Relaxed);
        }
    }
    pub(in crate::native) fn ask_isolation(&self) {
        self.isolate.store(true, Ordering::Relaxed);
    }
    pub(in crate::native) fn take_isolation(&self) -> bool {
        self.isolate.swap(false, Ordering::Relaxed)
    }
    fn programs(&self) -> MutexGuard<'_, Vec<(Key, Arc<Ready>, usize)>> {
        self.programs.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(in crate::native) fn bytes(&self) -> usize {
        self.programs().iter().map(|p| p.2).sum()
    }
    pub(in crate::native) fn clear(&self) {
        self.programs().clear();
        if let Ok(mut list) = self.broken.lock() {
            list.clear();
            self.damaged.store(false, Ordering::Relaxed);
        }
    }
    pub(super) fn find(&self, key: Key) -> Option<Arc<Ready>> {
        let mut list = self.programs();
        let i = list.iter().position(|p| p.0 == key)?;
        list[i..].rotate_left(1);
        list.last().map(|p| p.1.clone())
    }
    pub(super) fn keep(&self, key: Key, mut ready: Ready, limit: usize) {
        ready.reduce();
        let Some(bytes) = ready.bytes().filter(|&b| b <= limit) else {
            return;
        };
        let mut list = self.programs();
        list.retain(|p| p.0 != key);
        let mut used = bytes + list.iter().map(|p| p.2).sum::<usize>();
        while used > limit {
            used -= list.remove(0).2
        }
        list.push((key, Arc::new(ready), bytes))
    }
}
