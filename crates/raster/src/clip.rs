//! Zona visible. Casi todos los recortes de una página son cajas, y se guardan
//! como una sola fila que se repite. Los demás, solo con las filas que alcanzan.
use super::*;
use std::borrow::Cow;
use std::ops::{Index, Range};

#[test]
fn clipping_paper_keeps_deferred_rows_only_when_the_backdrop_is_clear() {
    let scene = |mark: bool| {
        let mut canvas = Canvas::new(300, 240, 4, 8 << 20).unwrap();
        let mut path = Path::default();
        if mark {
            path.rect(Matrix::default(), [10., 10., 45., 45.]).unwrap();
            canvas.fill(&path, [0; 3], false).unwrap();
            path.clear();
        }
        path.rect(Matrix::default(), [0., 0., 300., 240.]).unwrap();
        canvas.fill(&path, [255; 3], false).unwrap();
        path.clear();
        path.rect(Matrix::default(), [90.25, 45., 100., 110.])
            .unwrap();
        canvas.clip(&path, true).unwrap();
        assert_eq!(canvas.clip_bounds(), Some([90, 45, 191, 155]));
        if !mark {
            assert!(canvas.runs.is_some() && canvas.integrated.is_empty());
        }
        canvas.finish()
    };
    assert!(scene(false) == scene(true));
}

#[test]
fn clip_bounds_include_partial_pixels_and_restore_after_empty_intersections() {
    let mut canvas = Canvas::new(32, 16, 4, 1 << 20).unwrap();
    assert_eq!(canvas.clip_bounds(), Some([0, 0, 32, 16]));
    let mut path = Path::default();
    path.rect(Matrix::default(), [5.75, 4.75, 0.5, 0.5])
        .unwrap();
    path.rect(Matrix::default(), [11., 4., 1.25, 2.]).unwrap();
    canvas.clip(&path, false).unwrap();
    assert_eq!(canvas.clip_bounds(), Some([5, 4, 13, 6]));
    let saved = canvas.save_clip();
    let mut gap = Path::default();
    gap.rect(Matrix::default(), [8., 4., 1., 1.]).unwrap();
    canvas.clip(&gap, false).unwrap();
    assert_eq!(canvas.clip_bounds(), None);
    canvas.restore_clip(saved).unwrap();
    assert_eq!(canvas.clip_bounds(), Some([5, 4, 13, 6]));
}

static EMPTY: Row = Row::One([0.; 2]);

