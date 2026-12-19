// Added for Centollo PDF. See vendor/README.md.
//! Reduce large, opaque Flate scans by strips. Keep one overview and one
//! bounded working set of detail windows. Resume from the nearest strip.
use crate::Renderer;
use hayro_interpret::parallel;
use hayro_interpret::{CacheKey, RasterImage};
use kurbo::{Affine, Rect};
use scan_inflate::{Decoder, Part};
use std::sync::Arc;
use vello_cpu::{Pixmap, peniko::ImageQuality};

const SIDE: usize = 3072;
const THRESHOLD: u64 = 64 * 1024 * 1024;

pub(super) struct ScanCache {
    pub(super) failed: bool,
    index: ScanIndex,
    overview: Option<Window>,
    detail: Vec<Window>,
    detail_limit: usize,
}

const WINDOW_BYTES: usize = SIDE * SIDE * 4;

impl Default for ScanCache {
    fn default() -> Self {
        Self {
            failed: false,
            index: ScanIndex::default(),
            overview: None,
            detail: Vec::new(),
            detail_limit: 3 * WINDOW_BYTES,
        }
    }
}

impl ScanCache {
    pub(super) fn resize(&mut self, mib: usize) {
        // Always allow one full window, regardless of the host's hint.
        self.detail_limit = mib.clamp(36, 108) * 1024 * 1024;
        trim(&mut self.detail, self.detail_limit);
    }
}

fn trim(windows: &mut Vec<Window>, limit: usize) {
    // At most six windows, ordered from least to most recently used.
    while windows.len() > 6 || windows.iter().map(Window::bytes).sum::<usize>() > limit {
        windows.remove(0);
    }
}

// Keep at most 192 independent zlib states (under 10 MiB). Offsets are
// decompressed byte offsets. A checkpoint never refers to a temporary strip.
#[derive(Default)]
struct ScanIndex {
    key: Option<u128>,
    verified: bool,
    points: Vec<(usize, Decoder)>,
}

impl ScanIndex {
    fn resume(&mut self, key: u128, offset: usize) -> Option<(usize, Decoder)> {
        if self.key != Some(key) {
            self.points.clear();
            self.verified = false;
            self.key = Some(key);
        }
        if let Some((line, state)) = self.points.iter().rev().find(|(y, _)| *y <= offset)
            && let Some(decoder) = state.checkpoint()
        {
            return Some((*line, decoder));
        }
        Some((0, Decoder::new()?))
    }
}

struct Window {
    key: u128,
    region: Region,
    pixels: Arc<Pixmap>,
}

#[derive(Clone, Copy, PartialEq)]
struct Region {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    step: usize,
}

impl Region {
    fn bounds(&self) -> Rect {
        Rect::new(
            self.x as f64,
            self.y as f64,
            (self.x + self.w) as f64,
            (self.y + self.h) as f64,
        )
    }
}

impl Window {
    fn bytes(&self) -> usize {
        self.pixels.data_as_u8_slice().len()
    }

    // Derive each requested level directly from original pixels. Successive
    // reductions of rounded colours would accumulate error.
    fn level(&self, key: u128, region: Region) -> Option<Self> {
        let Region { x, y, w, h, step } = region;
        if self.key != key
            || self.region.step != 1
            || !matches!(step, 2 | 4 | 8 | 16)
            || !w.is_multiple_of(step)
            || !h.is_multiple_of(step)
            || !self.region.bounds().contains_rect(region.bounds())
        {
            return None;
        }
        let cols = w / step;
        let mut pixels = Pixmap::new(cols as u16, (h / step) as u16);
        let stride = self.region.w * 4;
        let data = self.pixels.data_as_u8_slice();
        let count = (step * step) as u32;
        let mut sums = vec![[0u32; 3]; cols];
        for (i, dest) in pixels
            .data_as_u8_slice_mut()
            .chunks_exact_mut(cols * 4)
            .enumerate()
        {
            sums.fill([0; 3]);
            for row in 0..step {
                let start = (y - self.region.y + i * step + row) * stride + (x - self.region.x) * 4;
                for (sum, block) in sums
                    .iter_mut()
                    .zip(data[start..start + w * 4].chunks_exact(step * 4))
                {
                    for p in block.chunks_exact(4) {
                        for k in 0..3 {
                            sum[k] += u32::from(p[k]);
                        }
                    }
                }
            }
            for (p, sum) in dest.chunks_exact_mut(4).zip(&sums) {
                p[..3].copy_from_slice(&sum.map(|s| ((s + count / 2) / count) as u8));
                p[3] = 255;
            }
        }
        Some(Self {
            key,
            region,
            pixels: Arc::new(pixels),
        })
    }
}

