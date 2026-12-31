//! Pinta texturas por filas: imágenes, grupos, patrones y degradados. Los
//! colores de un tramo se calculan primero y después se mezclan de una vez.
use super::*;
use std::ops::Range;

/// Parte de una reserva común. Reservar cada fila por separado obligaría a
/// los hilos a esperarse en el sistema.
#[derive(Clone)]
struct Samples {
    /// Vacío mientras su banda todavía está añadiendo colores.
    block: Option<Arc<Vec<[u8; 4]>>>,
    start: usize,
    len: usize,
}
impl Samples {
    fn get(&self) -> &[[u8; 4]] {
        let block = self.block.as_deref().map_or(&[][..], Vec::as_slice);
        &block[self.start..self.start + self.len]
    }
    fn shares(&self, other: &Self) -> bool {
        let block = match (&self.block, &other.block) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        block && self.start == other.start && self.len == other.len
    }
}

/// Colores ya muestreados, todavía sin mezclar con el fondo. Varias
/// subfilas pueden compartirlos aun cuando sus fondos sean distintos.
pub(super) struct Strip {
    pub(super) after: usize,
    pub(super) left: usize,
    clip: Span,
    rows: Range<u8>,
    colors: Samples,
    blend: Option<Arc<Composite>>,
    mask_start: usize,
}

impl Strip {
    /// Las cuatro muestras de altura comparten el mismo color y la misma máscara.
    pub(super) fn full_height(&self) -> bool {
        self.rows == (0..4)
    }
    pub(super) fn work(&self) -> usize {
        self.colors.len * self.rows.len()
    }
    pub(super) fn end(&self) -> usize {
        self.left + self.colors.len
    }

    pub(super) fn paint_sample(&self, k: u8, line: &mut [Color]) {
        if self.rows.contains(&k) {
            self.lay(&mut line[self.left..self.end()]);
        }
    }
    fn lay(&self, dst: &mut [Color]) {
        self.blend.as_deref().unwrap_or(&Composite::default()).lay(
            self.clip,
            (self.mask_start, self.left),
            dst,
            None,
            self.colors.get(),
        );
    }

    pub(super) fn paint(&self, line: &mut [Color], width: usize) {
        let first = usize::from(self.rows.start) * width + self.left;
        let size = self.colors.len;
        let same = self.rows.len() > 1
            && (self.blend.is_some() || size >= 64)
            && (1..self.rows.len()).all(|i| {
                let at = first + i * width;
                line[first..first + size].as_flattened() == line[at..at + size].as_flattened()
            });
        self.lay(&mut line[first..first + size]);
        for i in 1..self.rows.len() {
            let at = first + i * width;
            if same {
                line.copy_within(first..first + size, at);
            } else {
                self.lay(&mut line[at..at + size]);
            }
        }
    }
}

