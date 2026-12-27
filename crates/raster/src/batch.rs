//! Preparación de geometría independiente sobre un recorte inmutable.
use super::*;

/// Máximo de cruces simultáneos en un barrido.
pub(super) const CROSSINGS: usize = 4_000_000;

/// Extremos por bloques de ocho vértices sin una cadena de
/// comparaciones que abarque todo el trazado.
#[inline]
fn vertical(blocks: &[[Point; 8]]) -> [f64; 2] {
    const N: usize = 8;
    let (mut low, mut high) = ([f64::MAX; N], [f64::MIN; N]);
    for block in blocks {
        for i in 0..N {
            let y = block[i][1];
            low[i] = if y < low[i] { y } else { low[i] };
            high[i] = if y > high[i] { y } else { high[i] };
        }
    }
    let low = low.into_iter().fold(f64::MAX, f64::min);
    let high = high.into_iter().fold(f64::MIN, f64::max);
    [low, high]
}

/// Cada contorno repetido ocupa un solo juego de cruces. El cálculo de
/// las franjas y el barrido deben contar exactamente las mismas aristas.
pub(super) fn grouped_contours(path: &Path) -> impl Iterator<Item = (&[Point], i32)> {
    let mut contours = path.contours().peekable();
    std::iter::from_fn(move || {
        let points = contours.find(|p| p.len() >= 3)?;
        let mut copies = 1;
        while contours.next_if(|next| *next == points).is_some() {
            copies += 1;
        }
        Some((points, copies))
    })
}

/// Esquinas de los rectángulos compactados, con el sentido de su contorno.
pub(super) fn corners(path: &Path) -> impl Iterator<Item = ([Point; 4], i32)> {
    let boxes = path.boxes.iter().zip(&path.box_turns);
    boxes.map(|(&[l, t, r, b], &sign)| {
        let mut corners = [[l, t], [r, t], [r, b], [l, b]];
        if let Some([a, b]) = path.box_axis {
            corners = corners.map(|[x, y]| [a * x - b * y, b * x + a * y]);
        }
        (corners, i32::from(sign))
    })
}

/// Distribuye un trazado grande por subfilas sin separar los cruces de
/// una misma muestra. Un resultado vacío indica que basta el barrido normal.
pub(super) fn fill_bands(
    path: &Path,
    samples: usize,
    clip: std::ops::Range<usize>,
) -> Result<Vec<std::ops::Range<usize>>> {
    const MAX_WORK: usize = 4 * CROSSINGS;
    const TARGET: usize = CROSSINGS / 4;
    let sides = path.points.len() + 4 * path.boxes.len();
    if sides.saturating_mul(clip.len()) <= CROSSINGS || clip.is_empty() {
        return Ok(Vec::new());
    }
    // Las letras de una línea suelen ocupar una fracción mínima de la
    // altura. Acotar antes de reservar un contador por subfila.
    let clip = if path.boxes.is_empty() && path.deferred.is_empty() {
        let window = path.window(samples, &clip);
        if sides.saturating_mul(window.len()) <= CROSSINGS {
            return Ok(Vec::new());
        }
        window
    } else {
        clip
    };
    // Marcar el inicio y el fin de cada lado. La suma acumulada da el
    // número de cruces de cada subfila sin construirlos todavía.
    let mut delta = Vec::new();
    delta.try_reserve_exact(clip.len() + 1).map_err(|_| Limit)?;
    delta.resize(clip.len() + 1, 0i32);
    let row =
        |p: Point| first_sample(p[1] * samples as f64).clamp(clip.start, clip.end) - clip.start;
    let mut work = 0;
    let mut contour = |points: &[Point]| -> Result<()> {
        let mut last = row(points[points.len() - 1]);
        for &p in points {
            let next = row(p);
            if last != next {
                work += last.abs_diff(next);
                if work > MAX_WORK {
                    return Err(Limit);
                }
                delta[last.min(next)] += 1;
                delta[last.max(next)] -= 1;
                last = next;
            }
        }
        Ok(())
    };
    for (points, _) in corners(path) {
        contour(&points)?;
    }
    for (points, _) in grouped_contours(path) {
        contour(points)?;
    }
    if work <= CROSSINGS {
        return Ok(Vec::new());
    }
    let mut bands = Vec::new();
    let (mut start, mut count, mut live) = (clip.start, 0usize, 0i32);
    for (i, diff) in clip.clone().zip(delta) {
        live += diff;
        let row = live as usize;
        if row > CROSSINGS {
            return Err(Limit);
        }
        // Una sola subfila puede superar el objetivo, pero no el límite
        // del barrido. Comprobar todas antes de pintar la primera franja.
        if count > 0 && count + row > TARGET {
            bands.push(start..i);
            start = i;
            count = 0;
        }
        count += row;
    }
    bands.push(start..clip.end);
    Ok(bands)
}

