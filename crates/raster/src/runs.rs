//! Rellenos opacos en orden de pintura. Guardar los intervalos recortados
//! permite combinar cuatro subfilas en caché, sin recorrer cuatro imágenes
//! completas. Al cambiar de modo se materializan en el mismo orden.
use super::*;

// Los cuatro muestreos verticales de una línea comparten almacenamiento.
// El orden entre marcas de una misma subfila no cambia y la línea se
// mezcla una vez que se han pintado las cuatro subfilas.
pub(super) struct Runs {
    pub(super) paper: Color,
    background: Option<Mark>,
    prefix: Option<Arc<Layer>>,
    rows: Vec<Vec<Mark>>,
    // Solo se reserva al encontrar la primera textura que cabe en la lista.
    strips: Vec<Vec<texture::Strip>>,
    remaining: usize,
    replay: usize,
}

impl Runs {
    pub(super) fn new(w: usize, h: usize, samples: usize, spare: usize) -> Option<Self> {
        if samples != 4 || w * h < 65536 {
            return None;
        }
        // Una imagen a tamaño de página ocupa cuatro bytes por píxel.
        // Reservar margen para los tramos y las filas de trabajo sin
        // sobrepasar lo que queda del límite de la superficie.
        let budget = spare.min((w * h * 5).max(16 << 20));
        let lanes = if w * h >= 2 << 20 { 16 } else { 8 };
        let remaining = budget.checked_sub(h * size_of::<Vec<Mark>>() + (lanes * 4 + 1) * w * 3)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(h).ok()?;
        rows.resize_with(h, Vec::new);
        Some(Self {
            paper: [255; 3],
            rows,
            strips: Vec::new(),
            remaining,
            replay: (w * h).saturating_mul(8),
            background: None,
            prefix: None,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.strips.is_empty()
            && self.background.is_none()
            && self.prefix.is_none()
            && self.rows.iter().all(Vec::is_empty)
    }

    #[inline]
    pub(super) fn push(&mut self, i: usize, span: Span, color: Color) -> bool {
        let row = &mut self.rows[i / 4];
        if row.len() == row.capacity() {
            let room = Room::new(self.prefix.is_some(), self.rows.len(), self.remaining);
            let row = &mut self.rows[i / 4];
            let Some(cost) = room.grow(row, self.remaining) else {
                return false;
            };
            self.remaining -= cost;
            row.push(Mark::new(i, span, color, 1.));
            return true;
        }
        row.push(Mark::new(i, span, color, 1.));
        true
    }
    /// Filas de píxeles para añadirles marcas a la vez, y lo que pueden ocupar.
    pub(super) fn lines(&mut self, lines: std::ops::Range<usize>) -> (&mut [Vec<Mark>], Room) {
        let room = Room::new(self.prefix.is_some(), self.rows.len(), self.remaining);
        (&mut self.rows[lines], room)
    }
    /// Anota lo que queda libre después de llenar `lines`.
    pub(super) fn spend(&mut self, left: usize) {
        self.remaining = left;
    }

    fn paint_row(&self, y: usize, dst: &mut [Color], w: usize) {
        if let Some(run) = &self.background {
            for sub in dst.chunks_exact_mut(w) {
                paint(sub, run.span[0], run.span[1], run.color);
            }
        }
        self.paint_marks(y, dst, w, None);
    }

    fn prefix(&self, y: usize) -> &[Mark] {
        self.prefix.as_deref().map_or(&[], |layer| layer.line(y))
    }
    fn strips(&self, y: usize) -> &[texture::Strip] {
        self.strips.get(y).map_or(&[], Vec::as_slice)
    }

    /// Una textura se intercala entre las marcas que había al recibirla y
    /// las que lleguen después. Las reservas salen del mismo cupo.
    pub(super) fn insert_strips(
        &mut self,
        lines: std::ops::Range<usize>,
        bytes: usize,
        draw: impl FnOnce(&[Vec<Mark>], &mut [Vec<texture::Strip>]),
    ) -> bool {
        let overhead = if self.strips.is_empty() {
            self.rows.len() * size_of::<Vec<texture::Strip>>()
        } else {
            0
        };
        let Some(left) = self.remaining.checked_sub(bytes.saturating_add(overhead)) else {
            return false;
        };
        if self.strips.is_empty() {
            if self.strips.try_reserve_exact(self.rows.len()).is_err() {
                return false;
            }
            self.strips.resize_with(self.rows.len(), Vec::new);
        }
        self.remaining = left;
        draw(&self.rows[lines.clone()], &mut self.strips[lines]);
        true
    }

    /// Leer solo la subfila que el grupo necesita. Limitar la suma de las
    /// lecturas para que una sucesión de grupos anidados o superpuestos
    /// no vuelva a ejecutar las marcas de la página indefinidamente.
    pub(super) fn backdrop(
        &mut self,
        width: usize,
        w: usize,
        to_parent: Matrix,
        data: &mut [[u8; 4]],
        threads: usize,
    ) -> bool {
        let [a, 0., 0., d, e, f] = to_parent.0 else {
            return false;
        };
        let sample = |i: usize| {
            let v = d * (i as f64 + 0.5) + f;
            (0. ..self.rows.len() as f64)
                .contains(&v)
                .then_some((v * 4.) as usize)
        };
        for sub in (0..data.len() / w).filter_map(sample) {
            let Some(left) = self.replay.checked_sub(self.weight(sub / 4, width)) else {
                return false;
            };
            self.replay = left;
        }
        let aligned = a == 1. && e.fract() == 0. && e >= 0. && e + w as f64 <= width as f64;
        super::bands(threads.min(8), w, data, |first, rows| {
            let mut line = vec![self.paper; width];
            for (i, dst) in rows.chunks_exact_mut(w).enumerate() {
                let Some(sub) = sample(first + i) else {
                    continue;
                };
                line.fill(self.paper);
                if let Some(bg) = &self.background {
                    paint(&mut line, bg.span[0], bg.span[1], bg.color);
                }
                self.paint_marks(sub / 4, &mut line, width, Some(sub % 4));
                if aligned {
                    for (pixel, &[r, g, b]) in dst.iter_mut().zip(&line[e as usize..]) {
                        *pixel = [r, g, b, 255];
                    }
                    continue;
                }
                for (x, pixel) in dst.iter_mut().enumerate() {
                    let u = a * (x as f64 + 0.5) + e;
                    if (0. ..width as f64).contains(&u) {
                        let [r, g, b] = line[u as usize];
                        *pixel = [r, g, b, 255];
                    }
                }
            }
        });
        true
    }

    #[inline]
    fn paint_marks(&self, y: usize, dst: &mut [Color], w: usize, sub: Option<usize>) {
        let mut marks = self.rows[y].iter().enumerate().peekable();
        let paint = |dst: &mut [Color], run: &Mark| {
            if let Some(k) = sub {
                if run.subrow() == k {
                    run.paint(dst);
                }
                return;
            }
            let start = run.subrow() * w;
            run.paint(&mut dst[start..start + w]);
        };
        for run in self.prefix(y) {
            paint(dst, run);
        }
        for strip in self.strips(y) {
            while let Some((_, run)) = marks.next_if(|(i, _)| *i < strip.after) {
                paint(dst, run);
            }
            if let Some(k) = sub {
                strip.paint_sample(k as u8, dst);
            } else {
                strip.paint(dst, w);
            }
        }
        for (_, run) in marks {
            paint(dst, run);
        }
    }

    // Cada intervalo procesa dos bordes fraccionarios. Dividir por coste
    // estimado y no solo por altura evita franjas muy desiguales.
    fn weight(&self, y: usize, w: usize) -> usize {
        const EDGE_COST: usize = 32;
        let images = self
            .strips(y)
            .iter()
            .map(texture::Strip::work)
            .sum::<usize>();
        w + images + (self.rows[y].len() + self.prefix(y).len()) * EDGE_COST
    }
    /// Coste total y número de franjas que conviene resolver a la vez.
    pub(super) fn split(&self, w: usize, h: usize) -> (usize, usize) {
        // En superficies grandes, repartir también la mezcla de subfilas.
        // Las teselas pequeñas mantienen el límite de ocho puestos.
        let lanes = if w * h >= 2 << 20 { 16 } else { 8 };
        const MIN_WORK: usize = 300_000;
        let total: usize = (0..h).map(|y| self.weight(y, w)).sum();
        (total, (total / MIN_WORK).clamp(1, lanes).min(h))
    }

    /// Mezcla los intervalos y las últimas figuras sin guardar los cruces
    /// de toda la página. Las cuatro subfilas viven solo hasta emitir la banda.
    pub(super) fn finish_queue(
        self,
        pixels: Vec<Color>,
        queue: &queue::Queue,
        w: usize,
        h: usize,
        rows: usize,
        threads: usize,
    ) -> Vec<Color> {
        let mut out = if pixels.len() == w * h {
            pixels
        } else {
            drop(pixels);
            vec![[0; 3]; w * h]
        };
        let mut paper = vec![self.paper; w];
        if let Some(run) = &self.background {
            paint(&mut paper, run.span[0], run.span[1], run.color);
        }
        let work = out.chunks_mut(w * rows).enumerate();
        share(threads, work, |next| {
            let mut paint = queue.painter(rows, w, h);
            let mut scratch = vec![[0; 3]; rows * 4 * w];
            while let Some((batch, target)) = next() {
                let first = batch * rows;
                let lines = first..first + target.len() / w;
                if !queue.touches(lines.clone())
                    && lines.clone().all(|i| {
                        self.rows[i].is_empty()
                            && self.prefix(i).is_empty()
                            && self.strips(i).iter().all(texture::Strip::full_height)
                    })
                {
                    for (dst, i) in target.chunks_exact_mut(w).zip(lines) {
                        dst.copy_from_slice(&paper);
                        for strip in self.strips(i) {
                            strip.paint_sample(0, dst);
                        }
                    }
                    continue;
                }
                let band = &mut scratch[..4 * target.len()];
                for (i, dst) in band.chunks_exact_mut(4 * w).enumerate() {
                    for sub in dst.chunks_exact_mut(w) {
                        sub.copy_from_slice(&paper);
                    }
                    self.paint_marks(first + i, dst, w, None);
                }
                paint(first, band);
                for (dst, src) in target.chunks_exact_mut(w).zip(band.chunks_exact(w * 4)) {
                    let line = |k| src[k * w..][..w].as_flattened();
                    reduce(dst.as_flattened_mut(), line(0), line(1), line(2), line(3));
                }
            }
        });
        out
    }

    pub(super) fn finish(
        self,
        mut pixels: Vec<Color>,
        w: usize,
        h: usize,
        threads: usize,
    ) -> Vec<Color> {
        if threads >= 2 && pixels.len() != w * h {
            drop(pixels);
            pixels = vec![[0; 3]; w * h];
        } else {
            pixels.resize(w * h, self.paper);
        }
        let (total, jobs) = self.split(w, h);
        let jobs = jobs.min(threads.max(1));
        // El mismo fondo ya redondeado se comparte entre todas las bandas.
        let mut background = vec![self.paper; w];
        if let Some(run) = &self.background {
            paint(&mut background, run.span[0], run.span[1], run.color);
        }
        let draw = |y0: usize, out: &mut [Color]| {
            let mut line = vec![self.paper; 4 * w];
            for (i, dst) in out.chunks_exact_mut(w).enumerate() {
                let marks = &self.rows[y0 + i];
                let strips = self.strips(y0 + i);
                if marks.is_empty()
                    && self.prefix(y0 + i).is_empty()
                    && strips.iter().all(texture::Strip::full_height)
                {
                    dst.copy_from_slice(&background);
                    for strip in strips {
                        strip.paint_sample(0, dst);
                    }
                    continue;
                }
                // Fuera de las marcas las cuatro subfilas son idénticas.
                let (mut left, mut right) = (w as f64, 0.0_f64);
                for run in self.prefix(y0 + i).iter().chain(marks) {
                    left = left.min(run.span[0]);
                    right = right.max(run.span[1]);
                }
                for strip in self.strips(y0 + i) {
                    left = left.min(strip.left as f64);
                    right = right.max(strip.end() as f64);
                }
                let right = (right.ceil() as usize).min(w);
                let left = (left as usize).min(right);
                dst[..left].copy_from_slice(&background[..left]);
                dst[right..].copy_from_slice(&background[right..]);
                if left == right {
                    continue;
                }
                for sub in line.chunks_exact_mut(w) {
                    sub[left..right].copy_from_slice(&background[left..right]);
                }
                self.paint_marks(y0 + i, &mut line, w, None);
                // Dar al vectorizador cuatro tramos contiguos de igual longitud.
                let stride = w * 3;
                let (a, rest) = line.as_flattened().split_at(stride);
                let (b, rest) = rest.split_at(stride);
                let (c, d) = rest.split_at(stride);
                let part = left * 3..right * 3;
                let dst = &mut dst.as_flattened_mut()[part.clone()];
                reduce(
                    dst,
                    &a[part.clone()],
                    &b[part.clone()],
                    &c[part.clone()],
                    &d[part],
                );
            }
        };
        std::thread::scope(|scope| {
            let mut remaining = pixels.as_mut_slice();
            let mut start = 0;
            let mut work = 0;
            let f = &draw;
            // Esperar también la salida nativa antes de prestar los puestos
            // a la siguiente página, incluso si la última banda acaba pronto.
            let mut bands = Vec::with_capacity(jobs - 1);
            for k in 1..jobs {
                let mut end = start;
                let target = total / jobs * k;
                while end < h - (jobs - k) && (end == start || work < target) {
                    work += self.weight(end, w);
                    end += 1;
                }
                let (head, tail) = remaining.split_at_mut((end - start) * w);
                remaining = tail;
                bands.push(scope.spawn(move || f(start, head)));
                start = end;
            }
            f(start, remaining);
            for band in bands {
                band.join().unwrap();
            }
        });
        pixels
    }
}

// Un grupo contiene 16 canales contiguos, incluso si termina a mitad de
// un píxel. Ampliar a 16 bits antes de sumar evita el doble redondeo.
pub(super) fn reduce(out: &mut [u8], a: &[u8], b: &[u8], c: &[u8], d: &[u8]) {
    const N: usize = 16;
    let (dst, tail) = out.as_chunks_mut::<N>();
    let (aa, ta) = a.as_chunks::<N>();
    let (bb, tb) = b.as_chunks::<N>();
    let (cc, tc) = c.as_chunks::<N>();
    let (dd, td) = d.as_chunks::<N>();
    for ((((o, a), b), c), d) in dst.iter_mut().zip(aa).zip(bb).zip(cc).zip(dd) {
        for i in 0..N {
            o[i] = mean(a[i], b[i], c[i], d[i]);
        }
    }
    for i in 0..tail.len() {
        tail[i] = mean(ta[i], tb[i], tc[i], td[i]);
    }
}
pub(super) fn mean(a: u8, b: u8, c: u8, d: u8) -> u8 {
    ((u16::from(a) + u16::from(b) + u16::from(c) + u16::from(d) + 2) >> 2) as u8
}
impl Canvas {
    pub(super) fn materialize(&mut self) {
        self.drain();
        if let Some(runs) = self.runs.take() {
            let (width, n) = (self.width, self.width * self.height * self.samples);
            // Cada hilo estrena la memoria de su banda.
            self.pixels = vec![[0; 3]; n];
            bands(self.threads, width * 4, &mut self.pixels, |first, band| {
                // En papel blanco o negro se inicializa la franja de una vez.
                // El vector nuevo ya contiene ceros.
                if runs.paper == [runs.paper[0]; 3] {
                    if runs.paper[0] != 0 {
                        band.as_flattened_mut().fill(runs.paper[0]);
                    }
                } else {
                    band.fill(runs.paper);
                }
                for (i, row) in band.chunks_exact_mut(width * 4).enumerate() {
                    runs.paint_row(first + i, row, width);
                }
            });
        }
    }
}

// Un relleno diferido conserva el intervalo y el color originales. Repetir
// estas marcas sobre el fondo actual respeta el redondeo de cada borde.
#[derive(PartialEq)]
struct Window {
    size: (usize, usize),
    rows: std::ops::Range<usize>,
    span: Span,
}
impl Window {
    fn lines(&self) -> std::ops::Range<usize> {
        self.rows.start / 4..self.rows.end.div_ceil(4)
    }
}
pub struct RunStart {
    had_background: bool,
    had_prefix: bool,
    window: Window,
    lengths: Vec<usize>,
}
#[derive(Clone, Copy)]
pub(super) struct Mark {
    span: Span,
    /// Fracción de la altura de la subfila o, con OPACITY, opacidad del relleno.
    weight: f32,
    color: Color,
    /// Los dos bits bajos indican la subfila. Los siguientes distinguen
    /// Multiply y la opacidad sin agrandar las marcas de toda la página.
    row: u8,
}
impl Mark {
    const MULTIPLY: u8 = 4;
    const OPACITY: u8 = 8;
    fn subrow(&self) -> usize {
        usize::from(self.row & 3)
    }

    pub(super) fn with_multiply(mut self, multiply: bool) -> Self {
        if multiply {
            self.row |= Self::MULTIPLY;
        }
        self
    }

    pub(super) fn paint(&self, row: &mut [Color]) {
        if self.row & (Self::MULTIPLY | Self::OPACITY) == 0 {
            return queue::shade(row, self.span, self.color, self.weight);
        }
        let [l, r] = self.span;
        let end = (r.ceil() as usize).min(row.len());
        let translucent = self.row & Self::OPACITY != 0;
        let blend = Composite {
            blend: if translucent {
                Blend::Normal
            } else {
                Blend::Multiply
            },
            opacity: if translucent { self.weight } else { 1. },
            ..Default::default()
        };
        let first = (l.ceil() as usize).min(end);
        let last = (r as usize).clamp(first, end);
        for i in (l as usize..first).chain(last..end) {
            let x = i as f64;
            let cover = (r.min(x + 1.) - l.max(x)) as f32;
            blend.write(&mut row[i], None, 0, self.color, cover);
        }
        if translucent {
            return blend::uniform(&mut row[first..last], self.color, self.weight);
        }
        for dst in &mut row[first..last] {
            for (d, s) in dst.iter_mut().zip(self.color) {
                *d = ((u16::from(*d) * u16::from(s) + 127) / 255) as u8;
            }
        }
    }
    pub(super) fn new(line: usize, span: Span, color: Color, weight: f32) -> Self {
        Self {
            span,
            weight,
            color,
            row: (line % 4) as u8,
        }
    }
}
/// Reparto de la memoria de las marcas.
#[derive(Clone, Copy)]
pub(super) struct Room {
    /// Marcas que se reservan a la vez en una fila nueva, según lo que queda.
    sizes: [usize; 2],
    /// Memoria a partir de la cual se reserva con holgura.
    dense: usize,
    pub(super) left: usize,
}
impl Room {
    fn new(prefix: bool, rows: usize, left: usize) -> Self {
        // Reservar para dieciséis intervalos por subfila solo si queda
        // espacio para todas las líneas, incluso en páginas estrechas.
        Self {
            sizes: if prefix { [16; 2] } else { [64, 4] },
            dense: rows * 64 * size_of::<Mark>(),
            left,
        }
    }
    /// Amplía una fila llena si cabe en `left`. Devuelve lo que ocupa.
    fn grow(&self, row: &mut Vec<Mark>, left: usize) -> Option<usize> {
        let count = row.len().max(self.sizes[usize::from(left < self.dense)]);
        let cost = count * size_of::<Mark>();
        (left >= cost && row.try_reserve_exact(count).is_ok()).then_some(cost)
    }
    /// Añade una marca. Varios hilos descuentan de la misma memoria.
    #[inline]
    pub(super) fn push(
        &self,
        row: &mut Vec<Mark>,
        mark: Mark,
        left: &std::sync::atomic::AtomicUsize,
    ) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if row.len() == row.capacity() {
            let Some(cost) = self.grow(row, left.load(Relaxed)) else {
                return false;
            };
            let spent = left.fetch_update(Relaxed, Relaxed, |left| left.checked_sub(cost));
            if spent.is_err() {
                return false;
            }
        }
        row.push(mark);
        true
    }
}
pub struct Fills {
    window: Window,
    layer: Arc<Layer>,
}
struct Layer {
    start: usize,
    ends: Box<[usize]>,
    marks: Box<[Mark]>,
}
impl Layer {
    fn line(&self, y: usize) -> &[Mark] {
        if y < self.start || y - self.start >= self.ends.len() {
            return &[];
        }
        let i = y - self.start;
        let from = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.marks[from..self.ends[i]]
    }
}
impl Fills {
    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.layer.marks)
            + std::mem::size_of_val(&*self.layer.ends)
            + size_of::<Layer>()
            + 2 * size_of::<usize>()
    }
}
impl Canvas {
    #[inline]
    pub(super) fn paint_interval(&mut self, i: usize, [a, b]: Span, color: Color) {
        self.drain();
        if let Some(runs) = &mut self.runs {
            if runs.push(i, [a, b], color) {
                return;
            }
            self.materialize();
        }
        paint(
            &mut self.pixels[i * self.width..(i + 1) * self.width],
            a,
            b,
            color,
        );
    }

