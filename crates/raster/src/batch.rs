//! Preparación de geometría independiente sobre un recorte inmutable.
use super::*;

pub(super) fn scan(
    path: &Path,
    samples: usize,
    original: usize,
    height: usize,
    band: &std::ops::Range<usize>,
    rows: &mut [Crossings],
) -> Result<std::ops::Range<usize>> {
    if !path.boxes.is_empty() {
        return Err(Limit);
    }
    let s = samples as f64;
    let ceiling = samples * height;
    let (lo, hi) = if samples == original {
        (band.start, band.end)
    } else {
        (0, ceiling)
    };
    let sample = |p: Point| first_sample(p[1] * s).clamp(lo, hi);
    let mut active = std::ops::Range {
        start: ceiling,
        end: 0,
    };
    let mut total = 0usize;
    // Un mismo contorno puede aparecer miles de veces en la misma
    // operación. Acumular sus vueltas sin materializar los mismos cruces.
    let mut contours = path.contours().peekable();
    while let Some(points) = contours.next() {
        if points.len() < 3 {
            continue;
        }
        let mut copies = 1;
        while contours.next_if(|next| *next == points).is_some() {
            copies += 1
        }
        let mut last = points[points.len() - 1];
        // Dos aristas consecutivas comparten una muestra extrema. Cuantizar
        // cada vértice una sola vez y omitir aristas sin ninguna subfila.
        let mut previous = sample(last);
        let mut edge = |p: Point, current: usize| -> Result<()> {
            let (a, b, sign, start, end) = if current > previous {
                (last, p, 1, previous, current)
            } else if current < previous {
                (p, last, -1, current, previous)
            } else {
                last = p;
                return Ok(());
            };
            last = p;
            previous = current;
            active.start = active.start.min(start);
            active.end = active.end.max(end);
            total += end - start;
            if total > 4_000_000 {
                return Err(Limit);
            }
            let dx = (b[0] - a[0]) / (b[1] - a[1]);
            let mut x = a[0] + ((start as f64 + 0.5) / s - a[1]) * dx;
            for line in &mut rows[start..end] {
                line.push(x, sign * copies);
                x += dx / s;
            }
            Ok(())
        };
        // Desacoplar la cuantización de la escritura dispersa en las
        // subfilas. El recorrido conserva el orden incluso al cerrar.
        let (blocks, tail) = points.as_chunks::<64>();
        for block in blocks {
            let indices = block.map(sample);
            for (&p, i) in block.iter().zip(indices) {
                edge(p, i)?;
            }
        }
        for &p in tail {
            edge(p, sample(p))?;
        }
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
}
pub struct GeometryBatch {
    view: Projection,
    rows: Vec<Crossings>,
    marks: Vec<(Span, u32, Color)>,
    clips: Vec<stripes::Chains>,
    budget: usize,
}
impl Path {
    /// La ruta en paralelo solo especula con contornos de tamaño acotado.
    pub fn short_contour(&self) -> bool {
        self.points.len() <= 4096 && self.starts.len() <= 1 && self.boxes.is_empty()
    }
    pub(super) fn covers(&self, w: usize, h: usize) -> bool {
        matches!(self.rectangle(), Some(([l,r],[t,b])) if l<=0. && r>=w as f64 && t<=0. && b>=h as f64)
    }
}
impl Projection {
    pub fn chunk(&self, budget: usize) -> GeometryBatch {
        GeometryBatch {
            view: self.clone(),
            rows: Vec::new(),
            marks: Vec::new(),
            clips: Vec::new(),
            budget,
        }
    }
}
impl GeometryBatch {
    pub fn clipped(&self) -> bool {
        !self.clips.is_empty()
    }
    pub fn push(
        &mut self,
        path: &Path,
        color: Ink,
        odd: bool,
        clip: Option<(Path, bool)>,
    ) -> Result<()> {
        let v = &self.view;
        if let Some((p, _)) = clip {
            if !self.marks.is_empty() || !path.covers(v.width, v.height) || !p.boxes.is_empty() {
                return Err(Limit);
            }
            let chain = stripes::Chains::new(p, color).ok_or(Limit)?;
            let cost = chain.bytes() + 2 * size_of::<stripes::Chains>();
            self.budget = self.budget.checked_sub(cost).ok_or(Limit)?;
            if !v.can_clip {
                return Err(Limit);
            }
            self.clips.push(chain);
            return Ok(());
        }
        if self.clipped()
            || path.starts.len() != 1
            || path.covers(v.width, v.height)
            || path.points.len() > 4096
        {
            return Err(Limit);
        }
        if self.rows.is_empty() {
            self.rows
                .resize_with(v.height * v.samples, Crossings::default);
        }
        let range = scan(
            path,
            v.samples,
            v.samples,
            v.height,
            &v.clip.1,
            &mut self.rows,
        )?;
        let mut spans = Vec::new();
        let ink = rounded(color);
        for i in range {
            let row = self.rows[i].intersect_in(&v.clip.0[i], odd, &mut spans);
            for span in row.covered() {
                self.budget = self
                    .budget
                    .checked_sub(2 * size_of::<(Span, u32, Color)>())
                    .ok_or(Limit)?;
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
            can_clip: self.pending.is_some() && self.clip.2,
        })
    }
    pub(super) fn background(&mut self, color: Ink) {
        if self.pending.is_none() && self.runs.is_none() {
            self.flush()
        }
        self.pending = Some(color);
    }
    pub fn emit(&mut self, groups: Vec<GeometryBatch>) -> Result<()> {
        if groups.is_empty() {
            return Ok(());
        }
        if groups.iter().any(|g| {
            !Arc::ptr_eq(&g.view.clip.0, &self.clip.0)
                || self.dimensions() != (g.view.width, g.view.height)
                || self.samples != g.view.samples
                || g.clipped() != groups[0].clipped()
        }) {
            return Err(Geometry);
        }
        if groups[0].clipped() {
            let layers: Vec<_> = groups.iter().flat_map(|g| &g.clips).collect();
            return self.intersect_layers(&layers);
        }
        for group in groups {
            if !self.simple() {
                return Err(Geometry);
            }
            if self.pending.is_some() || self.runs.is_none() {
                self.commit_background()
            }
            for (span, i, ink) in group.marks {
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
                let active = scan(&path, samples, original, 40, &clip, &mut rows).unwrap();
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
                        let mut x = u[0] + ((start as f64 + 0.5) / s - u[1]) * dx;
                        for row in &mut reference[start..end] {
                            row.push((x, sign));
                            x += dx / s;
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
                    group.push(&bg, ink, false, Some((clip, false))).unwrap();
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
                        g.push(&bg, ink, false, Some((p, i % 2 == 0))).unwrap();
                    } else {
                        c.clip(&p, i % 2 == 0).unwrap();
                        c.fill_ink(&bg, ink, false).unwrap();
                    }
                }
                if parallel {
                    c.emit(vec![g]).unwrap()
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
