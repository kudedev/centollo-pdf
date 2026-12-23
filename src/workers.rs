//! Cupos de trabajo activo para las sesiones del motor independiente.
//! Las etapas de apertura, índice y dibujo toman turnos disjuntos.
//! No se espera una segunda reserva dentro de un turno.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

static ACTIVE: Mutex<usize> = Mutex::new(0);
static FREE: Condvar = Condvar::new();
static MAX: OnceLock<usize> = OnceLock::new();
pub(crate) fn maximum() -> usize {
    *MAX.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(32)))
}
// Una ventana solicita una reserva distinta por tesela. El contador solo
// orienta el reparto. La reserva real se sigue comprobando bajo el mutex.
static VIEWS: AtomicUsize = AtomicUsize::new(0);
#[must_use]
pub(crate) struct ActiveView(&'static AtomicUsize);
impl ActiveView {
    pub fn enter() -> Self {
        Self::register(&VIEWS)
    }
    fn register(counter: &'static AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter)
    }
    pub fn share(&self, requested: usize) -> usize {
        let views = self.0.load(Ordering::Relaxed).max(1);
        requested.clamp(1, (maximum() / views).max(1))
    }
}
impl Drop for ActiveView {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}
pub(crate) struct Workers(pub usize);
impl Workers {
    pub fn reserve(request: usize) -> Self {
        Self::reserve_until(request, &|| false).expect("reserva sin cancelación")
    }
    pub fn reserve_until(request: usize, stop: &dyn Fn() -> bool) -> Option<Self> {
        let capacity = maximum();
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        while *active == capacity {
            if stop() {
                return None;
            }
            active = FREE
                .wait_timeout(active, std::time::Duration::from_millis(4))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if stop() {
            return None;
        }
        let count = request.clamp(1, capacity - *active);
        *active += count;
        Some(Self(count))
    }
}
impl Drop for Workers {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        *active -= self.0;
        FREE.notify_all();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simultaneous_views_share_the_available_slots() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let a = ActiveView::register(&COUNT);
        assert_eq!(a.share(usize::MAX), maximum());
        {
            let b = ActiveView::register(&COUNT);
            assert_eq!(a.share(usize::MAX), (maximum() / 2).max(1));
            assert_eq!(b.share(1), 1);
        }
        assert_eq!(a.share(usize::MAX), maximum());
        drop(a);
        assert_eq!(COUNT.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn quota_is_returned_on_drop() {
        let jobs: Vec<_> = (1..=16)
            .map(|k| {
                std::thread::spawn(move || {
                    let slots = Workers::reserve(k);
                    assert!((1..=k).contains(&slots.0));
                    assert!(*ACTIVE.lock().unwrap() <= maximum());
                })
            })
            .collect();
        for j in jobs {
            j.join().unwrap()
        }
    }
}