impl Renderer<'_> {
    pub(super) fn draw_scan(&mut self, r: &RasterImage<'_>, transform: Affine) -> bool {
        let (w, h) = (r.width() as usize, r.height() as usize);
        let count = w as u64 * h as u64;
        if count < THRESHOLD || w.max(h) > 262144 || count > 4_294_967_296 {
            return false;
        }
        let Some(channels) = r.plain_flate_channels() else {
            return false;
        };
        let key = r.cache_key();
        let screen = Rect::new(
            0.,
            0.,
            f64::from(self.ctx.width()),
            f64::from(self.ctx.height()),
        );
        let full = Rect::new(0., 0., w as f64, h as f64);
        let visible = transform
            .inverse()
            .transform_rect_bbox(screen)
            .inflate(2., 2.)
            .intersect(full);
        let [a, b, c, d, _, _] = transform.as_coeffs();
        let scale = a.hypot(b).max(c.hypot(d));
        let base_step = w.max(h).div_ceil(SIDE).next_power_of_two();
        let detail = scale * base_step as f64 > 1.;
        let mut step = base_step;
        while step > 1
            && scale * step as f64 > 1.
            && visible.width().max(visible.height()) <= ((SIDE - 4) * (step / 2)) as f64
        {
            step /= 2;
        }
        let mut cache = self.global.scans.borrow_mut();
        let ScanCache {
            overview,
            detail: windows,
            detail_limit,
            index,
            ..
        } = &mut *cache;
        // Anchor intermediate levels to the image grid. Using a different
        // origin for the same pixels changes the rasterizer's f32 rounding.
        let axis = |len: usize, low: f64, high: f64| {
            if detail && step > 1 {
                let grid = 128 * step;
                let start = (low as usize).saturating_sub(2 * step) / grid * grid;
                let end = ((high.ceil() as usize)
                    .saturating_add(2 * step)
                    .div_ceil(grid)
                    * grid)
                    .min(len);
                if end > start && end - start <= SIDE * step {
                    return (start, end - start);
                }
            }
            // Decoding a horizontal band touches every column in the
            // source stream. Limit the number of rows for close-up views.
            let side = if detail && step == 1 && high - low <= 2044. {
                2048
            } else {
                SIDE
            };
            let size = len.min(side * step);
            let last = (len - size).div_ceil(step) * step;
            let center = ((low + high) * 0.5) as usize;
            let start = (center.saturating_sub(size / 2) / step * step).min(last);
            (start, (len - start).min(size))
        };
        let (x, width) = axis(w, visible.x0, visible.x1);
        let (y, height) = axis(h, visible.y0, visible.y1);
        let region = Region {
            x,
            y,
            w: width,
            h: height,
            step,
        };
        let hit = |win: &Window| {
            win.key == key
                && (win.region == region
                    || (step == 1
                        && win.region.step == 1
                        && win.region.bounds().contains_rect(visible)))
        };
        let win = if detail && let Some(i) = windows.iter().position(hit) {
            let recent = windows.remove(i);
            windows.push(recent);
            windows.last().unwrap()
        } else if !detail && let Some(win) = overview.as_ref().filter(|w| hit(w)) {
            win
        } else {
            let derived = if detail {
                windows.iter().rev().find_map(|win| win.level(key, region))
            } else {
                None
            };
            let win = if let Some(win) = derived {
                win
            } else {
                let data = r.stream().raw_data();
                let Some(pixels) = reduce(&data, w, h, channels, region, key, index) else {
                    // A failed large decode must not retry a multi-gigabyte allocation.
                    cache.failed = true;
                    return true;
                };
                Window {
                    key,
                    region,
                    pixels: Arc::new(pixels),
                }
            };
            if detail {
                windows.push(win);
                trim(windows, *detail_limit);
                windows.last().unwrap()
            } else {
                overview.insert(win)
            }
        };
        let origin = Affine::translate((win.region.x as f64, win.region.y as f64));
        let pixels = win.pixels.clone();
        let local = Affine::scale_non_uniform(
            win.region.w as f64 / f64::from(pixels.width()),
            win.region.h as f64 / f64::from(pixels.height()),
        );
        drop(cache);
        self.draw_pixmap(pixels, ImageQuality::Medium, transform * origin * local);
        true
    }
}

