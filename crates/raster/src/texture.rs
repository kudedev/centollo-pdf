//! Pinta texturas por filas: imágenes, grupos, patrones y degradados. Los
//! colores de un tramo se calculan primero y después se mezclan de una vez.
use super::*;
use std::ops::Range;

/// Fila de colores según la altura de una subfila.
trait Source: Sync {
    type Row;
    fn row(&self, y: f64) -> Self::Row;
    /// Si dos subfilas tienen los mismos colores.
    fn same(&self, a: &Self::Row, b: &Self::Row) -> bool;
    /// Colores de las columnas de `span`, o nada si esa fila no pinta. Puede
    /// prestarlos o escribirlos en `buffer`.
    fn colors<'a>(
        &'a self,
        row: &Self::Row,
        span: Range<usize>,
        buffer: &'a mut Vec<[u8; 4]>,
    ) -> &'a [[u8; 4]];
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
    row: R,
}
/// Columna donde la textura no llega.
const OUTSIDE: u32 = u32::MAX;
impl<R: Fn(f64) -> Option<usize> + Sync> Source for Nearest<'_, R> {
    type Row = Option<usize>;
    fn row(&self, y: f64) -> Option<usize> {
        (self.row)(y).map(|row| row * self.stride)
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
        let texture = Nearest {
            data,
            stride,
            exact: inside
                .into_iter()
                .all(|v| v[0].checked_add(1) == Some(v[1])),
            columns,
            row: |y| row(d * y + f),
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
                let (from, to) = (from.max(left), to.min(right));
                if from >= to {
                    continue;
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
                    let base = (first + k) / samples * width;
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
            for (dst, &[r, g, b, a]) in row.iter_mut().zip(colors) {
                match a {
                    255 => *dst = [r, g, b],
                    0 => {}
                    _ => mix(dst, [r, g, b], f64::from(a) / 255.),
                }
            }
            return;
        }
        let place = base + first + start;
        if self.knockout || self.gray || self.transfer.is_some() || self.blend != Blend::Normal {
            for (i, (dst, &[r, g, b, a])) in row.iter_mut().zip(colors).enumerate() {
                let alpha = alpha.as_deref_mut().map(|a| &mut a[i]);
                self.write(dst, alpha, place + i, [r, g, b], WEIGHTS[usize::from(a)]);
            }
            return;
        }
        // Lo mismo que `write` en el modo normal, sin sus casos raros.
        let mask = self.mask.as_ref().map(|m| &m[place..place + row.len()]);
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
