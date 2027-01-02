//! Rellenos y rayas opacos que esperan a pintarse juntos. Una subfila no
//! depende de las demás, así que cada hilo pinta todos en su banda de filas y
//! en su orden. El resultado es el mismo que pintándolos uno tras otro.
use super::*;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// Cruces que justifican otro hilo.
const GRAIN: usize = 1 << 14;
/// Cruces, puntos y piezas que se juntan como mucho.
const WORK: usize = 1 << 22;
const POINTS: usize = 1 << 19;
const PIECES: usize = 1 << 14;

#[derive(Default)]
pub(super) struct Queue {
    pieces: Vec<Piece>,
    work: usize,
    points: usize,
    /// Trazados ya pintados, para reutilizar su memoria.
    spare: Vec<Path>,
    lanes: Vec<Lane>,
}
/// Cruces de una banda. Vuelven a quedar vacíos después de cada trazado.
#[derive(Default)]
struct Lane {
    rows: Vec<Crossings>,
    spans: Vec<Span>,
}
struct Piece {
    shape: Shape,
    multiply: bool,
    clip: Clip,
    /// Subfilas que puede tocar.
    lines: Range<usize>,
    color: Color,
}
enum Shape {
    Fill(Path, bool, Option<Split>),
    Rule(Rule),
}
/// Segmentos horizontales a la misma altura.
pub(super) struct Rule {
    /// Extremos de cada uno, sin remates.
    pub segments: Vec<Span>,
    /// Bordes en subfilas, y altura y radios en píxeles.
    pub edges: Span,
    pub y: f64,
    pub radius: [f64; 2],
    pub cap: u8,
    pub samples: f64,
}
/// Integral de la semielipse unitaria entre dos alturas normalizadas.
/// Así, el remate de un trazo fino conserva su área al promediar cada franja.
fn semicircle(y: f64) -> f64 {
    let v = y.clamp(-1., 1.);
    0.5 * (v * (1. - v * v).sqrt() + v.asin())
}
impl Rule {
    /// Partes visibles en una subfila y qué fracción de su altura ocupan.
    pub(super) fn draw(&self, line: usize, clip: &Row, mut put: impl FnMut(Span, f32)) {
        let top = self.edges[0].max(line as f64);
        let bottom = self.edges[1].min((line + 1) as f64);
        let weight = bottom - top;
        if weight <= 0. {
            return;
        }
        let [rx, ry] = self.radius;
        let extra = match self.cap {
            1 => {
                let f = |v: f64| semicircle((v / self.samples - self.y) / ry);
                rx * ((f(bottom) - f(top)) * ry * self.samples / weight).clamp(0., 1.)
            }
            2 => rx,
            _ => 0.,
        };
        for [l, h] in clip.covered() {
            for &[left, right] in &self.segments {
                let span = [l.max(left - extra), h.min(right + extra)];
                if span[0] < span[1] {
                    put(span, weight as f32);
                }
            }
        }
    }
}
/// Pinta un tramo que ocupa parte de la altura de su subfila.
pub(super) fn shade(row: &mut [Color], [l, r]: Span, color: Color, weight: f32) {
    if weight >= 1. {
        return paint(row, l, r, color);
    }
    let weight = f64::from(weight);
    let first = l as usize;
    let last = (r.ceil() as usize).min(row.len());
    for (offset, pixel) in row[first..last].iter_mut().enumerate() {
        let x = (first + offset) as f64;
        mix(pixel, color, weight * (r.min(x + 1.) - l.max(x)));
    }
}
/// Dos rellenos opacos del mismo contorno con recortes rectangulares
/// contiguos. En la columna compartida hay que integrar las dos tintas antes
/// de aplicar la cobertura, o se transparenta el fondo entre las dos.
struct Split {
    x: f64,
    right: Color,
}

impl Split {
    fn draw(&self, [a, b]: Span, left: Color, mut put: impl FnMut(Span, Color)) {
        if b <= self.x {
            return put([a, b], left);
        }
        if a >= self.x {
            return put([a, b], self.right);
        }
        let l = a.max(self.x.floor());
        let r = b.min(self.x.ceil());
        if a < l {
            put([a, l], left);
        }
        let mut ink = left;
        mix(&mut ink, self.right, (r - self.x) / (r - l));
        put([l, r], ink);
        if r < b {
            put([r, b], self.right);
        }
    }
}