/// Fila de colores según la altura de una subfila.
trait Source: Sync {
    type Row;
    fn row(&self, y: f64) -> Self::Row;
    /// Si dos subfilas tienen los mismos colores.
    fn same(&self, a: &Self::Row, b: &Self::Row) -> bool;
    /// Cota de tramos distintos de una banda, que empieza sin muestras.
    fn strips(&self, rows: Range<usize>, _: &Clip) -> usize {
        rows.len() * 4
    }
    /// Cota de los colores que guarda una banda.
    fn storage(&self, rows: Range<usize>, columns: Range<usize>, clip: &Clip) -> usize {
        self.strips(rows, clip).saturating_mul(columns.len())
    }
    /// Si esa cota lee los colores y conviene repartirla.
    const MEASURED: bool = false;
    /// Colores que comparten todas las bandas.
    fn common(&self) -> usize {
        0
    }
    /// Colores de las columnas de `span`, o nada si esa fila no pinta. Puede
    /// prestarlos o escribirlos en `buffer`.
    fn colors<'a>(
        &'a self,
        row: &Self::Row,
        span: Range<usize>,
        buffer: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]];
    /// Si el tramo ya está en la caché, la lista de dibujo puede compartirlo.
    fn cached(&self, _: &Self::Row, _: Range<usize>) -> Option<Samples> {
        None
    }
    fn capture(
        &self,
        row: &Self::Row,
        span: Range<usize>,
        buffer: &mut Vec<[u8; 4]>,
        pool: &mut Vec<[u8; 4]>,
    ) -> Option<(usize, Samples)> {
        let visible = self.trim(row, span);
        if visible.is_empty() {
            return None;
        }
        let left = visible.start;
        if let Some(colors) = self.cached(row, visible.clone()) {
            return Some((left, colors));
        }
        let colors = self.colors(row, visible, buffer);
        let (start, len) = (pool.len(), colors.len());
        pool.extend_from_slice(colors);
        let block = None;
        (len > 0).then_some((left, Samples { block, start, len }))
    }
    /// Quita los extremos que se sabe transparentes.
    fn trim(&self, _: &Self::Row, span: Range<usize>) -> Range<usize> {
        span
    }
}
/// Color de cada punto por separado.
struct Points<P, C, S> {
    prepare: P,
    color: C,
    same: S,
}
impl<T, P, C, S> Source for Points<P, C, S>
where
    P: Fn(f64) -> T + Sync,
    C: Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    S: Fn(&T, &T) -> bool + Sync,
{
    type Row = T;
    fn row(&self, y: f64) -> T {
        (self.prepare)(y)
    }
    fn same(&self, a: &T, b: &T) -> bool {
        (self.same)(a, b)
    }
    fn colors<'a>(
        &'a self,
        row: &T,
        span: Range<usize>,
        buffer: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]] {
        buffer.clear();
        buffer.extend(span.map(|x| (self.color)(row, x as f64 + 0.5).unwrap_or_default()));
        buffer
    }
}
/// Tramos enteros. Sin fila no pinta nada.
struct Spans<P, F> {
    prepare: P,
    fill: F,
}
impl<T, P, F> Source for Spans<P, F>
where
    T: PartialEq,
    P: Fn(f64) -> Option<T> + Sync,
    F: Fn(&T, usize, &mut [[u8; 4]]) + Sync,
{
    type Row = Option<T>;
    fn row(&self, y: f64) -> Option<T> {
        (self.prepare)(y)
    }
    fn same(&self, a: &Option<T>, b: &Option<T>) -> bool {
        a == b
    }
    fn colors<'a>(
        &'a self,
        row: &Option<T>,
        span: Range<usize>,
        buffer: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]] {
        let Some(row) = row else { return &[] };
        buffer.clear();
        buffer.resize(span.len(), [0; 4]);
        (self.fill)(row, span.start, buffer);
        buffer
    }
}
/// Las filas de una celda sin giro vuelven a aparecer en posiciones no
/// consecutivas. Cada una tiene una sola copia, incluso entre franjas.
struct Pattern<R> {
    /// Dónde empieza cada fila de la celda, si se usa.
    rows: Vec<Option<usize>>,
    block: Arc<Vec<[u8; 4]>>,
    columns: Range<usize>,
    select: R,
}
impl<R> Source for Pattern<R>
where
    R: Fn(f64) -> Option<usize> + Sync,
{
    type Row = Option<usize>;
    fn row(&self, y: f64) -> Self::Row {
        (self.select)(y)
    }
    fn same(&self, a: &Self::Row, b: &Self::Row) -> bool {
        a == b
    }
    fn storage(&self, _: Range<usize>, _: Range<usize>, _: &Clip) -> usize {
        0
    }
    fn common(&self) -> usize {
        self.block.len()
    }
    fn cached(&self, row: &Self::Row, span: Range<usize>) -> Option<Samples> {
        Some(Samples {
            block: Some(self.block.clone()),
            start: self.rows[(*row)?]? + span.start - self.columns.start,
            len: span.len(),
        })
    }
    fn colors<'a>(
        &'a self,
        row: &Self::Row,
        span: Range<usize>,
        _: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]] {
        let Some(start) = row.and_then(|y| self.rows[y]) else {
            return &[];
        };
        &self.block[start..][span.start - self.columns.start..span.end - self.columns.start]
    }
}
/// Píxeles que coinciden con los de la superficie a partir de `left` y `top`.
struct Pixels<'a> {
    data: &'a [[u8; 4]],
    width: usize,
    left: usize,
    top: usize,
}
impl Source for Pixels<'_> {
    type Row = usize;
    fn row(&self, y: f64) -> usize {
        (y as usize - self.top) * self.width
    }
    fn same(&self, a: &usize, b: &usize) -> bool {
        a == b
            || self.data[*a..*a + self.width].as_flattened()
                == self.data[*b..*b + self.width].as_flattened()
    }
    const MEASURED: bool = true;
    fn storage(&self, rows: Range<usize>, columns: Range<usize>, clip: &Clip) -> usize {
        // En una capa con márgenes transparentes solo se guardan las
        // columnas con tinta. Las subfilas con el mismo recorte comparten
        // tanto el color como su reserva.
        let mut count = 0;
        for (i, y) in rows.enumerate() {
            let at = (y - self.top) * self.width;
            let share =
                i > 0 && clip.0[y * 4] == clip.0[y * 4 - 1] && self.same(&at, &(at - self.width));
            let copies = usize::from(!share)
                + (y * 4 + 1..y * 4 + 4)
                    .filter(|&j| clip.0[j] != clip.0[j - 1])
                    .count();
            if copies > 0 {
                count += copies * self.trim(&at, columns.clone()).len();
            }
        }
        count
    }
    fn colors<'a>(
        &'a self,
        &row: &usize,
        span: Range<usize>,
        _: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]] {
        &self.data[row + span.start - self.left..row + span.end - self.left]
    }
    fn trim(&self, &row: &usize, span: Range<usize>) -> Range<usize> {
        let line = &self.data[row + span.start - self.left..row + span.end - self.left];
        let Some(first) = line.iter().position(|p| p[3] > 0) else {
            return span.start..span.start;
        };
        let last = line.iter().rposition(|p| p[3] > 0).unwrap_or(first);
        span.start + first..span.start + last + 1
    }
}
/// Muestra más cercana de una textura sin girar.
struct Nearest<'a, R> {
    data: &'a [[u8; 4]],
    stride: usize,
    /// Columna de la textura para cada una de la superficie.
    columns: Vec<u32>,
    /// Si las columnas son consecutivas.
    exact: bool,
    /// Para imágenes grandes, las alturas que realmente se van a leer.
    mapped: Option<(usize, Vec<Option<usize>>)>,
    row: R,
}
/// Columna donde la textura no llega.
const OUTSIDE: u32 = u32::MAX;
impl<R: Fn(f64) -> Option<usize> + Sync> Source for Nearest<'_, R> {
    type Row = Option<usize>;
    fn row(&self, y: f64) -> Option<usize> {
        let row = match &self.mapped {
            Some((first, indices)) => indices[(y * 4.) as usize - first],
            None => (self.row)(y),
        };
        row.map(|row| row * self.stride)
    }
    fn strips(&self, rows: Range<usize>, clip: &Clip) -> usize {
        let Some((first, indices)) = &self.mapped else {
            return rows.len() * 4;
        };
        (rows.start * 4..rows.end * 4)
            .filter(|&j| {
                j == rows.start * 4
                    || indices[j - first] != indices[j - first - 1]
                    || clip.0[j] != clip.0[j - 1]
            })
            .count()
    }
    fn same(&self, a: &Option<usize>, b: &Option<usize>) -> bool {
        a == b
    }
    fn colors<'a>(
        &'a self,
        row: &Option<usize>,
        span: Range<usize>,
        buffer: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]] {
        let Some(row) = *row else { return &[] };
        let columns = &self.columns[span];
        if self.exact {
            let first = row + columns[0] as usize;
            return &self.data[first..first + columns.len()];
        }
        let line = &self.data[row..self.data.len().min(row + self.stride)];
        buffer.clear();
        buffer.extend(columns.iter().map(|&x| match x {
            OUTSIDE => [0; 4],
            x => line[x as usize],
        }));
        buffer
    }
}

