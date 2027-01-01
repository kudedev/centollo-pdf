//! Reduce una imagen RGB gigante mientras se descomprime. Cada hilo deshace
//! los filtros PNG de su parte y la suma en las celdas de salida, sin pasar
//! las filas por un coordinador.
//!
//! Una fila sin filtro o con Sub no depende de la anterior. Cada parte empieza
//! en la primera así y deja las de delante hasta que la parte vecina termine.
use super::*;
use scan_inflate::{accumulate_lines, rgb_totals};
use std::collections::HashMap;
use std::sync::Mutex;

/// Partes en que se divide una muestra que cae en el borde de dos celdas. Con
/// 16 por eje y celdas de hasta 256 muestras de lado, las sumas caben en `u32`.
pub(super) const PARTS: usize = 16;

/// Principio de cada celda en columnas y filas de la imagen, y el final de la
/// última, en unidades de `1 / PARTS` muestras.
pub(super) struct Grid {
    pub columns: Vec<usize>,
    pub lines: Vec<usize>,
}
impl Grid {
    /// Celdas de muestras enteras, como en el camino escalar.
    pub fn uniform([w, h, tw, th]: [usize; 4]) -> Self {
        let cuts = |n: usize, cells: usize| {
            let cut = |i: usize| (i as u64 * n as u64 / cells as u64) as usize * PARTS;
            (0..=cells).map(cut).collect()
        };
        Self {
            columns: cuts(w, tw),
            lines: cuts(h, th),
        }
    }
    fn size(&self) -> [usize; 2] {
        [self.columns.len() - 1, self.lines.len() - 1]
    }
    /// Muestras que toca la mayor celda en un eje. Las sumas parciales son de
    /// 16 bits.
    pub fn widest(&self) -> usize {
        let touched = |w: &[usize]| w[1].div_ceil(PARTS) - w[0] / PARTS;
        let widest = |cuts: &[usize]| cuts.windows(2).map(touched).max();
        widest(&self.columns).max(widest(&self.lines)).unwrap_or(0)
    }
}

/// Fila de salida a medias.
struct Cells {
    sums: Vec<[u32; 3]>,
    /// Alto ya sumado, en unidades de `1 / PARTS` filas.
    height: usize,
}
/// Lo que una parte deja a la siguiente.
#[derive(Default)]
struct Tail {
    /// Última fila completa ya restaurada. Vacía al principio.
    above: Vec<u8>,
    /// Fila cortada, todavía con su filtro.
    raw: Vec<u8>,
}
/// Principio de una parte que espera a la anterior.
struct Head {
    bytes: Vec<u8>,
    /// Sin ninguna fila independiente, el final de la parte también espera.
    rest: Option<(usize, Vec<u8>)>,
}
enum Seam {
    Tail(Tail),
    Head(Head),
}
pub(super) struct Fold<'a> {
    /// Bytes de una fila, con el selector de su filtro si lo hay.
    line: usize,
    predictor: Option<filters::Predictor>,
    grid: &'a Grid,
    rows: Vec<Mutex<Cells>>,
    /// Costuras a las que todavía les falta un lado, por su posición.
    seams: Mutex<HashMap<usize, Seam>>,
    /// Sumas por columna de la imagen que no usa ningún hilo.
    spare: Mutex<Vec<Vec<u16>>>,
}
/// Filas seguidas de la imagen que aún no se han repartido: varias de una misma
/// celda o una sola que comparten varias.
struct Sums {
    first: usize,
    lines: usize,
    columns: Vec<u16>,
}