impl Piece {
    fn join_clips(
        &mut self,
        next: &Path,
        odd: bool,
        clip: &Clip,
        lines: &Range<usize>,
        color: Color,
    ) -> bool {
        let Shape::Fill(path, prior_odd, split) = &mut self.shape else {
            return false;
        };
        if self.multiply
            || split.is_some()
            || self.lines != *lines
            || *prior_odd != odd
            || self.clip.same(clip)
            || !self.clip.compact()
            || !clip.compact()
        {
            return false;
        }
        let (Some([a, b]), Some([l, r])) = (self.clip.span(), clip.span()) else {
            return false;
        };
        let (span, x, left, right) = if b == l {
            ([a, r], l, self.color, color)
        } else if a == r {
            ([l, b], r, color, self.color)
        } else {
            return false;
        };
        if x == x.floor() || path != next {
            return false;
        }
        self.clip = Clip::even(span, lines.clone(), clip.0.len());
        self.color = left;
        *split = Some(Split { x, right });
        true
    }

    /// Pasa a `put` los tramos visibles de la pieza en las filas de `band`.
    fn draw(
        &self,
        (samples, height): (usize, usize),
        band: &Range<usize>,
        lane: &mut Lane,
        mut put: impl FnMut(usize, Span, Color, f32),
    ) {
        let lines = self.lines.start.max(band.start)..self.lines.end.min(band.end);
        if lines.is_empty() {
            return;
        }
        let clip = &self.clip.0;
        let (path, odd, split) = match &self.shape {
            Shape::Fill(path, odd, split) => (path, *odd, split),
            Shape::Rule(rule) => {
                for line in lines {
                    rule.draw(line, &clip[line], |span, weight| {
                        put(line, span, self.color, weight)
                    });
                }
                return;
            }
        };
        let mut emit = |line, span| match split {
            Some(parts) => parts.draw(span, self.color, |s, ink| put(line, s, ink, 1.)),
            None => put(line, span, self.color, 1.),
        };
        let limit = batch::CROSSINGS;
        let rows = &mut lane.rows;
        // Al entrar en la cola se ha comprobado que los cruces caben.
        let active = batch::scan(
            path, samples, samples, height, &lines, band.start, limit, rows,
        );
        for line in active.unwrap_or_default() {
            let row = &mut rows[line - band.start];
            let row = row.intersect_in(&clip[line], odd, &mut lane.spans);
            match row {
                Row::One([a, b]) if a < b => emit(line, [a, b]),
                Row::One(_) => {}
                Row::Many(_) => {
                    for span in row.covered() {
                        emit(line, span);
                    }
                    if let Row::Many(buffer) = row {
                        lane.spans = buffer;
                    }
                }
            }
        }
    }
}

impl Queue {
    /// Si el dibujo termina aquí, se pueden resolver los últimos contornos en
    /// la propia banda de salida. Limitar los barridos repetidos de piezas altas.
    pub(super) fn final_band(&self, width: usize, height: usize) -> Option<(usize, usize)> {
        if self.pieces.is_empty() || self.work < 4096 {
            return None;
        }
        // A gran escala una letra puede cruzar varias bandas. Reducir las
        // repeticiones sin dedicar más de 128 Ki píxeles por banda al ajuste.
        let rows = (32768 / width).clamp(12, 48);
        let rows = if width * height >= 2 << 20 {
            rows.max((131072 / width).min(28))
        } else {
            rows
        };
        let budget = 6 * self.points + 8192;
        let mut cost = self.pieces.len() * height.div_ceil(rows);
        for p in &self.pieces {
            let n = match &p.shape {
                Shape::Fill(path, _, _) => path.points.len() + 4 * path.boxes.len(),
                Shape::Rule(rule) => rule.segments.len(),
            };
            cost += n * (1 + p.lines.len().div_ceil(4 * rows));
            if cost > budget {
                return None;
            }
        }
        Some((rows, self.work))
    }

    pub(super) fn touches(&self, rows: Range<usize>) -> bool {
        self.pieces
            .iter()
            .any(|piece| piece.lines.start < 4 * rows.end && piece.lines.end > 4 * rows.start)
    }