impl Canvas {
    pub fn shade(&mut self, color: impl Fn(Point) -> Option<[u8; 4]> + Sync) {
        self.shade_rows(|y| y, |&y, x| color([x, y]));
    }

    /// Calcula una vez por subfila las coordenadas independientes de X.
    /// Cada trabajador conserva solo los datos de la fila en curso.
    pub fn shade_rows<T>(
        &mut self,
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    ) {
        self.shade_region([0, 0, self.width, self.height], prepare, color);
    }

    /// Limita el muestreo a una caja en coordenadas de la superficie.
    /// El recorte siempre se conserva con la precisión de las subfilas.
    pub fn shade_region<T>(
        &mut self,
        region: [usize; 4],
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    ) {
        let same = |_: &T, _: &T| false;
        self.sample(
            region,
            &Points {
                prepare,
                color,
                same,
            },
        );
    }

    /// Como `shade_region`, para un color que solo depende de X y de lo que
    /// devuelve `prepare`. Las subfilas de un píxel que parten del mismo valor,
    /// recorte y fondo se calculan una vez y se copian.
    pub fn shade_lines<T: PartialEq>(
        &mut self,
        region: [usize; 4],
        prepare: impl Fn(f64) -> T + Sync,
        color: impl Fn(&T, f64) -> Option<[u8; 4]> + Sync,
    ) {
        let same = T::eq;
        self.sample(
            region,
            &Points {
                prepare,
                color,
                same,
            },
        );
    }

    /// Como `shade_lines`, con los colores de un tramo escritos de una vez.
    /// `fill` recibe la primera columna y un búfer transparente. Donde
    /// `prepare` no da nada, no se pinta.
    pub fn shade_spans<T: PartialEq>(
        &mut self,
        region: [usize; 4],
        prepare: impl Fn(f64) -> Option<T> + Sync,
        fill: impl Fn(&T, usize, &mut [[u8; 4]]) + Sync,
    ) {
        self.sample(region, &Spans { prepare, fill });
    }

    /// Repite una celda ya proyectada a las columnas de la región. Cada
    /// índice elegido por `select` debe estar en `0..height`. `draw` recibe
    /// una muestra transparente por columna de la región.
    pub fn repeat_rows(
        &mut self,
        region: [usize; 4],
        height: usize,
        select: impl Fn(f64) -> Option<usize> + Sync,
        draw: impl Fn(usize, &mut [[u8; 4]]) + Sync,
    ) {
        let [left, top, right, bottom] = region;
        let width = right.saturating_sub(left);
        if width == 0 {
            return;
        }
        // Solo las filas de la celda que se ven, en una reserva.
        let fine = self.samples;
        let band = &self.clip.1;
        let lines = (top * fine).max(band.start)..(bottom * fine).min(band.end);
        let mut rows = vec![None; height];
        let mut used = Vec::new();
        for j in lines.start / fine * fine..lines.end.next_multiple_of(fine) {
            if let Some(y) = select((j as f64 + 0.5) / fine as f64)
                && rows[y].is_none()
            {
                rows[y] = Some(used.len() * width);
                used.push(y);
            }
        }
        let mut block = vec![[0; 4]; used.len() * width];
        super::bands(self.threads, width, &mut block, |first, lines| {
            for (line, &y) in lines.chunks_exact_mut(width).zip(&used[first..]) {
                draw(y, line);
            }
        });
        let pattern = Pattern {
            rows,
            block: Arc::new(block),
            columns: left..right,
            select,
        };
        self.sample(region, &pattern);
    }
    /// Pinta píxeles ya calculados para los de `region`, fila a fila.
    pub fn place(&mut self, region: [usize; 4], data: &[[u8; 4]]) {
        let [left, top, right, _] = region;
        let width = right.saturating_sub(left);
        let pixels = Pixels {
            data,
            width,
            left,
            top,
        };
        self.sample(region, &pixels);
    }

