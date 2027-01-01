//! Reconstrucción geométrica para copiar, leer y buscar. No modifica la ruta
//! de dibujo ni la extracción literal en orden de operadores.
mod bidi;
mod blocks;
use super::{Error, Point, Result, TextPage, TextSpan};
use crate::limits;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy)]
struct Position {
    x: f64,
    y: f64,
    right: f64,
    em: f64,
    upright: bool,
}

fn baseline(q: &[Point; 4]) -> Point {
    std::array::from_fn(|i| q[0][i] + 0.2 * (q[3][i] - q[0][i]))
}

fn direction(q: &[Point; 4]) -> usize {
    let x = q[1][0] - q[0][0];
    let y = q[1][1] - q[0][1];
    if x.abs() >= y.abs() {
        if x >= 0. { 0 } else { 2 }
    } else if y > 0. {
        1
    } else {
        3
    }
}

fn project([x, y]: Point, axis: usize) -> Point {
    match axis {
        0 => [x, y],
        1 => [y, -x],
        2 => [-x, -y],
        _ => [-y, x],
    }
}

impl Position {
    fn new(g: &TextSpan, axis: usize) -> Self {
        let q = &g.quad;
        let [x, y] = project(baseline(q), axis);
        let right = x + project(q[1], axis)[0] - project(q[0], axis)[0];
        let em = (q[0][0] - q[3][0]).hypot(q[0][1] - q[3][1]).max(1e-6);
        Self {
            x,
            y,
            right,
            em,
            upright: direction(q) == axis,
        }
    }
    fn continues(self, next: Self) -> bool {
        let unit = self.em.min(next.em);
        self.upright
            && next.upright
            && (self.y - next.y).abs() <= 0.3 * unit
            && (-0.35 * unit..=1.6 * unit).contains(&(next.x - self.right))
            && next.x >= self.x
    }
}

struct Run {
    bounds: [f64; 4],
    spans: Range<usize>,
    pos: Position,
}

impl Run {
    fn text<'a>(&self, page: &'a TextPage) -> &'a str {
        &page.content
            [page.glyphs[self.spans.start].range.start..page.glyphs[self.spans.end - 1].range.end]
    }
}

// Algunos generadores imprimen dos capas de rótulos, una con coordenadas
// redondeadas. Se comprueba cada esquina de cada glifo. Una letra aislada
// solo se elimina si coincide exactamente con otro tramo completo.
fn same_label(page: &TextPage, run: &Run, other: &Run, start: usize) -> bool {
    let count = run.spans.len();
    let end = start + count;
    if end > other.spans.end || (count < 3 && count != other.spans.len()) {
        return false;
    }
    let glyphs = &page.glyphs;
    if end < other.spans.end && glyphs[end - 1].range == glyphs[end].range {
        return false; // No dividir una sustitución ActualText.
    }
    let bytes = glyphs[start].range.start..glyphs[end - 1].range.end;
    if &page.content[bytes] != run.text(page) {
        return false;
    }
    let tolerance = if count > 1 {
        (run.pos.em * 0.01).min(0.125)
    } else {
        0.
    };
    glyphs[run.spans.clone()]
        .iter()
        .zip(&glyphs[start..end])
        .all(|(g, h)| {
            g.quad
                .iter()
                .flatten()
                .zip(h.quad.iter().flatten())
                .all(|(x, y)| (x - y).abs() <= tolerance)
        })
}

