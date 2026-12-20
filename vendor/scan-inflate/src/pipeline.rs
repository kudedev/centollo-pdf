//! Fixed pool for large images. At most one job per reusable Part is in
//! flight. The coordinator connects histories and emits pixels in order.
//! Workers can inflate the next part while an earlier one is being repaired.
use crate::Part;
use std::sync::{Mutex, mpsc};

enum Phase {
    Expand,
    Repair,
}
struct Job {
    index: usize,
    phase: Phase,
    part: Part,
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
    threads: usize,
    expand: impl Fn(usize, &mut Part) + Sync,
    mut connect: impl FnMut(&mut Part) -> Option<()>,
    mut emit: impl FnMut(&[Part]) -> Option<()>,
) -> Option<()> {
    let slots = parts.len();
    let (producer, work) = mpsc::channel::<Job>();
    let work = Mutex::new(work);
    std::thread::scope(|scope| {
        // Own the last work sender inside the scope. On every early return
        // dropping it stops all waiting workers before the implicit joins.
        let schedule = producer;
        let (reply, completed) = mpsc::channel();
        let mut jobs = Vec::new();
        let work = &work;
        let expand = &expand;
        for _ in 0..(threads - 1).min(slots) {
            let sender = reply.clone();
            jobs.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        let replies = Replies(sender);
                        loop {
                            let Ok(mut job) = work.lock().unwrap().recv() else {
                                break;
                            };
                            match job.phase {
                                Phase::Expand => expand(job.index, &mut job.part),
                                Phase::Repair => job.part.repair(),
                            }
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
            schedule
                .send(Job {
                    index,
                    phase: Phase::Expand,
                    part,
                })
                .ok()?;
        }
        // A slot cannot be reused until its previous output was consumed.
        let mut expanded: Vec<_> = (0..slots).map(|_| None).collect();
        let mut repaired: Vec<_> = (0..slots).map(|_| None).collect();
        let (mut link, mut output) = (0, 0);
        while output < count {
            let job = completed.recv().ok()??;
            let slot = job.index % slots;
            match job.phase {
                Phase::Expand => {
                    expanded[slot] = Some(job);
                    while let Some(mut item) = expanded[link % slots].take() {
                        connect(&mut item.part)?;
                        item.phase = Phase::Repair;
                        schedule.send(item).ok()?;
                        link += 1;
                    }
                }
                Phase::Repair => {
                    repaired[slot] = Some(job);
                    while let Some(mut item) = repaired[output % slots].take() {
                        emit(std::slice::from_ref(&item.part))?;
                        item.index += slots;
                        if item.index < count {
                            item.phase = Phase::Expand;
                            schedule.send(item).ok()?;
                        }
                        output += 1;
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
                4,
                |_, _| panic!("failed input"),
                |_| None,
                |_| None,
            )
        });
        assert!(outcome.is_err());
    }
}
