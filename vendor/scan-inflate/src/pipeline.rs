//! Fixed pool for large images. At most one job per reusable Part is in
//! flight. The coordinator connects histories in order, and also emits the
//! pixels in order unless the workers have already consumed them.
//! Workers can inflate the next part while an earlier one is being repaired.
use crate::Part;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, mpsc};

/// Admission of workers to the processor, which the caller may share with
/// other work. Each short job is run between the two calls.
pub trait Gate: Sync {
    fn enter(&self);
    fn leave(&self);
}
struct Admitted<'a>(Option<&'a dyn Gate>);
impl<'a> Admitted<'a> {
    fn new(gate: Option<&'a dyn Gate>) -> Self {
        if let Some(gate) = gate {
            gate.enter();
        }
        Self(gate)
    }
}
impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        if let Some(gate) = self.0 {
            gate.leave();
        }
    }
}

enum Phase {
    Expand,
    Repair,
}
struct Job {
    index: usize,
    phase: Phase,
    part: Part,
}

/// Pending jobs. Repairs go first, as they free a slot sooner and their data
/// is more likely to remain in cache.
#[derive(Default)]
struct Queue {
    jobs: Mutex<(VecDeque<Job>, bool)>,
    ready: Condvar,
}
impl Queue {
    fn send(&self, job: Job) -> Option<()> {
        let mut state = self.jobs.lock().ok()?;
        match job.phase {
            Phase::Expand => state.0.push_back(job),
            Phase::Repair => state.0.push_front(job),
        }
        drop(state);
        self.ready.notify_one();
        Some(())
    }
    fn recv(&self) -> Option<Job> {
        let mut state = self.jobs.lock().ok()?;
        loop {
            if state.1 {
                return None;
            }
            if let Some(job) = state.0.pop_front() {
                return Some(job);
            }
            state = self.ready.wait(state).ok()?;
        }
    }
}
/// Stops all waiting workers when the coordinator leaves, for any reason.
struct Schedule<'a>(&'a Queue);
impl Drop for Schedule<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.jobs.lock() {
            state.1 = true;
        }
        self.0.ready.notify_all();
    }
}

// A callback can panic. Wake the coordinator before unwinding so it never
// waits indefinitely for a missing slot. The scope propagates the panic.
struct Replies(mpsc::Sender<Option<Job>>);
impl Drop for Replies {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.0.send(None);
        }
    }
}