impl<'a> Fold<'a> {
    pub fn new(grid: &'a Grid, predictor: Option<filters::Predictor>) -> Self {
        let [tw, th] = grid.size();
        let cells = || {
            Mutex::new(Cells {
                sums: vec![[0; 3]; tw],
                height: 0,
            })
        };
        let start = Seam::Tail(Tail::default());
        Self {
            line: grid.columns[tw] / PARTS * 3 + usize::from(predictor.is_some()),
            predictor,
            rows: (0..th).map(|_| cells()).collect(),
            grid,
            seams: Mutex::new(HashMap::from([(0, start)])),
            spare: Mutex::default(),
        }
    }
    fn sums(&self) -> Sums {
        let spare = self.spare.lock().ok().and_then(|mut list| list.pop());
        let width = self.grid.size()[0];
        Sums {
            first: 0,
            lines: 0,
            columns: spare.unwrap_or_else(|| vec![0; self.grid.columns[width] / PARTS * 3]),
        }
    }
    /// Suma filas restauradas y seguidas de la imagen, con sus selectores.
    fn add(&self, sums: &mut Sums, mut first: usize, mut bytes: &[u8]) -> Option<()> {
        let lines = &self.grid.lines;
        while !bytes.is_empty() {
            let left = bytes.len() / self.line;
            let next = lines.partition_point(|&start| start <= first * PARTS);
            let start = *lines.get(next.checked_sub(1)?)?;
            // Un recorte puede dejar fuera las últimas.
            let Some(&end) = lines.get(next) else {
                return Some(());
            };
            // Las que caben enteras en la celda, o la que cruza su final.
            let count = (end / PARTS).saturating_sub(first).clamp(1, left);
            let shared = end < (first + 1) * PARTS;
            if shared || sums.first * PARTS < start || sums.first + sums.lines != first {
                self.flush(sums)?;
                sums.first = first;
            }
            let (part, rest) = bytes.split_at(count * self.line);
            accumulate_lines(&mut sums.columns, part, self.line);
            sums.lines += count;
            first += count;
            bytes = rest;
        }
        Some(())
    }
    fn flush(&self, sums: &mut Sums) -> Option<()> {
        if sums.lines == 0 {
            return Some(());
        }
        let grid = self.grid;
        let samples = sums.columns.as_chunks::<3>().0;
        let (top, bottom) = (sums.first * PARTS, (sums.first + sums.lines) * PARTS);
        let first = grid.lines.partition_point(|&start| start <= top);
        let rows = first.checked_sub(1)?..grid.lines.partition_point(|&start| start < bottom);
        let rows = rows.start..rows.end.min(self.rows.len());
        let mut totals = Vec::with_capacity(grid.columns.len());
        totals.extend(grid.columns.windows(2).map(|cut| {
            let (from, to) = (cut[0] / PARTS, cut[1].div_ceil(PARTS));
            let mut total = rgb_totals(&samples[from..to]).map(|v| v * PARTS as u32);
            // Lo que las muestras de los bordes dejan a las celdas vecinas.
            for (at, out) in [
                (from, cut[0] % PARTS),
                (to.wrapping_sub(1), to * PARTS - cut[1]),
            ] {
                if out > 0 {
                    for (sum, v) in total.iter_mut().zip(samples[at]) {
                        *sum -= u32::from(v) * out as u32;
                    }
                }
            }
            total
        }));
        for row in rows {
            let height = grid.lines[row + 1].min(bottom) - grid.lines[row].max(top);
            let weight = (height / sums.lines) as u32;
            let mut cells = self.rows[row].lock().ok()?;
            for (cell, total) in cells.sums.iter_mut().zip(&totals) {
                for (sum, n) in cell.iter_mut().zip(total) {
                    *sum += n * weight;
                }
            }
            cells.height += height;
        }
        sums.lines = 0;
        sums.columns.fill(0);
        Some(())
    }
    fn restore(&self, row: &mut [u8], above: &[u8]) -> Option<()> {
        match self.predictor {
            Some(predictor) => predictor.restore(row, above).ok(),
            None => Some(()),
        }
    }
    fn pixels<'b>(&self, row: &'b [u8]) -> &'b [u8] {
        &row[usize::from(self.predictor.is_some())..]
    }
    /// Suma una parte del flujo ya descomprimida. Admite cualquier orden.
    pub fn part(&self, offset: usize, bytes: &mut [u8]) -> Option<()> {
        let line = self.line;
        let end = offset + bytes.len();
        let first = offset.next_multiple_of(line);
        let whole = end / line * line;
        // Sin predictor todas las filas son independientes.
        let free = (first..whole)
            .step_by(line)
            .find(|&at| self.predictor.is_none() || bytes[at - offset] <= 1);
        let Some(free) = free else {
            let (head, rest) = match whole.checked_sub(offset) {
                Some(n) => bytes.split_at(n),
                None => bytes.split_at(0),
            };
            return self.meet(
                offset,
                Seam::Head(Head {
                    bytes: head.to_vec(),
                    rest: Some((end, rest.to_vec())),
                }),
            );
        };
        let (head, rest) = bytes.split_at_mut(free - offset);
        let (rows, raw) = rest.split_at_mut(whole - free);
        let mut sums = self.sums();
        self.rows(&mut sums, free / line, rows, &[])?;
        let above = self.pixels(&rows[rows.len() - line..]);
        self.finish(sums)?;
        self.meet(
            end,
            Seam::Tail(Tail {
                above: above.to_vec(),
                raw: raw.to_vec(),
            }),
        )?;
        self.meet(
            offset,
            Seam::Head(Head {
                bytes: head.to_vec(),
                rest: None,
            }),
        )
    }

    fn rows<'b>(
        &self,
        sums: &mut Sums,
        first: usize,
        rows: &'b mut [u8],
        mut above: &'b [u8],
    ) -> Option<()> {
        let line = self.line;
        // Tantas filas de una vez como quepan en la caché, para sumarlas
        // mientras siguen ahí.
        let group = if self.predictor.is_none() {
            rows.len()
        } else {
            (limits::GROUP / line).clamp(1, 16) * line
        };
        for (i, rows) in rows.chunks_mut(group.max(line)).enumerate() {
            for at in (0..rows.len()).step_by(line) {
                let (done, rest) = rows.split_at_mut(at);
                let above = match at.checked_sub(line) {
                    Some(last) => self.pixels(&done[last..]),
                    None => above,
                };
                self.restore(&mut rest[..line], above)?;
            }
            let rows = &*rows;
            self.add(sums, first + i * (group / line), rows)?;
            above = self.pixels(&rows[rows.len() - line..]);
        }
        Some(())
    }

    /// En orden se conocen todas las filas anteriores. Una sola suma por
    /// columna persiste entre bloques y no hay costuras que reconstruir.
    pub fn ordered(
        &self,
        doc: &Document,
        range: std::ops::Range<usize>,
        expected: usize,
        parallel: bool,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<()> {
        let mut above = Vec::new();
        let mut sums = self.sums();
        let mut offset = 0;
        filters::image_rows(doc, range, expected, self.line, parallel, |part| {
            if cancelled() || part.is_empty() || !part.len().is_multiple_of(self.line) {
                return None;
            }
            self.rows(&mut sums, offset / self.line, part, &above)?;
            offset += part.len();
            above.clear();
            above.extend_from_slice(self.pixels(&part[part.len() - self.line..]));
            Some(())
        })?;
        (offset == expected).then_some(())?;
        self.finish(sums)
    }

    fn finish(&self, mut sums: Sums) -> Option<()> {
        self.flush(&mut sums)?;
        self.spare.lock().ok()?.push(sums.columns);
        Some(())
    }
    /// Une los dos lados de una costura. El segundo en llegar hace el trabajo.
    fn meet(&self, mut offset: usize, mut side: Seam) -> Option<()> {
        loop {
            let other = {
                let mut seams = self.seams.lock().ok()?;
                match seams.remove(&offset) {
                    Some(other) => other,
                    None => {
                        seams.insert(offset, side);
                        return Some(());
                    }
                }
            };
            let (mut tail, head) = match (side, other) {
                (Seam::Tail(tail), Seam::Head(head)) | (Seam::Head(head), Seam::Tail(tail)) => {
                    (tail, head)
                }
                _ => return None,
            };
            let line = self.line;
            let mut row = (offset - tail.raw.len()) / line;
            let mut input = head.bytes.as_slice();
            let mut sums = self.sums();
            while tail.raw.len() + input.len() >= line {
                let (part, next) = input.split_at(line - tail.raw.len());
                input = next;
                tail.raw.extend_from_slice(part);
                self.restore(&mut tail.raw, &tail.above)?;
                self.add(&mut sums, row, &tail.raw)?;
                tail.above.clear();
                tail.above.extend_from_slice(self.pixels(&tail.raw));
                tail.raw.clear();
                row += 1;
            }
            self.finish(sums)?;
            tail.raw.extend_from_slice(input);
            let Some((end, rest)) = head.rest else {
                return tail.raw.is_empty().then_some(());
            };
            tail.raw.extend_from_slice(&rest);
            offset = end;
            side = Seam::Tail(tail);
        }
    }
    /// Imagen reducida, si han llegado todas las filas.
    pub fn image(self) -> Option<Image> {
        let [tw, th] = self.grid.size();
        let mut data = Vec::new();
        data.try_reserve_exact(tw * th).ok()?;
        for (cells, cut) in self.rows.into_iter().zip(self.grid.lines.windows(2)) {
            let cells = cells.into_inner().ok()?;
            if cells.height != cut[1] - cut[0] {
                return None;
            }
            for (sum, columns) in cells.sums.iter().zip(self.grid.columns.windows(2)) {
                let count = ((columns[1] - columns[0]) * cells.height) as u32;
                let [r, g, b] = sum.map(|v| ((v + count / 2) / count.max(1)) as u8);
                data.push([r, g, b, 255]);
            }
        }
        // Solo puede quedar el final del flujo, sin ninguna fila cortada.
        let seams = self.seams.into_inner().ok()?;
        let clean = |seam: &Seam| matches!(seam, Seam::Tail(tail) if tail.raw.is_empty());
        (seams.len() == 1 && seams.values().all(clean)).then(|| Image::new(tw, th, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn predictor(width: usize) -> filters::Predictor {
        let text = format!(
            "<< /Filter /FlateDecode /DecodeParms << /Columns {width} /Predictor 15 /Colors 3 >> >>"
        );
        let value = centollo_syntax::Cursor::new(text.as_bytes()).value();
        let value = value.unwrap();
        let predictor = filters::Predictor::image(value.dict().unwrap());
        predictor.unwrap().unwrap()
    }
    /// Reducción directa de las filas ya restauradas.
    fn reference(rows: &[Vec<u8>], grid: &Grid) -> Vec<[u8; 4]> {
        // Parte de cada muestra que cae en la celda.
        let shares = |cut: &[usize], n: usize| -> Vec<u32> {
            let share = |i: usize| {
                let (from, to) = (cut[0].max(i * PARTS), cut[1].min((i + 1) * PARTS));
                to.saturating_sub(from) as u32
            };
            (0..n).map(share).collect()
        };
        let mut out = Vec::new();
        for y in grid.lines.windows(2) {
            let lines = shares(y, rows.len());
            for x in grid.columns.windows(2) {
                let columns = shares(x, rows[0].len() / 3);
                let mut sums = [0u32; 3];
                for (row, line) in rows.iter().zip(&lines) {
                    for (p, column) in row.as_chunks::<3>().0.iter().zip(&columns) {
                        for (sum, &v) in sums.iter_mut().zip(p) {
                            *sum += u32::from(v) * line * column;
                        }
                    }
                }
                let n = ((y[1] - y[0]) * (x[1] - x[0])) as u32;
                let [r, g, b] = sums.map(|v| ((v + n / 2) / n) as u8);
                out.push([r, g, b, 255]);
            }
        }
        out
    }

    #[test]
    fn parts_in_any_order_match_the_direct_reduction() {
        let (w, h) = (37, 61);
        let grids = [
            Grid::uniform([w, h, 9, 13]),
            // Celdas desiguales, como las de una imagen que no empieza en el
            // borde de un píxel.
            Grid {
                columns: [0, 2, 11, 20, 29, 37].map(|v| v * PARTS).to_vec(),
                lines: [0, 1, 21, 42, 61].map(|v| v * PARTS).to_vec(),
            },
            // Bordes dentro de una muestra, y dos en la misma.
            Grid {
                columns: vec![0, 21, 165, 312, 313, 319, 335, 592],
                lines: vec![0, 15, 17, 320, 326, 330, 640, 951, 976],
            },
        ];
        for (filtered, few) in [(false, false), (true, false), (true, true)] {
            let predictor = filtered.then(|| predictor(w));
            let mut stream = Vec::new();
            let mut rows: Vec<Vec<u8>> = Vec::new();
            for y in 0..h {
                let mut row: Vec<_> = (0..3 * w).map(|x| (x * 31 + y * y * 7) as u8).collect();
                if filtered {
                    // Con pocas filas independientes muchas partes esperan.
                    let filter = if few && y != 40 { 2 + y % 3 } else { y * 3 % 5 };
                    row.insert(0, filter as u8);
                }
                stream.extend_from_slice(&row);
                if let Some(predictor) = predictor {
                    let above = rows.last().map_or(&[][..], |row| row);
                    predictor.restore(&mut row, above).unwrap();
                    row.remove(0);
                }
                rows.push(row);
            }
            for grid in &grids {
                let expected = reference(&rows, grid);
                for size in [1000, 113, 257, 50, 7] {
                    let count = stream.len().div_ceil(size);
                    for step in [1, 7, count - 1] {
                        let fold = Fold::new(grid, predictor);
                        for i in 0..count {
                            // El paso y la cuenta solo comparten el 1 como
                            // divisor en los casos que visitan todas.
                            let at = i * step % count * size;
                            if (0..i).any(|j| j * step % count * size == at) {
                                continue;
                            }
                            let end = (at + size).min(stream.len());
                            fold.part(at, &mut stream[at..end].to_vec()).unwrap();
                        }
                        let all = (0..count).all(|k| (0..count).any(|i| i * step % count == k));
                        match fold.image() {
                            Some(image) => assert!(image.data == expected),
                            None => assert!(!all, "{size} {step}"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn ordered_rows_keep_the_predictor_and_reject_incomplete_images() {
        mod support {
            include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
        }
        let (w, h) = (1031, 1061);
        let grid = Grid::uniform([w, h, 31, 33]);
        let predictor = Some(predictor(w));
        let mut rows = Vec::new();
        for y in 0..h {
            rows.push((2 + y % 3) as u8);
            rows.extend((0..3 * w).map(|x| (x ^ y) as u8));
        }
        let n = rows.len();
        let mut data = support::stored(&rows);
        let reference = Fold::new(&grid, predictor);
        reference.part(0, &mut rows).unwrap();
        let expected = reference.image().unwrap();
        let load = |bytes: &[u8]| {
            let pdf = support::scene(&[bytes, support::PAINT], true);
            let start = pdf.windows(16).position(|w| w == &bytes[..16]).unwrap();
            (
                Document::from_bytes(pdf).unwrap(),
                start..start + bytes.len(),
            )
        };
        let (doc, range) = load(&data);
        *data.last_mut().unwrap() ^= 1;
        let (damaged, bad) = load(&data);
        for parallel in [false, true] {
            let run = |doc, range, size, cancel| {
                let fold = Fold::new(&grid, predictor);
                fold.ordered(doc, range, size, parallel, &|| cancel)?;
                fold.image()
            };
            assert!(run(&doc, range.clone(), n, false).unwrap().data == expected.data);
            assert!(run(&doc, range.clone(), n, true).is_none());
            assert!(run(&doc, range.clone(), n - 1, false).is_none());
            assert!(run(&doc, range.clone(), n + 1, false).is_none());
            assert!(run(&doc, range.start..range.end - 1, n, false).is_none());
            assert!(run(&damaged, bad.clone(), n, false).is_none());
        }
    }

    #[test]
    fn png_rows_split_between_workers_match_the_serial_image() {
        let (w, h) = (127, 263);
        let grid = Grid::uniform([w, h, 9, 17]);
        let predictor = predictor(w);
        let mut stream = Vec::new();
        for y in 0..h {
            stream.push((y % 5) as u8);
            stream.extend((0..3 * w).map(|x| (x ^ y) as u8));
        }
        let serial = Fold::new(&grid, Some(predictor));
        serial.part(0, &mut stream.clone()).unwrap();
        let expected = serial.image().unwrap();
        for workers in [1, 2, 4, 8] {
            let fold = Fold::new(&grid, Some(predictor));
            let size = 4093;
            std::thread::scope(|scope| {
                for lane in 0..workers {
                    let (fold, stream) = (&fold, &stream);
                    scope.spawn(move || {
                        for (i, chunk) in
                            stream.chunks(size).enumerate().skip(lane).step_by(workers)
                        {
                            fold.part(i * size, &mut chunk.to_vec()).unwrap();
                        }
                    });
                }
            });
            assert!(fold.image().unwrap().data == expected.data);
        }
    }

    #[test]
    fn incomplete_or_invalid_rows_give_no_image() {
        let grid = Grid::uniform([2, 3, 1, 1]);
        let fold = Fold::new(&grid, None);
        fold.part(0, &mut [9; 12]).unwrap();
        assert!(fold.image().is_none());
        let fold = Fold::new(&grid, None);
        fold.part(0, &mut [9; 17]).unwrap();
        assert!(fold.image().is_none());
        let fold = Fold::new(&grid, Some(predictor(2)));
        assert!(fold.part(0, &mut [6; 21]).is_none());
        let fold = Fold::new(&grid, Some(predictor(2)));
        fold.part(0, &mut [0; 21]).unwrap();
        assert_eq!(fold.image().unwrap().data, [[0, 0, 0, 255]]);
    }
}
