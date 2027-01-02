//! Etiquetas autónomas con una sola cadena de texto. Si una etiqueta
//! está incompleta o necesita otro operador, se reanuda en su BT.
use super::super::text::{Kit, Text};
use super::*;
use centollo_raster::{Dab, GeometryBatch, Projection};
use std::sync::Arc;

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

impl Label {
    /// La traslación no afecta a la cobertura ni a los avances.
    fn scale(&self) -> (f64, [f64; 4]) {
        let [a, b, c, d, ..] = self.line.0;
        (self.size, [a, b, c, d])
    }
    /// Deja el texto al principio de la etiqueta.
    fn place(&self, t: &mut Text) {
        t.size = self.size;
        t.line = self.line;
        t.cursor = self.line;
    }
}

/// Etiquetas de un fragmento.
struct Group {
    labels: Vec<Label>,
    /// Si no se han compuesto aquí, lo hace el intérprete.
    drawn: Option<Drawn>,
    used: usize,
    /// Si el fragmento no contiene nada más.
    whole: bool,
}
/// Etiquetas ya compuestas, con el texto como queda tras la última.
struct Drawn {
    marks: Marks,
    text: Text,
    count: u64,
}
enum Marks {
    Dabs(Vec<Dab>),
    Shapes(Box<GeometryBatch>),
}
/// Lo que necesita un hilo para componer una serie del mismo recurso.
struct Style {
    name: Vec<u8>,
    kit: Kit,
    text: Text,
    matrix: Matrix,
    size: [usize; 2],
    ink: Color,
    view: Projection,
    budget: usize,
}
impl Style {
    /// `None` si alguna etiqueta usa otra fuente, un glifo sin cargar o un
    /// tamaño que se pinta de otra forma.
    fn draw(&self, input: &[u8], labels: &[Label]) -> Option<Drawn> {
        let mut text = self.text.clone();
        let first = labels.first()?;
        first.place(&mut text);
        let tiny = Kit::tiny(&text, self.matrix);
        // Amortizar la tabla entre las etiquetas de la misma escala.
        let blank = if tiny && labels.len() >= 16 {
            self.kit.blank_advances(&text, self.matrix)
        } else {
            None
        };
        let mut dabs = Vec::new();
        let mut shapes = self.view.chunk(self.budget);
        let mut path = Path::default();
        let mut used = 0;
        for label in labels {
            let input = &input[used..];
            label.place(&mut text);
            let same = label.scale() == first.scale();
            if input[label.name.clone()] != self.name
                || (!same && Kit::tiny(&text, self.matrix) != tiny)
            {
                return None;
            }
            let bytes = &input[label.text.clone()];
            if same
                && let Some(steps) = &blank
                && text.advance_blank(steps, bytes)
            {
                used += label.len;
                continue;
            }
            if tiny {
                self.kit
                    .dabs(&mut text, bytes, self.matrix, self.size, &mut dabs)?;
            } else {
                path.clear();
                self.kit.shapes(&mut text, bytes, self.matrix, &mut path)?;
                if !path.is_empty() {
                    shapes.push(&path, self.ink, false, None).ok()?;
                }
            }
            used += label.len;
        }
        Some(Drawn {
            marks: if tiny {
                Marks::Dabs(dabs)
            } else {
                Marks::Shapes(Box::new(shapes))
            },
            text,
            count: labels.len() as u64,
        })
    }
}

