// Modified for Centollo PDF. See vendor/README.md for the changes to Hayro 0.10.0.
//! Analytic winding coverage for large compound polygons. Store a difference
//! per pixel instead of one strip per edge crossing. Bound memory by the tile.

use hayro_interpret::parallel;
use kurbo::{Affine, BezPath, PathEl, Point};
use vello_cpu::Mask;

pub(super) fn polygon_mask(path: &BezPath, transform: Affine, w: u16, h: u16) -> Option<Mask> {
    let width = usize::from(w);
    let len = width * usize::from(h);
    if len == 0 || len > 4 * 1024 * 1024 {
        return None;
    }
    let mut rows = vec![0.0; len];
    // Only scan the path more than once for tall edges. For short segments
    // the extra path traversals would dominate the actual pixel work.
    let threads = parallel::threads();
    let elements = path.elements();
    let height = usize::from(h);
    let tall = threads > 1
        && height >= 128
        && elements.len() >= 32768
        && elements
            .windows(2)
            .take(512)
            .filter(|pair| {
                if let [PathEl::LineTo(a) | PathEl::MoveTo(a), PathEl::LineTo(b)] = pair {
                    ((transform * *a).y - (transform * *b).y).abs() > 64.
                } else {
                    false
                }
            })
            .count()
            >= 32;
    if elements
        .iter()
        .any(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..)))
    {
        return None;
    }
    let band = if tall {
        height.div_ceil(threads).max(64)
    } else {
        height
    };
    parallel::for_chunks(&mut rows, width * band, |index, strip| {
        let origin = index * band;
        let mut first = Point::ZERO;
        let mut last = first;
        for &el in elements {
            let end = match el {
                PathEl::MoveTo(p) => {
                    edge(strip, width, origin, last, first);
                    first = transform * p;
                    last = first;
                    continue;
                }
                PathEl::LineTo(p) => transform * p,
                PathEl::ClosePath => first,
                _ => unreachable!(),
            };
            edge(strip, width, origin, last, end);
            last = end;
        }
        edge(strip, width, origin, last, first);
    });

    let mut alpha = Vec::with_capacity(len);
    for row in rows.chunks_exact(width) {
        let mut winding = 0.0_f64;
        for delta in row {
            winding += delta;
            alpha.push((winding.abs().min(1.0) * 255.0).round() as u8);
        }
    }
    Some(Mask::from_parts(alpha, w, h))
}

fn edge(rows: &mut [f64], width: usize, origin: usize, a: Point, b: Point) {
    if a.y == b.y {
        return;
    }
    let (a, b, sign) = if a.y < b.y { (a, b, 1.0) } else { (b, a, -1.0) };
    let start = (a.y as usize).max(origin);
    let stop = (b.y.ceil() as usize).min(origin + rows.len() / width);
    if stop <= start {
        return;
    }
    let slope = (b.x - a.x) / (b.y - a.y);
    let mut y0 = a.y.max(origin as f64);
    let mut x0 = a.x + slope * (y0 - a.y);
    for y in start..stop {
        let y1 = b.y.min((y + 1) as f64);
        let x1 = x0 + slope * (y1 - y0);
        let row = &mut rows[(y - origin) * width..(y - origin + 1) * width];
        strip(row, x0.min(x1), x0.max(x1), (y1 - y0) * sign);
        y0 = y1;
        x0 = x1;
    }
}

// Integral of the area to the right of a straight edge in one scanline.
// Clip columns, not endpoints: an edge left of the tile still winds it.
#[inline]
fn strip(row: &mut [f64], left: f64, right: f64, weight: f64) {
    if right <= 0.0 {
        row[0] += weight;
        return;
    }
    if left >= row.len() as f64 {
        return;
    }
    let start = left as usize;
    let end = (right.ceil() as usize).min(row.len());
    if right <= (start + 1) as f64 && left >= 0.0 && end > start {
        let mid = 0.5 * (left + right) - start as f64;
        row[start] += weight * (1.0 - mid);
        if end < row.len() {
            row[end] += weight * mid;
        }
        return;
    }
    let mut prev = 0.0;
    for (offset, delta) in row[start..end].iter_mut().enumerate() {
        let x = (start + offset) as f64;
        let l = x.max(left);
        let r = (x + 1.0).min(right);
        let area = ((l + r) * 0.5 - left) * (r - l) / (right - left) + (x + 1.0 - r);
        *delta += weight * (area - prev);
        prev = area;
    }
    if end < row.len() {
        row[end] += weight * (1.0 - prev);
    }
}
