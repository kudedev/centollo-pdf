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

impl Space {
    pub(super) fn non_marking(&self) -> bool {
        matches!(self.0.as_ref(), Conversion::Tint(_, _, Plate::None))
    }
    pub(super) fn process(&self, args: Option<&[Value]>) -> Option<Color> {
        let Conversion::Tint(count, _, plate) = self.0.as_ref() else {
            return None;
        };
        if args.is_some_and(|v| v.len() != *count) {
            return None;
        }
        let remaining = |i: usize| -> Option<f32> {
            let v = match args {
                Some(a) => a.get(i)?.number().ok()?,
                None => 1.,
            };
            Some(255. - channel(v))
        };
        match plate {
            Plate::All => Some([remaining(0)?; 3]),
            Plate::Process(indices) => {
                let mut cmyk = [255.; 4];
                for (i, &channel) in indices[..*count].iter().enumerate() {
                    cmyk[channel] = remaining(i)?;
                }
                let [c, m, y, k] = cmyk;
                Some([c, m, y].map(|v| v * k / 255.))
            }
            _ => None,
        }
    }
    pub(super) fn pattern_channels(&self) -> Option<usize> {
        if let Conversion::Pattern(n) = self.0.as_ref() {
            Some(*n)
        } else {
            None
        }
    }
}
enum Plate {
    None,
    All,
    Process([usize; 4]),
    Other,
}

impl Plate {
    // Solo se pueden identificar las tintas de proceso por su nombre.
    // Una tinta directa desconocida no se sustituye por un canal CMYK.
    fn process(names: &[Value]) -> Self {
        let mut order = [0; 4];
        if names.len() > order.len() {
            return Self::Other;
        }
        for (i, name) in names.iter().enumerate() {
            let channel = match name.name() {
                Ok(b"Cyan") => 0,
                Ok(b"Magenta") => 1,
                Ok(b"Yellow") => 2,
                Ok(b"Black") => 3,
                _ => return Self::Other,
            };
            if order[..i].contains(&channel) {
                return Self::Other;
            }
            order[i] = channel;
        }
        Self::Process(order)
    }
}
struct TintTransform {
    function: Function,
    #[cfg(feature = "icc")]
    profile: Option<Box<images::icc::Profile>>,
}
enum Conversion {
    Pattern(usize),
    #[cfg(feature = "icc")]
    Icc(images::icc::Profile),
    Indexed(Vec<[u8; 3]>),
    Tint(usize, TintTransform, Plate),
    Lab {
        white: [f64; 3],
        range: [f64; 4],
    },
}

fn components(key: &[u8]) -> Result<usize> {
    match key {
        b"DeviceGray" => Ok(1),
        b"DeviceRGB" => Ok(3),
        b"DeviceCMYK" => Ok(4),
        _ => Err(Error::Unsupported("espacio alternativo de color")),
    }
}

fn device_initial(key: &[u8]) -> Result<(Option<Space>, Color, bool)> {
    let black_ink = components(key)? == 4;
    #[cfg(feature = "icc")]
    if black_ink {
        return Ok((None, device_cmyk([0., 0., 0., 1.])?, true));
    }
    Ok((None, [0.; 3], black_ink))
}

// Una única entrada por intérprete. La misma referencia puede aparecer con
// nombres locales distintos, tanto en el trazo como en el relleno.
#[cfg(feature = "icc")]
pub(super) type LastProfile = Option<(Id, Space, Color)>;

