//! Decodificación secuencial de escaneos cuyo lienzo RGBA completo
//! excedería el presupuesto. Se valida el flujo hasta su última fila.
use super::*;

pub(super) fn draw(
    doc: &Document,
    target: &mut Canvas,
    d: &Dict,
    raw: &Input,
    (inverse, size, aligned): (Matrix, [usize; 2], Option<&(Frame, Matrix)>),
    cancelled: &super::super::Cancel,
    stats: &mut Stats,
) -> Result<bool> {
    if doc.access().is_some()
        || ["Mask", "SMask", "Decode", "ImageMask", "F"]
            .iter()
            .any(|k| d.opt(k).is_some())
        || d.opt("BitsPerComponent").and_then(|v| v.uint().ok()) != Some(8)
    {
        return Ok(false);
    }
    let channels = match d.opt("ColorSpace").and_then(|v| v.name().ok()) {
        Some(b"DeviceGray") => 1,
        Some(b"DeviceRGB") => 3,
        _ => return Ok(false),
    };
    let w = doc.resolve(d.req("Width")?)?.uint()?;
    let h = doc.resolve(d.req("Height")?)?.uint()?;
    if w.max(h) > 262144 || size.contains(&0) {
        return Ok(false);
    }
    let pred = filters::Predictor::image(d)?;
    // Las mismas celdas que al leer la imagen entera.
    let grid = aligned
        .filter(|_| !resumable(d, pred, [w, h]))
        .and_then(|(frame, cells)| Some((frame.whole(w, h)?, cells.inverse()?)));
    let (inverse, [tw, th]) = match &grid {
        Some((cuts, cells)) => (*cells, [0, 1].map(|k| cuts[k].len() - 1)),
        None => (inverse, size),
    };
    let (cw, ch) = target.dimensions();
    let corners = [
        [0., 0.],
        [cw as f64, 0.],
        [0., ch as f64],
        [cw as f64, ch as f64],
    ]
    .map(|p| inverse.map(p));
    let span = |n: usize, vertical: bool| {
        let axis = corners
            .map(|[u, v]| ((if vertical { 1. - v } else { u } * n as f64) as usize).min(n - 1));
        axis.into_iter().min().unwrap().saturating_sub(1)
            ..(axis.into_iter().max().unwrap() + 2).min(n)
    };
    let xs = span(tw, false);
    let ys = span(th, true);
    let stride = w * channels;
    let len = stride.checked_mul(h).ok_or(Error::TooLarge)?;
    let pixels = xs.len().checked_mul(ys.len()).ok_or(Error::TooLarge)?;
    if d.opt("Filter").is_some() && pred.is_none() && !filters::flate_only(d) {
        return Ok(false);
    }
    let input = pred.map_or(Ok(len), |p| p.input_len(len))?;
    let extra = pred.map_or(0, |p| p.scratch());
    let scratch = stride + xs.len() * std::mem::size_of::<[u64; 3]>() + extra;
    if pixels > doc.options().surface_bytes.saturating_sub(scratch) / 4 {
        return Ok(false);
    }
    stats.bytes_decoded = stats
        .bytes_decoded
        .checked_add(input as u64)
        .filter(|&n| n <= doc.options().decoded_bytes)
        .ok_or(Error::Limit("imagen decodificada"))?;
    let cut = |axis: usize, i: usize, n: usize, cells: usize| match &grid {
        Some((cuts, _)) => cuts[axis][i],
        None => (i as u64 * n as u64 / cells as u64) as usize,
    };
    let col = |x: usize| cut(0, x, w, tw);
    let line = |y: usize| cut(1, y, h, th);
    let mut data = Vec::with_capacity(pixels);
    let mut totals = vec![[0u64; 3]; xs.len()];
    let mut row = Vec::with_capacity(stride);
    let mut y = ys.start;
    let mut count = 0;
    let result = visit_image(doc, d, raw, input, pred, &mut |mut src| {
        while !src.is_empty() {
            if count >= h {
                return Err(Syntax::Invalid("exceso de filas"));
            }
            if cancelled() {
                return Err(Syntax::Limit("cancelación"));
            }
            let n = (stride - row.len()).min(src.len());
            row.extend_from_slice(&src[..n]);
            src = &src[n..];
            if row.len() != stride {
                continue;
            }
            if y < ys.end && count >= line(y) {
                for (x, sum) in xs.clone().zip(&mut totals) {
                    for p in row[col(x) * channels..col(x + 1) * channels].chunks_exact(channels) {
                        for (a, &b) in sum.iter_mut().zip(p) {
                            *a += u64::from(b)
                        }
                    }
                }
                if count + 1 == line(y + 1) {
                    for (x, sum) in xs.clone().zip(&mut totals) {
                        let n = (col(x + 1) - col(x)) as u64 * (line(y + 1) - line(y)) as u64;
                        let [r, g, b] = sum.map(|v| ((v + n / 2) / n) as u8);
                        data.push(if channels == 1 {
                            [r, r, r, 255]
                        } else {
                            [r, g, b, 255]
                        });
                        *sum = [0; 3];
                    }
                    y += 1;
                }
            }
            row.clear();
            count += 1;
        }
        Ok(())
    });
    if cancelled() {
        return Err(Error::Cancelled);
    }
    result?;
    if count != h || !row.is_empty() || data.len() != pixels {
        return Err(Error::Pdf("imagen incompleta"));
    }
    let (w, h) = target.dimensions();
    target.shade_nearest(
        [0, 0, w, h],
        inverse,
        (&data, xs.len()),
        |u| Some(column(u, tw).filter(|x| xs.contains(x))? - xs.start),
        |v| Some(super::row(v, th).filter(|y| ys.contains(y))? - ys.start),
    );
    Ok(true)
}