/// La primera de `rows` corresponde a la subfila `base`.
#[allow(clippy::too_many_arguments)]
pub(super) fn scan(
    path: &Path,
    samples: usize,
    original: usize,
    height: usize,
    band: &std::ops::Range<usize>,
    base: usize,
    limit: usize,
    rows: &mut [Crossings],
) -> Result<std::ops::Range<usize>> {
    let s = samples as f64;
    let ceiling = samples * height;
    let (lo, hi) = if samples == original {
        (band.start, band.end)
    } else {
        (0, ceiling)
    };
    let sample = |p: Point| first_sample(p[1] * s).clamp(lo, hi);
    // Si todos los puntos caen en la subfila `line`, o fuera de la banda por
    // ese mismo lado, ninguno de sus lados la cruza.
    let idle = |points: &[Point], line: usize| {
        let (blocks, tail) = points.as_chunks::<8>();
        let [low, high] = vertical(blocks);
        (blocks.is_empty() || [low, high].map(|y| sample([0., y])) == [line; 2])
            && tail.iter().all(|&p| sample(p) == line)
    };
    let mut active = std::ops::Range {
        start: ceiling,
        end: 0,
    };
    let mut total = 0usize;
    let mut contour = |points: &[Point], copies: i32| -> Result<()> {
        let last = points[points.len() - 1];
        // Dos aristas consecutivas comparten una muestra extrema. Cuantizar
        // cada vértice una sola vez y omitir aristas sin ninguna subfila.
        let mut last = (last, sample(last));
        let mut edge = |last: &mut (Point, usize), p: Point, current: usize| -> Result<()> {
            let (from, previous) = std::mem::replace(last, (p, current));
            let (a, b, sign, start, end) = if current > previous {
                (from, p, 1, previous, current)
            } else if current < previous {
                (p, from, -1, current, previous)
            } else {
                return Ok(());
            };
            active.start = active.start.min(start);
            active.end = active.end.max(end);
            total += end - start;
            if total > limit {
                return Err(Limit);
            }
            // El cruce se calcula desde el primero del lado, aunque quede
            // fuera de la banda, para que sea el mismo en cualquiera.
            let first = if start == lo {
                first_sample(a[1] * s)
            } else {
                start
            };
            let side = stripes::Side::new([a, b], [first, end], s);
            for (line, row) in rows[start - base..end - base].iter_mut().zip(start..) {
                line.push(side.at(row), sign * copies);
            }
            Ok(())
        };
        // Desacoplar la cuantización de la escritura dispersa en las
        // subfilas. El recorrido conserva el orden incluso al cerrar.
        let (blocks, tail) = points.as_chunks::<64>();
        for block in blocks {
            if idle(block, last.1) {
                last.0 = block[63];
                continue;
            }
            let indices = block.map(sample);
            for (&p, i) in block.iter().zip(indices) {
                edge(&mut last, p, i)?;
            }
        }
        if !idle(tail, last.1) {
            for &p in tail {
                edge(&mut last, p, sample(p))?;
            }
        }
        Ok(())
    };
    for (points, sign) in corners(path) {
        contour(&points, sign)?;
    }
    for (points, copies) in grouped_contours(path) {
        contour(points, copies)?;
    }
    Ok(if total == 0 { 0..0 } else { active })
}