    pub(super) fn translucent_interval(&mut self, i: usize, span: Span, color: Color) {
        let mut mark = Mark::new(i, span, color, self.composite.opacity);
        mark.row |= Mark::OPACITY;
        self.paint_part(i, &mark);
    }

    fn paint_part(&mut self, i: usize, mark: &Mark) {
        if let Some(runs) = &mut self.runs {
            let row = &mut runs.rows[i / 4];
            let room = Room::new(runs.prefix.is_some(), self.height, runs.remaining);
            let left = std::sync::atomic::AtomicUsize::new(runs.remaining);
            let done = room.push(row, *mark, &left);
            runs.remaining = left.into_inner();
            if done {
                return;
            }
            self.materialize();
        }
        let row = &mut self.pixels[i * self.width..(i + 1) * self.width];
        mark.paint(row);
    }

    // Conservar los intervalos cuando se guarda el estado después de un
    // fondo opaco de página entera. Un recorte múltiple se compone por
    // la vía general para combinar coberturas de una misma columna.
    pub(super) fn commit_background(&mut self) {
        if self.runs.is_some()
            && self.clip.2
            && let Some(ink) = self.pending.take()
        {
            let color = rounded(ink);
            // Un fondo uniforme ocupa un solo intervalo para toda la
            // página. Con otro clip o marcas previas importa el orden.
            if let Some(runs) = self.runs.as_mut()
                && self.clip.1 == (0..runs.rows.len() * 4)
                && let Some(span) = self.clip.common()
                && span[0] < span[1]
                && runs.is_empty()
            {
                runs.background = Some(Mark {
                    span,
                    weight: 1.,
                    color,
                    row: 0,
                });
                return;
            }
            for i in self.clip.1.clone() {
                let Row::One([a, b]) = self.clip.0[i] else {
                    unreachable!()
                };
                if a < b {
                    self.paint_interval(i, [a, b], color);
                }
            }
        } else {
            self.flush();
        }
    }