// Read only complete rows. All offsets into the compressed input and
// counters of the decompressed bytes are independent of the pixel count.
fn reduce(
    data: &[u8],
    w: usize,
    h: usize,
    c: usize,
    region: Region,
    key: u128,
    index: &mut ScanIndex,
) -> Option<Pixmap> {
    let Region {
        x,
        y,
        w: width,
        h: height,
        step,
    } = region;
    let (cols, rows) = (width.div_ceil(step), height.div_ceil(step));
    let mut image = Pixmap::new(cols.try_into().ok()?, rows.try_into().ok()?);
    let stride = w.checked_mul(c)?;
    let per_chunk = (2 * 1024 * 1024 / stride).max(1);
    // The maximum vertical reduction is 128 rows of eight-bit samples.
    let mut sums = vec![0u16; width * c];
    if x == 0
        && y == 0
        && w == width
        && h == height
        && step > 1
        && let Some(points) = parallel_overview(data, &mut image, stride, h, c, step)
    {
        index.key = Some(key);
        index.points = points;
        index.verified = true;
        return Some(image);
    }
    if index.verified
        && index.key == Some(key)
        && parallel::threads() > 1
        && detail_bands(data, &mut image, index, region, stride, c).is_some()
    {
        return Some(image);
    }
    let (offset, mut decoder) = index.resume(key, y.checked_mul(stride)?)?;
    let first = offset.div_ceil(stride);
    let skip = first * stride - offset;
    if skip != 0 && decoder.read(data, &mut vec![0; skip])? != (skip, false) {
        return None;
    }
    let interval = (32 * 1024 * 1024 / stride).max(h.div_ceil(192));
    let mut done = false;
    let len = (y + height - first).checked_mul(stride)?;
    parallel::pipeline(
        len,
        stride * per_chunk,
        |start, block| {
            let (written, last) = decoder.read(data, block)?;
            let line = first + (start + block.len()) / stride;
            if written != block.len() || (last && line < h) {
                return None;
            }
            done = last;
            if line < h
                && line >= index.points.last().map_or(0, |(pos, _)| pos / stride) + interval
                && index.points.len() < 192
                && let Some(copy) = decoder.checkpoint()
            {
                index.points.push((line * stride, copy));
            }
            Some(())
        },
        |offset, block| {
            let start = first + offset / stride;
            for (i, row) in block.chunks_exact(stride).enumerate() {
                if start + i < y {
                    continue;
                }
                let line = start + i - y;
                for (dst, src) in sums.iter_mut().zip(&row[x * c..(x + width) * c]) {
                    *dst += u16::from(*src);
                }
                if (line + 1) % step != 0 && line + 1 != height {
                    continue;
                }
                let offset = (line / step) * cols * 4;
                let out = &mut image.data_as_u8_slice_mut()[offset..offset + cols * 4];
                write_line(out, &sums, step, c, line % step + 1);
                sums.fill(0);
            }
        },
    )?;
    if y + height == h && !done && decoder.read(data, &mut [0])? != (0, true) {
        return None;
    }
    Some(image)
}

// A verified overview already holds the real history of every restart.
// Split detail at the first whole output row after each checkpoint so that
// disjoint bands can decode directly into the destination without blending.
fn detail_bands(
    data: &[u8],
    image: &mut Pixmap,
    index: &mut ScanIndex,
    region: Region,
    stride: usize,
    c: usize,
) -> Option<()> {
    let Region { x, y, w, h, step } = region;
    let start = y.checked_mul(stride)?;
    let end = (y + h).checked_mul(stride)?;
    let band = stride * step;
    let mut cuts = vec![0];
    for &(pos, _) in &index.points {
        if pos > start && pos < end {
            let at = (pos - start).div_ceil(band) * step;
            if at < h && cuts.last() != Some(&at) {
                cuts.push(at);
            }
        }
    }
    if cuts.len() < 2 {
        return None;
    }
    cuts.push(h);
    let mut todo = Vec::new();
    let row = usize::from(image.width()) * 4;
    let mut dest = image.data_as_u8_slice_mut();
    for pair in cuts.windows(2) {
        let at = start + pair[0] * stride;
        let (offset, decoder) = index.resume(index.key?, at)?;
        let rows = pair[1] - pair[0];
        let (out, rest) = dest.split_at_mut(rows.div_ceil(step) * row);
        todo.push((decoder, at - offset, rows, out, false));
        dest = rest;
    }
    parallel::for_chunks(&mut todo, 1, |_, task| {
        let (decoder, skip, rows, out, ok) = &mut task[0];
        let chunk = (512 * 1024 / stride).max(1);
        let mut buf = vec![0; stride * chunk];
        while *skip > 0 {
            let n = buf.len().min(*skip);
            if decoder.read(data, &mut buf[..n]) != Some((n, false)) {
                return;
            }
            *skip -= n;
        }
        let mut sums = vec![0u16; w * c];
        for line in (0..*rows).step_by(chunk) {
            let n = chunk.min(*rows - line) * stride;
            if !matches!(decoder.read(data,&mut buf[..n]),Some((written,_)) if written==n) {
                return;
            }
            for (i, samples) in buf[..n].chunks_exact(stride).enumerate() {
                for (sum, &v) in sums.iter_mut().zip(&samples[x * c..(x + w) * c]) {
                    *sum += u16::from(v);
                }
                let r = line + i;
                if (r + 1) % step == 0 || r + 1 == *rows {
                    let off = r / step * row;
                    write_line(&mut out[off..off + row], &sums, step, c, r % step + 1);
                    sums.fill(0);
                }
            }
        }
        *ok = true;
    });
    todo.iter().all(|job| job.4).then_some(())
}

