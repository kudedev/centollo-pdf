//! Pintura del trazado en curso y de los sombreados sueltos.
use super::*;
// `color` es aquí la familia de operadores de color, no el módulo del motor.
use crate::native::color::Space;

impl Draw<'_> {
    /// `n`, `f`, `F`, `f*`, `B`, `B*`, `b`, `b*`, `S` y `s`: pinta el trazado, lo
    /// deja como recorte si lo pidió `W` y lo vacía.
    pub(super) fn paint_path(&mut self, op: &[u8], visible: bool) -> Result<()> {
        if matches!(op, b"s" | b"b" | b"b*") {
            self.path.close()?
        }
        if self.recorded.is_some() {
            if self
                .state
                .fill_space
                .as_ref()
                .is_some_and(Space::non_marking)
                || self
                    .state
                    .stroke_space
                    .as_ref()
                    .is_some_and(Space::non_marking)
            {
                return Err(patterns::FALLBACK);
            }
            return self.record(op);
        }
        let state = &self.state;
        let fill = visible
            && !matches!(op, b"n" | b"S" | b"s")
            && !state.fill_space.as_ref().is_some_and(Space::non_marking);
        let stroke = visible && !matches!(op, b"n" | b"f" | b"F" | b"f*");
        let combined = fill
            && stroke
            && state.stroke_opacity < 1.
            && !state.composite.alpha_is_shape
            && state.pattern.is_none()
            && state.stroke_pattern.is_none()
            && self.plate.is_none()
            && !state.stroke_space.as_ref().is_some_and(Space::non_marking)
            && state
                .overprint
                .composite(state.composite.clone(), true)
                .blend
                == state
                    .overprint
                    .composite(state.composite.clone(), false)
                    .blend;
        if combined {
            let _stage = stage(Stage::Stroke);
            self.canvas.fill_stroke(
                &self.path,
                state
                    .overprint
                    .ink(state.fill, state.composite.blend, false),
                op.ends_with(b"*"),
                state
                    .overprint
                    .ink(state.stroke, state.composite.blend, true),
                state.stroke_opacity,
                &state.stroke_style(),
            )?;
        }
        if fill && !combined {
            if self.state.pattern.is_none() && self.plate.as_ref().is_some_and(|p| p.omit(false)) {
                // Una tinta ajena con sobreimpresión conserva el fondo.
            } else if let Some(pattern) = self.state.pattern.clone() {
                self.pattern(&pattern, op.ends_with(b"*"))?
            } else {
                let _stage = stage(Stage::Fill);
                // Al llegar al relleno de una trama larga pueden haber
                // terminado los productores. Tomar solo los puestos libres
                // y devolverlos incluso si se cancela el dibujo.
                let workers = self.canvas.workers();
                let seat = self
                    .handoff
                    .share
                    .as_ref()
                    .filter(|share| share.shared() && self.path.bytes() >= limits::PATH)
                    .map(|share| share.claim());
                if let Some(seat) = &seat {
                    self.canvas.set_threads(1 + seat.1);
                }
                let painted = self.canvas.fill_ink_with_cancel(
                    &self.path,
                    self.state
                        .overprint
                        .ink(self.state.fill, self.state.composite.blend, false),
                    op.ends_with(b"*"),
                    self.cancelled.as_ref(),
                );
                if seat.is_some() {
                    self.canvas.set_threads(workers);
                }
                painted?
            }
        }
        if stroke && !combined {
            self.stroke()?
        }
        if let Some(odd) = self.clip.take() {
            let _stage = stage(Stage::Clip);
            self.canvas.clip(&self.path, odd)?
        }
        self.path.clear();
        Ok(())
    }
    /// `sh`: pinta un sombreado sobre todo el recorte.
    pub(super) fn shade(&mut self, a: &[Value], res: &Dict, m: Matrix) -> Result<()> {
        let objects = self.memory.resolve(self.doc, res.req("Shading")?)?;
        let v = objects
            .dict()?
            .get(only(a)?.name()?)
            .ok_or(Error::Pdf("sombreado"))?;
        self.paint_shading(v, m, false)
    }
}
