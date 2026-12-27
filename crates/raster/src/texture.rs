//! Pinta texturas por filas: imágenes, grupos, patrones y degradados. Los
//! colores de un tramo se calculan primero y después se mezclan de una vez.
use super::*;
use std::ops::Range;

type Samples = Arc<[[u8; 4]]>;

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
        self.colors.len() * self.rows.len()
    }
    pub(super) fn end(&self) -> usize {
        self.left + self.colors.len()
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
            &self.colors,
        );
    }

    pub(super) fn paint(&self, line: &mut [Color], width: usize) {
        let first = usize::from(self.rows.start) * width + self.left;
        let size = self.colors.len();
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
    /// Cota de tramos distintos. Cada banda empieza sin muestras anteriores.
    fn strips(&self, rows: Range<usize>, _: &Clip, _: usize) -> usize {
        rows.len() * 4
    }
    fn storage(
        &self,
        rows: Range<usize>,
        columns: Range<usize>,
        clip: &Clip,
        chunk: usize,
    ) -> usize {
        self.strips(rows, clip, chunk)
            .saturating_mul(columns.len() * 4 + 2 * size_of::<usize>())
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
    ) -> Option<(usize, Samples)> {
        let visible = self.trim(row, span);
        if visible.is_empty() {
            return None;
        }
        let start = visible.start;
        if let Some(colors) = self.cached(row, visible.clone()) {
            return Some((start, colors));
        }
        let colors = self.colors(row, visible, buffer);
        (!colors.is_empty()).then(|| (start, colors.into()))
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
struct Pattern<R, F> {
    rows: Vec<std::sync::OnceLock<Samples>>,
    columns: Range<usize>,
    select: R,
    draw: F,
}
impl<R, F> Pattern<R, F>
where
    F: Fn(usize) -> Samples,
{
    fn line(&self, y: usize) -> &Samples {
        self.rows[y].get_or_init(|| (self.draw)(y))
    }
}
impl<R, F> Source for Pattern<R, F>
where
    R: Fn(f64) -> Option<usize> + Sync,
    F: Fn(usize) -> Samples + Sync,
{
    type Row = Option<usize>;
    fn row(&self, y: f64) -> Self::Row {
        (self.select)(y)
    }
    fn same(&self, a: &Self::Row, b: &Self::Row) -> bool {
        a == b
    }
    fn storage(&self, rows: Range<usize>, columns: Range<usize>, clip: &Clip, _: usize) -> usize {
        let whole = columns == self.columns
            && clip.span().is_some_and(|[l, r]| {
                l as usize <= columns.start && r.ceil() as usize >= columns.end
            });
        let count = if whole {
            self.rows.len().min(rows.len() * 4)
        } else {
            rows.len() * 4
        };
        count.saturating_mul(columns.len() * 4 + 2 * size_of::<usize>())
    }
    fn cached(&self, row: &Self::Row, span: Range<usize>) -> Option<Samples> {
        let y = (*row)?;
        (span == self.columns).then(|| self.line(y).clone())
    }
    fn colors<'a>(
        &'a self,
        row: &Self::Row,
        span: Range<usize>,
        _: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]] {
        let Some(y) = *row else {
            return &[];
        };
        &self.line(y)[span.start - self.columns.start..span.end - self.columns.start]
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
    fn storage(
        &self,
        rows: Range<usize>,
        columns: Range<usize>,
        clip: &Clip,
        chunk: usize,
    ) -> usize {
        // En una capa con márgenes transparentes solo se guardan las
        // columnas con tinta. Las subfilas con el mismo recorte comparten
        // tanto el color como su reserva.
        let mut bytes = 0;
        for (i, y) in rows.enumerate() {
            let at = (y - self.top) * self.width;
            let share = !i.is_multiple_of(chunk)
                && clip.0[y * 4] == clip.0[y * 4 - 1]
                && self.same(&at, &(at - self.width));
            let copies = usize::from(!share)
                + (y * 4 + 1..y * 4 + 4)
                    .filter(|&j| clip.0[j] != clip.0[j - 1])
                    .count();
            if copies > 0 {
                let visible = self.trim(&at, columns.clone());
                if !visible.is_empty() {
                    bytes += copies * (visible.len() * 4 + 2 * size_of::<usize>());
                }
            }
        }
        bytes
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
    fn strips(&self, rows: Range<usize>, clip: &Clip, chunk: usize) -> usize {
        let Some((first, indices)) = &self.mapped else {
            return rows.len() * 4;
        };
        (rows.start * 4..rows.end * 4)
            .filter(|&j| {
                (j - rows.start * 4).is_multiple_of(chunk * 4)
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
    /// índice elegido por `select` debe estar en `0..height` y `draw` debe
    /// entregar exactamente una muestra por columna de la región.
    pub fn repeat_rows(
        &mut self,
        region: [usize; 4],
        height: usize,
        select: impl Fn(f64) -> Option<usize> + Sync,
        draw: impl Fn(usize) -> Arc<[[u8; 4]]> + Sync,
    ) {
        self.sample(
            region,
            &Pattern {
                rows: (0..height).map(|_| Default::default()).collect(),
                columns: region[0]..region[2],
                select,
                draw,
            },
        );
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
        let bytes = if simple_clip {
            texture
                .storage(top..bottom, left..right, &self.clip, chunk)
                .saturating_add(height * 4 * size_of::<Strip>())
        } else {
            let count = (top..bottom).map(|y| capacity(y * 4)).sum::<usize>();
            count.saturating_mul(size_of::<Strip>() + width * 4 + 2 * size_of::<usize>())
        }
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
            let parts = rows.chunks_mut(chunk).enumerate();
            share(jobs, parts, |next| {
                let mut buffer = Vec::new();
                while let Some((n, lines)) = next() {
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
                                        && strip.left == *start && Arc::ptr_eq(&strip.colors, cached)
                                    {
                                        strip.rows.end += 1;
                                        continue;
                                    }
                                    (*start, cached.clone())
                                } else {
                                    let Some((a, colors)) = texture.capture(&state, a..b, &mut buffer)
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
        let bands = self
            .threads
            .min((((bottom - top) * samples * (right - left)) / 131072).max(1));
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
        if self.knockout || self.gray || self.transfer.is_some() || self.blend != Blend::Normal {
            for (i, (dst, &[r, g, b, a])) in row.iter_mut().zip(colors).enumerate() {
                let alpha = alpha.as_deref_mut().map(|a| &mut a[i]);
                self.write(dst, alpha, place + i, [r, g, b], WEIGHTS[usize::from(a)]);
            }
            return;
        }
        // Lo mismo que `write` en el modo normal, sin sus casos raros.
        let mask = self.mask.as_ref().map(|m| &m[place..place + row.len()]);
        // Con papel opaco, la opacidad de salida es siempre uno. Evitamos
        // dividir los tres canales y consultar el alfa en cada píxel.
        if alpha.is_none() {
            for (i, (dst, &[r, g, b, a])) in row.iter_mut().zip(colors).enumerate() {
                let cover = mask.map_or(1., |m| WEIGHTS[usize::from(m[i])]);
                let sa = WEIGHTS[usize::from(a)] * self.opacity * cover;
                if sa == 1. {
                    *dst = [r, g, b];
                } else if sa > 0. {
                    for (d, s) in dst.iter_mut().zip([r, g, b]) {
                        let v = f32::from(*d);
                        *d = byte(v + (f32::from(s) - v) * sa);
                    }
                }
            }
            return;
        }
        for (i, (dst, &[r, g, b, a])) in row.iter_mut().zip(colors).enumerate() {
            let cover = mask.map_or(1., |m| f32::from(m[i]) / 255.);
            let sa = WEIGHTS[usize::from(a)] * self.opacity * cover;
            if sa <= 0. {
                continue;
            }
            let below = alpha.as_deref_mut().map(|a| &mut a[i]);
            let da = below.as_deref().map_or(1., |a| f32::from(*a) / 255.);
            if sa == 1. || (da == 0. && sa >= f32::MIN_POSITIVE) {
                *dst = [r, g, b];
                if let Some(below) = below {
                    *below = byte(sa * 255.);
                }
                continue;
            }
            let total = sa + da * (1. - sa);
            for (d, s) in dst.iter_mut().zip([r, g, b]) {
                let v = f32::from(*d);
                *d = byte(v + (f32::from(s) - v) * sa / total);
            }
            if let Some(below) = below {
                *below = byte(total * 255.);
            }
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
}
