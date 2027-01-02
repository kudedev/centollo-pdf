//! Objetos de texto: su estado, su posición y la muestra de cadenas.
use super::*;
// `color` es aquí la familia de operadores de color, no el módulo del motor.
use crate::native::color::Space;

impl Draw<'_> {
    /// De `BT` a `"`. Los glifos de una fuente Type 3 son contenido y se
    /// pintan como tal.
    pub(super) fn text(
        &mut self,
        op: &[u8],
        a: &[Value],
        res: &Dict,
        m: Matrix,
        visible: bool,
    ) -> Result<()> {
        let recover = self.doc.preview() && !self.extracting();
        let t = &mut self.state.text;
        match op {
            b"BT" => {
                t.line = Matrix::default();
                t.cursor = t.line;
                t.open = true
            }
            b"ET" => {
                t.open = false;
                self.fonts.end(self.canvas)?;
                if visible && let Some(s) = &mut self.fonts.extracted {
                    s.content.push('\n')
                }
            }
            // Un tamaño suelto no selecciona ni sustituye una fuente.
            b"Tf" if recover && matches!(a, [Value::Num(_)]) => {}
            b"Tf" => {
                let [font, size] = a else {
                    return Err(Error::Pdf("Tf"));
                };
                t.size = size.number()?;
                t.font = Some(self.fonts.select(self.doc, res, font.name()?)?);
            }
            b"Td" | b"TD" => {
                let [x, y] = nums(a)?;
                if op == b"TD" {
                    t.lead = -y
                }
                t.next(x, y)
            }
            b"Tm" => {
                t.line = Matrix(nums(a)?);
                t.cursor = t.line
            }
            b"T*" => t.next(0., -t.lead),
            b"Tw" => t.word = only(a)?.number()?,
            b"Tc" => t.spacing = only(a)?.number()?,
            b"Ts" => t.rise = only(a)?.number()?,
            b"Tz" => t.horizontal = only(a)?.number()? / 100.,
            b"Tr" => t.mode = only(a)?.uint()?,
            b"TL" => t.lead = only(a)?.number()?,
            _ => {
                if op == b"'" || op == b"\"" {
                    t.next(0., -t.lead)
                }
                let value = if op == b"\"" {
                    let [word, spacing, value] = a else {
                        return Err(Error::Pdf("espaciado"));
                    };
                    t.word = word.number()?;
                    t.spacing = spacing.number()?;
                    value
                } else {
                    only(a)?
                };
                // Un TJ de ajustes sin glifos puede preceder a la
                // primera fuente. Sin tamaño no aporta avance ni tinta.
                if recover
                    && t.font.is_none()
                    && t.size == 0.
                    && matches!(value, Value::Array(items) if items.iter().all(|v|matches!(v,Value::Num(_))))
                {
                    return Ok(());
                }
                let saved_mode = t.mode;
                // Conservar el avance y el recorte aunque no se deposite tinta.
                if self.plate.as_ref().is_some_and(|p| p.omit(false))
                    || self
                        .state
                        .fill_space
                        .as_ref()
                        .is_some_and(Space::non_marking)
                {
                    t.mode = match saved_mode {
                        0 | 4 => saved_mode + 3,
                        2 | 6 => saved_mode - 1,
                        _ => saved_mode,
                    };
                }
                if let Some(font) = t.font.and_then(|id| self.fonts.programs.get(&id)).cloned() {
                    t.mode = saved_mode;
                    if self.plate.is_some() {
                        return Err(Error::Unsupported("Type3 en plancha"));
                    }
                    return self.show_programs(&font, value, res);
                }
                // Pedir los contornos sin depositar el relleno plano.
                // El modo de trazo también conserva el recorte de texto.
                let fill_pattern = self
                    .state
                    .pattern
                    .clone()
                    .filter(|_| visible && t.mode.is_multiple_of(2) && t.mode <= 6);
                let stroke = visible && matches!(t.mode, 1 | 2 | 5 | 6);
                if fill_pattern.is_some() {
                    t.mode = (t.mode & 4) | 1;
                }
                let show = stage(Stage::Text);
                let shown = self.fonts.show(
                    t,
                    value,
                    m,
                    self.state
                        .overprint
                        .ink(self.state.fill, self.state.composite.blend, false),
                    self.canvas,
                    visible,
                );
                show.end();
                t.mode = saved_mode;
                shown?;
                if fill_pattern.is_some() || stroke {
                    let glyphs = self.fonts.take_path();
                    if glyphs.current().is_ok() {
                        let saved = std::mem::replace(&mut self.path, glyphs);
                        if let Some(pattern) = fill_pattern {
                            self.pattern(&pattern, false)?;
                        }
                        if stroke {
                            self.stroke()?;
                        }
                        self.path = saved;
                    }
                }
            }
        }
        Ok(())
    }
}
