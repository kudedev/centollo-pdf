//! Rellenos opacos en orden de pintura. Guardar los intervalos recortados
//! permite combinar cuatro subfilas en caché, sin recorrer cuatro imágenes
//! completas. Al cambiar de modo se materializan en el mismo orden.
use super::*;

// Los cuatro muestreos verticales de una línea comparten almacenamiento.
// El orden entre marcas de una misma subfila no cambia y la línea se
// mezcla una vez que se han pintado las cuatro subfilas.
pub(super) struct Runs {
    background: Option<Mark>,
    rows: Vec<Vec<Mark>>,
    remaining: usize,
}

impl Runs {
    pub(super) fn new(w: usize, h: usize, samples: usize, spare: usize) -> Option<Self> {
        if samples != 4 || w * h < 65536 {
            return None;
        }
        let budget = spare.min(16 << 20);
        let lanes = if w * h >= 2 << 20 { 16 } else { 8 };
        let remaining = budget.checked_sub(h * size_of::<Vec<Mark>>() + (lanes * 4 + 1) * w * 3)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(h).ok()?;
        rows.resize_with(h, Vec::new);
        Some(Self {
            rows,
            remaining,
            background: None,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.background.is_none() && self.rows.iter().all(Vec::is_empty)
    }

    #[inline]
    pub(super) fn push(&mut self, i: usize, span: Span, color: Color) -> bool {
        // Reservar para dieciséis intervalos por subfila solo si queda
        // espacio para todas las líneas, incluso en páginas estrechas.
        let dense = self.rows.len() * 64 * size_of::<Mark>();
        let row = &mut self.rows[i / 4];
        if row.len() == row.capacity() {
            let first = if self.remaining >= dense { 64 } else { 4 };
            let count = row.len().max(first);
            let cost = count * size_of::<Mark>();
            if self.remaining < cost || row.try_reserve_exact(count).is_err() {
                return false;
            }
            self.remaining -= cost;
        }
        row.push(Mark {
            span,
            color,
            row: i as u32,
        });
        true
    }

    fn paint_row(&self, y: usize, dst: &mut [Color], w: usize) {
        if let Some(run) = &self.background {
            for sub in dst.chunks_exact_mut(w) {
                paint(sub, run.span[0], run.span[1], run.color);
            }
        }
        self.paint_marks(y, dst, w);
    }

    fn paint_marks(&self, y: usize, dst: &mut [Color], w: usize) {
        for run in &self.rows[y] {
            let start = (run.row as usize % 4) * w;
            paint(
                &mut dst[start..start + w],
                run.span[0],
                run.span[1],
                run.color,
            );
        }
    }

    pub(super) fn finish(
        self,
        mut pixels: Vec<Color>,
        w: usize,
        h: usize,
        threads: usize,
    ) -> Vec<Color> {
        let large = w * h >= 2 << 20;
        if threads >= 2 {
            drop(pixels);
            pixels = vec![[0; 3]; w * h];
        } else {
            pixels.resize(w * h, [255; 3]);
        }
        // En superficies grandes, repartir también la mezcla de subfilas.
        // Las teselas pequeñas mantienen el límite de ocho puestos.
        let lanes = if large { 16 } else { 8 };
        // Cada intervalo procesa dos bordes fraccionarios. Dividir por
        // coste estimado y no solo por altura evita franjas muy desiguales.
        const EDGE_COST: usize = 32;
        const MIN_WORK: usize = 300_000;
        let weight = |row: &Vec<Mark>| w + row.len() * EDGE_COST;
        let total: usize = self.rows.iter().map(weight).sum();
        let jobs = threads
            .clamp(1, lanes)
            .min(h)
            .min((total / MIN_WORK).max(1));
        // El mismo fondo ya redondeado se comparte entre todas las bandas.
        let mut background = vec![[255; 3]; w];
        if let Some(run) = &self.background {
            paint(&mut background, run.span[0], run.span[1], run.color);
        }
        let draw = |y0: usize, out: &mut [Color]| {
            let mut line = vec![[255; 3]; 4 * w];
            for (i, dst) in out.chunks_exact_mut(w).enumerate() {
                let marks = &self.rows[y0 + i];
                // Fuera de las marcas las cuatro subfilas son idénticas.
                let (mut left, mut right) = (w as f64, 0.0_f64);
                for run in marks {
                    left = left.min(run.span[0]);
                    right = right.max(run.span[1]);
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
                self.paint_marks(y0 + i, &mut line, w);
                // Dar al vectorizador cuatro tramos contiguos de igual longitud.
                let stride = w * 3;
                let (a, rest) = line.as_flattened().split_at(stride);
                let (b, rest) = rest.split_at(stride);
                let (c, d) = rest.split_at(stride);
                let part = left * 3..right * 3;
                let dst = &mut dst.as_flattened_mut()[part.clone()];
                for ((((o, a), b), c), d) in dst
                    .iter_mut()
                    .zip(&a[part.clone()])
                    .zip(&b[part.clone()])
                    .zip(&c[part.clone()])
                    .zip(&d[part])
                {
                    *o = mean(*a, *b, *c, *d);
                }
            }
        };
        std::thread::scope(|scope| {
            let mut remaining = pixels.as_mut_slice();
            let mut start = 0;
            let mut work = 0;
            let f = &draw;
            for k in 1..jobs {
                let mut end = start;
                let target = total / jobs * k;
                while end < h - (jobs - k) && (end == start || work < target) {
                    work += weight(&self.rows[end]);
                    end += 1;
                }
                let (head, tail) = remaining.split_at_mut((end - start) * w);
                remaining = tail;
                scope.spawn(move || f(start, head));
                start = end;
            }
            f(start, remaining);
        });
        pixels
    }
}
pub(super) fn mean(a: u8, b: u8, c: u8, d: u8) -> u8 {
    ((u16::from(a) + u16::from(b) + u16::from(c) + u16::from(d) + 2) >> 2) as u8
}
impl Canvas {
    pub(super) fn materialize(&mut self) {
        if let Some(runs) = self.runs.take() {
            self.pixels
                .resize(self.width * self.height * self.samples, [255; 3]);
            for (i, row) in self.pixels.chunks_exact_mut(self.width * 4).enumerate() {
                runs.paint_row(i, row, self.width);
            }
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
    window: Window,
    lengths: Vec<usize>,
}
#[derive(Clone, Copy)]
struct Mark {
    span: Span,
    row: u32,
    color: Color,
}
pub struct Fills {
    window: Window,
    marks: Box<[Mark]>,
}
impl Fills {
    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.marks)
    }
}
impl Canvas {
    #[inline]
    pub(super) fn paint_interval(&mut self, i: usize, [a, b]: Span, color: Color) {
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
                && let Row::One(span) = self.clip.0[0]
                && span[0] < span[1]
                && runs.is_empty()
                && self
                    .clip
                    .0
                    .iter()
                    .all(|row| matches!(row, Row::One(v) if *v == span))
            {
                runs.background = Some(Mark {
                    span,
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

    fn run_window(&self) -> Option<Window> {
        if self.pending.is_some() || !self.simple() || !self.clip.2 {
            return None;
        }
        self.runs.as_ref()?;
        let rows = self.clip.1.clone();
        let band = &self.clip.0[rows.clone()];
        let Row::One(span) = *band.first()? else {
            return None;
        };
        if span[0] >= span[1] || !band.iter().all(|r| matches!(r,Row::One(v) if *v==span)) {
            return None;
        }
        Some(Window {
            size: self.dimensions(),
            rows,
            span,
        })
    }
    pub fn begin_fills(&self, limit: usize) -> Option<RunStart> {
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
            had_background: self.runs.as_ref()?.background.is_some(),
        })
    }
    pub fn end_fills(&self, start: RunStart, limit: usize) -> Option<Fills> {
        if self.run_window()? != start.window
            || self.runs.as_ref()?.background.is_some() != start.had_background
        {
            return None;
        }
        let rows = &self.runs.as_ref()?.rows[start.window.lines()];
        let count = rows
            .iter()
            .zip(&start.lengths)
            .try_fold(0usize, |s, (r, &i)| s.checked_add(r.len().checked_sub(i)?))?;
        if count == 0 || count > limit / size_of::<Mark>() {
            return None;
        }
        let mut marks = Vec::new();
        marks.try_reserve_exact(count).ok()?;
        for (r, i) in rows.iter().zip(start.lengths) {
            marks.extend_from_slice(&r[i..]);
        }
        Some(Fills {
            window: start.window,
            marks: marks.into_boxed_slice(),
        })
    }
    pub fn replay_fills(&mut self, fills: &Fills) -> bool {
        if self.run_window().as_ref() != Some(&fills.window) {
            return false;
        }
        for &Mark {
            row,
            span: [a, b],
            color,
        } in &fills.marks
        {
            let i = row as usize;
            self.paint_interval(i, [a, b], color);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
