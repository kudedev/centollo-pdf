//! Una cadena ascendente y otra descendente dan exactamente dos cortes
//! por subfila. Para un recorte simple no hace falta ordenar eventos.
use super::*;

impl Canvas {
    pub(super) fn clip_band(&mut self, path: &Path, color: Ink) -> Result<bool> {
        if !self.clip.2 || path.starts.len() != 1 || path.points.len() < 3 || !path.boxes.is_empty()
        {
            return Ok(false);
        }
        let band = self.clip.1.clone();
        if band.is_empty() {
            return Ok(true);
        }
        if self.edges.len() < band.end {
            self.edges.resize(band.end, [0.; 2]);
        }
        let mut last = *path.points.last().unwrap();
        let mut turns = 0;
        let mut previous = None;
        let mut first = band.end;
        let mut end = band.start;
        let s = self.samples as f64;
        let sample = |y: f64| first_sample(y * s).clamp(band.start, band.end);
        let mut prior = sample(last[1]);
        for &p in &path.points {
            let up = p[1] > last[1];
            let (a, b) = if up { (last, p) } else { (p, last) };
            last = p;
            if a[1] == b[1] {
                continue;
            }
            if previous.is_some_and(|v| v != up) {
                turns += 1;
                if turns > 2 {
                    return Ok(false);
                }
            }
            previous = Some(up);
            let current = sample(p[1]);
            let (l, r) = if up {
                (prior, current)
            } else {
                (current, prior)
            };
            prior = current;
            if l >= r {
                continue;
            }
            first = first.min(l);
            end = end.max(r);
            let origin = if l == band.start {
                first_sample(a[1] * s)
            } else {
                l
            };
            let side = stripes::Side::new([a, b], [origin, r], s);
            for (edge, row) in self.edges[l..r].iter_mut().zip(l..) {
                edge[up as usize] = side.at(row);
            }
        }
        self.integrate()?;
        self.edges[band.start..first].fill([0.; 2]);
        self.edges[end..band.end].fill([0.; 2]);
        let rows = Arc::make_mut(&mut self.clip.0).whole_mut();
        let mut next = band.start..band.start;
        let width = self.width;
        for (i, (row, &[u, v])) in rows[band.clone()]
            .iter_mut()
            .zip(&self.edges[band.clone()])
            .enumerate()
        {
            let i = i + band.start;
            let Row::One(span) = row else { unreachable!() };
            let [a, b] = *span;
            if a < b {
                let (lo, hi) = if u <= v { (u, v) } else { (v, u) };
                if lo <= a && hi >= b {
                    next.end = i + 1;
                    continue;
                }
                let l = a.max(lo);
                let r = b.min(hi);
                *span = [l, r];
                if l < r {
                    next.end = i + 1;
                }
                let base = i / self.samples * width;
                let dst = &mut self.integrated[base..base + width];
                let bg = &self.pixels[i * width..(i + 1) * width];
                if l < r {
                    if l > a {
                        expose(dst, bg, a, l, color, self.samples)
                    }
                    if r < b {
                        expose(dst, bg, r, b, color, self.samples)
                    }
                    continue;
                }
                expose(dst, bg, a, b, color, self.samples);
            }
            if next.start == i {
                next.start += 1
            }
        }
        next.end = next.end.max(next.start);
        self.clip.1 = next;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chains_match_general_intersections() {
        let run = |simple, reverse| {
            let mut c = Canvas::new(54, 47, 4, 1 << 20).unwrap();
            c.clip.2 = simple;
            let mut cover = Path::default();
            cover.rect(Matrix::default(), [0., 0., 54., 47.]).unwrap();
            for n in 0..68 {
                c.fill(&cover, [n, 254 - n, 14], false).unwrap();
                let u = n as f64 * 0.4;
                let mut p = Path::default();
                let mut points = [
                    [29., u - 4.],
                    [49. - u, 25.],
                    [48. - u, 29.],
                    [23., 50. - u],
                    [u - 7., 22.],
                ];
                if reverse {
                    points.reverse()
                }
                p.begin(points[0]).unwrap();
                for &v in &points[1..] {
                    p.line(v).unwrap()
                }
                c.clip(&p, n % 2 == 0).unwrap();
            }
            c.finish()
        };
        for reverse in [true, false] {
            assert_eq!(run(true, reverse), run(false, reverse))
        }
    }
}