// Una capa puede agrupar varias etiquetas cercanas. Considerar primero
// los tramos largos para no perder sus otras etiquetas. Las celdas de
// 1/4 de punto limitan la búsqueda a cuatro candidatos por tramo.
fn deduplicate(page: &TextPage, runs: &mut Vec<Run>) {
    if runs.len() < 2 {
        return;
    }
    // Distintos rótulos pueden compartir origen y prefijo. Conservar
    // primero el criterio exacto aunque después ocupen la misma celda.
    {
        let mut exact = std::collections::HashSet::new();
        runs.retain(|run| {
            let first = &page.glyphs[run.spans.start].quad;
            let end = &page.glyphs[run.spans.end - 1].quad;
            let points = [first[0], first[3], end[1]].map(|p| p.map(f64::to_bits));
            exact.insert((points, run.text(page)))
        });
    }
    let mut order: Vec<_> = (0..runs.len()).collect();
    order.sort_unstable_by_key(|&i| (std::cmp::Reverse(runs[i].spans.len()), i));
    let mut skip = vec![false; runs.len()];
    let mut seen: HashMap<_, (usize, usize)> = HashMap::new();
    let coords = |i: usize| page.glyphs[i].quad[0].map(|v| v * 4.);
    let prefix = |i: usize| page.content.as_bytes()[page.glyphs[i].range.start];
    let cells = |v: f64| [(v - 0.5).floor() as i32, (v + 0.5).floor() as i32];
    let labels = runs[order[(runs.len() - 1) / 2]].spans.len() <= 12;
    'next: for i in order {
        let span = runs[i].spans.clone();
        let [x, y] = coords(span.start);
        for a in cells(x) {
            for b in cells(y) {
                if let Some(&(j, start)) = seen.get(&(a, b, prefix(span.start)))
                    && same_label(page, &runs[i], &runs[j], start)
                {
                    skip[i] = true;
                    continue 'next;
                }
            }
        }
        // En prosa basta con indexar el inicio de cada tramo.
        let positions = if labels {
            span.len().saturating_sub(2).max(1)
        } else {
            1
        };
        for j in span.clone().take(positions) {
            if j != span.start && page.glyphs[j - 1].range == page.glyphs[j].range {
                continue;
            }
            let [x, y] = coords(j);
            seen.insert((x.floor() as i32, y.floor() as i32, prefix(j)), (i, j));
        }
    }
    let mut flags = skip.into_iter();
    runs.retain(|_| flags.next() == Some(false));
}

fn runs(page: &TextPage, axis: usize) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut i = 0;
    let mut last = None::<Position>;
    while i < page.glyphs.len() {
        let start = i;
        let g = &page.glyphs[i];
        i += 1;
        while i < page.glyphs.len() && page.glyphs[i].range == g.range {
            i += 1;
        }
        if g.range.is_empty() {
            continue;
        }
        let mut pos = Position::new(g, axis);
        if i > start + 1 {
            pos.right = Position::new(&page.glyphs[i - 1], axis).right;
        }
        let adjacent = start > 0 && page.glyphs[start - 1].range.end == g.range.start;
        if let Some(run) = runs.last_mut()
            && adjacent
            && last.is_some_and(|p| {
                p.continues(pos)
                    || (!p.upright && {
                        let local = direction(&g.quad);
                        Position::new(&page.glyphs[start - 1], local)
                            .continues(Position::new(g, local))
                    })
            })
        {
            run.spans.end = i;
            run.pos.right = pos.right;
        } else {
            runs.push(Run {
                spans: start..i,
                bounds: [0.; 4],
                pos,
            });
        }
        last = Some(pos);
    }
    deduplicate(page, &mut runs);
    for run in &mut runs {
        run.bounds = blocks::bounds(page, run.spans.clone(), axis);
    }
    runs
}

// Ordenar por bandas de línea antes de ordenar en X. Un comparador que
// tratase dos alturas cercanas como iguales no sería transitivo.
fn lines(runs: &mut [Run]) -> Vec<Range<usize>> {
    attach_scripts(runs);
    runs.sort_by(|a, b| a.pos.y.total_cmp(&b.pos.y));
    let mut lines = Vec::new();
    let mut i = 0;
    while i < runs.len() {
        let start = i;
        let p = runs[i].pos;
        i += 1;
        // En planos pequeños dos rótulos pueden compartir la ordenada sin
        // compartir la línea de lectura.
        while i < runs.len()
            && runs[i].pos.upright == p.upright
            && (runs[i].pos.y - p.y).abs() <= 0.32 * p.em.min(runs[i].pos.em)
        {
            i += 1;
        }
        runs[start..i].sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x));
        lines.push(start..i);
    }
    blocks::sections(runs, margin_notes(runs, columns(runs, lines)))
}

// Conservar en la línea los índices contiguos que cambian de tamaño y
// elevación, aunque su línea base caiga fuera de la banda normal.
fn attach_scripts(runs: &mut [Run]) {
    for i in 0..runs.len() {
        let s = runs[i].pos;
        if !s.upright || runs[i].spans.len() > 6 {
            continue;
        }
        for n in [i.wrapping_sub(1), i + 1] {
            let Some(other) = runs.get(n) else { continue };
            let b = other.pos;
            let gap = if n < i { s.x - b.right } else { b.x - s.right };
            if b.upright
                && s.em < 0.84 * b.em
                && gap.abs() < b.em * 0.16
                && (s.y - b.y).abs() <= b.em * 0.6
            {
                runs[i].pos.y = b.y;
                break;
            }
        }
    }
}