    /// Pinta sin interpolar una textura con filas de `stride` píxeles.
    /// `column` y `row` convierten cada coordenada, ya transformada por
    /// `inverse`, en un índice. Devuelven `None` donde la textura no llega.
    pub fn shade_nearest(
        &mut self,
        [left, top, right, bottom]: [usize; 4],
        inverse: Matrix,
        (data, stride): (&[[u8; 4]], usize),
        column: impl Fn(f64) -> Option<usize> + Sync,
        row: impl Fn(f64) -> Option<usize> + Sync,
    ) {
        let [a, b, c, d, e, f] = inverse.0;
        if b != 0. || c != 0. {
            return self.shade_region(
                [left, top, right, bottom],
                |y| y,
                |&y, x| {
                    let [u, v] = inverse.map([x, y]);
                    Some(data[row(v)? * stride + column(u)?])
                },
            );
        }
        // Sin giro, cada fila y cada columna eligen la misma muestra en toda
        // la superficie.
        let mut columns = vec![OUTSIDE; self.width];
        let right = right.min(self.width);
        let mut reach = right..left;
        for (x, slot) in columns.iter_mut().enumerate().take(right).skip(left) {
            if let Some(source) = column(a * (x as f64 + 0.5) + e) {
                *slot = source as u32;
                reach = reach.start.min(x)..x + 1;
            }
        }
        if reach.is_empty() {
            return;
        }
        let inside = columns[reach.clone()].windows(2);
        let top = top.max(self.clip.1.start / self.samples);
        let bottom = bottom
            .min(self.height)
            .min(self.clip.1.end.div_ceil(self.samples));
        if bottom <= top {
            return;
        }
        let lookup = |y| row(d * y + f);
        let mapped = (self.runs.is_some()
            && self.simple()
            && self.clip.2
            && reach.len() * (bottom - top) >= 65536)
            .then(|| {
                let indices = (top * 4..bottom * 4)
                    .map(|j| lookup((j as f64 + 0.5) * 0.25))
                    .collect();
                (top * 4, indices)
            });
        let texture = Nearest {
            data,
            stride,
            exact: inside
                .into_iter()
                .all(|v| v[0].checked_add(1) == Some(v[1])),
            columns,
            mapped,
            row: lookup,
        };
        self.sample([reach.start, top, reach.end, bottom], &texture);
    }

