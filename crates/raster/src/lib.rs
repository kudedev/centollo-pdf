//! Rasterizador en coordenadas locales de la superficie, sin tipos PDF.
#![forbid(unsafe_code)]
mod batch;
mod blend;
mod specks;
mod stripes;
pub use batch::{GeometryBatch, Projection, Scratch};
pub use specks::{Speck, Specks};
mod blit;
pub use blend::{Blend, Composite};
pub use clip::Clip;
mod boxes;
mod clip;
mod density;
mod monotone;
mod mosaic;
mod queue;
mod runs;
pub use mosaic::{Piece, Texture, Veil, Window, mosaic};
pub use runs::{Fills, RunStart};
use runs::{Runs, mean};
mod stroke;
mod texture;
mod twin;
mod winding;
pub use stroke::{Faint, Stroke};
mod matrix;
pub use matrix::Matrix;
mod path;
pub use path::{Outline, Path};
mod crossings;
use crossings::{Crossings, Row, Span};
mod canvas;
pub use canvas::Canvas;
use canvas::first_sample;
mod fill;
use fill::{mix, paint};
mod dabs;
pub use dabs::Dab;
mod background;
use background::{expose, reveal};
mod finish;
use std::sync::Arc;
pub type Point = [f64; 2];
pub type Color = [u8; 3];
pub type Ink = [f32; 3];
/// `v.round() as u8`, que en x86-64 sin SSE4.1 llama a la biblioteca matemática
/// por cada canal. Con el mayor número menor que ½, la suma solo alcanza el
/// entero siguiente cuando la parte decimal llega a ½.
#[inline]
pub fn byte(v: f32) -> u8 {
    (v + 0.5f32.next_down()) as u8
}
/// Lo mismo con doble precisión.
#[inline]
pub fn byte64(v: f64) -> u8 {
    (v + 0.5f64.next_down()) as u8
}
/// Búfer de ceros. El sistema entrega esa memoria ya limpia y cada hilo
/// estrena la de su banda. Rellenarla aquí la recorrería entera en uno solo.
pub fn zeroed<T: Copy + Default>(count: usize) -> Result<Vec<T>> {
    Vec::<T>::new()
        .try_reserve_exact(count)
        .map_err(|_| Limit)?;
    Ok(vec![T::default(); count])
}
/// Reparte filas completas entre hilos, incluido el actual. `run` recibe el
/// número de la primera fila de su banda.
pub fn bands<T: Send>(
    threads: usize,
    width: usize,
    data: &mut [T],
    run: impl Fn(usize, &mut [T]) + Sync,
) {
    // Con menos elementos, crear un hilo cuesta más que el trabajo.
    let jobs = threads.min(data.len() / 65536);
    if jobs <= 1 {
        return run(0, data);
    }
    let rows = (data.len() / width).div_ceil(jobs);
    let run = &run;
    std::thread::scope(|scope| {
        let mut bands = data.chunks_mut(rows * width).enumerate();
        let first = bands.next();
        for (i, band) in bands {
            scope.spawn(move || run(i * rows, band));
        }
        if let Some((_, band)) = first {
            run(0, band)
        }
    });
}
/// Reparte elementos entre hilos, incluido el actual. Cada uno pide el
/// siguiente cuando termina, así que admite núcleos y trabajos desiguales.
pub(crate) fn share<I: Iterator + Send>(
    threads: usize,
    items: I,
    run: impl Fn(&mut dyn FnMut() -> Option<I::Item>) + Sync,
) {
    share_with(threads, None, items, run);
}

/// Recordar la primera cancelación, aunque la señal no sea permanente.
fn share_cancellable<I: Iterator + Send>(
    threads: usize,
    items: I,
    stop: &(dyn Fn() -> bool + Sync),
    run: impl Fn(&mut dyn FnMut() -> Option<I::Item>) + Sync,
) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let cancelled = AtomicBool::new(false);
    share(threads, items, |next| {
        run(&mut || {
            if cancelled.load(Relaxed) || stop() {
                cancelled.store(true, Relaxed);
                None
            } else {
                next()
            }
        });
    });
    if cancelled.into_inner() {
        Err(Cancelled)
    } else {
        Ok(())
    }
}
/// Puestos que un reparto comparte con otros trabajos.
pub trait Crew: Sync {
    /// Ejecuta `work` en cuanto haya un puesto libre. Deja de esperar si
    /// `left` indica que ya no queda nada.
    fn join(&self, left: &dyn Fn() -> bool, work: &mut dyn FnMut());
    /// Ya han pedido puesto todos los hilos del reparto.
    fn ready(&self);
    /// Quienes esperan deben volver a consultar `left`.
    fn done(&self);
}
/// Como `share`, pero los demás hilos piden puesto. El actual ya tiene el suyo.
pub(crate) fn share_with<I: Iterator + Send>(
    threads: usize,
    crew: Option<&dyn Crew>,
    items: I,
    run: impl Fn(&mut dyn FnMut() -> Option<I::Item>) + Sync,
) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let items = std::sync::Mutex::new(items);
    let left = AtomicBool::new(true);
    let work = || {
        run(&mut || {
            let item = items.lock().ok()?.next();
            if item.is_none() {
                left.store(false, Relaxed);
            }
            item
        })
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(|| match crew {
                Some(crew) => crew.join(&|| left.load(Relaxed), &mut || work()),
                None => work(),
            });
        }
        if let Some(crew) = crew {
            crew.ready();
        }
        work();
        if let Some(crew) = crew {
            crew.done();
        }
    });
}
fn rounded(c: Ink) -> Color {
    c.map(byte)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Limit,
    Geometry,
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Failure>;
use Failure::*;

#[cfg(test)]
mod tests {
    #[test]
    fn bytes_round_like_the_library() {
        let near = |center: f64| {
            let (mut low, mut high) = (center, center);
            let (mut below, mut above) = (center as f32, center as f32);
            for _ in 0..40 {
                for v in [low, high, -low] {
                    assert_eq!(super::byte64(v), v.round() as u8, "{v:e}");
                }
                for v in [below, above, -below] {
                    assert_eq!(super::byte(v), v.round() as u8, "{v:e}");
                }
                (low, high) = (low.next_down(), high.next_up());
                (below, above) = (below.next_down(), above.next_up());
            }
        };
        // Alrededor de cada entero y de cada mitad.
        for k in 0..=520 {
            near(f64::from(k) / 2.);
        }
        for v in [
            f64::NAN,
            f64::INFINITY,
            1e300,
            f64::MIN_POSITIVE,
            8.4e6,
            1e10,
        ] {
            near(v);
        }
        for i in 0..200_000 {
            let v = f64::from(i) * 255. / 199_999.;
            assert_eq!(super::byte64(v), v.round() as u8, "{v:e}");
            assert_eq!(super::byte(v as f32), (v as f32).round() as u8, "{v:e}");
        }
    }
    #[test]
    fn bands_cover_every_row_once() {
        for (width, height) in [(1, 200_000), (613, 331), (70_000, 3), (7, 9), (5, 0)] {
            for threads in [1, 3, 8] {
                let mut data = vec![usize::MAX; width * height];
                super::bands(threads, width, &mut data, |first, band| {
                    assert_eq!(band.len() % width, 0);
                    for (i, v) in band.iter_mut().enumerate() {
                        assert_eq!(*v, usize::MAX);
                        *v = first * width + i
                    }
                });
                assert!(data.iter().copied().eq(0..width * height));
            }
        }
    }
}
