// Modified for Centollo PDF. See vendor/README.md.
use crate::canvas::{Canvas, bounds};
use crate::color::{color_error, lerp_color};
use crate::encode::EncodedShadingPattern;
use crate::parallel;
use crate::shading::ShadingFunction;
use kurbo::{Affine, Point, Rect};

const FUNCTION_CELL: usize = 16;
const FUNCTION_TOLERANCE: f32 = 0.01;
const FUNCTION_PIXEL_CELL: usize = 4;

pub(crate) fn draw_function(
    canvas: &mut Canvas,
    domain: Rect,
    function: &ShadingFunction,
    transform: Affine,
    pattern: &EncodedShadingPattern,
) {
    let area = transform
        .transform_rect_bbox(domain)
        .intersect(canvas.bounds());

    if area.width() <= 0.0 || area.height() <= 0.0 {
        return;
    }

    let (x0, y0) = (area.x0.floor() as usize, area.y0.floor() as usize);
    // A discontinuity can be completely invisible at all nine probes of
    // an adaptive cell. Evaluate these functions on the actual pixel grid.
    if let ShadingFunction::Single(f) = function
        && f.num_inputs() == 2
        && f.needs_pixel_centers()
    {
        let inverse = transform.inverse();
        let width = canvas.width;
        let y1 = (area.y1.ceil() as usize).min(canvas.height);
        let x1 = (area.x1.ceil() as usize).min(width);
        let channels = f.num_outputs();
        parallel::for_chunks(
            &mut canvas.pixels[y0 * width..y1 * width],
            width,
            |row, pixels| {
                let y = (y0 + row) as f64 + 0.5;
                let mut input = Vec::with_capacity((x1 - x0) * 2);
                let mut columns = Vec::with_capacity(x1 - x0);
                for x in x0..x1 {
                    let p = inverse * Point::new(x as f64 + 0.5, y);
                    if domain.contains(p) {
                        columns.push(x);
                        input.extend([p.x as f32, p.y as f32]);
                    }
                }
                let mut output = vec![0.; columns.len() * channels];
                if f.eval(&input, &mut output).is_some() {
                    for (x, values) in columns.into_iter().zip(output.chunks_exact(channels)) {
                        pixels[x] = pattern.convert(values);
                    }
                } else {
                    for (x, values) in columns.into_iter().zip(input.chunks_exact(2)) {
                        pixels[x] = pattern.eval(function, values);
                    }
                }
            },
        );
        return;
    }
    let columns = (area.x1.ceil() as usize - x0).div_ceil(FUNCTION_CELL);
    let rows = (area.y1.ceil() as usize - y0).div_ceil(FUNCTION_CELL);
    let stride = columns * (FUNCTION_CELL / FUNCTION_PIXEL_CELL) + 1;
    let entries = stride * (rows * (FUNCTION_CELL / FUNCTION_PIXEL_CELL) + 1);
    // Neighbours at every adaptive subdivision share edge midpoints.
    // Allocate a bounded grid only for the integer sample locations.
    let samples = if (1024..=262144).contains(&entries) {
        (0..entries).map(|_| std::sync::OnceLock::new()).collect()
    } else {
        Vec::new()
    };
    let sampler = FunctionSampler {
        samples,
        x0,
        y0,
        stride,
        function,
        inverse: transform.inverse(),
        domain,
        pattern,
    };
    let corner =
        |column: usize, row: usize| [x0 + column * FUNCTION_CELL, y0 + row * FUNCTION_CELL];
    // Retain the grid of shared corners, but paint disjoint strips. All
    // sampling positions stay in the original coordinate system.
    let stride = columns + 1;
    let mut grid = vec![[0.0; 4]; stride * (rows + 1)];
    let large = rows * columns >= 64 && parallel::threads() > 1;
    let batch = if large { 1 } else { rows + 1 };
    parallel::for_chunks(&mut grid, stride * batch, |i, chunk| {
        for (r, line) in chunk.chunks_exact_mut(stride).enumerate() {
            for (col, value) in line.iter_mut().enumerate() {
                *value = sampler.sample(corner(col, i * batch + r));
            }
        }
    });
    let (width, height) = (canvas.width, canvas.height);
    let end = (y0 + rows * FUNCTION_CELL).min(height);
    parallel::for_chunks(
        &mut canvas.pixels[y0 * width..end * width],
        width * batch * FUNCTION_CELL,
        |i, pixels| {
            let start = y0 + i * batch * FUNCTION_CELL;
            let mut band = Band {
                width,
                height,
                start,
                pixels,
            };
            for row in i * batch..((i + 1) * batch).min(rows) {
                let previous = &grid[row * stride..];
                let current = &previous[stride..];
                for column in 0..columns {
                    let corners = [
                        previous[column],
                        previous[column + 1],
                        current[column],
                        current[column + 1],
                    ];
                    draw_function_cell(
                        &mut band,
                        &sampler,
                        corner(column, row),
                        FUNCTION_CELL,
                        corners,
                    );
                }
            }
        },
    );
}

