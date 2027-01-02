//! Series de rellenos o de marcas de un flujo largo. Mientras se pinta un
//! bloque, los hilos ya analizan los siguientes. Se supone que la serie
//! continúa: si un bloque se corta antes, se descartan los posteriores y se
//! vuelven a leer en orden.
use super::geometry::Sheet;
use super::specks::Marks;
use super::*;
use std::collections::VecDeque;
use std::sync::Arc;

/// Bloques analizados o en análisis que pueden esperar.
pub(super) const DEPTH: usize = 2;
/// Los de un tipo de bloque. Los recortes ocupan muchas veces su texto y se
/// tarda más en pintarlos que en prepararlos.
pub(super) fn depth(clips: bool) -> usize {
    if clips { 1 } else { DEPTH }
}
/// Texto que merece otra parte del mismo bloque.
const LEFT: usize = 512 << 10;
/// Veces que se admite volver atrás en los rellenos de una página.
const BREAKS: u32 = 3;

enum Task {
    Fills(Sheet),
    Marks(Marks),
}
impl Task {
    fn start(&self) -> usize {
        match self {
            Self::Fills(sheet) => sheet.start,
            Self::Marks(marks) => marks.start,
        }
    }
    /// Posición desde la que sigue el bloque siguiente.
    fn end(&self) -> usize {
        match self {
            Self::Fills(sheet) => sheet.end(),
            Self::Marks(marks) => marks.end(),
        }
    }
    fn depth(&self) -> usize {
        match self {
            Self::Fills(sheet) => sheet.depth(),
            Self::Marks(_) => DEPTH,
        }
    }
    fn stop(&self) {
        match self {
            Self::Fills(sheet) => sheet.stop(),
            Self::Marks(marks) => marks.stop(),
        }
    }
    fn data(self) -> Arc<Vec<u8>> {
        match self {
            Self::Fills(sheet) => sheet.data,
            Self::Marks(marks) => marks.data,
        }
    }
}
#[derive(Default)]
pub(super) struct Flow {
    pending: VecDeque<Task>,
    /// Bloques ya pintados, para no volver a pedir su memoria.
    spare: Vec<Vec<u8>>,
    /// El bloque anterior era de rellenos y se ha repartido entero.
    open: bool,
    breaks: u32,
}
impl Flow {
    /// Si hay recortes pendientes de pintar, que van antes que analizar otros.
    pub fn clipping(&self) -> bool {
        self.pending.front().is_some_and(|task| task.depth() == 1)
    }
    /// Anota que una serie de rellenos llega al final del bloque.
    pub fn reached_the_end(&mut self) {
        self.open = self.breaks < BREAKS;
    }
    /// Olvida lo pendiente tras un error. Los hilos dejan de analizarlo.
    pub fn abandon(&mut self) {
        self.pending.drain(..).for_each(|task| task.stop());
        self.open = false;
    }
}

impl Draw<'_> {
    /// Reparte un bloque sin esperar a los anteriores, en varias partes si
    /// ocupa mucho una vez analizado. `tail` se queda con lo que sigue al último
    /// relleno repartido. Devuelve `false` si hay que interpretarlo:
    /// entonces ya no queda nada pendiente y empieza en `start`.
    pub(super) fn follow(
        &mut self,
        tail: &mut Arc<Vec<u8>>,
        start: &mut usize,
        args: &mut Vec<Value>,
        res: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<bool> {
        loop {
            let fills = std::mem::take(&mut self.handoff.flow.open);
            if !(fills || self.handoff.series.is_some()) || !args.is_empty() {
                return Ok(false);
            }
            let task = if fills {
                self.sheet(pool, tail, *start, true).map(Task::Fills)
            } else {
                self.marks_ahead(pool, tail, *start).map(Task::Marks)
            };
            let Some(task) = task else {
                self.catch_up(tail, start, args, res, pool)?;
                return Ok(false);
            };
            let mut rest = self.handoff.flow.spare.pop().unwrap_or_default();
            rest.clear();
            rest.extend_from_slice(&tail[task.end()..]);
            *tail = Arc::new(rest);
            *start = 0;
            let depth = task.depth();
            self.handoff.flow.pending.push_back(task);
            self.handoff.flow.open = fills;
            if self.handoff.flow.pending.len() > depth {
                self.settle_task(tail, start, args, res, pool)?;
            }
            // Lo que falta para otra parte llega con el bloque siguiente.
            if !self.handoff.flow.open || tail.len() < LEFT {
                return Ok(true);
            }
        }
    }
    /// Pinta todo lo pendiente.
    pub(super) fn catch_up(
        &mut self,
        tail: &mut Arc<Vec<u8>>,
        start: &mut usize,
        args: &mut Vec<Value>,
        res: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<()> {
        while !self.handoff.flow.pending.is_empty() {
            self.settle_task(tail, start, args, res, pool)?;
        }
        self.handoff.flow.open = false;
        self.handoff.flow.spare.clear();
        Ok(())
    }
    fn settle_task(
        &mut self,
        tail: &mut Arc<Vec<u8>>,
        start: &mut usize,
        args: &mut Vec<Value>,
        res: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<()> {
        let Some(mut task) = self.handoff.flow.pending.pop_front() else {
            return Ok(());
        };
        let mut from = task.start()
            + match &mut task {
                Task::Fills(sheet) => {
                    let batch = self.paint_sheet(pool, sheet);
                    if let Some(share) = &self.handoff.share {
                        // Por si no llegó a pintar nada.
                        share.release();
                    }
                    batch?.used
                }
                Task::Marks(marks) => self.settle_marks(pool, marks)?,
            };
        if from == task.end() {
            if let Ok(data) = Arc::try_unwrap(task.data())
                && self.handoff.flow.spare.len() < DEPTH
            {
                self.handoff.flow.spare.push(data);
            }
            return Ok(());
        }
        // Lo que ya se había repartido se interpreta en su orden, cada bloque
        // hasta donde empieza el siguiente.
        self.handoff.flow.breaks += u32::from(matches!(task, Task::Fills(_)));
        let later: Vec<_> = self.handoff.flow.pending.drain(..).collect();
        later.iter().for_each(Task::stop);
        let mut carry = Vec::new();
        for (i, task) in std::iter::once(task).chain(later).enumerate() {
            if i > 0 {
                from = task.start();
            }
            // El delimitador que sigue a un relleno también empieza el siguiente.
            let end = task.end();
            let bytes = task.data();
            let stop = bytes.len().min(end + 1);
            carry.extend_from_slice(&bytes[from..stop]);
            let end = carry.len() - (stop - end);
            drop(bytes);
            let data = Arc::new(std::mem::take(&mut carry));
            let read = self.feed(&data, 0, args, res, false, pool)?;
            carry.extend_from_slice(&data[read.min(end)..end]);
        }
        self.handoff.flow.open = false;
        if !carry.is_empty() {
            carry.extend_from_slice(&tail[*start..]);
            *tail = Arc::new(carry);
            *start = 0;
        }
        Ok(())
    }
}
