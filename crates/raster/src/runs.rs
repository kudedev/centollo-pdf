//! Rellenos opacos en orden de pintura. Guardar los intervalos recortados
//! permite combinar cuatro subfilas en caché, sin recorrer cuatro imágenes
//! completas. Al cambiar de modo se materializan en el mismo orden.
use super::*;

struct Run {
    span: Span,
    color: Color,
}

pub(super) struct Runs {
    background: Option<Run>,
    rows: Vec<Vec<Run>>,
    remaining: usize,
}

impl Runs {
    pub(super) fn new(w: usize, h: usize, samples: usize, spare: usize) -> Option<Self> {
        if samples != 4 || w * h < 65536 {
            return None;
        }
        let budget = spare.min(16 << 20);
        let lanes = if w * h >= 2 << 20 { 16 } else { 8 };
        let remaining =
            budget.checked_sub(h * 4 * size_of::<Vec<Run>>() + (lanes * 4 + 1) * w * 3)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(h * 4).ok()?;
        rows.resize_with(h * 4, Vec::new);
        Some(Self {
            rows,
            remaining,
            background: None,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.background.is_none() && self.rows.iter().all(Vec::is_empty)
    }

    pub(super) fn push(&mut self, i: usize, span: Span, color: Color) -> bool {
        let row = &mut self.rows[i];
        if row.len() == row.capacity() {
            // En filas con varias figuras, evitar dos reasignaciones
            // por subfila. Si hay poco presupuesto, mantener lotes pequeños.
            let count = row.len().max(if self.remaining >= 16 * size_of::<Run>() {
                16
            } else {
                4
            });
            let cost = count * size_of::<Run>();
            if self.remaining < cost || row.try_reserve_exact(count).is_err() {
                return false;
            }
            self.remaining -= cost;
        }
        row.push(Run { span, color });
        true
    }

    fn paint_row(&self, i: usize, dst: &mut [Color]) {
        if let Some(run) = &self.background {
            paint(dst, run.span[0], run.span[1], run.color);
        }
        self.paint_marks(i, dst);
    }

    fn paint_marks(&self, i: usize, dst: &mut [Color]) {
        for &Run {
            span: [l, r],
            color,
        } in &self.rows[i]
        {
            paint(dst, l, r, color);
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
        if large && threads >= 2 {
            drop(pixels);
            pixels = vec![[0; 3]; w * h];
        } else {
            pixels.resize(w * h, [255; 3]);
        }
        // En superficies grandes, repartir también la mezcla de subfilas.
        // Las teselas pequeñas mantienen el límite de ocho puestos.
        let lanes = if large { 16 } else { 8 };
        let jobs = threads.clamp(1, lanes).min((w * h / 85000).max(1));
        let height = h.div_ceil(jobs);
        // El mismo fondo ya redondeado se comparte entre todas las bandas.
        let mut background = vec![[255; 3]; w];
        if let Some(run) = &self.background {
            paint(&mut background, run.span[0], run.span[1], run.color);
        }
        let draw = |y0: usize, out: &mut [Color]| {
            let mut line = vec![[255; 3]; 4 * w];
            for (i, dst) in out.chunks_exact_mut(w).enumerate() {
                let first = 4 * (y0 + i);
                let marks = &self.rows[first..first + 4];
                // Fuera de las marcas las cuatro subfilas son idénticas.
                let (mut left, mut right) = (w, 0);
                for run in marks.iter().flatten() {
                    left = left.min(run.span[0] as usize);
                    right = right.max(run.span[1].ceil() as usize);
                }
                let right = right.min(w);
                let left = left.min(right);
                dst[..left].copy_from_slice(&background[..left]);
                dst[right..].copy_from_slice(&background[right..]);
                if left == right {
                    continue;
                }
                for (j, sub) in line.chunks_exact_mut(w).enumerate() {
                    sub[left..right].copy_from_slice(&background[left..right]);
                    self.paint_marks(first + j, sub);
                }
                // Dar al vectorizador cuatro tramos contiguos de igual longitud.
                let stride = w * 3;
                let (a, rest) = line.as_flattened().split_at(stride);
                let (b, rest) = rest.split_at(stride);
                let (c, d) = rest.split_at(stride);
                let dst = dst.as_flattened_mut();
                for k in left * 3..right * 3 {
                    dst[k] = mean(a[k], b[k], c[k], d[k]);
                }
            }
        };
        std::thread::scope(|scope| {
            let mut bands = pixels.chunks_mut(w * height);
            let first = bands.next().unwrap();
            let f = &draw;
            let mut jobs = Vec::new();
            for (i, band) in bands.enumerate() {
                jobs.push(scope.spawn(move || f((i + 1) * height, band)));
            }
            f(0, first);
            for job in jobs {
                if let Err(e) = job.join() {
                    std::panic::resume_unwind(e);
                }
            }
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
            for (i, row) in self.pixels.chunks_exact_mut(self.width).enumerate() {
                runs.paint_row(i, row);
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
pub struct RunStart {
    had_background: bool,
    window: Window,
    lengths: Vec<usize>,
}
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
                && self.clip.1 == (0..runs.rows.len())
                && let Row::One(span) = self.clip.0[0]
                && span[0] < span[1]
                && runs.is_empty()
                && self
                    .clip
                    .0
                    .iter()
                    .all(|row| matches!(row, Row::One(v) if *v == span))
            {
                runs.background = Some(Run { span, color });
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
        if window.rows.len() * size_of::<usize>() > limit {
            return None;
        }
        let lengths = self.runs.as_ref()?.rows[window.rows.clone()]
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
        let rows = &self.runs.as_ref()?.rows[start.window.rows.clone()];
        let count = rows
            .iter()
            .zip(&start.lengths)
            .try_fold(0usize, |s, (r, &i)| s.checked_add(r.len().checked_sub(i)?))?;
        if count == 0 || count > limit / size_of::<Mark>() {
            return None;
        }
        let mut marks = Vec::new();
        marks.try_reserve_exact(count).ok()?;
        for ((r, i), y) in rows
            .iter()
            .zip(start.lengths)
            .zip(start.window.rows.clone())
        {
            marks.extend(r[i..].iter().map(|m| Mark {
                row: y as u32,
                span: m.span,
                color: m.color,
            }));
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