    fn sample(&mut self, region: [usize; 4], texture: &impl Source) {
        self.compose(
            |canvas| {
                let [left, top, right, bottom] = region;
                let Clip(_, band, _) = &canvas.clip;
                [
                    left,
                    top.max(band.start / canvas.samples),
                    right,
                    bottom.min(band.end.div_ceil(canvas.samples)),
                ]
            },
            |canvas| canvas.sample_on(region, texture),
        );
    }
    /// Una imagen pequeña no debería obligar a escribir las cuatro
    /// subfilas de toda la página. Guardamos solo el tramo que se ve,
    /// en orden de pintura y dentro del presupuesto de los rellenos.
    fn defer_texture<X: Source>(
        &mut self,
        [left, top, right, bottom]: [usize; 4],
        texture: &X,
    ) -> bool {
        if self.runs.is_none()
            || (!self.clip.2 && self.pending.is_some())
            || self.alpha.is_some()
            || self.composite.knockout
            || self.composite.backdrop.is_some()
            || self.composite.transfer.is_some()
            || self.composite.gray
        {
            return false;
        }
        self.drain();
        if self.pending.is_some() {
            self.commit_background();
        }
        let Some(runs) = &mut self.runs else {
            return false;
        };
        let clip = &self.clip.0;
        let height = bottom - top;
        let width = right - left;
        // Incluso si todas las alturas eligen muestras distintas deben
        // caber antes de empezar. No se repite el muestreo si falta sitio.
        let jobs = self.threads.min(width * height / 32768).max(1);
        let chunk = height.div_ceil(jobs);
        let stride = self.width;
        let composite = &self.composite;
        let blend_bytes = if composite.simple() {
            0
        } else {
            let mask = composite.mask.as_ref().map_or(0, |_| {
                height * stride + size_of::<Vec<u8>>() + 2 * size_of::<usize>()
            });
            mask + size_of::<Composite>() + 2 * size_of::<usize>()
        };
        let simple_clip = self.clip.2;
        let capacity = |first: usize| {
            if simple_clip {
                4
            } else {
                (first..first + 4)
                    .map(|j| clip[j].spans().len())
                    .sum::<usize>()
            }
        };
        // En recortes disjuntos cada intervalo puede requerir un tramo.
        // covered() solo combina intervalos, nunca aumenta su número.
        let mut room = vec![0; height.div_ceil(chunk)];
        let threads = if X::MEASURED && simple_clip { jobs } else { 1 };
        share(threads, room.iter_mut().enumerate(), |next| {
            while let Some((n, room)) = next() {
                let lines = top + n * chunk..bottom.min(top + (n + 1) * chunk);
                *room = if simple_clip {
                    texture.storage(lines, left..right, &self.clip)
                } else {
                    let count = lines.map(|y| capacity(y * 4)).sum::<usize>();
                    count.saturating_mul(width)
                };
            }
        });
        let strips = if simple_clip {
            height * 4
        } else {
            (top..bottom).map(|y| capacity(y * 4)).sum()
        };
        let colors = room
            .iter()
            .fold(texture.common(), |a, &b| a.saturating_add(b));
        let bytes = colors
            .saturating_mul(4)
            .saturating_add(strips * size_of::<Strip>())
            .saturating_add(blend_bytes);
        runs.insert_strips(top..bottom, bytes, |marks, rows| {
            // No retener una máscara de página entera por una sola marca.
            let blend = (!composite.simple()).then(|| {
                let mut blend = composite.clone();
                if let Some(mask) = &composite.mask && height < self.height {
                    blend.mask = Some(Arc::new(mask[top * stride..bottom * stride].to_vec()));
                }
                Arc::new(blend)
            });
            let parts = rows.chunks_mut(chunk).zip(room).enumerate();
            share(jobs, parts, |next| {
                let mut buffer = Vec::new();
                while let Some((n, (lines, room))) = next() {
                    let mut pool = Vec::with_capacity(room);
                    let mut previous: Option<(X::Row, Span, usize, Samples)> = None;
                    for (i, dst) in lines.iter_mut().enumerate() {
                        let at = n * chunk + i;
                        let first = (top + at) * 4;
                        if simple_clip && !(first..first + 4).any(|j| {
                            matches!(clip[j], Row::One([l, r]) if l < r && l < right as f64 && r > left as f64)
                        }) {
                            continue;
                        }
                        dst.reserve_exact(capacity(first));
                        for k in 0..4 {
                            let state = texture.row((first + k) as f64 * 0.25 + 0.125);
                            let mut sampled = None;
                            for span @ [l, r] in clip[first + k].covered() {
                                let a = left.max(l as usize);
                                let b = right.min(r.ceil() as usize);
                                if a >= b {
                                    continue;
                                }
                                // Una muestra puede cruzar el límite entre píxeles.
                                // Solo se comparte su color, cada fondo se mezcla aparte.
                                let (a, colors) = if let Some((prev, bounds, start, cached)) = &previous
                                    && *bounds == span && texture.same(prev, &state)
                                {
                                    if k != 0 && let Some(strip) = dst.last_mut()
                                        && strip.rows.end == k as u8 && strip.clip == span
                                        && strip.left == *start && strip.colors.shares(cached)
                                    {
                                        strip.rows.end += 1;
                                        continue;
                                    }
                                    (*start, cached.clone())
                                } else {
                                    let Some((a, colors)) = texture.capture(&state, a..b, &mut buffer, &mut pool)
                                    else { continue; };
                                    sampled = Some((span, a, colors.clone()));
                                    (a, colors)
                                };
                                dst.push(Strip {
                                    after: marks[at].len(),
                                    blend: blend.clone(),
                                    mask_start: at * stride,
                                    left: a,
                                    clip: span,
                                    rows: k as u8..k as u8 + 1,
                                    colors,
                                });
                            }
                            if let Some((span, a, colors)) = sampled {
                                previous = Some((state, span, a, colors));
                            }
                        }
                    }
                    if pool.is_empty() {
                        continue;
                    }
                    pool.shrink_to_fit();
                    let pool = Arc::new(pool);
                    // Las texturas anteriores ya tienen su reserva.
                    for strip in lines.iter_mut().flat_map(|line| line.iter_mut().rev()) {
                        strip.colors.block.get_or_insert_with(|| pool.clone());
                    }
                }
            });
        })
    }
    fn sample_on<X: Source>(&mut self, [left, top, right, bottom]: [usize; 4], texture: &X) {
        // Las filas que el recorte deja fuera no se visitan. Una página puede
        // tener miles de imágenes pequeñas, cada una con el suyo.
        let top = top.max(self.clip.1.start / self.samples);
        let bottom = bottom
            .min(self.height)
            .min(self.clip.1.end.div_ceil(self.samples));
        let right = right.min(self.width);
        if left >= right || top >= bottom {
            return;
        }
        if self.defer_texture([left, top, right, bottom], texture) {
            return;
        }
        // Una capa sigue plana si nada distingue las subfilas de un píxel.
        let fine = self.samples;
        let height = |j: usize| (j as f64 + 0.5) / fine as f64;
        let flat = self.flat
            && self.alpha.is_some()
            && (top..bottom).all(|y| {
                let first = y * fine;
                let state = texture.row(height(first));
                (first + 1..first + fine).all(|j| {
                    self.clip.0[j] == self.clip.0[first]
                        && texture.same(&texture.row(height(j)), &state)
                })
            });
        if flat {
            self.start_layer(1);
        } else {
            self.flush();
        }
        let Self {
            pixels,
            alpha,
            clip,
            width,
            composite,
            ..
        } = self;
        // Subfilas guardadas de cada píxel, y las que separan dos de ellas.
        let (samples, sub) = if flat { (1, fine) } else { (fine, 1) };
        let width = *width;
        let start = top * samples;
        let region = start * width..bottom * samples * width;
        let pixels = &mut pixels[region.clone()];
        let alpha = alpha.as_deref_mut().map(|a| &mut a[region]);
        // Consultar el fondo o la opacidad cuesta varias veces más que copiar.
        let effort = if composite.simple() { 1 } else { 4 };
        let bands = self
            .threads
            .min((((bottom - top) * samples * (right - left)) * effort / 131072).max(1));
        let stride = (bottom - top).div_ceil(bands) * samples * width;
        let paint = |base: usize, pixels: &mut [Color], mut opacity: Option<&mut [u8]>| {
            let mut states = Vec::with_capacity(samples);
            let mut buffer = Vec::new();
            for at in (0..pixels.len()).step_by(samples * width) {
                let first = start + base + at / width;
                // Solo se comparan y copian las columnas que cubre el recorte.
                let (mut from, mut to) = (right, left);
                for row in (0..samples).map(|k| &clip.0[first * sub + k]) {
                    for [l, r] in row.covered() {
                        from = from.min(l as usize);
                        to = to.max(r.ceil() as usize);
                    }
                }
                let (mut from, mut to) = (from.max(left), to.min(right));
                if from >= to {
                    continue;
                }
                // Saltar también los márgenes transparentes de la máscara.
                // El calado puede borrar el fondo incluso con opacidad cero.
                let base = first / samples * width;
                if !composite.knockout
                    && let Some(mask) = &composite.mask
                {
                    let part = &mask[base + from..base + to];
                    let Some(left) = part.iter().position(|&a| a != 0) else {
                        continue;
                    };
                    to = from + part.iter().rposition(|&a| a != 0).unwrap() + 1;
                    from += left;
                }
                states.clear();
                states.extend((first..first + samples).map(|j| texture.row(height(j * sub))));
                let even = states[1..].iter().all(|s| texture.same(&states[0], s));
                let visible = match even {
                    true => texture.trim(&states[0], from..to),
                    false => from..to,
                };
                if visible.is_empty() {
                    continue;
                }
                let span = at + visible.start..at + visible.end;
                let mut copies = 0u64;
                for k in 1..samples {
                    let other = span.start + k * width..span.end + k * width;
                    if (even || texture.same(&states[0], &states[k]))
                        && clip.0[first] == clip.0[first + k]
                        && pixels[span.clone()] == pixels[other.clone()]
                        && opacity
                            .as_deref()
                            .is_none_or(|a| a[span.clone()] == a[other])
                    {
                        copies |= 1 << k
                    }
                }
                for (k, state) in states.iter().enumerate() {
                    let place = at + k * width;
                    if copies >> k & 1 == 1 {
                        pixels.copy_within(span.clone(), place + visible.start);
                        if let Some(alpha) = &mut opacity {
                            alpha.copy_within(span.clone(), place + visible.start);
                        }
                        continue;
                    }
                    let row = &mut pixels[place..place + width];
                    let mut alpha = opacity.as_deref_mut().map(|a| &mut a[place..place + width]);
                    for [l, r] in clip.0[(first + k) * sub].covered() {
                        let a = (l as usize).max(visible.start);
                        let b = (r.ceil() as usize).min(visible.end);
                        if l >= r || a >= b {
                            continue;
                        }
                        let colors = texture.colors(state, a..b, &mut buffer);
                        if colors.is_empty() {
                            continue;
                        }
                        let alpha = alpha.as_deref_mut().map(|v| &mut v[a..b]);
                        composite.lay([l, r], (base, a), &mut row[a..b], alpha, colors);
                    }
                }
            }
        };
        if bands == 1 {
            paint(0, pixels, alpha);
            return;
        }
        let paint = &paint;
        std::thread::scope(|scope| {
            let mut a = alpha.map(|v| v.chunks_mut(stride));
            let mut it = pixels.chunks_mut(stride);
            let first = it.next().unwrap();
            let head = a.as_mut().and_then(Iterator::next);
            let mut jobs = Vec::new();
            for (index, chunk) in it.enumerate() {
                let aux = a.as_mut().and_then(Iterator::next);
                jobs.push(scope.spawn(move || paint((index + 1) * stride / width, chunk, aux)));
            }
            paint(0, first, head);
            for job in jobs {
                if let Err(e) = job.join() {
                    std::panic::resume_unwind(e);
                }
            }
        });
    }
}
/// Comprobar varios alfa a la vez con operaciones de palabra.
fn opaque(colors: &[[u8; 4]]) -> bool {
    let (blocks, tail) = colors.as_chunks::<8>();
    let mut alpha = u32::MAX;
    for block in blocks {
        for &pixel in block {
            alpha &= u32::from_ne_bytes(pixel);
        }
        if alpha.to_ne_bytes()[3] != 255 {
            return false;
        }
    }
    tail.iter().all(|p| p[3] == 255)
}

