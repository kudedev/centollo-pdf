//! Rellenos que exceden el presupuesto de ordenación de cruces. Cada arista
//! suma su signo en la primera muestra a su derecha. La suma acumulada da
//! el número de vueltas, incluso con agujeros, cruces y contornos repetidos.
use super::{density::COLUMNS, *};

// Acotar tanto las visitas a aristas como el recorrido de la rejilla.
// En esta vía un cruce es una suma de enteros, sin reserva ni ordenación.
const MAX_STEPS: u64 = 4_000_000_000;
const SCRATCH: usize = 64 << 20;

struct Edge {
    side: stripes::Side,
    turn: i32,
}

// Al ampliar la vista, reducir la subdivisión horizontal antes de rechazar
// el dibujo. Reservar parte del trabajo para visitar las aristas.
fn resolution(pixels: usize) -> usize {
    let mut scale = COLUMNS;
    while scale > 32 && pixels as u64 * scale as u64 > 1 << 31 {
        scale /= 2;
    }
    scale
}

/// Recorre una fila de la rejilla, que empieza en la columna `left` de la
/// superficie, y entrega cada píxel cubierto con su fracción de tinta.
fn paint(
    changes: &[i32],
    left: usize,
    scale: usize,
    clip: &Row,
    odd: bool,
    mut put: impl FnMut(usize, f32),
) {
    let mask = if odd { 1 } else { -1 };
    let mut spans = clip
        .spans()
        .iter()
        .map(|s| s.map(|x| density::sample(x, scale)));
    let mut visible = spans.next().unwrap_or_default();
    let mut winding = 0;
    for (x, steps) in (left..).zip(changes.chunks_exact(scale)) {
        let start = x * scale;
        let mut covered = 0;
        if visible[0] <= start && visible[1] >= start + scale {
            for step in steps {
                winding += step;
                covered += usize::from(winding & mask != 0);
            }
        } else {
            for (i, step) in steps.iter().enumerate() {
                winding += step;
                while start + i >= visible[1] {
                    let Some(next) = spans.next() else {
                        if covered != 0 {
                            put(x, covered as f32 / scale as f32);
                        }
                        return;
                    };
                    visible = next;
                }
                covered += usize::from(start + i >= visible[0] && winding & mask != 0);
            }
        }
        if covered != 0 {
            put(x, covered as f32 / scale as f32);
        }
    }
}

impl Canvas {
    pub(super) fn fill_winding(
        &mut self,
        path: &Path,
        ink: Ink,
        odd: bool,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<()> {
        let clip = self.clip.1.clone();
        let w = self.width;
        // La precisión no depende del tamaño del trazado, el trabajo sí.
        let scale = resolution(w * clip.len());
        let [left, top, right, bottom] = self.touched(path);
        let clip = clip.start.max(top * self.samples)..clip.end.min(bottom * self.samples);
        if clip.is_empty() || left >= right {
            return Ok(());
        }
        let columns = (right - left) * scale;
        let mut work = columns as u64 * clip.len() as u64;
        let depth = size_of::<Color>() + usize::from(self.alpha.is_some());
        let available = self
            .limit
            .saturating_sub(w * self.height * self.samples * depth);
        let sides =
            path.points.len() + path.boxes.len() * if path.box_axis.is_some() { 4 } else { 2 };
        let storage = sides * size_of::<Edge>();
        let scratch = available.saturating_sub(storage).min(SCRATCH);
        let lines = scratch / size_of::<i32>() / columns;
        if lines == 0 || work > MAX_STEPS {
            return Err(Limit);
        }
        // El trabajo admitido no depende del número de hilos disponibles.
        let height = lines.min(8);
        let passes = clip.len().div_ceil(height) as u64;
        let mut edges = Vec::new();
        edges.try_reserve_exact(sides).map_err(|_| Limit)?;
        let s = self.samples as f64;
        let mut contour = |points: &[Point], copies: i32| -> Result<()> {
            if odd && copies % 2 == 0 {
                return Ok(());
            }
            let mut last = points[points.len() - 1];
            for &p in points {
                let (a, b, turn) = if last[1] < p[1] {
                    (last, p, copies)
                } else {
                    (p, last, -copies)
                };
                last = p;
                let first = first_sample(a[1] * s);
                let start = first.max(clip.start);
                let end = first_sample(b[1] * s).min(clip.end);
                if start >= end {
                    continue;
                }
                work += passes + (end - start) as u64;
                if work > MAX_STEPS {
                    return Err(Limit);
                }
                edges.push(Edge {
                    side: stripes::Side::new([a, b], [first, end], s),
                    turn,
                });
            }
            Ok(())
        };
        for (points, sign) in batch::corners(path) {
            contour(&points, sign)?;
        }
        for (points, copies) in batch::grouped_contours(path) {
            contour(points, copies)?;
        }
        let jobs = self.threads.min(lines / height).min(passes as usize);
        let jobs = jobs.min(1 + (work >> 18) as usize);
        // El límite de puntos de Path acota también la suma absoluta de
        // las vueltas de una muestra. Todos los contadores caben en i32.
        self.flush();
        self.materialize();
        let simple = self.simple();
        let (color, composite, samples) = (rounded(ink), &self.composite, self.samples);
        let area = clip.start * w..clip.end * w;
        let mut covers = self
            .alpha
            .as_mut()
            .map(|alpha| alpha[area.clone()].chunks_mut(height * w));
        let clips = &self.clip.0;
        let bands = self.pixels[area].chunks_mut(height * w);
        let bands = bands
            .map(|band| (band, covers.as_mut().and_then(Iterator::next)))
            .enumerate();
        share_cancellable(jobs, bands, stop, |next| {
            let mut grid = vec![0i32; columns * height];
            while let Some((i, (pixels, mut covers))) = next() {
                let first = clip.start + i * height;
                let end = first + pixels.len() / w;
                grid.fill(0);
                for Edge { side, turn } in &edges {
                    let start = first.max(side.first as usize);
                    for y in start..end.min(side.end as usize) {
                        let col = density::sample(side.at(y), scale);
                        // Los cruces a la izquierda cuentan desde la primera
                        // columna. Los de la derecha ya no afectan a la imagen.
                        let col = col.saturating_sub(left * scale);
                        if col < columns {
                            grid[(y - first) * columns + col] += turn;
                        }
                    }
                }
                let rows = pixels.chunks_exact_mut(w).zip(grid.chunks_exact(columns));
                for (j, ((row, changes), clip)) in rows.zip(clips.range(first..end)).enumerate() {
                    if simple {
                        paint(changes, left, scale, clip, odd, |x, weight| {
                            density::mix(&mut row[x], ink, weight)
                        });
                        continue;
                    }
                    let place = (first + j) / samples * w;
                    paint(changes, left, scale, clip, odd, |x, weight| {
                        let cover = covers.as_deref_mut().map(|cover| &mut cover[j * w + x]);
                        composite.write(&mut row[x], cover, place + x, color, weight);
                    });
                }
            }
        })
    }
}
