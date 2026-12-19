//! Presupuesto por renderizador para píxeles reutilizables. La lectura del
//! sistema se limita a una vez por segundo, nunca se hace por tesela.
use hayro::RenderCache;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
struct Budget {
    detail_mib: usize,
    forms_mib: usize,
}

fn budget(memory: Option<(u64, u64)>) -> Budget {
    match memory {
        Some((total, available)) if total <= 4096 || available < 1024 => Budget {
            detail_mib: 36,
            forms_mib: 4,
        },
        Some((total, available)) if total > 8192 && available >= 3072 => Budget {
            detail_mib: 108,
            forms_mib: 16,
        },
        _ => Budget {
            detail_mib: 72,
            forms_mib: 8,
        },
    }
}

#[cfg(target_os = "linux")]
fn memory_mib() -> Option<(u64, u64)> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mib = |key| -> Option<u64> {
        info.lines()
            .find_map(|line| line.strip_prefix(key))?
            .split_ascii_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
            .map(|n| n / 1024)
    };
    Some((mib("MemTotal:")?, mib("MemAvailable:")?))
}

#[cfg(target_os = "macos")]
use crate::macos::memory_mib;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory_mib() -> Option<(u64, u64)> {
    None
}

#[derive(Default)]
pub(super) struct Monitor {
    last: Option<(Instant, Budget)>,
}

impl Monitor {
    pub(super) fn refresh(&mut self, cache: &RenderCache<'_>) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|(at, _)| now.duration_since(at) < Duration::from_secs(1))
        {
            return;
        }
        let next = budget(memory_mib());
        if self.last.is_none_or(|(_, current)| current != next) {
            cache.set_raster_budget(next.detail_mib, next.forms_mib);
        }
        self.last = Some((now, next));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_pressure_takes_priority_over_capacity() {
        assert_eq!(budget(Some((16384, 4096))).detail_mib, 108);
        assert_eq!(budget(Some((8192, 4096))).detail_mib, 72);
        assert_eq!(budget(Some((4096, 3072))).detail_mib, 36);
        assert_eq!(budget(Some((32768, 640))).detail_mib, 36);
        assert_eq!(budget(None).forms_mib, 8);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn native_memory_sample_is_plausible() {
        let (total, available) = memory_mib().unwrap();
        assert!(total > 0 && available <= total);
    }
}