/// Intervalos visibles de cada subfila. Fuera de `lines` están vacías.
#[derive(Clone)]
pub(super) struct Lines {
    lines: Range<usize>,
    /// Una fila por línea, o la única que comparten todas.
    rows: Vec<Row>,
    even: bool,
    /// Subfilas de la superficie.
    count: usize,
}
impl Index<usize> for Lines {
    type Output = Row;
    #[inline]
    fn index(&self, line: usize) -> &Row {
        if !self.lines.contains(&line) {
            return &EMPTY;
        }
        match self.even {
            true => &self.rows[0],
            false => &self.rows[line - self.lines.start],
        }
    }
}
impl Lines {
    pub(super) fn len(&self) -> usize {
        self.count
    }
    pub(super) fn range(&self, lines: Range<usize>) -> impl Iterator<Item = &Row> + Clone {
        lines.map(|line| &self[line])
    }
    /// Todas las filas, también las que quedan fuera de la banda.
    pub(super) fn whole(&self) -> Cow<'_, [Row]> {
        if !self.even && self.rows.len() == self.count {
            return Cow::Borrowed(&self.rows);
        }
        Cow::Owned(self.range(0..self.count).cloned().collect())
    }
    /// Lo mismo, para cambiarlas.
    pub(super) fn whole_mut(&mut self) -> &mut [Row] {
        if self.even || self.rows.len() != self.count {
            self.rows = self.whole().into_owned();
            self.lines = 0..self.count;
            self.even = false;
        }
        &mut self.rows
    }
}
/// Filas, banda fuera de la cual todas están vacías, y si cada una tiene un
/// solo intervalo.
#[derive(Clone)]
pub struct Clip(
    pub(super) Arc<Lines>,
    pub(super) Range<usize>,
    pub(super) bool,
);
impl Clip {
    /// El recorte se guarda en una sola fila, sin listas de intervalos.
    pub fn compact(&self) -> bool {
        self.0.even
    }
    pub(super) fn full(width: usize, count: usize) -> Self {
        Self::even([0., width as f64], 0..count, count)
    }
    /// El mismo intervalo en todas las filas de `lines`.
    pub(super) fn even(span: Span, lines: Range<usize>, count: usize) -> Self {
        let band = match span[0] < span[1] {
            true => lines.clone(),
            false => lines.start..lines.start,
        };
        let lines = Lines {
            lines,
            rows: vec![Row::One(span)],
            even: true,
            count,
        };
        Self(Arc::new(lines), band, true)
    }
    /// Filas de la banda visible.
    pub(super) fn visible(&self) -> impl Iterator<Item = &Row> + Clone {
        self.0.range(self.1.clone())
    }
    /// Para calcular una envolvente basta consultar una vez la fila común.
    pub(super) fn distinct_rows(&self) -> impl Iterator<Item = &Row> {
        self.visible()
            .take(if self.0.even { 1 } else { self.1.len() })
    }
    /// Intervalo de todas las filas de la banda visible, si es el mismo.
    pub(super) fn span(&self) -> Option<Span> {
        let mut rows = self.visible();
        let Row::One(span) = *rows.next()? else {
            return None;
        };
        let equal = |row: &Row| matches!(row, Row::One(v) if *v == span);
        (self.0.even || rows.all(equal)).then_some(span)
    }
    /// Lo mismo, si además ocupa la superficie de arriba abajo.
    pub(super) fn common(&self) -> Option<Span> {
        self.span().filter(|_| self.1 == (0..self.0.count))
    }
    pub(super) fn is_empty(&self) -> bool {
        self.distinct_rows()
            .all(|row| row.spans().iter().all(|&[l, r]| l >= r))
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && self.1 == other.1 && self.2 == other.2
    }
    /// Si la caja contiene todo lo visible.
    fn inside(&self, [l, r]: Span, lines: &Range<usize>) -> bool {
        lines.start <= self.1.start
            && lines.end >= self.1.end
            && self.span().is_some_and(|[a, b]| l <= a && b <= r)
    }
    /// Recorta por una caja.
    fn cut_box(&mut self, span: Span, lines: Range<usize>) {
        let start = lines.start.clamp(self.1.start, self.1.end);
        let lines = start..lines.end.clamp(start, self.1.end);
        match (self.0.even, &self.0.rows[..]) {
            (true, [Row::One([a, b])]) => {
                let span = [a.max(span[0]), b.min(span[1])];
                *self = Self::even(span, lines, self.0.count);
            }
            _ => self.cut(lines, |_, row| row.within(span)),
        }
    }
    /// Deja solo `lines` y pasa cada una por `narrow`.
    fn cut(&mut self, lines: Range<usize>, mut narrow: impl FnMut(usize, &Row) -> Row) {
        let start = lines.start.clamp(self.1.start, self.1.end);
        let lines = start..lines.end.clamp(start, self.1.end);
        let mut rows = Vec::with_capacity(lines.len());
        let mut band = lines.start..lines.start;
        let (mut same, mut plain) = (lines == self.1, true);
        for line in lines.clone() {
            let old = &self.0[line];
            let new = narrow(line, old);
            if matches!(new, Row::One([a, b]) if a >= b) {
                if band.start == line {
                    band.start += 1;
                }
            } else {
                band.end = line + 1;
            }
            plain &= matches!(new, Row::One(_));
            same &= *old == new;
            rows.push(new);
        }
        // Un recorte que ya cumplía lo pedido sigue compartido.
        if !same {
            self.0 = Arc::new(Lines {
                lines,
                rows,
                even: false,
                count: self.0.count,
            });
        }
        self.1 = band.start..band.end.max(band.start);
        self.2 = plain;
    }
}
impl Row {
    fn within(&self, [l, r]: Span) -> Row {
        let cut = |[a, b]: Span| [a.max(l), b.min(r)];
        let spans = match self {
            Row::One(span) => return Row::One(cut(*span)),
            Row::Many(spans) => spans,
        };
        let mut left: Vec<_> = spans.iter().map(|&s| cut(s)).collect();
        left.retain(|s| s[0] < s[1]);
        match left.as_slice() {
            [] => Row::One([0.; 2]),
            [span] => Row::One(*span),
            _ => Row::Many(left),
        }
    }
}