// Detectar un canal de separación persistente. Las filas que cruzan el
// canal (por ejemplo, un título) cierran el bloque de dos columnas.
fn columns(runs: &[Run], bands: Vec<Range<usize>>) -> Vec<Range<usize>> {
    if bands.len() < 2 {
        return bands;
    }
    let left = runs.iter().map(|r| r.pos.x).fold(f64::INFINITY, f64::min);
    let right = runs
        .iter()
        .map(|r| r.pos.right)
        .fold(f64::NEG_INFINITY, f64::max);
    let width = right - left;
    // Exigir suficiente texto a ambos lados para no convertir una tabla
    // de claves cortas y valores en dos listas independientes.
    let gutter = |a: Position, b: Position| {
        let x = (b.x + a.right) * 0.5;
        (a.upright
            && b.upright
            && b.x - a.right > 1.55 * a.em.max(b.em)
            && (a.right - a.x).min(b.right - b.x) > width * 0.21
            && (0.25..0.75).contains(&((x - left) / width)))
        .then_some(x)
    };
    let mut gaps: Vec<_> = bands
        .iter()
        .flat_map(|band| runs[band.clone()].windows(2))
        .filter_map(|pair| gutter(pair[0].pos, pair[1].pos))
        .collect();
    if gaps.len() < 2 {
        return bands;
    }
    let middle = gaps.len() / 2;
    let split = *gaps.select_nth_unstable_by(middle, f64::total_cmp).1;
    let mut result = Vec::new();
    let mut i = 0;
    while i < bands.len() {
        let start = i;
        let mut a = Vec::new();
        let mut b = Vec::new();
        let mut aligned = 0;
        while i < bands.len() {
            let line = &bands[i];
            if i > start {
                let previous = runs[bands[i - 1].start].pos;
                let here = runs[line.start].pos;
                if here.y - previous.y > 2.5 * previous.em.max(here.em) {
                    break;
                }
            }
            let row = &runs[line.clone()];
            let mid = row.partition_point(|r| r.pos.x < split);
            if row[..mid].iter().any(|r| r.pos.right > split) {
                break;
            }
            if mid > 0 {
                a.push(line.start..line.start + mid);
            }
            if mid < row.len() {
                b.push(line.start + mid..line.end);
            }
            if mid > 0 && mid < row.len() && gutter(row[mid - 1].pos, row[mid].pos).is_some() {
                aligned += 1;
            }
            i += 1;
        }
        // Un encabezado o pie aislado se mantiene en su posición.
        if aligned >= 2
            && a.first().is_some_and(|r| {
                runs[r.start].pos.y <= runs[b[0].start].pos.y + 2. * runs[r.start].pos.em
            })
        {
            result.extend(a);
            result.extend(b);
        } else {
            result.extend_from_slice(&bands[start..i]);
        }
        if i == start {
            result.push(bands[i].clone());
            i += 1;
        }
    }
    result
}

// Si un pequeño rótulo al margen comparte altura con el comienzo de un
// párrafo con sangría francesa, conservar unidas las líneas del párrafo.
fn margin_notes(runs: &[Run], lines: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let mut output = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        i += 1;
        if line.len() == 2 && i < lines.len() {
            let a = runs[line.start].pos;
            let b = runs[line.start + 1].pos;
            let continuation = runs[lines[i].start].pos;
            let indent = continuation.x - a.x;
            if b.x - a.right > 1.65 * a.em
                && b.right - b.x < 8. * a.em
                && a.right - a.x > 10. * a.em
                && indent > a.em
                && indent < 8. * a.em
                && continuation.x < a.right
            {
                let start = i;
                let mut y = a.y;
                while i < lines.len() && lines[i].len() == 1 {
                    let p = runs[lines[i].start].pos;
                    if (p.em - a.em).abs() > a.em * 0.04
                        || (p.x - continuation.x).abs() > a.em * 0.25
                        || p.y <= y
                        || p.y - y > 1.45 * a.em
                    {
                        break;
                    }
                    y = p.y;
                    i += 1;
                }
                if i > start {
                    output.push(line.start..line.start + 1);
                    output.extend_from_slice(&lines[start..i]);
                    output.push(line.start + 1..line.end);
                    continue;
                }
            }
        }
        output.push(line.clone());
    }
    output
}

