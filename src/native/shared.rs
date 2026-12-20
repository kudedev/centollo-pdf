//! Coordinación por revisión y visibilidad de capas. El índice solo guarda
//! referencias débiles. La expulsión local sigue liberando píxeles.
use super::{Error, Key, Result, Rgb, RgbImage};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Shared {
    state: Mutex<State>,
    ready: Condvar,
}
#[derive(Default)]
struct State {
    images: VecDeque<(Key, Weak<Box<[Rgb]>>)>,
    pending: Vec<Key>,
}
pub(super) enum Access {
    Hit(RgbImage),
    Draw(Ticket),
}

pub(super) struct Ticket {
    shared: Arc<Shared>,
    key: Key,
}

impl Shared {
    pub fn acquire(self: &Arc<Self>, key: Key, stop: &dyn Fn() -> bool) -> Result<Access> {
        let mut state = self.state.lock().map_err(|_| Error::Render)?;
        loop {
            if stop() {
                return Err(Error::Cancelled);
            }
            if let Some(i) = state.images.iter().position(|(k, _)| *k == key)
                && let Some((_, weak)) = state.images.remove(i)
                && let Some(data) = weak.upgrade()
            {
                state.images.push_front((key, weak));
                return Ok(Access::Hit(RgbImage {
                    width: key.region.width,
                    height: key.region.height,
                    data,
                }));
            }
            if !state.pending.contains(&key) {
                state.pending.push(key);
                return Ok(Access::Draw(Ticket {
                    shared: self.clone(),
                    key,
                }));
            }
            // La sesión que espera puede cancelarse aunque la que dibuja continúe.
            state = self
                .ready
                .wait_timeout(state, Duration::from_millis(4))
                .map_err(|_| Error::Render)?
                .0;
        }
    }
}

impl Ticket {
    pub fn publish(&self, image: &RgbImage) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.images.len() >= 1024 {
            state.images.pop_back();
        }
        state
            .images
            .push_front((self.key, Arc::downgrade(&image.data)));
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending.retain(|k| *k != self.key);
        self.shared.ready.notify_all();
    }
}