struct Band<'a> {
    width: usize,
    height: usize,
    start: usize,
    pixels: &'a mut [[f32; 4]],
}

struct FunctionSampler<'a> {
    function: &'a ShadingFunction,
    inverse: Affine,
    domain: Rect,
    pattern: &'a EncodedShadingPattern,
    samples: Vec<std::sync::OnceLock<[f32; 4]>>,
    x0: usize,
    y0: usize,
    stride: usize,
}

impl FunctionSampler<'_> {
    fn sample(&self, [x, y]: [usize; 2]) -> [f32; 4] {
        let draw = || self.sample_at(Point::new(x as f64, y as f64));
        let index =
            (y - self.y0) / FUNCTION_PIXEL_CELL * self.stride + (x - self.x0) / FUNCTION_PIXEL_CELL;
        if let Some(sample) = self.samples.get(index) {
            *sample.get_or_init(draw)
        } else {
            draw()
        }
    }

    fn sample_at(&self, point: Point) -> [f32; 4] {
        let point = self.inverse * point;
        self.pattern
            .eval(self.function, &[point.x as f32, point.y as f32])
    }

    fn contains(&self, point: Point) -> bool {
        self.domain.contains(self.inverse * point)
    }
}

fn draw_function_cell(
    canvas: &mut Band<'_>,
    sampler: &FunctionSampler<'_>,
    [x, y]: [usize; 2],
    size: usize,
    corners: [[f32; 4]; 4],
) {
    let corners_in_domain = [[0, 0], [size, 0], [0, size], [size, size]]
        .map(|[dx, dy]| sampler.inverse * Point::new((x + dx) as f64, (y + dy) as f64));

    if x >= canvas.width
        || y >= canvas.height
        || !bounds(&corners_in_domain).overlaps(sampler.domain)
    {
        return;
    }

    let inside = corners_in_domain
        .into_iter()
        .all(|p| sampler.domain.contains(p));

    if size <= FUNCTION_PIXEL_CELL {
        fill_cell(canvas, sampler, [x, y], size, inside, |center, _| {
            sampler.sample_at(center)
        });

        return;
    }

    let half = size / 2;
    let [c00, c10, c01, c11] = corners;
    let top = sampler.sample([x + half, y]);
    let left = sampler.sample([x, y + half]);
    let middle = sampler.sample([x + half, y + half]);
    let right = sampler.sample([x + size, y + half]);
    let bottom = sampler.sample([x + half, y + size]);

    let error = [
        color_error(top, lerp_color(c00, c10, 0.5)),
        color_error(left, lerp_color(c00, c01, 0.5)),
        color_error(right, lerp_color(c10, c11, 0.5)),
        color_error(bottom, lerp_color(c01, c11, 0.5)),
        color_error(
            middle,
            lerp_color(lerp_color(c00, c11, 0.5), lerp_color(c10, c01, 0.5), 0.5),
        ),
    ]
    .into_iter()
    .fold(0.0, f32::max);

    let quarters = [
        ([x, y], [c00, top, left, middle]),
        ([x + half, y], [top, c10, middle, right]),
        ([x, y + half], [left, middle, c01, bottom]),
        ([x + half, y + half], [middle, right, bottom, c11]),
    ];

    for (origin, corners) in quarters {
        if error > FUNCTION_TOLERANCE {
            draw_function_cell(canvas, sampler, origin, half, corners);
        } else {
            let [c00, c10, c01, c11] = corners;
            fill_cell(canvas, sampler, origin, half, inside, |_, [u, v]| {
                lerp_color(lerp_color(c00, c10, u), lerp_color(c01, c11, u), v)
            });
        }
    }
}

fn fill_cell(
    canvas: &mut Band<'_>,
    sampler: &FunctionSampler<'_>,
    [x, y]: [usize; 2],
    size: usize,
    inside: bool,
    color: impl Fn(Point, [f32; 2]) -> [f32; 4],
) {
    for row in y..(y + size).min(canvas.height) {
        for column in x..(x + size).min(canvas.width) {
            let center = Point::new(column as f64 + 0.5, row as f64 + 0.5);

            if inside || sampler.contains(center) {
                let position = [column - x, row - y].map(|o| (o as f32 + 0.5) / size as f32);
                canvas.pixels[(row - canvas.start) * canvas.width + column] =
                    color(center, position);
            }
        }
    }
}