impl Canvas {
    pub fn clip_is_empty(&self) -> bool {
        self.clip.is_empty()
    }
    /// Caja de píxeles que toca el recorte, con los extremos derecho e inferior
    /// excluidos. Se incluyen las columnas y filas con cobertura parcial.
    pub fn clip_bounds(&self) -> Option<[usize; 4]> {
        let band = &self.clip.1;
        let (mut left, mut right) = (self.width, 0);
        for row in self.clip.distinct_rows() {
            for &[l, r] in row.spans() {
                if l < r {
                    left = left.min(l as usize);
                    right = right.max(r.ceil() as usize);
                }
            }
            if left == 0 && right == self.width {
                break;
            }
        }
        let right = right.min(self.width);
        (left < right).then_some([
            left,
            band.start / self.samples,
            right,
            band.end.div_ceil(self.samples),
        ])
    }
    pub fn save_clip(&mut self) -> Clip {
        // Materializar antes de capturar los intervalos de un formulario.
        self.both(|canvas| {
            if canvas.pending.is_some() {
                canvas.commit_background();
            }
        });
        self.snapshot_clip()
    }
    /// Copia lógica para guardar el estado gráfico sin cerrar el relleno en curso.
    pub fn snapshot_clip(&self) -> Clip {
        // El recorte usa copia en escritura. Guardarlo no cambia la cobertura
        // y no requiere redondear prematuramente el fondo pendiente.
        self.clip.clone()
    }
    pub fn restore_clip(&mut self, clip: Clip) -> Result<()> {
        self.both(|canvas| canvas.reopen(clip.clone()))
    }
    fn reopen(&mut self, clip: Clip) -> Result<()> {
        if clip.same(&self.clip) {
            return Ok(());
        }
        if clip.0.len() != self.height * self.samples {
            return Err(Geometry);
        }
        if self.pending.is_some() {
            self.commit_background();
        }
        self.clip = clip;
        Ok(())
    }
    pub fn clip(&mut self, path: &Path, odd: bool) -> Result<()> {
        // Las dos superficies de una página aislada tienen siempre el mismo
        // recorte. Sin un relleno a medias basta calcularlo una vez.
        let shared = self.pending.is_none()
            && self.twin.as_ref().is_some_and(|twin| {
                twin.canvas.pending.is_none() && twin.canvas.clip.same(&self.clip)
            });
        if !shared {
            return self.both(|canvas| canvas.narrow(path, odd));
        }
        self.narrow(path, odd)?;
        let clip = self.clip.clone();
        self.mirror(|canvas| {
            canvas.settle_clip();
            canvas.clip = clip;
        });
        Ok(())
    }
    /// Un recorte nuevo cierra lo pintado en una superficie sin rellenos por
    /// filas.
    fn settle_clip(&mut self) {
        if self.runs.is_none() && self.alpha.is_none() && !self.is_settled() {
            self.flush()
        }
    }
    fn narrow(&mut self, path: &Path, odd: bool) -> Result<()> {
        if path.boxes.is_empty()
            && let Some((span, [top, bottom])) = path.rectangle()
        {
            let line = |y: f64| first_sample(y * self.samples as f64);
            let lines = line(top)..line(bottom);
            // Muchos programas repiten el recorte de la página en cada objeto.
            if self.clip.inside(span, &lines) {
                return Ok(());
            }
            // Un fondo idéntico al papel todavía virgen no cambia ninguna
            // muestra. Recortar ese fondo no requiere materializar todas las
            // subfilas ni reservar un acumulador de coma flotante por píxel.
            if self
                .pending
                .is_some_and(|ink| ink == self.paper.map(f32::from))
                && self.runs.as_ref().is_some_and(Runs::is_empty)
            {
                self.pending = None;
            }
            if self.pending.is_none() {
                self.settle_clip();
                self.clip.cut_box(span, lines);
                return Ok(());
            }
        }
        if let Some(color) = self.pending
            && self.clip_band(path, color)?
        {
            return Ok(());
        }
        self.crossings(path)?;
        let Some(color) = self.pending else {
            self.settle_clip();
            let rows = &mut self.rows;
            let mut spans = Vec::new();
            self.clip.cut(self.active.clone(), |line, row| {
                rows[line].intersect_in(row, odd, &mut spans)
            });
            return Ok(());
        };
        self.integrate()?;
        let old = self.clip.clone();
        let rows = &mut self.rows;
        self.clip
            .cut(old.1.clone(), |line, row| rows[line].intersect(row, odd));
        // El siguiente relleno opaco solo puede sustituir el interior.
        // Consolidar los intervalos que salen del recorte acumulado.
        let (width, samples) = (self.width, self.samples);
        for line in old.1 {
            let (before, after) = (&old.0[line], &self.clip.0[line]);
            if before != after {
                let pixels = &self.pixels[line * width..(line + 1) * width];
                let start = line / samples * width;
                let sums = &mut self.integrated[start..start + width];
                stripes::uncover(sums, pixels, before, after, color, samples);
            }
        }
        Ok(())
    }
}
