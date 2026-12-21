//! Espacios de color de los operadores de pintura vectorial.
use super::*;
use crate::native::shade::Function;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Space(Arc<Conversion>);

impl PartialEq for Space {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

enum Conversion {
    Indexed(Vec<[u8; 3]>),
    Tint(usize, Function),
    Lab { white: [f64; 3], range: [f64; 4] },
}

fn components(key: &[u8]) -> Result<usize> {
    match key {
        b"DeviceGray" => Ok(1),
        b"DeviceRGB" => Ok(3),
        b"DeviceCMYK" => Ok(4),
        _ => Err(Error::Unsupported("espacio alternativo de color")),
    }
}

pub(super) fn select(
    doc: &Document,
    res: &Dict,
    key: &[u8],
    stats: &mut Stats,
) -> Result<(Option<Space>, Color)> {
    if components(key).is_ok() {
        return Ok((None, [0.; 3]));
    }
    let dict = doc.resolve(res.req("ColorSpace")?)?;
    let value = doc.resolve(
        dict.dict()?
            .get(key)
            .ok_or(Error::Pdf("espacio de color"))?,
    )?;
    if let Value::Name(name) = &value {
        components(name)?;
        return Ok((None, [0.; 3]));
    }
    let items = value.array()?;
    let kind = items
        .first()
        .ok_or(Error::Pdf("espacio de color vacío"))?
        .name()?;
    let (conv, initial) = match (kind, items) {
        (b"Indexed", [_, _, _, _]) => {
            let palette = images::palette::indexed(doc, &Dict::default(), items, 8)?;
            let initial = palette[0].map(f32::from);
            (Conversion::Indexed(palette), initial)
        }
        (b"Separation", [_, names, base, f]) | (b"DeviceN", [_, names, base, f, ..]) => {
            let names = doc.resolve(names)?;
            let count = if kind == b"Separation" {
                if names.name()? == b"None" {
                    return Err(Error::Unsupported("tinta sin impresión"));
                }
                1
            } else {
                let array = names.array()?;
                for name in array {
                    name.name()?;
                }
                array.len()
            };
            if !(1..=2).contains(&count) {
                return Err(Error::Unsupported("número de tintas"));
            }
            let channels = components(doc.resolve(base)?.name()?)?;
            let fun = Function::load(doc, f, count, channels, stats)?;
            let initial = tint(&fun, [1.; 2], stats, doc.0.options.calculations)?;
            (Conversion::Tint(count, fun), initial)
        }
        (b"Lab", [_, spec]) => {
            let spec = doc.resolve(spec)?;
            let d = spec.dict()?;
            let white = d.req("WhitePoint")?.numbers()?;
            let range = d
                .opt("Range")
                .map(Value::numbers)
                .transpose()?
                .unwrap_or([-100., 100., -100., 100.]);
            if white[0] <= 0.
                || white[1] != 1.
                || white[2] <= 0.
                || range[0] > range[1]
                || range[2] > range[3]
            {
                return Err(Error::Pdf("parámetros Lab"));
            }
            if let Some(b) = d.opt("BlackPoint")
                && b.numbers::<3>()? != [0.; 3]
            {
                return Err(Error::Unsupported("punto negro Lab"));
            }
            (
                Conversion::Lab { white, range },
                lab([0.; 3], white, range)?,
            )
        }
        _ => return Err(Error::Unsupported("espacio de color")),
    };
    Ok((Some(Space(Arc::new(conv))), initial))
}

fn tint(function: &Function, args: [f64; 2], stats: &mut Stats, limit: u64) -> Result<Color> {
    stats.calculations = stats.calculations.saturating_add(function.cost() as u64);
    if stats.calculations > limit {
        return Err(Error::Limit("cálculos de tinta"));
    }
    let [r, g, b, _] = function.sample(args)?;
    Ok([r, g, b].map(f32::from))
}

pub(super) fn paint(
    space: &Option<Space>,
    args: &[Value],
    stats: &mut Stats,
    limit: u64,
) -> Result<Color> {
    let Some(space) = space else {
        return color(args);
    };
    match space.0.as_ref() {
        Conversion::Indexed(p) => {
            Ok(p[only(args)?.number()?.round().clamp(0., 255.) as usize].map(f32::from))
        }
        Conversion::Tint(count, f) => {
            if args.len() != *count {
                return Err(Error::Pdf("componentes de tinta"));
            }
            let mut input = [0.; 2];
            for (dst, v) in input.iter_mut().zip(args) {
                *dst = v.number()?.clamp(0., 1.);
            }
            tint(f, input, stats, limit)
        }
        Conversion::Lab { white, range } => lab(nums(args)?, *white, *range),
    }
}

// Lab -> XYZ ajustado al blanco del documento -> Bradford D65 -> sRGB.
fn lab([l, a, b]: [f64; 3], white: [f64; 3], limits: [f64; 4]) -> Result<Color> {
    const BRADFORD: [[f64; 3]; 3] = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    const INV: [[f64; 3]; 3] = [
        [0.9869929, -0.1470543, 0.1599627],
        [0.4323053, 0.5183603, 0.0492912],
        [-0.0085287, 0.0400428, 0.9684867],
    ];
    const RGB: [[f64; 3]; 3] = [
        [3.2404542, -1.5371385, -0.4985314],
        [-0.969266, 1.8760108, 0.041556],
        [0.0556434, -0.2040259, 1.0572252],
    ];
    let mul = |m: [[f64; 3]; 3], v: [f64; 3]| m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2]);
    let y = (l.clamp(0., 100.) + 16.) / 116.;
    let xyz = [
        y + a.clamp(limits[0], limits[1]) / 500.,
        y,
        y - b.clamp(limits[2], limits[3]) / 200.,
    ]
    .map(|v| {
        if v > 6. / 29. {
            v * v * v
        } else {
            108. / 841. * (v - 4. / 29.)
        }
    });
    let source = mul(BRADFORD, white);
    if source.iter().any(|v| *v <= 0. || !v.is_finite()) {
        return Err(Error::Pdf("blanco Lab"));
    }
    let dest = mul(BRADFORD, [0.95047, 1., 1.08883]);
    let mut cone = mul(BRADFORD, std::array::from_fn(|i| xyz[i] * white[i]));
    for i in 0..3 {
        cone[i] *= dest[i] / source[i];
    }
    Ok(mul(RGB, mul(INV, cone)).map(|v| {
        channel(if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        })
    }))
}
