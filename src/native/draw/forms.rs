//! Caché por renderizador para formularios vectoriales opacos.
//! Las entradas contienen marcas ordenadas dentro de cada subfila.
//! No almacenan el fondo ni los recursos de la página.
use super::*;
use centollo_raster::Fills;
use std::collections::VecDeque;

// Los operadores admitidos solo dependen de la transformación, del
// color inicial y del contenido del propio formulario. Un nombre de
// recurso podría significar algo distinto en cada página.
pub(super) fn independent(op: &[u8], args: &[Value]) -> bool {
    match op {
        b"q" | b"Q" | b"cm" | b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" | b"g" | b"rg"
        | b"k" | b"f" | b"F" | b"f*" | b"n" => true,
        b"cs" => {
            matches!(args,[Value::Name(k)] if matches!(k.as_slice(),b"DeviceRGB"|b"DeviceGray"|b"DeviceCMYK"))
        }
        b"sc" | b"scn" => args.iter().all(|v| matches!(v, Value::Num(_))),
        _ => false,
    }
}
struct Entry {
    id: Id,
    matrix: Matrix,
    ink: Color,
    operations: u64,
    fills: Fills,
}
impl Entry {
    fn cost(&self) -> usize {
        self.fills.bytes() + 4 * size_of::<Self>()
    }
}

#[derive(Default)]
pub(crate) struct Forms {
    items: VecDeque<Entry>,
    checked: Option<Id>,
    pub(crate) bytes: usize,
    #[cfg(feature = "fonts")]
    pub(super) fonts: super::super::text::FontCache,
}

impl Draw<'_> {
    pub(super) fn can_batch(&self) -> bool {
        self.active.is_empty() || (self.handoff.form && self.active.len() == 1)
    }

    pub(super) fn form(&mut self, id: Id, resources: &Dict) -> Result<()> {
        if self.active.len() == 1
            && self.forms.checked != Some(id)
            && self.recorded.is_none()
            && self.pattern_depth == 0
            && !self.extracting()
            && self.visible()
            && self.state.composite == Default::default()
            && self.state.stroke_opacity == 1.
            && resources.opt("XObject").is_some()
        {
            self.check_copies(id)?;
            self.forms.checked = Some(id);
        }
        let max = self.doc.options().form_capacity();
        if self.handoff.form
            || max < 4 * size_of::<Entry>()
            || self.active.len() != 1
            || self.extracting()
            || self.recorded.is_some()
            || self.state.pattern.is_some()
            || self.state.fill_space.is_some()
            || self.state.composite != Default::default()
            || !self.visible()
            || self.pattern_depth != 0
        {
            return self.execute(&[id], resources);
        }
        let matrix = self.state.matrix;
        let ink = self.state.fill;
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        let start = self.stats.operations;
        if let Some(i) = self.forms.items.iter().position(|v| {
            v.id == id && v.matrix == matrix && v.ink == ink && self.canvas.replay_fills(&v.fills)
        }) {
            let entry = self.forms.items.remove(i).unwrap();
            self.stats.operations = start
                .checked_add(entry.operations)
                .ok_or(Error::Limit("operaciones"))?;
            self.forms.items.push_front(entry);
            if self.stats.operations > self.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            self.stats.form_hits += 1;
            return Ok(());
        }
        let limit = max - 4 * size_of::<Entry>();
        let Some(cursor) = self.canvas.begin_fills(limit) else {
            return self.execute(&[id], resources);
        };
        self.pure_fills = true;
        self.execute(&[id], resources)?;
        if std::mem::take(&mut self.pure_fills)
            && let Some(fills) = self.canvas.end_fills(cursor, limit)
        {
            let entry = Entry {
                id,
                matrix,
                ink,
                operations: self.stats.operations - start,
                fills,
            };
            let cost = entry.cost();
            while self.forms.items.len() >= 64 || self.forms.bytes + cost > max {
                self.forms.bytes -= self.forms.items.pop_back().unwrap().cost();
            }
            self.forms.bytes += cost;
            self.forms.items.push_front(entry);
        }
        Ok(())
    }
}
