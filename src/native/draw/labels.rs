//! Etiquetas autónomas con una sola cadena de texto. Si una etiqueta
//! está incompleta o necesita otro operador, se reanuda en su BT.
use super::*;

struct Label {
    name: std::ops::Range<usize>,
    size: f64,
    line: Matrix,
    text: std::ops::Range<usize>,
    len: usize,
}
fn label(input: &[u8], terminated: bool) -> Option<Label> {
    let mut c = Cursor::new(input);
    c.expect(b"BT").ok()?;
    c.skip();
    if c.byte().ok()? != b'/' || centollo_syntax::delimiter(*c.rest().first()?) {
        return None;
    }
    let name_start = c.pos;
    let name = c.word().ok()?;
    if name.len() > 65536 || name.contains(&b'#') {
        return None;
    }
    c.skip();
    let size = c.short_number()?;
    c.expect(b"Tf").ok()?;
    let mut values = [0.; 6];
    let mut n = 0;
    while n < 6 {
        c.skip();
        let Some(v) = c.short_number() else { break };
        values[n] = v;
        n += 1;
    }
    let line = match (n, c.word().ok()?) {
        (2, b"Td") => Matrix::default().concat(Matrix([1., 0., 0., 1., values[0], values[1]])),
        (6, b"Tm") => Matrix(values),
        _ => return None,
    };
    c.skip();
    let array = c.rest().first() == Some(&b'[');
    if array {
        c.pos += 1;
        c.skip()
    }
    if c.byte().ok()? != b'(' {
        return None;
    }
    let text_start = c.pos;
    let s = c.rest();
    let end = s
        .iter()
        .take(256)
        .position(|v| matches!(v, b'(' | b')' | b'\\' | b'\r' | b'\n'))?;
    if s[end] != b')' {
        return None;
    }
    c.pos += end + 1;
    if array {
        c.skip();
        if c.byte().ok()? != b']' {
            return None;
        }
        c.expect(b"TJ").ok()?;
    } else {
        c.expect(b"Tj").ok()?;
    }
    c.expect(b"ET").ok()?;
    // Una partición acaba en un ET cuyo delimitador ya fue comprobado.
    if !terminated && c.rest().is_empty() {
        return None;
    }
    Some(Label {
        name: name_start..name_start + name.len(),
        size,
        line,
        text: text_start..text_start + end,
        len: c.pos,
    })
}

impl Draw<'_> {
    pub(super) fn labels(
        &mut self,
        pool: &mut super::parallel::Pool,
        data: &std::sync::Arc<Vec<u8>>,
        start: usize,
        res: &Dict,
    ) -> Result<usize> {
        let bytes = &data[start..];
        if self.extracting()
            || !self.visible()
            || !self.active.is_empty()
            || self.recording.is_some()
            || self.recorded.is_some()
            || self.pattern_depth != 0
            || self.charproc.is_some()
            || self.canvas.projection().is_none()
            || self.state.text.mode != 0
            || self.state.overprint != Default::default()
            || self.state.pattern.is_some()
            || self.state.composite != Default::default()
        {
            return Ok(0);
        }
        let mut used = 0;
        let mut previous = None;
        let mut blank = None;
        let mut cached = None;
        let mut text = Value::Bytes(Vec::new());
        let workers = self.canvas.workers().min(10).min(bytes.len() / (64 << 10));
        let parsed = if workers >= 3
            && self.doc.0.options.surface_bytes >= 8 << 20
            && label(bytes, false).is_some()
        {
            super::segments::partition(
                pool,
                data,
                start,
                workers,
                |w| {
                    if &w[1..3] == b"ET" && centollo_syntax::space(w[3]) {
                        3
                    } else {
                        0
                    }
                },
                |mut piece| {
                    let mut labels = Vec::with_capacity(piece.len() / 48);
                    while !piece.is_empty() {
                        let row = label(piece, true)?;
                        piece = &piece[row.len..];
                        labels.push(row);
                    }
                    Some(labels)
                },
            )
        } else {
            None
        };
        let mut rows = parsed.into_iter().flat_map(|(groups, _)| groups).flatten();
        while let Some(row) = rows.next().or_else(|| label(&bytes[used..], false)) {
            let name = &bytes[used..][row.name];
            let font = match cached {
                Some((prior, id)) if prior == name => id,
                _ => {
                    let id = self.fonts.select(self.doc, res, name)?;
                    if self.fonts.programs.contains_key(&id) {
                        break;
                    }
                    cached = Some((name, id));
                    id
                }
            };
            if used == 0 {
                self.canvas.set_composite(self.state.composite.clone())?;
            }
            self.stats.operations += 5;
            if self.stats.operations > self.doc.0.options.operations {
                return Err(Error::Limit("operaciones"));
            }
            if self.stats.operations % 4096 < 5 && (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            let t = &mut self.state.text;
            t.size = row.size;
            t.font = Some(font);
            t.line = row.line;
            t.cursor = t.line;
            let [a, b, c, d, ..] = t.line.0;
            let style = (font, row.size, [a, b, c, d]);
            // En esta serie no cambian el espaciado ni la escala horizontal.
            // La traslación no afecta al área. Esperar una repetición evita
            // calcular una tabla por etiqueta cuando se alternan los estilos.
            if previous != Some(style) {
                previous = Some(style);
                blank = None;
            } else if blank.is_none() {
                blank = Some(self.fonts.blank_advances(t, self.state.matrix, self.canvas));
            }
            if let Some(Some(steps)) = &blank {
                let mut dx = 0.;
                for &code in &bytes[used..][row.text.clone()] {
                    dx += steps[code as usize];
                }
                if dx.is_finite() {
                    t.cursor = t.line.concat(Matrix([1., 0., 0., 1., dx, 0.]));
                    used += row.len;
                    continue;
                }
            }
            let Value::Bytes(buf) = &mut text else {
                unreachable!()
            };
            buf.clear();
            buf.extend_from_slice(&bytes[used..][row.text]);
            let _stage = stage(Stage::Text);
            self.fonts.show(
                t,
                &text,
                self.state.matrix,
                self.state.fill,
                self.canvas,
                true,
            )?;
            used += row.len;
        }
        Ok(used)
    }
}