/// Opacidad de 0 a 1 de cada valor de un byte.
static WEIGHTS: [f32; 256] = {
    let mut table = [0.; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = (i as f64 / 255.) as f32;
        i += 1;
    }
    table
};
impl Composite {
    /// Mezcla los colores de un tramo que empieza en la columna `first`. Los
    /// píxeles de los extremos pueden estar cubiertos solo en parte.
    fn lay(
        &self,
        [l, r]: Span,
        (base, first): (usize, usize),
        row: &mut [Color],
        mut alpha: Option<&mut [u8]>,
        colors: &[[u8; 4]],
    ) {
        let count = row.len();
        // Centro cubierto por completo, si lo hay.
        let start = (l.ceil() as usize).saturating_sub(first).min(count);
        let end = (r as usize).saturating_sub(first).clamp(start, count);
        let replace = alpha.is_none() && self.simple();
        for i in (0..start).chain(end..count) {
            let x = (first + i) as f64;
            let [red, green, blue, a] = colors[i];
            let weight = ((x + 1.).min(r) - x.max(l)) * f64::from(a) / 255.;
            if replace {
                mix(&mut row[i], [red, green, blue], weight);
            } else {
                let alpha = alpha.as_deref_mut().map(|a| &mut a[i]);
                let place = base + first + i;
                self.write(&mut row[i], alpha, place, [red, green, blue], weight as f32);
            }
        }
        let inner = start..end;
        let (row, colors) = (&mut row[inner.clone()], &colors[inner.clone()]);
        let mut alpha = alpha.map(|a| &mut a[inner]);
        if replace {
            // Una franja de fotografía opaca no necesita comprobar la opacidad
            // entre escrituras. Los bordes fraccionarios ya están resueltos.
            if count >= 64 && opaque(colors) {
                for (dst, &[r, g, b, _]) in row.iter_mut().zip(colors) {
                    *dst = [r, g, b];
                }
                return;
            }
            for (dst, &[r, g, b, a]) in row.iter_mut().zip(colors) {
                match a {
                    255 => *dst = [r, g, b],
                    0 => {}
                    _ => {
                        // El divisor impar impide empates. Redondear el
                        // numerador entero da el mismo resultado que mix.
                        let a = u16::from(a);
                        for (d, s) in dst.iter_mut().zip([r, g, b]) {
                            *d = ((u16::from(s) * a + u16::from(*d) * (255 - a) + 127) / 255) as u8;
                        }
                    }
                }
            }
            return;
        }
        let place = base + first + start;
        if self.simple()
            && let Some(below) = alpha.as_deref_mut()
            && below.iter().all(|&a| a == 0)
        {
            for ((dst, alpha), &[r, g, b, a]) in row.iter_mut().zip(below).zip(colors) {
                if a != 0 {
                    *dst = [r, g, b];
                    *alpha = a;
                }
            }
            return;
        }
        // Con papel y muestra opacos, Multiply se reduce a un producto
        // por canal. En los bordes se conserva la cobertura fraccionaria.
        if self.blend == Blend::Multiply
            && alpha.is_none()
            && !self.knockout
            && !self.gray
            && self.opacity == 1.
            && self.mask.is_none()
            && self.transfer.is_none()
            && self.backdrop.is_none()
        {
            for (dst, &[r, g, b, a]) in row.iter_mut().zip(colors) {
                if a == 255 {
                    for (d, s) in dst.iter_mut().zip([r, g, b]) {
                        *d = ((u16::from(*d) * u16::from(s) + 127) / 255) as u8;
                    }
                } else if a != 0 {
                    self.write(dst, None, 0, [r, g, b], WEIGHTS[usize::from(a)]);
                }
            }
            return;
        }
        let cover = self.mask.as_ref().map(|m| &m[place..place + row.len()]);
        if self.cover(row, alpha.as_deref_mut(), colors, cover) {
            return;
        }
        for (i, (dst, &[r, g, b, a])) in row.iter_mut().zip(colors).enumerate() {
            let alpha = alpha.as_deref_mut().map(|a| &mut a[i]);
            self.write(dst, alpha, place + i, [r, g, b], WEIGHTS[usize::from(a)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_runs_keep_partial_edges_and_isolated_transparency() {
        let blend = Composite::default();
        for width in [63, 64, 65, 66, 73] {
            let span = [2.25, 2. + width as f64 - 0.125];
            let mut colors: Vec<_> = (0..width).map(|i| [i as u8, 41, 237, 255]).collect();
            for i in 0..width {
                for alpha in [255, 0, 127] {
                    colors[i][3] = alpha;
                    let mut row = vec![[71, 23, 45]; width];
                    let mut expected = row.clone();
                    blend.lay(span, (0, 2), &mut row, None, &colors);
                    for j in 0..width {
                        blend.lay(span, (0, 2 + j), &mut expected[j..=j], None, &colors[j..=j]);
                    }
                    assert_eq!(row, expected, "width={width} index={i} alpha={alpha}");
                }
                colors[i][3] = 255;
            }
        }
    }

    #[test]
    fn blocks_match_each_sample() {
        use Blend::*;
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };
        for blend in [
            Normal, Multiply, Screen, Darken, Lighten, Overlay, HardLight, SoftLight, ColorDodge,
            ColorBurn, Difference, Exclusion, Luminosity,
        ] {
            for (opacity, masked, width) in [
                (1., false, 4099),
                (0.57, false, 4096),
                (0.3, true, 4111),
                (1., true, 15),
            ] {
                let mut level = |i: usize| match i % 5 {
                    0 => 0,
                    1 => 255,
                    _ => random(),
                };
                let colors: Vec<_> = (0..width)
                    .map(|i| [level(i), level(i / 5), level(i / 3), level(i / 7)])
                    .collect();
                let paper: Vec<_> = (0..width)
                    .map(|i| [level(i / 25), level(i / 2), level(i / 11)])
                    .collect();
                let mask = (0..width).map(|i| level(i / 4)).collect::<Vec<_>>();
                let composite = Composite {
                    blend,
                    opacity,
                    mask: masked.then(|| std::sync::Arc::new(mask)),
                    ..Default::default()
                };
                let below: Vec<_> = (0..width).map(|i| level(i / 6)).collect();
                for layer in [false, true] {
                    let mut row = paper.clone();
                    let mut alpha = below.clone();
                    let covers = layer.then_some(&mut alpha[..]);
                    composite.lay([0., width as f64], (0, 0), &mut row, covers, &colors);
                    for (i, &[r, g, b, a]) in colors.iter().enumerate() {
                        let (mut color, mut cover) = (paper[i], below[i]);
                        let dest = layer.then_some(&mut cover);
                        composite.write(&mut color, dest, i, [r, g, b], f32::from(a) / 255.);
                        let found = (row[i], alpha[i]);
                        assert_eq!(found, (color, cover), "{blend:?} {opacity} {layer} {i}");
                    }
                }
            }
        }
    }
    #[test]
    fn multiply_on_paper_matches_compositing_each_sample() {
        let blend = Composite {
            blend: Blend::Multiply,
            ..Default::default()
        };
        let colors: Vec<_> = (0..=255).map(|s| [s, s, s, 255 - s % 3]).collect();
        for d in 0..=255 {
            let mut row = [[d; 3]; 256];
            blend.lay([0., 256.], (0, 0), &mut row, None, &colors);
            for (pixel, &[r, g, b, a]) in row.iter().zip(&colors) {
                let mut expected = [d; 3];
                blend.write(&mut expected, None, 0, [r, g, b], f32::from(a) / 255.);
                assert_eq!(*pixel, expected);
            }
        }
    }
    #[test]
    fn shade_rows_prepares_once_per_subrow_across_bands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = AtomicUsize::new(0);
        let mut actual = Canvas::new(512, 192, 3, 1 << 22).unwrap();
        actual.set_threads(4);
        actual.shade_rows(
            |y| {
                count.fetch_add(1, Ordering::Relaxed);
                y.floor() as u8
            },
            |&red, x| Some([red, (x as usize % 251) as u8, 17, 255]),
        );
        let pixels = actual.finish();
        assert_eq!(count.load(Ordering::Relaxed), 192 * 3);
        for (i, pixel) in pixels.iter().enumerate() {
            assert_eq!(*pixel, [(i / 512) as u8, (i % 512 % 251) as u8, 17]);
        }
    }

    #[test]
    fn sampling_only_visits_the_rows_that_the_clip_keeps() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for (y, height, rows) in [(20., 8., 8), (0., 3.5, 4), (590.25, 40., 10), (300., 0., 0)] {
            for threads in [1, 5] {
                let mut canvas = Canvas::new(500, 600, 4, 16 << 20).unwrap();
                canvas.set_threads(threads);
                let mut path = Path::default();
                path.rect(Matrix::default(), [100., y, 9., height]).unwrap();
                canvas.clip(&path, false).unwrap();
                let calls = AtomicUsize::new(0);
                canvas.shade_lines(
                    [0, 0, 500, 600],
                    |y| {
                        calls.fetch_add(1, Ordering::Relaxed);
                        y as u8
                    },
                    |&v, x| Some([v, x as u8, 0, 255]),
                );
                assert_eq!(calls.into_inner(), rows * 4, "{y} {height} {threads}");
                let painted = canvas.finish().iter().filter(|c| c[2] == 0).count();
                assert!(painted <= rows * 9, "{painted}");
            }
        }
    }
    #[test]
    fn regional_sampling_preserves_absolute_coordinates_and_clip() {
        let run = |limited| {
            let mut canvas = Canvas::new(515, 513, 3, 1 << 25).unwrap();
            canvas.set_threads(4);
            let mut path = Path::default();
            path.rect(Matrix::default(), [7.6, 20.8, 380.4, 425.7])
                .unwrap();
            canvas.clip(&path, false).unwrap();
            let color = |x: f64, y: f64| [(x * 0.4) as u8, (y * 0.3) as u8, 188, 144];
            if limited {
                canvas.shade_region([21, 31, usize::MAX, 381], |y| y, |&y, x| Some(color(x, y)));
                canvas.shade_region([0, 513, 10, usize::MAX], |_| panic!(), |_, _| None);
            } else {
                canvas
                    .shade(|[x, y]| (x >= 21. && (31.0..381.0).contains(&y)).then(|| color(x, y)));
            }
            canvas.finish()
        };
        assert_eq!(run(true), run(false));
    }
}