impl TextPage {
    pub(in crate::native) fn ordered(self, vertical: &[usize]) -> Result<Self> {
        if vertical.is_empty() {
            return self.into_reading_order();
        }
        if vertical.len() == self.glyphs.len() {
            return self.vertical_columns();
        }
        // Mantener juntos los glifos que comparten un ActualText. Separar
        // las orientaciones solo cuando hay un corte horizontal libre.
        // Así un encabezado entre dos grupos de columnas no se desplaza
        // al principio de la página. En bandas solapadas manda el primer
        // glifo de cada orientación en orden visual.
        struct Group {
            top: f64,
            bottom: f64,
            spans: Range<usize>,
            vertical: bool,
        }
        let mut groups = Vec::new();
        let mut index = 0;
        let mut positions = vertical.iter().copied().peekable();
        for group in self.glyphs.chunk_by(|a, b| a.range == b.range) {
            let end = index + group.len();
            let is_vertical = positions.peek().is_some_and(|&n| n < end);
            while positions.peek().is_some_and(|&n| n < end) {
                positions.next();
            }
            let mut top = f64::INFINITY;
            let mut bottom = f64::NEG_INFINITY;
            for g in group {
                for [_, y] in g.quad {
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
            groups.push(Group {
                top,
                bottom,
                spans: index..end,
                vertical: is_vertical,
            });
            index = end;
        }
        groups.sort_by(|a, b| a.top.total_cmp(&b.top));
        let mut out = Self::default();
        let mut start = 0;
        while start < groups.len() {
            let mut bottom = groups[start].bottom;
            let mut end = start + 1;
            let first = groups[start].vertical;
            let mut mixed = false;
            while let Some(g) = groups.get(end) {
                if g.top >= bottom && (g.vertical != first || mixed) {
                    break;
                }
                mixed |= g.vertical != first;
                bottom = bottom.max(g.bottom);
                end += 1;
            }
            // El algoritmo habitual necesita el orden de los operadores
            // para reconocer direcciones y desplazamientos de línea.
            groups[start..end].sort_unstable_by_key(|g| g.spans.start);
            let mut parts = [Self::default(), Self::default()];
            for g in &groups[start..end] {
                parts[usize::from(g.vertical != first)]
                    .append_group(&self, &self.glyphs[g.spans.clone()]);
            }
            for (part, is_vertical) in parts.into_iter().zip([first, !first]) {
                if part.glyphs.is_empty() {
                    continue;
                }
                let part = if is_vertical {
                    part.vertical_columns()?
                } else {
                    part.into_reading_order()?
                };
                if part.content.is_empty() {
                    continue;
                }
                if !out.content.is_empty() && !out.content.ends_with('\n') {
                    out.content.push('\n');
                }
                let offset = out.content.len();
                if offset + part.content.len() > limits::TEXT {
                    return Err(Error::Limit("texto de lectura"));
                }
                out.content.push_str(&part.content);
                out.glyphs.extend(part.glyphs.into_iter().map(|g| TextSpan {
                    range: g.range.start + offset..g.range.end + offset,
                    quad: g.quad,
                }));
            }
            start = end;
        }
        Ok(out)
    }

    fn append_group(&mut self, source: &Self, group: &[TextSpan]) {
        let start = self.content.len();
        self.content
            .push_str(&source.content[group[0].range.clone()]);
        let range = start..self.content.len();
        self.glyphs.extend(group.iter().map(|g| TextSpan {
            range: range.clone(),
            quad: g.quad,
        }));
    }
    fn into_reading_order(self) -> Result<Self> {
        if self.glyphs.is_empty() {
            return Ok(self);
        }
        let mut counts = [0usize; 4];
        for g in &self.glyphs {
            if !g.quad.iter().flatten().all(|v| v.is_finite()) {
                return Err(Error::Pdf("posición de texto"));
            }
            counts[direction(&g.quad)] += 1;
        }
        let axis = (0..4).max_by_key(|i| counts[*i]).unwrap();
        let mut runs = runs(&self, axis);
        let mut out = Self::default();
        let mut prev = None;
        if blocks::diagram(&self, &mut runs) {
            // Un rótulo puede repartir sus palabras entre varios BT/ET.
            // Se conserva el espacio de búsqueda si comparten línea local.
            let mut last = None::<usize>;
            for run in &runs {
                let first = &self.glyphs[run.spans.start];
                let local = direction(&first.quad);
                if let Some(p) = last {
                    if Position::new(&self.glyphs[p], local).continues(Position::new(first, local))
                    {
                        if !run.text(&self).starts_with(char::is_whitespace) {
                            out.space();
                        }
                    } else {
                        out.content.push('\n');
                    }
                }
                out.append(&self, run);
                last = Some(run.spans.end - 1);
                if out.content.len() >= limits::TEXT {
                    return Err(Error::Limit("texto de lectura"));
                }
            }
            out.content.push('\n');
            return Ok(out.logical());
        }
        for band in lines(&mut runs) {
            let line = &runs[band];
            if let Some(before) = prev {
                if joins(&self, before, &line[0]) {
                    out.content.pop();
                    out.glyphs.pop();
                } else {
                    out.content.push('\n');
                }
            }
            for (i, run) in line.iter().enumerate() {
                if i > 0 {
                    let before = line[i - 1].pos;
                    if run.pos.x - before.right >= before.em.min(run.pos.em) * 0.16 {
                        out.space();
                    }
                }
                out.append(&self, run);
            }
            if out.content.len() >= limits::TEXT {
                return Err(Error::Limit("texto de lectura"));
            }
            prev = line.last();
        }
        if !out.content.is_empty() {
            out.content.push('\n');
        }
        Ok(out.logical())
    }

    fn space(&mut self) {
        if !self.content.is_empty() && !self.content.ends_with(char::is_whitespace) {
            self.content.push(' ');
        }
    }

    fn append(&mut self, source: &Self, run: &Run) {
        let axis = direction(&source.glyphs[run.spans.start].quad);
        let mut previous = None::<Position>;
        let mut last = None::<(Range<usize>, Range<usize>)>;
        for g in &source.glyphs[run.spans.clone()] {
            let p = Position::new(g, axis);
            let range = if let Some((old, new)) = &last
                && *old == g.range
            {
                new.clone()
            } else {
                let value = &source.content[g.range.clone()];
                if p.upright
                    && previous.is_some_and(|q| p.x - q.right >= 0.16 * p.em.min(q.em))
                    && !value.starts_with(char::is_whitespace)
                {
                    self.space();
                }
                let start = self.content.len();
                self.content.push_str(value);
                let new = start..self.content.len();
                last = Some((g.range.clone(), new.clone()));
                new
            };
            self.glyphs.push(TextSpan {
                range,
                quad: g.quad,
            });
            previous = Some(p);
        }
    }
}

fn joins(page: &TextPage, prev: &Run, next: &Run) -> bool {
    let a = prev.pos;
    let b = next.pos;
    let end = prev.spans.end - 1;
    let hyphen = &page.glyphs[end].range;
    a.upright
        && b.upright
        && (0.5..=1.8).contains(&((b.y - a.y) / a.em))
        && b.x < a.right
        && b.em / a.em > 0.8
        && b.em / a.em < 1.25
        && &page.content[hyphen.clone()] == "-"
        && end > prev.spans.start
        && page.glyphs[end - 1].range != *hyphen
        && page.content[..hyphen.start].ends_with(char::is_alphabetic)
        && (next.text(page).starts_with(char::is_lowercase)
            || (next
                .text(page)
                .chars()
                .take_while(|c| c.is_uppercase())
                .take(2)
                .count()
                == 2
                && page.content[..hyphen.start]
                    .chars()
                    .rev()
                    .take_while(|c| c.is_uppercase())
                    .take(2)
                    .count()
                    == 2))
}

impl TextPage {
    // Conservar los cuadriláteros originales de los glifos. El eje de avance
    // de una columna vertical sigue la dirección local de arriba hacia abajo.
    pub(in crate::native) fn vertical_columns(self) -> Result<Self> {
        if self.glyphs.len() < 2 || self.glyphs.iter().any(|g| g.range.is_empty()) {
            return Ok(self);
        }
        let axis = (direction(&self.glyphs[0].quad) + 1) % 4;
        let mut positions = Vec::with_capacity(self.glyphs.len());
        for group in self.glyphs.chunk_by(|a, b| a.range == b.range) {
            let g = &group[0];
            if (direction(&g.quad) + 1) % 4 != axis {
                return Ok(self);
            }
            let [x, y] = project(g.quad[3], axis);
            let em = (project(g.quad[0], axis)[0] - x).abs();
            if ![x, y, em].into_iter().all(f64::is_finite) || em < 1e-6 {
                return Ok(self);
            }
            positions.push((y, x, em, group));
        }
        positions.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut i = 0;
        let mut out = Self::default();
        while i < positions.len() {
            let start = i;
            let (y, _, em, _) = positions[i];
            i += 1;
            while i < positions.len() && positions[i].0 - y <= em.min(positions[i].2) * 0.45 {
                i += 1;
            }
            positions[start..i].sort_by(|a, b| a.1.total_cmp(&b.1));
            for &(_, _, _, group) in &positions[start..i] {
                out.append_group(&self, group);
            }
            if out.content.len() >= limits::TEXT {
                return Err(Error::Limit("texto de lectura"));
            }
            out.content.push('\n');
        }
        Ok(out)
    }
}
