//! Funciones ya analizadas por un renderizador. Al ampliar o desplazar una
//! página se dibujan muchas regiones con el mismo programa, y analizarlo puede
//! costar más que evaluarlo. Solo se guarda lo que hace falta para evaluar, que
//! son las constantes y el final del programa.
use super::{Batch, Curve, Function};
use crate::native::offload::Link;
use crate::native::{Document, Result};
use centollo_syntax::{Id, Object, Value};
use std::collections::VecDeque;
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

/// Memoria aproximada de un valor.
fn size(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::Array(a) => a.iter().map(size).sum(),
            Value::Dict(d) => d.iter().map(|(key, v)| 32 + key.len() + size(v)).sum(),
            Value::Name(s) | Value::Bytes(s) => s.len(),
            _ => 0,
        }
}
/// Un objeto tal como está o el valor al que lleva su referencia.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Whole(Id),
    Resolved(Id),
}
/// Un valor de los recursos, propio o de un objeto que comparten otros usos.
pub(in crate::native) enum Held<'a> {
    Direct(&'a Value),
    Shared(Arc<Object>),
}
impl std::ops::Deref for Held<'_> {
    type Target = Value;
    fn deref(&self) -> &Value {
        match self {
            Held::Direct(value) => value,
            Held::Shared(object) => &object.value,
        }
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
    /// Del más reciente al más antiguo, con su tamaño. Se vacía al terminar.
    objects: Mutex<VecDeque<(Source, Arc<Object>, usize)>>,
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
    /// Un formulario o unos recursos se usan muchas veces en una página, y cada
    /// lectura vuelve a interpretar su texto.
    pub(in crate::native) fn object(&self, doc: &Document, id: Id) -> Result<Arc<Object>> {
        self.recall(Source::Whole(id), || doc.object(id))
    }
    pub(in crate::native) fn resolve<'a>(
        &self,
        doc: &Document,
        value: &'a Value,
    ) -> Result<Held<'a>> {
        let Value::Ref(id) = value else {
            return Ok(Held::Direct(value));
        };
        let object = self.recall(Source::Resolved(*id), || {
            Ok(Object {
                value: doc.resolve(value)?,
                stream: None,
                source: None,
            })
        })?;
        Ok(Held::Shared(object))
    }
    fn recall(&self, key: Source, read: impl FnOnce() -> Result<Object>) -> Result<Arc<Object>> {
        const COUNT: usize = 64;
        const BYTES: usize = 4 << 20;
        let list = || self.objects.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut list = list();
            if let Some(i) = list.iter().position(|entry| entry.0 == key) {
                list.make_contiguous()[..=i].rotate_right(1);
                return Ok(list[0].1.clone());
            }
        }
        let object = Arc::new(read()?);
        let bytes = size(&object.value);
        if bytes <= BYTES {
            let mut list = list();
            let mut used = bytes + list.iter().map(|entry| entry.2).sum::<usize>();
            while (used > BYTES || list.len() >= COUNT)
                && let Some(last) = list.pop_back()
            {
                used -= last.2;
            }
            list.push_front((key, object.clone(), bytes));
        }
        Ok(object)
    }
    /// Suelta los objetos al terminar una página.
    pub(in crate::native) fn release(&self) {
        *self.objects.lock().unwrap_or_else(|e| e.into_inner()) = VecDeque::new();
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
        self.release();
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
