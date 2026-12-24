use super::*;
use crate::native::text::type3::Programs;

impl Draw<'_> {
    pub(super) fn show_programs(
        &mut self,
        font: &Programs,
        value: &Value,
        res: &Dict,
    ) -> Result<()> {
        let t = self.state.text.clone();
        let base = self.state.matrix.concat(t.cursor);
        let items = match value {
            Value::Array(a) => a.as_slice(),
            _ => std::slice::from_ref(value),
        };
        let mut x = 0.;
        for item in items {
            if let Value::Num(adjust) = item {
                x -= adjust * t.size * t.horizontal / 1000.;
                continue;
            }
            let Value::Bytes(bytes) = item else {
                return Err(Error::Pdf("cadena Type 3"));
            };
            for code in bytes {
                if (self.cancelled)() {
                    return Err(Error::Cancelled);
                }
                let ch = &font.chars[usize::from(*code)];
                let transform =
                    base.concat(Matrix([t.size * t.horizontal, 0., 0., t.size, x, t.rise]));
                if self.visible() {
                    if let Some(text) = &mut self.fonts.extracted {
                        text.record(
                            &ch.text,
                            self.fonts.marked.iter_mut().flatten().next(),
                            ch.width,
                            transform,
                        )?;
                    } else if let Some(id) = ch.id
                        && !matches!(t.mode, 3 | 7)
                    {
                        let matrix = transform.concat(font.matrix);
                        let res = font.resources.as_ref().unwrap_or(res);
                        let drawn = self.once(Some(id), |draw| draw.character(id, matrix, res));
                        if drawn.is_err() {
                            self.forgive(drawn)?;
                        }
                    }
                }
                x += (ch.width * t.size + t.spacing + if *code == 32 { t.word } else { 0. })
                    * t.horizontal;
            }
        }
        self.state.text.cursor = t.cursor.concat(Matrix([1., 0., 0., 1., x, 0.]));
        Ok(())
    }
    fn character(&mut self, id: Id, transform: Matrix, res: &Dict) -> Result<()> {
        // Cortar únicamente la llamada cíclica. Los demás glifos del
        // texto conservan su avance y su programa.
        if self.doc.0.preview && self.active.contains(&id) {
            return Ok(());
        }
        if self.active.len() >= 32 || self.active.contains(&id) {
            return Err(Error::Limit("recursión Type 3"));
        }
        let clip = self.canvas.save_clip();
        let mut child = setup(
            self.doc,
            transform,
            self.canvas,
            self.cancelled,
            self.stats,
            self.memory,
        );
        child.active = self.active.clone();
        child.active.insert(id);
        child.state = self.state.clone();
        child.state.matrix = transform;
        child.charproc = Some(false);
        let mut drawn = child.execute(&[id], res);
        if drawn.is_ok() && child.charproc != Some(true) && !child.tolerant() {
            drawn = Err(Error::Pdf("métricas Type 3 ausentes"));
        }
        self.canvas.restore_clip(clip)?;
        self.canvas.set_composite(self.state.composite.clone())?;
        drawn
    }
}
