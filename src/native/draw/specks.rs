//! Series largas de marcas diminutas y opacas del mismo color: puntos,
//! segmentos de una fracción de píxel y cuadraditos. Su orden no importa, así
//! que se leen por partes y se reúnen en una sola máscara.
mod reader;
use super::*;
use centollo_raster::{Speck, Specks};
use centollo_syntax::space;
use reader::{Group, Kinds, Reader};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Contenido por delante desde el que compensa preparar la máscara.
pub(super) const LONG: usize = 256 << 10;
/// Marcas que se comprueban antes.
const FIRST: usize = 64;

/// Matriz y diámetro de los puntos, si los hay.
pub(super) type Disk = Option<(Matrix, f64)>;
/// Serie que puede seguir en el bloque siguiente.
pub(super) struct Series {
    mask: Arc<Specks>,
    disk: Disk,
    kinds: Kinds,
    ink: Color,
    /// Marcas ya aceptadas que los hilos aún están añadiendo a la máscara.
    drawing: VecDeque<parallel::Work<()>>,
}
impl Series {
    /// Añade marcas a la máscara sin esperar. Su orden no importa.
    fn draw(&mut self, pool: &mut parallel::Pool, lists: Vec<Vec<Speck>>, threads: usize) {
        let total: usize = lists.iter().map(Vec::len).sum();
        if threads > 1 && total >= 4096 {
            if self.drawing.len() > flow::DEPTH
                && let Some(work) = self.drawing.pop_front()
            {
                work.finish();
            }
            let (mask, parts) = (self.mask.clone(), vec![0..0; lists.len()]);
            let lists = Arc::new(lists);
            let shared = lists.clone();
            let work = pool.start(&Arc::default(), parts, threads, move |i, _| {
                mask.draw(&shared[i]);
                Some(())
            });
            if let Some(work) = work {
                return self.drawing.push_back(work);
            }
            return lists.iter().for_each(|list| self.mask.draw(list));
        }
        lists.iter().for_each(|list| self.mask.draw(list));
    }
    fn wait(&mut self) {
        for work in self.drawing.drain(..) {
            work.finish();
        }
    }
}
/// Bloque de una serie que leen los hilos.
pub(super) struct Marks {
    pub data: Arc<Vec<u8>>,
    pub start: usize,
    ranges: Vec<std::ops::Range<usize>>,
    threads: usize,
    stop: Arc<AtomicBool>,
    work: Option<parallel::Work<Part>>,
}
impl Marks {
    /// Posición que sigue a la última marca repartida.
    pub fn end(&self) -> usize {
        self.ranges.last().map_or(self.start, |range| range.end)
    }
    /// Los hilos dejan de leer lo que falte.
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}
/// Parte ya leída. `used` es el final de su última marca.
#[derive(Default)]
pub(super) struct Part {
    specks: Vec<Speck>,
    count: u64,
    used: usize,
}
fn read(
    bytes: &[u8],
    m: Matrix,
    mask: &Specks,
    kinds: Kinds,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Part {
    let mut part = Part::default();
    let mut input = Reader::new(bytes);
    let mut group = Group::default();
    for i in 1u32.. {
        let more = input.group(m, kinds, &mut group);
        // Casi todas caen sobre otras anteriores.
        group.place(mask, &mut part.specks);
        part.count += group.count;
        if !more || i.is_multiple_of(16) && cancelled() {
            break;
        }
    }
    part.used = input.at;
    part
}

/// Final de la primera marca que termina a partir de `from`.
fn boundary(bytes: &[u8], from: usize) -> Option<usize> {
    let window = &bytes[from..bytes.len().min(from + 512)];
    let ends = |w: &[u8]| space(w[0]) && matches!(w[1], b'S' | b'f' | b'F') && space(w[2]);
    Some(from + window.windows(3).position(ends)? + 3)
}
fn split(bytes: &[u8], base: usize, lanes: usize) -> Option<Vec<std::ops::Range<usize>>> {
    let last = boundary(bytes, bytes.len().checked_sub(512)?)?;
    let mut parts = Vec::with_capacity(lanes);
    let mut start = 0;
    for i in 1..lanes {
        let end = boundary(bytes, last * i / lanes)?;
        if end >= last {
            break;
        }
        parts.push(base + start..base + end);
        start = end;
    }
    parts.push(base + start..base + last);
    Some(parts)
}

impl Draw<'_> {
    /// Tipos de marca que admite el estado actual, según empiece la serie.
    fn speck_kinds(&self, stroke: bool) -> Option<Kinds> {
        let s = &self.state;
        if self.plate.is_some()
            || self.recording.is_some()
            || self.recorded.is_some()
            || !self.active.is_empty()
            || self.pattern_depth != 0
            || !self.visible()
            || self.extracting()
            || self.clip.is_some()
            || !self.path.is_empty()
            || s.composite != Default::default()
            || s.overprint != Default::default()
            || s.colorless
        {
            return None;
        }
        let marking =
            |space: &Option<color::Space>| !space.as_ref().is_some_and(color::Space::non_marking);
        let strokes = s.stroke_pattern.is_none()
            && marking(&s.stroke_space)
            && s.dash.is_empty()
            && s.width > 0.
            && s.stroke_opacity == 1.;
        let fills = s.pattern.is_none() && marking(&s.fill_space);
        // Lo que no pinta puede ir con cualquier color.
        let silent = s.cap != 1;
        let same = s.stroke == s.fill || silent;
        Some(Kinds {
            strokes: strokes && (stroke || same),
            fills: fills && (!stroke || same),
            silent,
        })
    }
    /// Reúne las marcas que siguen. Deja la serie abierta si puede continuar
    /// en el bloque siguiente, y si no la pinta. Devuelve los bytes leídos.
    pub(super) fn specks(
        &mut self,
        pool: &mut parallel::Pool,
        data: &Arc<Vec<u8>>,
        start: usize,
        (stroke, end): (bool, bool),
    ) -> Result<usize> {
        let m = self.state.matrix;
        let bytes = &data[start..];
        let mut series = match self.handoff.series.take() {
            Some(series) => series,
            None => {
                let Some(kinds) = self.speck_kinds(stroke) else {
                    return Ok(0);
                };
                let mut input = Reader::new(bytes);
                if !input.starts(m, kinds, FIRST) {
                    return Ok(0);
                }
                let disk = (kinds.strokes && !kinds.silent).then_some((m, self.state.width));
                // La máscara de la zona anterior ya está vacía.
                let mask = match self.handoff.mask.take() {
                    Some((mask, other)) if other == disk && self.canvas.accepts(&mask) => mask,
                    _ => match self.canvas.specks(disk) {
                        Some(mask) => Arc::new(mask),
                        None => return Ok(0),
                    },
                };
                self.end_row(pool)?;
                Series {
                    mask,
                    disk,
                    kinds,
                    drawing: VecDeque::new(),
                    ink: if stroke && !kinds.silent {
                        self.state.stroke
                    } else {
                        self.state.fill
                    },
                }
            }
        };
        let mut used = 0;
        let mut whole = true;
        if let Some(mut marks) = self.read_marks(pool, &series, data, start) {
            (used, whole) = self.place_marks(pool, &mut series, &mut marks)?;
        }
        // El resto es menor que una parte. Lo último puede estar a medias.
        if whole {
            let stop = self.cancelled.as_ref();
            let rest = read(&bytes[used..], m, &series.mask, series.kinds, stop);
            series.mask.draw(&rest.specks);
            self.count(rest.count)?;
            used += rest.used;
            whole = bytes.len() - used < 512;
        }
        if whole && !end {
            self.handoff.series = Some(series);
        } else {
            self.end_series(series)?;
        }
        Ok(used)
    }
    /// Pinta la máscara de una serie terminada y la guarda para la siguiente.
    fn end_series(&mut self, mut series: Series) -> Result<()> {
        series.wait();
        let _stage = stage(Stage::Fill);
        self.canvas.set_composite(self.state.composite.clone())?;
        self.canvas.emit_specks(&series.mask, series.ink)?;
        self.handoff.mask = Some((series.mask, series.disk));
        Ok(())
    }
    /// Reparte un bloque de la serie sin esperarlo.
    fn read_marks(
        &self,
        pool: &mut parallel::Pool,
        series: &Series,
        data: &Arc<Vec<u8>>,
        start: usize,
    ) -> Option<Marks> {
        let bytes = &data[start..];
        let threads = self.lanes().min(bytes.len() >> 16).max(1);
        let parts = split(bytes, start, (6 * threads).min(bytes.len() >> 15).max(1))?;
        let (mask, kinds, m) = (series.mask.clone(), series.kinds, self.state.matrix);
        let cancelled = self.cancelled.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let useless = stop.clone();
        let work = pool.start(data, parts.clone(), threads, move |_, bytes| {
            let end = || useless.load(Relaxed) || cancelled();
            Some(read(bytes, m, &mask, kinds, &end))
        });
        Some(Marks {
            data: data.clone(),
            start,
            ranges: parts,
            threads,
            stop,
            work,
        })
    }
    /// Espera un bloque y añade sus marcas a la máscara. Devuelve los bytes
    /// leídos y si no contenía nada más.
    fn place_marks(
        &mut self,
        pool: &mut parallel::Pool,
        series: &mut Series,
        marks: &mut Marks,
    ) -> Result<(usize, bool)> {
        let found = marks.work.take().and_then(parallel::Work::finish);
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        // Una parte solo vale si las anteriores se han leído enteras.
        let (mut used, mut whole) = (0, false);
        let mut lists = Vec::with_capacity(marks.ranges.len());
        for (part, range) in found.into_iter().flatten().zip(&marks.ranges) {
            whole = part.used == range.len();
            self.count(part.count)?;
            used = range.start - marks.start + part.used;
            lists.push(part.specks);
            if !whole {
                break;
            }
        }
        series.draw(pool, lists, marks.threads);
        Ok((used, whole))
    }
    /// Reparte el bloque siguiente de la serie abierta.
    pub(super) fn marks_ahead(
        &self,
        pool: &mut parallel::Pool,
        data: &Arc<Vec<u8>>,
        start: usize,
    ) -> Option<Marks> {
        let series = self.handoff.series.as_ref()?;
        (data.len() - start >= LONG && self.lanes() > 1)
            .then(|| self.read_marks(pool, series, data, start))?
    }
    /// Añade las marcas de un bloque adelantado. Si no llega a su final, la
    /// serie termina ahí. Devuelve los bytes leídos.
    pub(super) fn settle_marks(
        &mut self,
        pool: &mut parallel::Pool,
        marks: &mut Marks,
    ) -> Result<usize> {
        let Some(mut series) = self.handoff.series.take() else {
            return Ok(0);
        };
        let (used, whole) = self.place_marks(pool, &mut series, marks)?;
        if whole {
            self.handoff.series = Some(series);
        } else {
            self.end_series(series)?;
        }
        Ok(used)
    }
    fn count(&mut self, operations: u64) -> Result<()> {
        self.stats.operations += operations;
        if self.stats.operations > self.doc.options().operations {
            return Err(Error::Limit("operaciones"));
        }
        Ok(())
    }
}