pub(super) fn run(
    parts: Vec<Part>,
    count: usize,
    (threads, ordered, gate): (usize, bool, Option<&dyn Gate>),
    expand: impl Fn(usize, &mut Part) + Sync,
    repair: impl Fn(&mut Part) + Sync,
    mut connect: impl FnMut(&mut Part) -> Option<()>,
    mut emit: impl FnMut(usize, &[Part]) -> Option<()>,
) -> Option<()> {
    let slots = parts.len();
    let queue = Queue::default();
    std::thread::scope(|scope| {
        // On every early return this stops the workers before the implicit joins.
        let schedule = Schedule(&queue);
        let (reply, completed) = mpsc::channel();
        let mut jobs = Vec::new();
        let queue = &queue;
        let expand = &expand;
        let repair = &repair;
        for _ in 0..(threads - 1).min(slots) {
            let sender = reply.clone();
            jobs.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        let replies = Replies(sender);
                        while let Some(mut job) = queue.recv() {
                            let admitted = Admitted::new(gate);
                            match job.phase {
                                Phase::Expand => expand(job.index, &mut job.part),
                                Phase::Repair => repair(&mut job.part),
                            }
                            drop(admitted);
                            if replies.0.send(Some(job)).is_err() {
                                break;
                            }
                        }
                    })
                    .ok()?,
            );
        }
        drop(reply);
        for (index, part) in parts.into_iter().enumerate() {
            queue.send(Job {
                index,
                phase: Phase::Expand,
                part,
            })?;
        }
        // A slot cannot be reused until its previous output was consumed.
        // Unlinked parts are contiguous, as are ordered parts not yet
        // emitted, so an index modulo the number of slots never collides.
        let mut expanded: Vec<_> = (0..slots).map(|_| None).collect();
        let mut repaired: Vec<_> = (0..slots).map(|_| None).collect();
        let (mut link, mut output, mut next) = (0, 0, slots);
        while output < count {
            let job = completed.recv().ok()??;
            let slot = job.index % slots;
            match job.phase {
                Phase::Expand => {
                    expanded[slot] = Some(job);
                    while let Some(mut item) = expanded[link % slots].take() {
                        connect(&mut item.part)?;
                        item.phase = Phase::Repair;
                        queue.send(item)?;
                        link += 1;
                    }
                }
                Phase::Repair => {
                    let mut ready = Some(job);
                    if ordered {
                        repaired[slot] = ready;
                        ready = repaired[output % slots].take();
                    }
                    while let Some(mut item) = ready {
                        emit(item.index, std::slice::from_ref(&item.part))?;
                        output += 1;
                        if next < count {
                            item.index = next;
                            item.phase = Phase::Expand;
                            queue.send(item)?;
                            next += 1;
                        }
                        ready = repaired[output % slots].take();
                    }
                }
            }
        }
        drop(schedule);
        for job in jobs {
            if let Err(panic) = job.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Some(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(panic = "unwind")]
    fn unwind_cannot_strand_a_slot() {
        let outcome = std::panic::catch_unwind(|| {
            let parts = (0..4).map(|_| Part::default()).collect();
            run(
                parts,
                8,
                (4, true, None),
                |_, _| panic!("failed input"),
                |_| (),
                |_| None,
                |_, _| None,
            )
        });
        assert!(outcome.is_err());
    }

    #[test]
    fn a_gate_limits_the_jobs_in_progress() {
        #[derive(Default)]
        struct Turnstile(Mutex<[usize; 2]>, Condvar);
        impl Gate for Turnstile {
            fn enter(&self) {
                let mut state = self.0.lock().unwrap();
                while state[0] == 2 {
                    state = self.1.wait(state).unwrap();
                }
                state[0] += 1;
                state[1] += 1;
            }
            fn leave(&self) {
                self.0.lock().unwrap()[0] -= 1;
                self.1.notify_one();
            }
        }
        let gate = Turnstile::default();
        let running = std::sync::atomic::AtomicUsize::new(0);
        let relaxed = std::sync::atomic::Ordering::SeqCst;
        run(
            (0..6).map(|_| Part::default()).collect(),
            40,
            (7, true, Some(&gate)),
            |_, _| {
                assert!(running.fetch_add(1, relaxed) < 2);
                std::thread::sleep(std::time::Duration::from_micros(200));
                running.fetch_sub(1, relaxed);
            },
            |_| (),
            |_| Some(()),
            |_, _| Some(()),
        )
        .unwrap();
        assert_eq!(*gate.0.lock().unwrap(), [0, 80]);
    }

    #[test]
    fn every_part_is_linked_in_order_and_emitted_once() {
        for (slots, threads, count) in [(4, 4, 4), (4, 3, 29), (9, 5, 40), (3, 8, 31)] {
            for ordered in [true, false] {
                let parts = (0..slots).map(|_| Part::default()).collect();
                let (mut linked, mut seen) = (0, Vec::new());
                run(
                    parts,
                    count,
                    (threads, ordered, None),
                    |index, part| {
                        // Uneven work, so that parts finish out of order.
                        std::thread::sleep(std::time::Duration::from_micros(index as u64 % 5 * 90));
                        part.len = index;
                    },
                    |part| part.checksum = part.len as u32 + 1,
                    |part| {
                        linked += 1;
                        (part.len + 1 == linked).then_some(())
                    },
                    |index, parts| {
                        seen.push(index);
                        (parts[0].checksum as usize == index + 1).then_some(())
                    },
                )
                .unwrap();
                assert!(!ordered || seen.is_sorted());
                seen.sort();
                assert!(seen.into_iter().eq(0..count));
            }
        }
    }
}
