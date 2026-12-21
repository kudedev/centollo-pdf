//! Intersecciones sucesivas de contornos monótonos en Y.
//! Cada banda conserva el orden de las capas y todas las subfilas del píxel.
use super::*;

pub(crate) struct Chains {
    points: Vec<Point>,
    turn: usize,
    pub(super) ink: Ink,
}
impl Chains {
    pub(super) fn bytes(&self) -> usize {
        self.points.capacity() * size_of::<Point>()
    }
    pub(super) fn new(mut path: Path, ink: Ink) -> Option<Self> {
        if path.starts.len() != 1 || path.points.len() < 3 || !path.boxes.is_empty() {
            return None;
        }
        let p = &mut path.points;
        let lo = p
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a[1].total_cmp(&b[1]))?
            .0;
        p.rotate_left(lo);
        let turn = p
            .windows(2)
            .position(|w| w[1][1] < w[0][1])
            .unwrap_or(p.len() - 1);
        if p[turn..].windows(2).any(|w| w[1][1] > w[0][1]) {
            return None;
        }
        // Dos cadenas de abajo arriba. Dejar los dos extremos en ambas.
        let min = p[0];
        let max = p[turn];
        p[turn + 1..].reverse();
        p.insert(turn + 1, min);
        p.push(max);
        Some(Self {
            points: path.points,
            turn: turn + 1,
            ink,
        })
    }
    fn edges(&self, out: &mut [Span], y: usize, first: usize, s: usize) {
        let scale = s as f64;
        for (dir, pts) in [&self.points[..self.turn], &self.points[self.turn..]]
            .into_iter()
            .enumerate()
        {
            let i = pts
                .partition_point(|p| p[1] * scale <= y as f64 + 0.5)
                .saturating_sub(1);
            let mut l = first_sample(pts[i][1] * scale).max(first);
            for w in pts[i..].windows(2) {
                if l >= y + out.len() {
                    break;
                }
                let r = first_sample(w[1][1] * scale).min(y + out.len());
                if l < r && r > y {
                    let [a, b] = w[0];
                    let slope = (w[1][0] - a) / (w[1][1] - b);
                    let mut x = a + ((l as f64 + 0.5) / scale - b) * slope;
                    let delta = slope / scale;
                    // Repetir las mismas sumas que el barrido continuo.
                    if delta != 0. {
                        for _ in l..y {
                            x += delta;
                        }
                    }
                    for row in &mut out[l.saturating_sub(y)..r - y] {
                        row[dir] = x;
                        x += delta;
                    }
                }
                l = r.max(first);
            }
        }
    }
}