impl Draw<'_> {
    /// Estilo de una serie que empieza en `label`, si se puede componer aparte.
    fn label_style(&mut self, res: &Dict, name: &[u8], parts: usize) -> Result<Option<Style>> {
        let font = self.fonts.select(self.doc, res, name)?;
        let mut text = self.state.text.clone();
        text.font = Some(font);
        let (Some(kit), Some(view)) = (self.fonts.kit(&text), self.canvas.projection()) else {
            return Ok(None);
        };
        let (width, height) = self.canvas.dimensions();
        Ok(Some(Style {
            name: name.to_vec(),
            kit,
            text,
            matrix: self.state.matrix,
            size: [width, height],
            ink: self.state.fill,
            view,
            budget: self.doc.options().surface_bytes.min(limits::APART) / parts,
        }))
    }
    /// Pinta en orden las etiquetas compuestas por los hilos.
    fn place_labels(&mut self, drawn: &mut Vec<Drawn>) -> Result<()> {
        if drawn.is_empty() {
            return Ok(());
        }
        let _stage = stage(Stage::Text);
        self.canvas.set_composite(self.state.composite.clone())?;
        let (mut dabs, mut shapes) = (Vec::new(), Vec::new());
        for group in drawn.drain(..) {
            self.stats.operations += 5 * group.count;
            if self.stats.operations > self.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            self.state.text = group.text;
            match group.marks {
                Marks::Dabs(list) => {
                    self.canvas.emit(std::mem::take(&mut shapes))?;
                    dabs.push(list);
                }
                Marks::Shapes(batch) => {
                    self.canvas
                        .dabs(&std::mem::take(&mut dabs), self.state.fill);
                    shapes.push(*batch);
                }
            }
        }
        self.canvas.emit(shapes)?;
        self.canvas.dabs(&dabs, self.state.fill);
        Ok(())
    }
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
        let workers = self.lanes().min(10).min(bytes.len() / limits::SHARE);
        let first = (workers >= 3 && self.doc.options().surface_bytes >= limits::PARSERS)
            .then(|| label(bytes, false))
            .flatten();
        let parsed = match first {
            Some(first) => {
                let style = self.label_style(res, &bytes[first.name], 3 * workers)?;
                let parts = super::segments::prefix(bytes, start, workers, |w| {
                    3 * usize::from(&w[1..3] == b"ET" && centollo_syntax::space(w[3]))
                });
                let style = style.map(Arc::new);
                pool.parse(data, parts, workers, move |_, piece| {
                    let mut labels = Vec::with_capacity(piece.len() / 48);
                    let mut used = 0;
                    while used < piece.len()
                        && let Some(row) = label(&piece[used..], true)
                    {
                        used += row.len;
                        labels.push(row);
                    }
                    let drawn = style.as_ref().and_then(|s| s.draw(piece, &labels));
                    Some(Group {
                        labels: if drawn.is_some() { Vec::new() } else { labels },
                        drawn,
                        used,
                        whole: used == piece.len(),
                    })
                })
            }
            None => None,
        };
        let mut groups = parsed.unwrap_or_default().into_iter();
        let mut rows = Vec::new().into_iter();
        let mut drawn = Vec::new();
        loop {
            let row = match rows.next() {
                Some(row) => row,
                None => match groups.next() {
                    Some(group) => {
                        // Lo que sigue a otro contenido se lee después.
                        if !group.whole {
                            groups = Vec::new().into_iter();
                        }
                        match group.drawn {
                            Some(labels) => {
                                used += group.used;
                                drawn.push(labels);
                            }
                            None => rows = group.labels.into_iter(),
                        }
                        continue;
                    }
                    None => match label(&bytes[used..], false) {
                        Some(row) => row,
                        None => break,
                    },
                },
            };
            self.place_labels(&mut drawn)?;
            let name = &bytes[used..][row.name.clone()];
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
            if self.stats.operations > self.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            if self.stats.operations % 4096 < 5 && (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            let t = &mut self.state.text;
            row.place(t);
            t.font = Some(font);
            let style = (font, row.scale());
            // En esta serie no cambian el espaciado ni la escala horizontal.
            // La traslación no afecta al área. Esperar una repetición evita
            // calcular una tabla por etiqueta cuando se alternan los estilos.
            if previous != Some(style) {
                previous = Some(style);
                blank = None;
            } else if blank.is_none() {
                blank = Some(self.fonts.blank_advances(t, self.state.matrix, self.canvas));
            }
            if let Some(Some(steps)) = &blank
                && t.advance_blank(steps, &bytes[used..][row.text.clone()])
            {
                used += row.len;
                continue;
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
        self.place_labels(&mut drawn)?;
        Ok(used)
    }
}