    pub(super) fn painter(
        &self,
        rows: usize,
        width: usize,
        height: usize,
    ) -> impl FnMut(usize, &mut [Color]) + '_ {
        let mut lane = Lane::default();
        lane.rows.resize_with(4 * rows, Crossings::default);
        move |first, pixels| {
            let start = 4 * first;
            let band = start..start + pixels.len() / width;
            for piece in &self.pieces {
                piece.draw((4, height), &band, &mut lane, |y, span, color, weight| {
                    let row = &mut pixels[(y - start) * width..][..width];
                    runs::Mark::new(y, span, color, weight)
                        .with_multiply(piece.multiply)
                        .paint(row);
                });
            }
        }
    }
}

impl Canvas {
    /// Si un relleno opaco puede esperar sin que nada dependa todavía de él.
    fn waits(&self) -> bool {
        self.simple() && self.is_settled()
    }
    /// Una tinta multiplicativa sobre papel opaco solo depende del
    /// píxel de debajo. Se puede resolver con los demás intervalos.
    pub(super) fn can_multiply(&self) -> bool {
        let c = &self.composite;
        self.runs.is_some()
            && self.is_settled()
            && self.alpha.is_none()
            && c.blend == Blend::Multiply
            && c.opacity == 1.
            && !c.gray
            && !c.knockout
            && c.mask.is_none()
            && c.transfer.is_none()
            && c.backdrop.is_none()
    }
    /// Si no hay ningún fondo a medio componer.
    pub(super) fn is_settled(&self) -> bool {
        self.pending.is_none() && !self.flat && self.integrated.is_empty()
    }
    /// Dos rectángulos opacos consecutivos que comparten un borde cubren
    /// el píxel entero. Mezclar cada cobertura sobre la anterior dejaría ver
    /// el papel. Solo en esa columna, la primera tinta es el fondo completo
    /// sobre el que se aplica la fracción exacta de la segunda.
    fn shared_edge(&mut self, next: &Path, lines: &Range<usize>) {
        let Some(([l, r], _)) = next.rectangle() else {
            return;
        };
        if !self.simple() || !next.deferred.is_empty() {
            return;
        }
        let Some(previous) = self.queue.pieces.last_mut() else {
            return;
        };
        if previous.multiply
            || previous.lines != *lines
            || !previous.clip.same(&self.clip)
            || !self.clip.compact()
        {
            return;
        }
        let Shape::Fill(path, _, None) = &mut previous.shape else {
            return;
        };
        if !path.boxes.is_empty() || !path.deferred.is_empty() {
            return;
        }
        let Some(([a, b], _)) = path.rectangle() else {
            return;
        };
        let (edge, end) = if b == l && a <= l.floor() && r >= l.ceil() {
            (l, l.ceil())
        } else if a == r && l <= r.floor() && b >= r.ceil() {
            (r, r.floor())
        } else {
            return;
        };
        if edge == end
            || !self
                .clip
                .span()
                .is_some_and(|[x, y]| x <= edge.floor() && y >= edge.ceil())
        {
            return;
        }
        for point in &mut path.points {
            if point[0] == edge {
                point[0] = end;
            }
        }
    }

    /// Apunta un relleno para más tarde. Devuelve `false` si necesita otra ruta.
    pub(super) fn postpone(&mut self, path: &Path, color: Color, odd: bool) -> bool {
        let Some((lines, work, sides)) = self.ready_fill(path) else {
            return false;
        };
        if lines.is_empty() {
            return true;
        }
        if self.composite.blend == Blend::Normal
            && let Some(previous) = self.queue.pieces.last_mut()
            && previous.join_clips(path, odd, &self.clip, &lines, color)
        {
            return true;
        }
        let mut copy = self.queue.spare.pop().unwrap_or_default();
        copy.clone_from(path);
        self.join(Shape::Fill(copy, odd, None), lines, color, work, sides);
        true
    }
    /// Entrega el trazado de un relleno de texto a la cola. A diferencia
    /// de un trazo o recorte, el siguiente operador ya no lo necesita.
    pub fn fill_text(&mut self, path: &mut Path, ink: Ink) -> Result<()> {
        // Una superficie doble necesita el mismo contorno en ambos fondos.
        // Las figuras grandes y los fondos mantienen sus rutas habituales.
        if self.twin.is_none()
            && path.points.len() > 5
            && path.points.len() < density::DENSE
            && path.points.capacity() <= 2 * path.points.len()
            && let Some((lines, work, sides)) = self.ready_fill(path)
        {
            if !lines.is_empty() {
                let mut spare = self.queue.spare.pop().unwrap_or_default();
                spare.clear();
                let owned = std::mem::replace(path, spare);
                self.join(
                    Shape::Fill(owned, false, None),
                    lines,
                    rounded(ink),
                    work,
                    sides,
                );
            }
        } else {
            self.fill_ink(path, ink, false)?;
        }
        path.clear();
        Ok(())
    }