impl Canvas {
    pub(super) fn intersect_layers(&mut self, layers: &[&Chains]) -> Result<()> {
        if layers.is_empty() {
            return Ok(());
        }
        if !self.simple() || !self.clip.2 {
            return Err(Geometry);
        }
        let mut ink = self.pending.ok_or(Geometry)?;
        self.integrate()?;
        let (w, s) = (self.width, self.samples);
        let band = self.clip.1.clone();
        let pixels = &self.pixels;
        let rows = &mut Arc::make_mut(&mut self.clip.0)[..];
        // El límite superior cambia cuando desaparece una fila. Resolver
        // primero el borde superior y comunicar sus inicios al resto.
        let mut starts = vec![usize::MAX; layers.len()];
        let draw = |y: usize,
                    clip: &mut [Row],
                    sums: &mut [Ink],
                    starts: &[usize],
                    mut record: Option<&mut [usize]>| {
            let origin = y * s;
            let mut spans: Vec<_> = clip
                .iter()
                .map(|r| match r {
                    Row::One(span) => *span,
                    _ => unreachable!(),
                })
                .collect();
            let mut edge = vec![[0.; 2]; clip.len()];
            let mut low = band.start.max(origin);
            let mut high = band.end.min(origin + clip.len());
            let mut color = ink;
            for (j, p) in layers.iter().enumerate() {
                if low >= high {
                    break;
                }
                let first = if starts[j] != usize::MAX {
                    starts[j]
                } else if let Some(ref mut r) = record {
                    r[j] = low;
                    low
                } else {
                    unreachable!()
                };
                let active = &mut edge[..high - low];
                // Ambas cadenas monótonas escriben en todas las subfilas
                // entre sus extremos. Solo hay que limpiar la parte exterior.
                let lo = first_sample(p.points[0][1] * s as f64).clamp(low, high);
                let hi = first_sample(p.points[p.turn - 1][1] * s as f64).clamp(low, high);
                active[..lo - low].fill([0.; 2]);
                active[hi - low..].fill([0.; 2]);
                p.edges(active, low, first, s);
                let mut next = low;
                let top = low;
                for (i, (span, &[u, v])) in spans[low - origin..high - origin]
                    .iter_mut()
                    .zip(active.iter())
                    .enumerate()
                {
                    let [a, b] = *span;
                    if a >= b {
                        continue;
                    }
                    let (lo, hi) = if u <= v { (u, v) } else { (v, u) };
                    if lo <= a && hi >= b {
                        next = top + i + 1;
                        continue;
                    }
                    let l = a.max(lo);
                    let r = b.min(hi);
                    *span = [l, r];
                    let j = top + i;
                    let start = (j - origin) / s * w;
                    let acc = &mut sums[start..start + w];
                    let bg = &pixels[j * w..(j + 1) * w];
                    if l < r {
                        next = j + 1;
                        if l > a {
                            expose(acc, bg, a, l, color, s)
                        }
                        if r < b {
                            expose(acc, bg, r, b, color, s)
                        }
                    } else {
                        expose(acc, bg, a, b, color, s);
                    }
                }
                high = next;
                while low < high && spans[low - origin][0] >= spans[low - origin][1] {
                    low += 1;
                }
                color = p.ink;
            }
            for (row, span) in clip.iter_mut().zip(spans) {
                *row = Row::One(span);
            }
        };
        let mut y = band.start / s;
        let end = band.end.div_ceil(s);
        while y < end {
            let b = (y + 6).min(end);
            let from = y;
            // Si esta franja se agota, la próxima completa los inicios
            // que siguen sin conocerse. Los anteriores se conservan.
            let mut recorded = vec![usize::MAX; layers.len()];
            draw(
                y,
                &mut rows[y * s..b * s],
                &mut self.integrated[y * w..b * w],
                &starts,
                Some(&mut recorded),
            );
            for (k, v) in recorded.into_iter().enumerate() {
                if v != usize::MAX {
                    starts[k] = v;
                }
            }
            y = b;
            if rows[from * s..b * s]
                .iter()
                .any(|r| matches!(r,Row::One([a,b]) if a<b))
            {
                break;
            }
        }
        if y < end {
            let step = (end - y).div_ceil(self.threads.saturating_sub(1).clamp(1, 12));
            std::thread::scope(|scope| {
                let mut stripes = rows[y * s..end * s]
                    .chunks_mut(step * s)
                    .zip(self.integrated[y * w..end * w].chunks_mut(step * w));
                let (r, t) = stripes.next().unwrap();
                let draw = &draw;
                let starts = &starts;
                let mut jobs = Vec::new();
                for (j, (r, t)) in stripes.enumerate() {
                    jobs.push(scope.spawn(move || draw(y + (j + 1) * step, r, t, starts, None)));
                }
                draw(y, r, t, starts, None);
                for job in jobs {
                    if let Err(e) = job.join() {
                        std::panic::resume_unwind(e);
                    }
                }
            });
        }
        ink = layers.last().unwrap().ink;
        self.pending = Some(ink);
        let live = |r: &Row| matches!(r,Row::One([a,b]) if a<b);
        let a = rows[band.clone()]
            .iter()
            .position(live)
            .unwrap_or(band.len());
        let b = rows[band.clone()]
            .iter()
            .rposition(live)
            .map_or(a, |i| i + 1);
        self.clip.1 = band.start + a..band.start + b;
        Ok(())
    }
}