    // Un rectángulo que cruza todas las subfilas del lienzo puede tener
    // bordes horizontales fraccionarios. Con recorte uniforme el intervalo
    // es idéntico en todas ellas, incluso si queda un margen sin pintar.
    pub(super) fn initial_strip(&mut self, path: &Path, color: Color) -> bool {
        if !path.boxes.is_empty() {
            return false;
        }
        let Some(([x, r], [y, b])) = path.rectangle() else {
            return false;
        };
        let Some(runs) = self.runs.as_mut() else {
            return false;
        };
        if !self.clip.2
            || self.clip.1 != (0..self.height * 4)
            || first_sample(y * 4.) != 0
            || first_sample(b * 4.) < self.height * 4
            || !runs.is_empty()
        {
            return false;
        }
        let Some(span) = self.clip.common() else {
            return false;
        };
        let span = [span[0].max(x), span[1].min(r)];
        if span[0] < span[1] {
            runs.background = Some(Mark {
                span,
                weight: 1.,
                color,
                row: 0,
            });
        }
        true
    }

    fn run_window(&self) -> Option<Window> {
        if self.pending.is_some() || !self.simple() || !self.clip.2 {
            return None;
        }
        // Fills solo guarda intervalos de tinta plana.
        if !self.runs.as_ref()?.strips.is_empty() {
            return None;
        }
        let rows = self.clip.1.clone();
        let span = self.clip.span().filter(|span| span[0] < span[1])?;
        Some(Window {
            size: self.dimensions(),
            rows,
            span,
        })
    }
    pub fn begin_fills(&mut self, limit: usize) -> Option<RunStart> {
        self.drain();
        let window = self.run_window()?;
        if window.lines().len() * size_of::<usize>() > limit {
            return None;
        }
        let lengths = self.runs.as_ref()?.rows[window.lines()]
            .iter()
            .map(Vec::len)
            .collect();
        Some(RunStart {
            window,
            lengths,
            had_prefix: self.runs.as_ref()?.prefix.is_some(),
            had_background: self.runs.as_ref()?.background.is_some(),
        })
    }
    pub fn end_fills(&mut self, start: RunStart, limit: usize) -> Option<Fills> {
        self.drain();
        if self.run_window()? != start.window
            || self.runs.as_ref()?.prefix.is_some() != start.had_prefix
            || self.runs.as_ref()?.background.is_some() != start.had_background
        {
            return None;
        }
        let rows = &self.runs.as_ref()?.rows[start.window.lines()];
        let count = rows
            .iter()
            .zip(&start.lengths)
            .try_fold(0usize, |s, (r, &i)| s.checked_add(r.len().checked_sub(i)?))?;
        let overhead =
            rows.len() * size_of::<usize>() + size_of::<Layer>() + 2 * size_of::<usize>();
        if count == 0 || count > limit.checked_sub(overhead)? / size_of::<Mark>() {
            return None;
        }
        let mut marks = Vec::new();
        marks.try_reserve_exact(count).ok()?;
        let mut ends = start.lengths;
        for (r, i) in rows.iter().zip(&mut ends) {
            marks.extend_from_slice(&r[*i..]);
            *i = marks.len();
        }
        let layer = Arc::new(Layer {
            start: start.window.lines().start,
            marks: marks.into_boxed_slice(),
            ends: ends.into_boxed_slice(),
        });
        Some(Fills {
            window: start.window,
            layer,
        })
    }
    pub fn replay_fills(&mut self, fills: &Fills) -> bool {
        self.both(|canvas| canvas.replay(fills))
    }
    fn replay(&mut self, fills: &Fills) -> bool {
        self.drain();
        if self.run_window().as_ref() != Some(&fills.window) {
            return false;
        }
        // Si solo existe el fondo, compartir las marcas del formulario
        // y superponer los rellenos posteriores sin copiar el contenido.
        if let Some(runs) = &mut self.runs
            && runs.prefix.is_none()
            && runs.rows.iter().all(Vec::is_empty)
            && runs.remaining >= fills.bytes()
        {
            runs.remaining -= fills.bytes();
            runs.prefix = Some(fills.layer.clone());
            return true;
        }
        for line in fills.window.lines() {
            for mark in fills.layer.line(line) {
                self.paint_part(line * 4 + mark.subrow(), mark);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disjoint_clips_share_fractional_columns_and_respect_the_strip_budget() {
        let (w, h) = (400, 260);
        let pixels: Vec<_> = (0..100 * 80).map(|i| [i as u8, 77, 155, 181]).collect();
        let draw = |budget: Option<usize>| {
            let mut canvas = Canvas::new(w, h, 4, 16 << 20).unwrap();
            let mut clip = Path::default();
            // El primer hueco cae dentro de la columna 30.
            for (x, width) in [(12.25, 18.05), (30.75, 23.5), (70.25, 42.)] {
                clip.rect(Matrix::default(), [x, 20.25, width, 66.5])
                    .unwrap();
            }
            canvas.clip(&clip, false).unwrap();
            assert!(!canvas.clip.2);
            canvas
                .set_composite(Composite {
                    mask: Some(Arc::new((0..w * h).map(|i| (i % 251) as u8).collect())),
                    opacity: 0.73,
                    ..Default::default()
                })
                .unwrap();
            if let Some(limit) = budget {
                canvas.runs.as_mut().unwrap().remaining = limit;
            } else {
                canvas.materialize();
            }
            canvas.place([10, 10, 110, 90], &pixels);
            assert_eq!(canvas.runs.is_some(), budget == Some(2 << 20));
            canvas.finish()
        };
        let expected = draw(None);
        assert!(expected == draw(Some(2 << 20)));
        assert!(expected == draw(Some(1024)));
    }

    #[test]
    fn repeating_rows_are_shared_across_bands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (w, h) = (400, 260);
        let draw = |defer: bool, cropped: bool| {
            let mut canvas = Canvas::new(w, h, 4, 16 << 20).unwrap();
            canvas.set_threads(4);
            if cropped {
                let mut clip = Path::default();
                clip.rect(Matrix::default(), [50.3, 1.25, 200.5, 238.7])
                    .unwrap();
                canvas.clip(&clip, false).unwrap();
            }
            if defer {
                // Caben los tramos y tres filas, pero no una copia por subfila.
                // Un recorte toma su parte de esas mismas filas.
                canvas.runs.as_mut().unwrap().remaining = 200_000;
            } else {
                canvas.materialize();
            }
            let calls = AtomicUsize::new(0);
            canvas.repeat_rows(
                [10, 0, w - 10, h],
                3,
                |y| Some((y * 4.) as usize % 3),
                |k, line| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    for (x, color) in (10..).zip(line) {
                        *color = [x as u8, 80 * k as u8, 62, 171];
                    }
                },
            );
            assert_eq!(calls.load(Ordering::Relaxed), 3);
            assert_eq!(canvas.runs.is_some(), defer);
            canvas.finish()
        };
        for crop in [false, true] {
            assert!(draw(false, crop) == draw(true, crop));
        }
    }

    #[test]
    fn deferred_layers_match_full_samples_with_masks_and_fractional_clips() {
        let (w, h) = (400, 260);
        let mut pixels = vec![[0u8; 4]; 340 * 180];
        for (y, line) in pixels.chunks_exact_mut(340).enumerate() {
            if y < 5 || y == 94 {
                continue;
            }
            for (x, pixel) in line[9..330].iter_mut().enumerate() {
                *pixel = [x as u8, (y / 6) as u8, 93, (x * 7) as u8];
            }
        }
        let draw = |defer: bool, small: bool| {
            let mut canvas = Canvas::new(w, h, 4, 16 << 20).unwrap();
            canvas.set_threads(4);
            if !defer {
                canvas.materialize();
            }
            let mut clip = Path::default();
            clip.rect(Matrix::default(), [32.35, 19.5, 340.7, 190.2])
                .unwrap();
            canvas.clip(&clip, false).unwrap();
            let mut path = Path::default();
            path.begin([0., 15.]).unwrap();
            path.line([367.4, 64.9]).unwrap();
            path.line([90., 244.4]).unwrap();
            canvas
                .set_composite(Composite {
                    opacity: 0.43,
                    ..Default::default()
                })
                .unwrap();
            canvas.fill(&path, [91, 71, 3], false).unwrap();
            if defer && small {
                canvas.runs.as_mut().unwrap().remaining = 1024;
            }
            for blend in [Blend::Normal, Blend::Multiply] {
                canvas
                    .set_composite(Composite {
                        mask: Some(Arc::new((0..w * h).map(|i| (i % 251) as u8).collect())),
                        blend,
                        opacity: 0.79,
                        ..Default::default()
                    })
                    .unwrap();
                canvas.place([20, 13, 360, 193], &pixels);
            }
            assert_eq!(canvas.runs.is_some(), defer && !small);
            let mut result = Vec::new();
            for matrix in [
                Matrix([1., 0., 0., 1., 14., 18.999]),
                Matrix([1., 0., 0., 1., 14.1, 18.999]),
                Matrix([0.89, 0., 0., 1.4, -12., 24.75]),
                Matrix([-1., 0., 0., -1., 200., 100.]),
            ] {
                result.push(canvas.group_backdrop(232, 63, matrix).unwrap());
            }
            if defer && !small {
                let runs = canvas.runs.as_mut().unwrap();
                runs.replay = 0;
            }
            result.push(canvas.group_backdrop(232, 63, Matrix::default()).unwrap());
            assert!(canvas.runs.is_none());
            (result, canvas.finish())
        };
        let expected = draw(false, false);
        assert!(expected == draw(true, false));
        assert!(expected == draw(true, true));
    }

    #[test]
    fn images_follow_the_marks_across_clipping_and_early_flush() {
        let render = |defer: bool, flush: bool| {
            let mut canvas = Canvas::new(500, 300, 4, 12 << 20).unwrap();
            canvas.set_threads(4);
            if !defer {
                canvas.materialize();
            }
            let mut p = Path::default();
            p.rect(Matrix::default(), [35.1, 21.3, 376.6, 199.4])
                .unwrap();
            canvas.fill(&p, [120, 45, 80], false).unwrap();
            let saved = canvas.save_clip();
            canvas.clip(&p, false).unwrap();
            let fills = canvas.begin_fills(65536);
            for i in [3, 11] {
                canvas.shade_lines(
                    [22, 16, 445, 247],
                    |y| (y * 2.) as u8,
                    |&v, x| Some([v, x as u8, 193, v.wrapping_add(i)]),
                );
                let mut shape = Path::default();
                shape
                    .rect(Matrix::default(), [80.4, 72.7, 86.8, 77.])
                    .unwrap();
                canvas.fill(&shape, [47, i, 3], false).unwrap();
            }
            if defer {
                assert!(canvas.runs.is_some());
                assert!(canvas.end_fills(fills.unwrap(), 65536).is_none());
            }
            canvas.restore_clip(saved).unwrap();
            if flush {
                canvas.materialize();
            }
            canvas.finish()
        };
        let expected = render(false, true);
        for flush in [false, true] {
            assert!(render(true, flush) == expected);
        }
    }

    #[test]
    fn repeated_texture_rows_fit_and_a_second_image_can_force_a_flush() {
        let render = |defer: bool| {
            let mut canvas = Canvas::new(1024, 1024, 4, 32 << 20).unwrap();
            canvas.set_threads(4);
            if !defer {
                canvas.materialize();
            }
            let source: Vec<_> = (0..256 * 32)
                .map(|x| [x as u8, (x / 10) as u8, 28, (x / 3) as u8])
                .collect();
            for i in 0..5 {
                let inv = Matrix([1., 0., 0., -1., i as f64 * 2., 1024.]);
                canvas.shade_nearest(
                    [0, 100, 1024, 990],
                    inv,
                    (&source, 256),
                    |x| Some((x as usize / 4) % 256),
                    |y| {
                        Some(if i == 0 {
                            (y as usize / 32) % 32
                        } else {
                            (y * 4.) as usize % 32
                        })
                    },
                );
                if i == 0 {
                    assert_eq!(canvas.runs.is_some(), defer);
                }
            }
            assert!(canvas.runs.is_none());
            canvas.finish()
        };
        assert!(render(true) == render(false));
    }

    #[test]
    fn multiply_on_paper_keeps_partial_edges_and_order() {
        let draw = |defer: bool| {
            let mut c = Canvas::new(300, 300, 4, 8 << 20).unwrap();
            let mut p = Path::default();
            p.rect(Matrix::default(), [26.8, 11.6, 184.8, 209.6])
                .unwrap();
            c.fill(&p, [80, 52, 209], false).unwrap();
            if !defer {
                c.materialize();
            }
            c.set_composite(Composite {
                blend: Blend::Multiply,
                ..Default::default()
            })
            .unwrap();
            for n in 0..3 {
                p.clear();
                p.rect(Matrix::default(), [22.3 + n as f64 * 8.6, 5., 200.4, 116.7])
                    .unwrap();
                c.fill(&p, [35, 41, 32], false).unwrap();
            }
            c.set_composite(Composite::default()).unwrap();
            c.drain();
            assert_eq!(c.runs.is_some(), defer);
            c.finish()
        };
        assert!(draw(true) == draw(false));
    }

    #[test]
    fn uniform_rectangle_clip_preserves_saved_clip_and_subrow_edges() {
        let (w, h) = (419, 261);
        let draw = |defer| {
            let mut c = Canvas::new(w, h, 4, if defer { 8 << 20 } else { w * h * 12 }).unwrap();
            let saved = c.save_clip();
            let mut clip = Path::default();
            clip.rect(Matrix::default(), [41.19, 0.125, 291.7, h as f64])
                .unwrap();
            c.clip(&clip, true).unwrap();
            let narrow = c.save_clip();
            clip.clear();
            clip.rect(Matrix::default(), [0., -90., 425., 380.])
                .unwrap();
            c.clip(&clip, false).unwrap();
            if defer {
                assert!(Arc::ptr_eq(&narrow.0, &c.clip.0));
            }
            c.fill(&clip, [18, 33, 78], false).unwrap();
            c.restore_clip(saved).unwrap();
            clip.clear();
            clip.rect(Matrix::default(), [12.4, 87., 360.25, 76.8])
                .unwrap();
            c.fill(&clip, [218, 65, 123], false).unwrap();
            c.finish()
        };
        assert!(draw(true) == draw(false));
    }
    #[test]
    fn fractional_initial_strips_match_eager_rows() {
        let (w, h) = (601, 337);
        for (y, dy, shared) in [
            (0., 337., true),
            (-1., 340., true),
            (0.125, 337., true),
            (0.126, 337., false),
            (0., 336.875, false),
        ] {
            let draw = |defer, force| {
                let mut canvas =
                    Canvas::new(w, h, 4, if defer { 16 << 20 } else { w * h * 12 }).unwrap();
                canvas.set_threads(4);
                let mut rect = Path::default();
                rect.rect(Matrix::default(), [0.15, 0., 599.3, 337.])
                    .unwrap();
                canvas.clip(&rect, false).unwrap();
                rect.clear();
                rect.rect(Matrix::default(), [568.85, y, -520.6, dy])
                    .unwrap();
                canvas.fill(&rect, [21, 84, 219], true).unwrap();
                if defer {
                    assert_eq!(canvas.runs.as_ref().unwrap().background.is_some(), shared);
                }
                for i in (0..h * 4).step_by(5) {
                    canvas.paint_interval(i, [12.2, 585.7], [137, 17, 65]);
                }
                if force {
                    canvas.materialize();
                }
                canvas.finish()
            };
            let reference = draw(false, false);
            assert!(reference == draw(true, false));
            assert!(reference == draw(true, true));
        }
    }

    #[test]
    fn shared_form_preserves_order_on_top_of_background() {
        let mut source = Canvas::new(401, 305, 4, 8 << 20).unwrap();
        let start = source.begin_fills(1 << 20).unwrap();
        for i in (0..305 * 4).step_by(7) {
            source.paint_interval(i, [5.7, 396.8], [92, 138, 209]);
        }
        let fills = source.end_fills(start, 1 << 20).unwrap();
        let draw = |shared, force| {
            let mut c = Canvas::new(401, 305, 4, 8 << 20).unwrap();
            c.background([10., 75., 154.]);
            c.commit_background();
            let start = c.begin_fills(1 << 20).unwrap();
            if shared {
                assert!(c.replay_fills(&fills));
                assert!(c.runs.as_ref().unwrap().prefix.is_some());
                assert!(c.end_fills(start, 1 << 20).is_none());
            } else {
                for i in (0..305 * 4).step_by(7) {
                    c.paint_interval(i, [5.7, 396.8], [92, 138, 209]);
                }
            }
            if force {
                c.materialize();
            }
            c.paint_interval(0, [3.2, 45.8], [97, 0, 180]);
            c.set_threads(4);
            c.finish()
        };
        let single = draw(false, false);
        assert!(single == draw(true, false));
        assert!(single == draw(true, true));
    }
    #[test]
    fn channel_reduction_matches_scalar_for_unaligned_tails() {
        let input: Vec<u8> = (0..400).map(|i| (i * 79 + 14) as u8).collect();
        for n in 0..96 {
            let mut out = vec![0; n];
            let line = |start: usize| &input[start..start + n];
            reduce(&mut out, line(1), line(101), line(203), line(304));
            for (i, &v) in out.iter().enumerate() {
                assert_eq!(
                    v,
                    mean(input[1 + i], input[101 + i], input[203 + i], input[304 + i])
                );
            }
        }
    }
    #[test]
    fn replay_keeps_order_across_partial_rows_and_a_full_buffer() {
        let (w, h) = (601, 337);
        let mut canvas = Canvas::new(w, h, 4, 16 << 20).unwrap();
        let mut clip = Path::default();
        clip.rect(Matrix::default(), [0., 0.4, 600.6, 336.2])
            .unwrap();
        canvas.clip(&clip, false).unwrap();
        let start = canvas.begin_fills(1 << 20).unwrap();
        let paint = |c: &mut Canvas| {
            for y in c.clip.1.clone() {
                c.paint_interval(y, [12.2, 28.7], [y as u8, 16, 31]);
                c.paint_interval(y, [15.3, 25.9], [7, 124, 201]);
                c.paint_interval(y, [13.3, 17.9], [255, 24, 21]);
            }
        };
        for _ in 0..3 {
            paint(&mut canvas);
        }
        let fills = canvas.end_fills(start, 1 << 20).unwrap();
        for _ in 0..3 {
            paint(&mut canvas);
        }
        let expected = canvas.finish();
        for n in [0, 2048, 1 << 20] {
            let mut other = Canvas::new(w, h, 4, 16 << 20).unwrap();
            other.clip(&clip, false).unwrap();
            for _ in 0..3 {
                paint(&mut other);
            }
            other.runs.as_mut().unwrap().remaining = n;
            assert!(other.replay_fills(&fills));
            assert_eq!(other.runs.is_some(), n == 1 << 20);
            assert_eq!(other.finish(), expected);
        }
    }
    #[test]
    fn shared_background_matches_eager_paint_and_keeps_captures_independent() {
        let (w, h) = (601, 337);
        let draw = |defer, force| {
            let mut canvas =
                Canvas::new(w, h, 4, if defer { 16 << 20 } else { w * h * 12 }).unwrap();
            canvas.set_threads(4);
            let mut path = Path::default();
            path.rect(Matrix::default(), [0.1, 0., 600.75, h as f64])
                .unwrap();
            canvas.clip(&path, false).unwrap();
            let start = canvas.begin_fills(1 << 20);
            canvas.background([90., 160., 80.]);
            canvas.commit_background();
            if defer {
                assert!(canvas.runs.as_ref().unwrap().background.is_some());
                assert!(canvas.end_fills(start.unwrap(), 1 << 20).is_none());
            }
            for y in (0..h * 4).step_by(9) {
                let x = (y % 580) as f64;
                canvas.paint_interval(y, [x + 0.125, x + 14.75], [17, 91, 212]);
            }
            if force {
                canvas.materialize();
            }
            canvas.finish()
        };
        let expected = draw(false, false);
        assert!(expected == draw(true, false));
        assert!(expected == draw(true, true));
    }
    #[test]
    fn deferred_storage_grows_only_when_subrows_are_needed() {
        let (w, h) = (700, 301);
        let mut canvas = Canvas::new(w, h, 4, 16 << 20).unwrap();
        assert!(canvas.runs.is_some());
        assert!(canvas.pixels.capacity() >= w * h && canvas.pixels.capacity() < w * h * 4);
        canvas.paint_interval(0, [0., 1.], [0, 0, 0]);
        canvas.materialize();
        assert_eq!(canvas.pixels.len(), w * h * 4);
        assert_eq!(canvas.pixels[0], [0; 3]);
        assert_eq!(canvas.pixels[w], [255; 3]);
        assert_eq!(canvas.finish()[0], [191; 3]);
        assert!(Canvas::new(w, h, 4, w * h * 12 - 1).is_err());
    }

    #[test]
    fn large_surfaces_match_single_thread_with_partial_last_band() {
        let (w, h) = (2049, 1025);
        let draw = |threads| {
            let mut runs = Runs::new(w, h, 4, 16 << 20).unwrap();
            for y in 0..h {
                let x = (y % 17) as f64;
                assert!(runs.push(y * 4 + y % 4, [x + 0.125, x + 9.75], [13, 85, 179]));
            }
            runs.finish(Vec::new(), w, h, threads)
        };
        let single = draw(1);
        assert_ne!(single[w * (h - 1) + (h - 1) % 17 + 1], [255; 3]);
        assert!(single == draw(16));
    }

    #[test]
    fn bands_match_eager_rows_with_odd_width_clips_and_fallback() {
        let draw = |budget, threads, mode| {
            let mut canvas = Canvas::new(709, 573, 4, budget).unwrap();
            assert_eq!(canvas.runs.is_some(), budget > 709 * 573 * 12);
            canvas.set_threads(threads);
            if mode == 1
                && let Some(runs) = &mut canvas.runs
            {
                runs.remaining = 4000;
            }
            let mut clip = Path::default();
            clip.rect(Matrix::default(), [0.4, 1.2, 708., 571.])
                .unwrap();
            canvas.clip(&clip, false).unwrap();
            for k in 0..19 {
                let x = k as f64 * 28.;
                let mut p = Path::default();
                p.begin([x, 3.8]).unwrap();
                p.cubic([x + 210., 311.], [x - 11., 657.], [x + 130.2, 569.4])
                    .unwrap();
                p.line([x - 9.4, 360.5]).unwrap();
                canvas
                    .fill(&p, [k * 11, 15, 243 - k * 3], k % 2 == 0)
                    .unwrap();
            }
            if mode == 2 {
                canvas.speck([60.4, 83.8], 0.7, [24., 12., 31.]);
            }
            canvas.drain();
            assert_eq!(canvas.runs.is_some(), budget > 709 * 573 * 12 && mode == 0);
            canvas.finish()
        };
        for mode in 0..3 {
            let expected = draw(709 * 573 * 12, 1, mode);
            for threads in [1, 4] {
                let actual = draw(16 << 20, threads, mode);
                assert!(expected == actual);
            }
        }
    }
}