// El límite incluye las marcas por subfila o los contornos, nunca
// superficies completas por trabajador.
#[derive(Clone)]
pub struct Projection {
    width: usize,
    height: usize,
    samples: usize,
    clip: Clip,
    can_clip: bool,
    cuts: stripes::Cuts,
}
pub struct GeometryBatch {
    view: Projection,
    rows: Vec<Crossings>,
    marks: Vec<(Span, u32, Color)>,
    clips: stripes::Layers,
    full: bool,
    budget: usize,
    // Cruces por trazado, y también los que conservan todas las filas.
    crossings: usize,
}
impl Path {
    /// Puntos tras aproximar las curvas, una medida del coste de rellenar.
    pub fn weight(&self) -> usize {
        self.points.len()
    }
    /// Cruces con las subfilas si el trazado cupiera entero en la página.
    pub(super) fn crossings(&self, samples: usize) -> f64 {
        // Las sumas independientes se pueden calcular a la vez.
        const N: usize = 8;
        let from = &self.points[..self.points.len().saturating_sub(1)];
        let to = &self.points[self.points.len().min(1)..];
        let mut sums = [0.; N];
        for (a, b) in from.chunks(N).zip(to.chunks(N)) {
            for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
                *sum += (b[1] - a[1]).abs();
            }
        }
        sums.iter().sum::<f64>() * samples as f64
    }
    /// Si se rellena siempre con el barrido exacto.
    fn exact(&self) -> bool {
        self.points.len() < density::DENSE && self.boxes.is_empty()
    }
    /// Un solo contorno que se rellena siempre con el barrido exacto.
    pub fn single_contour(&self) -> bool {
        self.exact() && self.starts.len() <= 1
    }
    /// La ruta en paralelo solo especula con contornos de tamaño acotado.
    pub fn short_contour(&self) -> bool {
        self.points.len() <= 4096 && self.starts.len() <= 1 && self.boxes.is_empty()
    }
    /// Subfilas de una banda que puede tocar el trazado.
    pub(super) fn window(
        &self,
        samples: usize,
        band: &std::ops::Range<usize>,
    ) -> std::ops::Range<usize> {
        let (blocks, tail) = self.points.as_chunks::<8>();
        let [mut top, mut bottom] = vertical(blocks);
        for p in tail {
            top = top.min(p[1]);
            bottom = bottom.max(p[1]);
        }
        let row = |y: f64| first_sample(y * samples as f64).clamp(band.start, band.end);
        row(top)..row(bottom).max(row(top))
    }
    pub(super) fn covers(&self, w: usize, h: usize) -> bool {
        matches!(self.rectangle(), Some(([l,r],[t,b])) if l<=0. && r>=w as f64 && t<=0. && b>=h as f64)
    }
}
/// Filas de cruces vacías que conservan su reserva entre lotes.
#[derive(Default)]
pub struct Scratch {
    rows: Vec<Crossings>,
    marks: Vec<(Span, u32, Color)>,
    clips: stripes::Layers,
}
impl Projection {
    pub fn chunk(&self, budget: usize) -> GeometryBatch {
        self.chunk_from(budget, Scratch::default())
    }
    /// Lote que reutiliza la memoria de otro ya emitido.
    pub fn chunk_from(&self, budget: usize, scratch: Scratch) -> GeometryBatch {
        GeometryBatch {
            view: self.clone(),
            rows: scratch.rows,
            marks: scratch.marks,
            clips: scratch.clips,
            full: false,
            budget,
            crossings: CROSSINGS,
        }
    }
    /// Si es de esperar que un lote con ese presupuesto admita el trazado. Hay
    /// como mucho un intervalo cada dos cruces, y cada uno cuenta doble.
    pub fn fits(&self, path: &Path, budget: usize) -> bool {
        path.crossings(self.samples) <= (budget / size_of::<(Span, u32, Color)>()) as f64
    }
    /// Lote que reutiliza unas filas. Los cruces de cada trazado también
    /// caben en el presupuesto, porque hay varios lotes a la vez.
    pub fn chunk_in(&self, budget: usize, scratch: Scratch) -> GeometryBatch {
        GeometryBatch {
            crossings: CROSSINGS.min(budget / size_of::<(f64, i32)>()),
            ..self.chunk_from(budget, scratch)
        }
    }
}
impl GeometryBatch {
    /// Recupera las filas cuando ya no se van a añadir trazados.
    pub fn reclaim(&mut self) -> Scratch {
        Scratch {
            rows: std::mem::take(&mut self.rows),
            ..Scratch::default()
        }
    }
    /// Si el último recorte rechazado cabe en un lote nuevo.
    pub fn full(&self) -> bool {
        self.full && self.clipped()
    }
    fn recycle(self) -> Scratch {
        let (mut clips, mut marks) = (self.clips, self.marks);
        clips.clear(2 * self.budget);
        marks.clear();
        Scratch {
            rows: self.rows,
            marks,
            clips,
        }
    }
    /// Memoria que ocupan los recortes aceptados.
    pub fn clip_bytes(&self) -> usize {
        self.clips.bytes()
    }
    pub fn clipped(&self) -> bool {
        self.clips.len() > 0
    }
    /// Rellenos o recortes con relleno ya aceptados. Cada relleno puede haber
    /// dejado varios intervalos.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.marks.len() + self.clips.len()
    }
    /// Cambia el color de los primeros elementos, preparados sin conocerlo.
    pub fn tint(&mut self, count: usize, ink: Ink) {
        for mark in self.marks.iter_mut().take(count) {
            mark.2 = rounded(ink);
        }
        self.clips.tint(count, ink);
    }
    /// Un error no deja marcas del trazado rechazado.
    pub fn push(
        &mut self,
        path: &Path,
        color: Ink,
        odd: bool,
        clip: Option<(&Path, bool)>,
    ) -> Result<()> {
        let v = &self.view;
        if let Some((p, odd)) = clip {
            if !self.marks.is_empty() || !path.covers(v.width, v.height) || !p.boxes.is_empty() {
                return Err(Limit);
            }
            if !v.can_clip {
                return Err(Limit);
            }
            let clip = self.clips.push((p, odd), color, &v.cuts, self.budget);
            self.full |= clip.is_err();
            return clip;
        }
        if self.clipped()
            || path.starts.is_empty()
            || path.covers(v.width, v.height)
            || !path.exact()
        {
            return Err(Limit);
        }
        // Las filas quedan vacías entre dos trazados y son intercambiables.
        // Bastan las del trazado más alto, no las de toda la página.
        let window = path.window(v.samples, &v.clip.1);
        let base = window.start;
        if self.rows.len() < window.len() {
            self.rows.resize_with(window.len(), Crossings::default);
        }
        let range = scan(
            path,
            v.samples,
            v.samples,
            v.height,
            &window,
            base,
            self.crossings,
            &mut self.rows,
        );
        // Un trazado interrumpido deja cruces que no deben reutilizarse.
        let range = range.inspect_err(|_| self.rows.clear())?;
        let mut spans = Vec::new();
        let ink = rounded(color);
        let start = self.marks.len();
        // Sin este límite, cada fila conservaría el máximo de todos los trazados.
        let kept = (self.crossings / self.rows.len().max(1)).max(16);
        for i in range {
            let events = &mut self.rows[i - base];
            let row = events.intersect_in(&v.clip.0[i], odd, &mut spans);
            if events.extra.capacity() > kept {
                events.extra = Vec::new()
            }
            for span in row.covered() {
                let cost = 2 * size_of::<(Span, u32, Color)>();
                let Some(budget) = self.budget.checked_sub(cost) else {
                    self.marks.truncate(start);
                    self.rows.clear();
                    return Err(Limit);
                };
                self.budget = budget;
                self.marks.push((span, i as u32, ink));
            }
            if let Row::Many(buf) = row {
                spans = buf
            }
        }
        Ok(())
    }
}
impl Canvas {
    pub fn workers(&self) -> usize {
        self.threads
    }
    pub fn projection(&self) -> Option<Projection> {
        self.simple().then(|| Projection {
            width: self.width,
            height: self.height,
            samples: self.samples,
            clip: self.clip.clone(),
            can_clip: self.pending.is_some(),
            cuts: stripes::Cuts::new(self.samples, self.clip.1.clone(), self.threads),
        })
    }
    pub(super) fn background(&mut self, color: Ink) {
        if self.pending.is_none() && self.runs.is_none() {
            self.flush()
        }
        self.pending = Some(color);
    }
    /// Pinta los lotes en orden. Devuelve su memoria para los siguientes.
    pub fn emit(&mut self, groups: Vec<GeometryBatch>) -> Result<Vec<Scratch>> {
        self.emit_with(groups, None)
    }
    /// Como `emit`, con los puestos compartidos con otros trabajos. Los
    /// recortes pueden haberse preparado antes de aplicar los anteriores.
    pub fn emit_with(
        &mut self,
        groups: Vec<GeometryBatch>,
        crew: Option<&dyn Crew>,
    ) -> Result<Vec<Scratch>> {
        if groups.is_empty() {
            return Ok(Vec::new());
        }
        if groups.iter().any(|g| {
            let same = match g.clipped() {
                true => g.view.cuts.covers(self.samples, &self.clip.1),
                false => Arc::ptr_eq(&g.view.clip.0, &self.clip.0),
            };
            !same
                || self.dimensions() != (g.view.width, g.view.height)
                || self.samples != g.view.samples
                || g.view.cuts != groups[0].view.cuts
                || g.clipped() != groups[0].clipped()
        }) {
            return Err(Geometry);
        }
        // El reparto con otros trabajos solo admite una vuelta.
        self.mirror(|canvas| canvas.lay(&groups, None))
            .unwrap_or(Ok(()))?;
        self.lay(&groups, crew)?;
        Ok(groups.into_iter().map(GeometryBatch::recycle).collect())
    }
    fn lay(&mut self, groups: &[GeometryBatch], crew: Option<&dyn Crew>) -> Result<()> {
        if groups[0].clipped() {
            let layers: Vec<_> = groups.iter().map(|g| &g.clips).collect();
            return self.intersect_layers(&layers, &groups[0].view.cuts, crew);
        }
        for group in groups {
            if !self.simple() {
                return Err(Geometry);
            }
            if self.pending.is_some() || self.runs.is_none() {
                self.commit_background()
            }
            for &(span, i, ink) in &group.marks {
                self.paint_interval(i as usize, span, ink);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_fill_keeps_winding_across_bands_and_limits_total_work() {
        let triangles = |count: usize| {
            let mut path = Path::default();
            for i in 0..count {
                let x = 1.25 + (i % 2) as f64;
                path.begin([x, 0.125]).unwrap();
                path.line([12.75, 58.25]).unwrap();
                path.line([x, 63.75]).unwrap();
                path.close().unwrap();
            }
            path
        };
        let many = triangles(13_002);
        let few = triangles(2);
        let cuts = fill_bands(&many, 4, 3..252).unwrap();
        assert!(cuts.len() > 1);
        assert_eq!(
            cuts.into_iter().flatten().collect::<Vec<_>>(),
            (3..252).collect::<Vec<_>>()
        );
        let mut limited = Canvas::new(16, 64, 16, 1 << 20).unwrap();
        assert!(matches!(limited.fill(&many, [0; 3], true), Err(Limit)));
        assert!(limited.finish().iter().all(|p| *p == [255; 3]));
        let pixels = |path: &Path, odd| {
            let mut canvas = Canvas::new(16, 64, 4, 1 << 20).unwrap();
            let mut clip = Path::default();
            clip.rect(Matrix::default(), [0., 0.75, 16., 62.25])
                .unwrap();
            canvas.clip(&clip, false).unwrap();
            canvas.fill(path, [30, 60, 90], odd).unwrap();
            if path.points.len() >= density::DENSE {
                assert!(canvas.rows.iter().all(|row| row.extra.capacity() == 0));
            }
            canvas.finish()
        };
        // Se repite cada triángulo un número impar de veces.
        for odd in [false, true] {
            let expected = pixels(&few, odd);
            assert!(expected.iter().any(|p| *p != [255; 3]));
            assert_eq!(pixels(&many, odd), expected);
        }
    }

    #[test]
    fn reused_rows_keep_a_bounded_reservation() {
        let canvas = Canvas::new(60, 200, 4, 8 << 20).unwrap();
        let view = canvas.projection().unwrap();
        // Cada trazado cruza toda la página y acumula sus vueltas en una banda
        // distinta. Sin límite, cada fila guardaría el máximo de todos.
        let path = |band: usize, turns: usize| {
            let y = band as f64 * 5.;
            let mut path = Path::default();
            path.begin([3., 0.]).unwrap();
            for p in [[3., 200.], [6., 200.], [6., y]] {
                path.line(p).unwrap();
            }
            for _ in 0..turns {
                for p in [[50., y], [50., y + 5.], [10., y + 5.], [10., y]] {
                    path.line(p).unwrap();
                }
            }
            path.line([6., 0.]).unwrap();
            path.close().unwrap();
            path
        };
        let budget = 1 << 20;
        let mut scratch = Scratch::default();
        for band in 0..40 {
            let path = path(band, 1000);
            let mut batch = view.chunk_in(budget, scratch);
            let mut fresh = view.chunk(budget);
            for b in [&mut batch, &mut fresh] {
                b.push(&path, [1.; 3], false, None).unwrap();
            }
            assert!(!batch.marks.is_empty() && batch.marks == fresh.marks);
            scratch = batch.reclaim();
            let events: usize = scratch.rows.iter().map(|row| row.extra.capacity()).sum();
            assert!(
                events * size_of::<(f64, i32)>() <= budget,
                "{band} {events}"
            );
        }
        // Un trazado que no cabe se rechaza y queda para la vía general.
        let mut batch = view.chunk_in(budget, scratch);
        assert!(batch.push(&path(7, 4000), [1.; 3], false, None).is_err());
        let mut fresh = view.chunk(budget);
        fresh.push(&path(7, 4000), [1.; 3], false, None).unwrap();
        assert!(batch.marks.is_empty() && !fresh.marks.is_empty());
    }
    #[test]
    fn block_boundaries_keep_crossings_and_winding_in_order() {
        for n in [63, 64, 65, 127, 128, 129] {
            let mut path = Path::default();
            for i in 0..n {
                let p = [(i * 7 % 61) as f64, ((i * 17 % 213) as f64 - 27.5) / 4.];
                if i == 0 {
                    path.begin(p).unwrap();
                } else {
                    path.line(p).unwrap();
                }
            }
            for (samples, original, clip) in [
                (4, 4, 0..160),
                (4, 4, 9..150),
                (4, 4, 42..42),
                (2, 4, 23..88),
            ] {
                let mut rows: Vec<_> = (0..samples * 40).map(|_| Crossings::default()).collect();
                let active =
                    scan(&path, samples, original, 40, &clip, 0, CROSSINGS, &mut rows).unwrap();
                let mut reference = vec![Vec::new(); samples * 40];
                let s = samples as f64;
                let mut a = *path.points.last().unwrap();
                for &b in &path.points {
                    let (u, v, sign) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
                    let sample = |p: Point| {
                        let y = first_sample(p[1] * s).min(samples * 40);
                        if original == samples {
                            y.clamp(clip.start, clip.end)
                        } else {
                            y
                        }
                    };
                    let start = sample(u);
                    let end = sample(v);
                    if start < end {
                        let dx = (v[0] - u[0]) / (v[1] - u[1]);
                        // El origen no depende del recorte.
                        let first = first_sample(u[1] * s);
                        let x = u[0] + ((first as f64 + 0.5) / s - u[1]) * dx;
                        for (i, row) in reference[start..end].iter_mut().enumerate() {
                            row.push((x + (start + i - first) as f64 * (dx / s), sign));
                        }
                    }
                    a = b;
                }
                let first = reference
                    .iter()
                    .position(|v| !v.is_empty())
                    .unwrap_or_default();
                let end = reference
                    .iter()
                    .rposition(|v| !v.is_empty())
                    .map_or(0, |i| i + 1);
                assert_eq!(active, first..end);
                for (line, expected) in rows.iter().zip(reference) {
                    let actual = if line.len <= 2 {
                        &line.first[..line.len]
                    } else {
                        &line.extra[..]
                    };
                    assert_eq!(actual, expected);
                }
            }
        }
    }

    #[test]
    fn a_batch_keeps_as_many_rows_as_its_tallest_path() {
        let mut c = Canvas::new(90, 400, 4, 8 << 20).unwrap();
        let mut serial = Canvas::new(90, 400, 4, 8 << 20).unwrap();
        let mut hole = Path::default();
        hole.rect(Matrix::default(), [7.3, 12.6, 71.4, 361.9])
            .unwrap();
        for canvas in [&mut c, &mut serial] {
            canvas.clip(&hole, false).unwrap();
        }
        let mut group = c.projection().unwrap().chunk(8 << 20);
        // Alturas y posiciones desordenadas, algunas fuera del recorte.
        for (k, height) in [9., 30., 4., 57., 12., 0., 41.].into_iter().enumerate() {
            for step in 0..12 {
                let top = (step * 37 + k * 211) as f64 % 431. - 17.25;
                let left = (step * 13 + k * 5) as f64 % 80.;
                let mut path = Path::default();
                path.begin([left, top]).unwrap();
                path.line([left + 19.5, top + height * 0.4]).unwrap();
                path.line([left - 6.1, top + height * 0.7]).unwrap();
                path.line([left + 11., top + height]).unwrap();
                path.close().unwrap();
                let ink = [(step * 20) as f32, (k * 30) as f32, 77.5];
                let odd = step % 2 == 0;
                group.push(&path, ink, odd, None).unwrap();
                serial.fill_ink(&path, ink, odd).unwrap();
            }
        }
        assert!(group.rows.len() <= 58 * 4, "{}", group.rows.len());
        // Las mismas filas sirven para otro lote.
        let kept = group.reclaim();
        let mut other = c.projection().unwrap().chunk_in(8 << 20, kept);
        let mut last = Path::default();
        last.begin([10., 300.]).unwrap();
        last.line([60., 310.5]).unwrap();
        last.line([12.5, 321.]).unwrap();
        other.push(&last, [9., 8., 7.], false, None).unwrap();
        serial.fill_ink(&last, [9., 8., 7.], false).unwrap();
        c.emit(vec![group, other]).unwrap();
        assert!(c.finish() == serial.finish());
    }

    #[test]
    fn empty_stripes_relay_limits_beyond_the_channel_capacity() {
        let draw = |workers, parallel| {
            let mut c = Canvas::new(73, 121, 4, 8 << 20).unwrap();
            c.set_threads(workers);
            let mut bg = Path::default();
            bg.rect(Matrix::default(), [-1., -1., 76., 125.]).unwrap();
            c.fill(&bg, [13, 42, 65], false).unwrap();
            let mut group = c.projection().unwrap().chunk(8 << 20);
            for k in 0..553 {
                let mut clip = Path::default();
                let top = (k as f64) * 0.239;
                clip.begin([2.25, top]).unwrap();
                clip.line([70., top + 0.9]).unwrap();
                clip.line([56.5, 125.]).unwrap();
                clip.line([12., 125.]).unwrap();
                let ink = [(k % 253) as f32, 35.5, 147.2];
                if parallel {
                    group.push(&bg, ink, false, Some((&clip, false))).unwrap();
                } else {
                    c.clip(&clip, false).unwrap();
                    c.fill_ink(&bg, ink, false).unwrap();
                }
            }
            if parallel {
                c.emit(vec![group]).unwrap();
            }
            assert!(c.clip_is_empty());
            c.finish()
        };
        let reference = draw(1, false);
        for n in [1, 2, 7, 18] {
            assert!(draw(n, true) == reference);
        }
    }

    #[test]
    fn clipped_stripes_preserve_rounded_boundaries_and_continuation() {
        for (workers, samples) in [(1, 4), (2, 4), (7, 4), (12, 4), (18, 4), (7, 3), (7, 8)] {
            let draw = |parallel: bool| {
                let mut c = Canvas::new(193, 217, samples, 8 << 20).unwrap();
                c.set_threads(workers);
                let mut bg = Path::default();
                bg.rect(Matrix::default(), [-1., -1., 200., 220.]).unwrap();
                c.fill(&bg, [12, 232, 174], false).unwrap();
                let view = c.projection().unwrap();
                let mut g = view.chunk(8 << 20);
                for i in 0..172 {
                    let k = i as f64 * 0.52;
                    let mut p = Path::default();
                    let mut points = [
                        [91.4, k - 12.],
                        [183.8, 94.],
                        [156., 215. - k * 0.41],
                        [25.4, 212. - k * 0.33],
                        [3. + k, 117.7],
                    ];
                    points.rotate_left(i % 5);
                    if i % 2 == 1 {
                        points.reverse();
                    }
                    p.begin(points[0]).unwrap();
                    for &v in &points[1..] {
                        p.line(v).unwrap()
                    }
                    if i % 3 == 0 {
                        p.close().unwrap();
                    }
                    let ink = [i as f32, 13.2, 187.4];
                    if parallel {
                        g.push(&bg, ink, false, Some((&p, i % 2 == 0))).unwrap();
                    } else {
                        c.clip(&p, i % 2 == 0).unwrap();
                        c.fill_ink(&bg, ink, false).unwrap();
                    }
                }
                if parallel {
                    c.emit(vec![g]).unwrap();
                }
                let mut cover = Path::default();
                cover
                    .rect(Matrix::default(), [42.2, 51.3, 112., 92.4])
                    .unwrap();
                c.fill(&cover, [55, 78, 91], false).unwrap();
                c.finish()
            };
            assert!(draw(true) == draw(false), "trabajadores {workers}");
        }
    }
}