fn write_line(out: &mut [u8], sums: &[u16], step: usize, c: usize, lines: usize) {
    for (dest, group) in out.chunks_exact_mut(4).zip(sums.chunks(step * c)) {
        let channels = if c == 3 {
            scan_inflate::rgb_totals(group.as_chunks::<3>().0)
        } else {
            [group.iter().map(|&v| u32::from(v)).sum(), 0, 0]
        };
        let count = (group.len() / c * lines) as u32;
        let [r, g, b] = channels.map(|v| ((v + count / 2) / count) as u8);
        dest[0] = r;
        dest[1] = if c == 3 { g } else { r };
        dest[2] = if c == 3 { b } else { r };
        dest[3] = 255;
    }
}

// Segments are cut at bit boundaries, independently of pixel rows. Retain
// at most one unfinished group of rows between batches. Each output row is
// the exact same integer box average as in the serial path.
fn parallel_overview(
    data: &[u8],
    image: &mut Pixmap,
    stride: usize,
    h: usize,
    c: usize,
    step: usize,
) -> Option<Vec<(usize, Decoder)>> {
    let band = stride.checked_mul(step)?;
    let len = stride.checked_mul(h)?;
    if band > 8 * 1024 * 1024 {
        return None;
    }
    let row = usize::from(image.width()) * 4;
    let mut carry = Vec::<u8>::new();
    scan_inflate::parallel(
        data,
        len,
        parallel::threads(),
        |batch, op| parallel::for_chunks(batch, 1, |i, p| op(i, &mut p[0])),
        |base, parts| {
            let first = base / band;
            let mut end = base;
            let mut spans = vec![(base - carry.len(), carry.as_slice())];
            for block in parts.iter().map(Part::bytes) {
                spans.push((end, block));
                end += block.len();
            }
            let last = if end == len {
                end.div_ceil(band)
            } else {
                end / band
            };
            let dest = &mut image.data_as_u8_slice_mut()[first * row..last * row];
            parallel::for_chunks(dest, row, |i, out| {
                let mut sums = vec![0u16; stride];
                let start = (first + i) * band;
                let finish = (start + band).min(len);
                for &(pos, bytes) in &spans {
                    let a = start.max(pos);
                    let b = finish.min(pos + bytes.len());
                    if a >= b {
                        continue;
                    }
                    let mut line = (a - start) % stride;
                    let mut samples = &bytes[a - pos..b - pos];
                    while !samples.is_empty() {
                        let n = samples.len().min(stride - line);
                        for (dst, src) in sums[line..line + n].iter_mut().zip(&samples[..n]) {
                            *dst += u16::from(*src);
                        }
                        samples = &samples[n..];
                        line = 0;
                    }
                }
                write_line(out, &sums, step, c, (finish - start) / stride);
            });
            if first != last {
                carry.clear();
            }
            let mut pos = base;
            for bytes in parts.iter().map(Part::bytes) {
                let skip = (last * band).saturating_sub(pos).min(bytes.len());
                carry.extend_from_slice(&bytes[skip..]);
                pos += bytes.len();
            }
            Some(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_budget_evicts_oldest_windows() {
        let mut cache = ScanCache::default();
        let pixels = Arc::new(Pixmap::new(2048, 2048));
        for key in 0..4 {
            cache.detail.push(Window {
                key,
                region: Region {
                    x: 0,
                    y: 0,
                    w: 2048,
                    h: 2048,
                    step: 1,
                },
                pixels: pixels.clone(),
            });
        }
        cache.resize(72);
        assert_eq!(cache.detail.len(), 4);
        cache.resize(36);
        assert_eq!(
            cache.detail.iter().map(|w| w.key).collect::<Vec<_>>(),
            [2, 3]
        );
        cache.resize(0);
        assert_eq!(cache.detail_limit, WINDOW_BYTES);
    }

    #[test]
    fn reduction_keeps_partial_rgb_and_gray_groups() {
        let mut out = [0; 8];
        write_line(&mut out, &[9, 12, 15, 3, 6, 9, 0, 3, 6], 2, 3, 3);
        assert_eq!(out, [2, 3, 4, 255, 0, 1, 2, 255]);
        write_line(&mut out, &[1, 2, 25], 2, 1, 1);
        assert_eq!(out, [2, 2, 2, 255, 25, 25, 25, 255]);
    }
}