    fn ready_fill(&mut self, path: &Path) -> Option<(Range<usize>, usize, usize)> {
        let sides = path.points.len() + 4 * path.boxes.len();
        let band = &self.clip.1;
        if !(self.waits() || self.can_multiply()) || path.covers(self.width, self.height) {
            return None;
        }
        // Un fondo que cruza toda la página tiene su propio sitio.
        if self.runs.is_some()
            && self.queue.pieces.is_empty()
            && let Some((_, [top, bottom])) = path.rectangle()
            && first_sample(top * self.samples as f64) == 0
            && first_sample(bottom * self.samples as f64) >= self.clip.0.len()
        {
            return None;
        }
        let lines = if path.boxes.is_empty() && path.deferred.is_empty() {
            path.window(self.samples, band)
        } else {
            let Some([_, top, _, bottom]) = path.reach() else {
                return Some((0..0, 0, 0));
            };
            let line = |y: f64| first_sample(y * self.samples as f64).clamp(band.start, band.end);
            line(top)..line(bottom)
        };
        if lines.is_empty() {
            return Some((0..0, 0, 0));
        }
        let boxes = path.boxes.iter().map(|b| (b[3] - b[1]).abs());
        let boxes = boxes.sum::<f64>() * 2. * self.samples as f64;
        let work = (path.crossings(self.samples) + boxes) as usize;
        // Cada contorno se cierra con un lado que no mide más que los demás.
        let most = work.saturating_mul(2).saturating_add(2 * sides);
        if most.min(sides.saturating_mul(lines.len())) > batch::CROSSINGS {
            return None;
        }
        if path.points.len() <= 5 && path.boxes.is_empty() {
            self.shared_edge(path, &lines);
        }
        Some((lines, work.min(WORK), sides))
    }
    /// Apunta una raya, o la devuelve si hay que pintarla ya.
    pub(super) fn postpone_rule(
        &mut self,
        rule: Rule,
        lines: Range<usize>,
        color: Color,
    ) -> Option<Rule> {
        if !self.waits() {
            return Some(rule);
        }
        let count = rule.segments.len();
        let work = count * lines.len();
        self.join(Shape::Rule(rule), lines, color, work, count);
        None
    }
    fn join(
        &mut self,
        shape: Shape,
        lines: Range<usize>,
        color: Color,
        work: usize,
        points: usize,
    ) {
        let queue = &mut self.queue;
        queue.work += work;
        queue.points += points;
        queue.pieces.push(Piece {
            shape,
            multiply: self.composite.blend == Blend::Multiply,
            clip: self.clip.clone(),
            lines,
            color,
        });
        if queue.work >= WORK || queue.points >= POINTS || queue.pieces.len() >= PIECES {
            self.drain();
        }
    }
    /// Pinta lo que estaba en espera. Hay que llamarla antes de leer o cambiar
    /// las muestras de otra forma.
    #[inline]
    pub(super) fn drain(&mut self) {
        if !self.queue.pieces.is_empty() {
            self.paint_queue();
        }
    }
    #[inline(never)]
    fn paint_queue(&mut self) {
        // Mientras se pinta, la cola está vacía.
        let mut queue = std::mem::take(&mut self.queue);
        let starts = queue.pieces.iter().map(|piece| piece.lines.start);
        let ends = queue.pieces.iter().map(|piece| piece.lines.end);
        let samples = self.samples;
        let first = starts.min().unwrap_or(0) / samples;
        let last = ends.max().unwrap_or(0).div_ceil(samples);
        let threads = self.threads.min(queue.work / GRAIN).max(1);
        // Más bandas que hilos, porque el dibujo no se reparte por igual.
        let count = match threads {
            1 => 1,
            n => 4 * n,
        };
        let height = (last - first).div_ceil(count).max(4);
        while queue.lanes.len() < threads {
            queue.lanes.push(Lane::default());
        }
        let lanes = std::sync::Mutex::new(std::mem::take(&mut queue.lanes));
        let take = || {
            let mut lane = lanes.lock().ok().and_then(|mut lanes| lanes.pop())?;
            if lane.rows.len() < height * samples {
                lane.rows.resize_with(height * samples, Crossings::default);
            }
            Some(lane)
        };
        let give = |lane| {
            if let Ok(mut lanes) = lanes.lock() {
                lanes.push(lane);
            }
        };
        let size = (samples, self.height);
        let pieces = &queue.pieces;
        // Si los intervalos no caben, cada banda sigue sobre las muestras desde
        // la primera pieza que le falta.
        let place = [first, last, height];
        if let Some(done) = self.mark_queue(pieces, size, place, threads, &take, &give) {
            self.materialize();
            let width = self.width;
            let stride = height * samples * width;
            let area = first * samples * width..last * samples * width;
            let bands = self.pixels[area].chunks_mut(stride).enumerate();
            share(threads, bands, |next| {
                let Some(mut lane) = take() else { return };
                while let Some((k, pixels)) = next() {
                    let start = (first + k * height) * samples;
                    let band = start..start + pixels.len() / width;
                    for piece in &pieces[done.get(k).copied().unwrap_or(0)..] {
                        piece.draw(size, &band, &mut lane, |line, span, color, weight| {
                            let row = &mut pixels[(line - start) * width..][..width];
                            runs::Mark::new(line, span, color, weight)
                                .with_multiply(piece.multiply)
                                .paint(row);
                        });
                    }
                }
                give(lane);
            });
        }
        queue.lanes = lanes.into_inner().unwrap_or_default();
        for piece in queue.pieces.drain(..) {
            if let Shape::Fill(path, _, _) = piece.shape
                && queue.spare.len() < 64
                && path.points.capacity() < 1 << 14
            {
                queue.spare.push(path);
            }
        }
        (queue.work, queue.points) = (0, 0);
        self.queue = queue;
    }
    /// Guarda los tramos en las filas diferidas. Si no las hay o les falta
    /// sitio, devuelve cuántas piezas ha terminado cada banda.
    fn mark_queue(
        &mut self,
        pieces: &[Piece],
        size: (usize, usize),
        [first, last, height]: [usize; 3],
        threads: usize,
        take: &(dyn Fn() -> Option<Lane> + Sync),
        give: &(dyn Fn(Lane) + Sync),
    ) -> Option<Vec<usize>> {
        let Some(runs) = &mut self.runs else {
            return Some(Vec::new());
        };
        let samples = size.0;
        let (rows, room) = runs.lines(first..last);
        let mut done = vec![0; rows.len().div_ceil(height)];
        let left = AtomicUsize::new(room.left);
        let full = AtomicBool::new(false);
        let bands = rows.chunks_mut(height).zip(&mut done).enumerate();
        share(threads, bands, |next| {
            let Some(mut lane) = take() else { return };
            // Filas que ha tocado la pieza actual y lo que tenían antes.
            let mut touched: Vec<(usize, usize)> = Vec::new();
            while let Some((k, (rows, done))) = next() {
                let start = (first + k * height) * samples;
                let band = start..start + rows.len() * samples;
                for piece in pieces {
                    if full.load(Relaxed) {
                        break;
                    }
                    touched.clear();
                    let mut fits = true;
                    piece.draw(size, &band, &mut lane, |line, span, color, weight| {
                        let i = (line - start) / samples;
                        let row = &mut rows[i];
                        if touched.last().is_none_or(|last| last.0 != i) {
                            touched.push((i, row.len()));
                        }
                        let mark = runs::Mark::new(line, span, color, weight)
                            .with_multiply(piece.multiply);
                        fits = fits && room.push(row, mark, &left);
                    });
                    if !fits {
                        for &(i, length) in touched.iter().rev() {
                            rows[i].truncate(length);
                        }
                        full.store(true, Relaxed);
                        break;
                    }
                    *done += 1;
                }
            }
            give(lane);
        });
        runs.spend(left.into_inner());
        full.into_inner().then_some(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_rectangles_share_the_fractional_column() {
        let draw = |reverse: bool, gap: f64| {
            let mut canvas = Canvas::new(300, 240, 4, 8 << 20).unwrap();
            let mut parts = [(10., 90.25, [255, 0, 0]), (100.25 + gap, 43., [0, 0, 255])];
            if reverse {
                parts.reverse();
            }
            for (x, w, color) in parts {
                let mut p = Path::default();
                p.rect(Matrix::default(), [x, 5., w, 100.]).unwrap();
                canvas.fill(&p, color, false).unwrap();
            }
            canvas.finish()[10 * 300 + 100]
        };
        assert_eq!(draw(false, 0.), [64, 0, 191]);
        assert_eq!(draw(true, 0.), [64, 0, 191]);
        assert!(draw(false, 0.25)[1] > 0);
    }

    #[test]
    fn two_clips_of_one_shape_share_the_column_without_showing_paper() {
        let draw = |reverse: bool, gap: f64, inset: f64| {
            let mut canvas = Canvas::new(40, 30, 4, 1 << 20).unwrap();
            let full = canvas.save_clip();
            let mut path = Path::default();
            path.rect(Matrix::default(), [10. + inset, 3., 12., 20.])
                .unwrap();
            let mut parts = [(0., 10.75, [255, 0, 0]), (10.75 + gap, 25., [0, 0, 255])];
            if reverse {
                parts.reverse();
            }
            for (x, w, color) in parts {
                let mut clip = Path::default();
                clip.rect(Matrix::default(), [x, 0., w, 30.]).unwrap();
                canvas.clip(&clip, false).unwrap();
                canvas.fill(&path, color, false).unwrap();
                canvas.restore_clip(full.clone()).unwrap();
            }
            canvas.finish()[12 * 40 + 10]
        };
        for reverse in [false, true] {
            assert_eq!(draw(reverse, 0., 0.), [191, 0, 64]);
            // La mezcla y luego la cobertura se redondean por separado.
            let partial = draw(reverse, 0., 0.5);
            assert!(
                partial
                    .into_iter()
                    .zip([191, 128, 191])
                    .all(|(a, b)| a.abs_diff(b) <= 1)
            );
            assert!(draw(reverse, 0.125, 0.)[1] > 0);
        }
    }

    #[test]
    fn text_reuses_the_contour_and_preserves_clips_and_blends() {
        let draw = |take: bool, threads| {
            let mut canvas = Canvas::new(480, 320, 4, 16 << 20).unwrap();
            canvas.set_threads(threads);
            let full = canvas.save_clip();
            let mut path = Path::default();
            path.rect(Matrix::default(), [35.3, 10., 421., 301.])
                .unwrap();
            canvas.clip(&path, false).unwrap();
            assert!(canvas.rows.is_empty());
            for n in 0..180 {
                if n == 70 {
                    canvas.restore_clip(full.clone()).unwrap();
                }
                if n == 130 {
                    canvas
                        .set_composite(Composite {
                            opacity: 0.6,
                            ..Default::default()
                        })
                        .unwrap();
                }
                path.clear();
                let x = f64::from(n * 29 % 480) + 0.3;
                let y = f64::from(n * 17 % 320) - 4.1;
                path.begin([x, y]).unwrap();
                for [u, v] in [[12., 1.], [6., 6.], [17., 13.], [1., 15.], [2., 4.]] {
                    path.line([x + u, y + v]).unwrap();
                }
                path.close().unwrap();
                let ink = [n as f32, 0., 48.];
                if take {
                    canvas.fill_text(&mut path, ink).unwrap();
                    assert!(path.is_empty());
                } else {
                    canvas.fill_ink(&path, ink, false).unwrap();
                }
                if n == 0 {
                    assert!(canvas.rows.is_empty());
                    assert_eq!(canvas.queue.pieces.len(), 1);
                }
            }
            canvas.finish()
        };
        let expected = draw(false, 1);
        assert!(draw(true, 1) == expected);
        assert!(draw(true, 8) == expected);
    }

    #[test]
    fn final_queue_overwrites_every_recycled_pixel() {
        let render = |threads, fused| {
            let (w, h) = (601, 483);
            let mut canvas = Canvas::new(w, h, 4, 32 << 20).unwrap();
            canvas.set_threads(threads);
            for k in 0..220 {
                let x = (k * 23 % 590) as f64 + 0.3;
                let y = (k * 67 % 474) as f64;
                let mut p = Path::default();
                p.begin([x, y]).unwrap();
                p.line([x + 15., y + 17.2]).unwrap();
                p.line([x - 7., y + 12.]).unwrap();
                canvas.fill(&p, [0, k as u8, 171], false).unwrap();
                if k == 28 {
                    canvas.drain();
                }
            }
            if fused {
                assert!(canvas.final_band().is_some());
                canvas.finish_into(vec![[77; 3]; w * h])
            } else {
                canvas.drain();
                canvas.finish()
            }
        };
        let expected = render(1, false);
        for threads in [1, 3, 8] {
            assert!(render(threads, true) == expected);
        }
    }

    /// Letras, rayas, recortes y un trazado que gira, en un orden que importa.
    fn draw(threads: usize, room: Option<usize>, eager: bool) -> Vec<Color> {
        let mut canvas = Canvas::new(531, 467, 4, 32 << 20).unwrap();
        canvas.set_threads(threads);
        if let (Some(room), Some(runs)) = (room, &mut canvas.runs) {
            runs.spend(room);
        }
        let step = |canvas: &mut Canvas| {
            if eager {
                canvas.drain();
            }
        };
        for k in 0..240 {
            let [x, y] = [(k * 37 % 500) as f64, (k * 61 % 440) as f64 + 0.3];
            let color = [k as u8, 255 - k as u8, (k * 7) as u8];
            let mut path = Path::default();
            path.begin([x, y]).unwrap();
            path.cubic([x + 60., y - 9.], [x - 20., y + 50.], [x + 33.4, y + 41.])
                .unwrap();
            path.line([x + 3., y + 90.5]).unwrap();
            canvas.fill(&path, color, k % 3 == 0).unwrap();
            step(&mut canvas);
            if k % 5 == 0 {
                let mut line = Path::default();
                line.begin([x, y + 7.2]).unwrap();
                line.line([x + 71.3, y + 7.2]).unwrap();
                let stroke = Stroke {
                    width: 0.4 + k as f64 / 90.,
                    cap: (k / 5 % 3) as u8,
                    matrix: Matrix::default(),
                    join: 0,
                    miter: 10.,
                    dash: &[],
                    phase: 0.,
                };
                let ink = color.map(f32::from);
                canvas.stroke(&line, ink, &stroke).unwrap();
                step(&mut canvas);
            }
            if k == 90 || k == 170 {
                let mut clip = Path::default();
                clip.rect(Matrix::default(), [k as f64 / 9., 11.7, 450., 430.])
                    .unwrap();
                canvas.clip(&clip, false).unwrap();
            }
        }
        canvas.finish()
    }

    #[test]
    fn waiting_fills_match_one_at_a_time() {
        let expected = draw(1, None, true);
        assert!(expected.iter().any(|&pixel| pixel != [255; 3]));
        for threads in [1, 3, 16] {
            // Sin sitio, unas bandas terminan sobre las muestras.
            for room in [None, Some(0), Some(60_000), Some(200_000)] {
                assert!(draw(threads, room, false) == expected, "{threads} {room:?}");
            }
        }
    }

    #[test]
    fn a_fill_across_many_bands_keeps_every_crossing() {
        // Un contorno largo con puntos que no salen de su subfila.
        let mut path = Path::default();
        path.begin([5., 3.]).unwrap();
        for k in 0..900 {
            let x = 5. + k as f64 / 2.;
            path.line([x, 3. + (k % 7) as f64 / 100.]).unwrap();
        }
        for k in 0..900 {
            path.line([455. - k as f64 / 2., 460. - (k % 90) as f64 * 5.])
                .unwrap();
        }
        let draw = |threads, copies| {
            let mut canvas = Canvas::new(480, 470, 4, 32 << 20).unwrap();
            canvas.set_threads(threads);
            for k in 0..copies {
                canvas.fill(&path, [k * 20, 90, 200], k % 2 == 0).unwrap();
            }
            canvas.finish()
        };
        assert!(draw(1, 8) == draw(8, 8));
        assert!(draw(1, 1) != vec![[255; 3]; 480 * 470]);
    }
}