pub(super) fn select(
    doc: &Document,
    res: &Dict,
    key: &[u8],
    stats: &mut Stats,
    #[cfg(feature = "icc")] last: &mut LastProfile,
) -> Result<(Option<Space>, Color, bool)> {
    if components(key).is_ok() {
        return device_initial(key);
    }
    let dict = doc.resolve(res.req("ColorSpace")?)?;
    let value = doc.resolve(
        dict.dict()?
            .get(key)
            .ok_or(Error::Pdf("espacio de color"))?,
    )?;
    if let Value::Name(name) = &value {
        return device_initial(name);
    }
    let items = value.array()?;
    let kind = items
        .first()
        .ok_or(Error::Pdf("espacio de color vacío"))?
        .name()?;
    let (conv, initial) = match (kind, items) {
        #[cfg(feature = "icc")]
        (b"ICCBased", [_, profile]) => {
            let id = profile.id()?;
            if let Some((prev, space, initial)) = last.as_ref()
                && *prev == id
            {
                return Ok((Some(space.clone()), *initial, false));
            }
            let conversion = images::icc::Profile::load(doc, profile, stats)?;
            let initial = conversion
                .single(&[0; 4][..conversion.channels()])?
                .map(f32::from);
            let space = Space(Arc::new(Conversion::Icc(conversion)));
            *last = Some((id, space.clone(), initial));
            return Ok((Some(space), initial, false));
        }
        (b"Pattern", [_, base]) => {
            let count = components(doc.resolve(base)?.name()?)?;
            (Conversion::Pattern(count), [0.; 3])
        }
        (b"Indexed", [_, _, _, _]) => {
            let palette = images::palette::indexed(doc, &Dict::default(), items, 8)?;
            let initial = palette[0].map(f32::from);
            (Conversion::Indexed(palette), initial)
        }
        (b"Separation", [_, names, base, f]) | (b"DeviceN", [_, names, base, f, ..]) => {
            let names = doc.resolve(names)?;
            let count = if kind == b"Separation" {
                1
            } else {
                let array = names.array()?;
                for name in array {
                    name.name()?;
                }
                array.len()
            };
            if !(1..=8).contains(&count) {
                return Err(Error::Unsupported("número de tintas"));
            }
            let base = doc.resolve(base)?;
            #[cfg(feature = "icc")]
            let (channels, profile) = if let Ok([kind, profile]) = base.array()
                && kind.name()? == b"ICCBased"
            {
                let profile = images::icc::Profile::load(doc, profile, stats)?;
                (profile.channels(), Some(Box::new(profile)))
            } else {
                (components(base.name()?)?, None)
            };
            #[cfg(not(feature = "icc"))]
            let channels = components(base.name()?)?;
            let fun = TintTransform {
                function: Function::load(doc, f, count, channels, stats)?,
                #[cfg(feature = "icc")]
                profile,
            };
            let plate = if kind == b"Separation" {
                match names.name()? {
                    b"None" => Plate::None,
                    b"All" => Plate::All,
                    _ if channels == 4 => Plate::process(std::slice::from_ref(&names)),
                    _ => Plate::Other,
                }
            } else if names
                .array()?
                .iter()
                .all(|n| n.name().ok() == Some(b"None"))
            {
                Plate::None
            } else if base.name().ok() == Some(b"DeviceCMYK") {
                Plate::process(names.array()?)
            } else {
                Plate::Other
            };
            let initial = tint(&fun, &plate, [1.; 8], stats, doc.0.options.calculations)?;
            (Conversion::Tint(count, fun, plate), initial)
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
    Ok((Some(Space(Arc::new(conv))), initial, false))
}

fn tint(
    transform: &TintTransform,
    plate: &Plate,
    args: [f64; 8],
    stats: &mut Stats,
    limit: u64,
) -> Result<Color> {
    let function = &transform.function;
    stats.calculations = stats.calculations.saturating_add(function.cost() as u64);
    if stats.calculations > limit {
        return Err(Error::Limit("cálculos de tinta"));
    }
    if matches!(plate, Plate::All) {
        return Ok([255. - channel(args[0]); 3]);
    }
    if matches!(plate, Plate::None) {
        return Ok([0.; 3]);
    }
    #[cfg(feature = "icc")]
    if let Some(profile) = &transform.profile {
        let input = function
            .tint_components(args)?
            .map(|v| channel(v).round() as u8);
        return Ok(profile.single(&input[..profile.channels()])?.map(f32::from));
    }
    let [r, g, b, _] = function.tint(args)?;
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
        #[cfg(feature = "icc")]
        Conversion::Icc(profile) => {
            if args.len() != profile.channels() {
                return Err(Error::Pdf("componentes ICC"));
            }
            let mut input = [0; 4];
            for (dst, v) in input.iter_mut().zip(args) {
                *dst = channel(v.number()?).round() as u8;
            }
            Ok(profile.single(&input[..args.len()])?.map(f32::from))
        }
        Conversion::Pattern(_) => Err(Error::Pdf("falta el nombre del patrón")),
        Conversion::Indexed(p) => {
            Ok(p[only(args)?.number()?.round().clamp(0., 255.) as usize].map(f32::from))
        }
        Conversion::Tint(count, f, plate) => {
            if args.len() != *count {
                return Err(Error::Pdf("componentes de tinta"));
            }
            let mut input = [0.; 8];
            for (dst, v) in input.iter_mut().zip(args) {
                *dst = v.number()?.clamp(0., 1.);
            }
            tint(f, plate, input, stats, limit)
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

#[cfg(feature = "icc")]
pub(super) fn device_cmyk(ink: [f64; 4]) -> Result<Color> {
    Ok(images::icc::Profile::cmyk(ink)?.map(f32::from))
}
