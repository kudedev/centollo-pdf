//! Espacios de color. Una misma conversión sirve a los operadores de pintura,
//! los sombreados, las paletas y las muestras de imagen.
use super::*;
use crate::native::images::INKS;
use crate::native::shade::Function;
use std::sync::Arc;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub(in crate::native) enum Intent {
    #[default]
    Relative,
    Absolute,
    Perceptual,
    Saturation,
}
impl Intent {
    pub(in crate::native) fn parse(name: &[u8]) -> Self {
        match name {
            b"Perceptual" => Self::Perceptual,
            b"Saturation" => Self::Saturation,
            b"AbsoluteColorimetric" => Self::Absolute,
            _ => Self::Relative,
        }
    }
}

#[derive(Clone)]
pub(in crate::native) struct Space(Arc<Conversion>);

impl PartialEq for Space {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl State {
    // Conservamos los componentes de origen por si cambia ri después de sc.
    pub(super) fn set_intent(&mut self, name: &[u8]) -> Result<()> {
        self.change_intent(Intent::parse(name))
    }
    pub(super) fn change_intent(&mut self, next: Intent) -> Result<()> {
        if self.intent == next {
            return Ok(());
        }
        self.intent = next;
        #[cfg(feature = "icc")]
        for (space, ink, samples) in [
            (&self.fill_space, &mut self.fill, self.icc_samples[0]),
            (&self.stroke_space, &mut self.stroke, self.icc_samples[1]),
        ] {
            if let Some(Space(conversion)) = space
                && let Conversion::Icc(profile) = conversion.as_ref()
            {
                *ink = profile
                    .color(&samples[..profile.channels()], next)?
                    .map(f32::from);
            }
        }
        Ok(())
    }
    pub(super) fn ink_color(
        &mut self,
        stroke: bool,
        args: &[Value],
        stats: &mut Stats,
        limit: u64,
    ) -> Result<Color> {
        let space = if stroke {
            &self.stroke_space
        } else {
            &self.fill_space
        };
        #[cfg(feature = "icc")]
        if let Some(Space(conversion)) = space
            && let Conversion::Icc(profile) = conversion.as_ref()
        {
            if args.len() != profile.channels() {
                return Err(Error::Pdf("componentes ICC"));
            }
            let samples = &mut self.icc_samples[usize::from(stroke)];
            for (dst, v) in samples.iter_mut().zip(args) {
                *dst = channel(v.number()?).round() as u8;
            }
            return Ok(profile
                .color(&samples[..args.len()], self.intent)?
                .map(f32::from));
        }
        paint(space, args, stats, limit)
    }
}
impl Space {
    #[cfg(feature = "icc")]
    pub(super) fn initial(&self, intent: Intent, fallback: Color) -> Result<Color> {
        if intent != Intent::Relative
            && let Conversion::Icc(profile) = self.0.as_ref()
        {
            return Ok(profile
                .color(&[0; 4][..profile.channels()], intent)?
                .map(f32::from));
        }
        Ok(fallback)
    }
    pub(super) fn non_marking(&self) -> bool {
        match self.0.as_ref() {
            Conversion::Tint(_, _, Plate::None) => true,
            Conversion::Pattern(_, Some(base)) => base.non_marking(),
            _ => false,
        }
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
        if let Conversion::Pattern(n, _) = self.0.as_ref() {
            Some(*n)
        } else {
            None
        }
    }
    /// Espacio del color que acompaña a un patrón sin color propio.
    pub(super) fn underlying(&self) -> &Option<Space> {
        match self.0.as_ref() {
            Conversion::Pattern(_, base) => base,
            _ => &None,
        }
    }
    pub(in crate::native) fn channels(&self) -> usize {
        match self.0.as_ref() {
            Conversion::Pattern(n, _) | Conversion::Tint(n, ..) => *n,
            #[cfg(feature = "icc")]
            Conversion::Icc(profile) => profile.channels(),
            Conversion::Indexed(_) | Conversion::Gray { .. } => 1,
            Conversion::Rgb { .. } | Conversion::Lab { .. } => 3,
        }
    }
    /// Operaciones por color, para el límite de cálculos.
    pub(in crate::native) fn cost(&self) -> u64 {
        match self.0.as_ref() {
            Conversion::Tint(_, transform, _) => transform.function.cost() as u64,
            _ => 0,
        }
    }
    /// Valores mínimo y máximo de un componente.
    pub(in crate::native) fn range(&self, channel: usize) -> [f64; 2] {
        match self.0.as_ref() {
            Conversion::Lab { range, .. } => match channel {
                0 => [0., 100.],
                1 => [range[0], range[1]],
                _ => [range[2], range[3]],
            },
            Conversion::Indexed(_) => [0., 255.],
            #[cfg(feature = "icc")]
            Conversion::Icc(profile) => profile.range(channel),
            _ => [0., 1.],
        }
    }
    /// Muestras de ocho bits de las que depende por completo el color. Cada una
    /// sale de un solo componente, sin decrecer. Nada si no es así.
    pub(in crate::native) fn samples(&self, _input: &[f64]) -> Option<[u8; 4]> {
        match self.0.as_ref() {
            #[cfg(feature = "icc")]
            Conversion::Icc(_) => {
                let mut samples = [0; 4];
                for (dst, v) in samples.iter_mut().zip(_input) {
                    *dst = channel(*v).round() as u8;
                }
                Some(samples)
            }
            _ => None,
        }
    }
    /// Color de unos componentes que van de 0 a 1 dentro de su intervalo, como
    /// las muestras de una imagen o los bytes de una paleta.
    pub(in crate::native) fn scaled(&self, input: &[f64]) -> Result<[u8; 3]> {
        let mut values = [0.; INKS];
        let values = values
            .get_mut(..input.len())
            .ok_or(Error::Pdf("componentes de color"))?;
        for (i, (value, v)) in values.iter_mut().zip(input).enumerate() {
            let [lo, hi] = self.range(i);
            *value = lo + v * (hi - lo);
        }
        Ok(self.convert(values)?.map(|v| v.round() as u8))
    }
    pub(in crate::native) fn convert(&self, input: &[f64]) -> Result<Color> {
        if input.len() != self.channels() {
            return Err(Error::Pdf("componentes de color"));
        }
        match self.0.as_ref() {
            #[cfg(feature = "icc")]
            Conversion::Icc(profile) => {
                let samples = self.samples(input).ok_or(Error::Pdf("ICC"))?;
                Ok(profile.single(&samples[..input.len()])?.map(f32::from))
            }
            Conversion::Pattern(..) => Err(Error::Pdf("falta el nombre del patrón")),
            Conversion::Indexed(p) => {
                Ok(p[input[0].round().clamp(0., 255.) as usize].map(f32::from))
            }
            Conversion::Tint(_, f, plate) => {
                let mut args = [0.; INKS];
                for (dst, v) in args.iter_mut().zip(input) {
                    *dst = v.clamp(0., 1.);
                }
                tint(f, plate, args)
            }
            Conversion::Lab { white, range } => lab([input[0], input[1], input[2]], *white, *range),
            Conversion::Gray { white, gamma } => {
                let v = input[0].clamp(0., 1.).powf(*gamma);
                adapted(white.map(|w| w * v), *white)
            }
            Conversion::Rgb {
                white,
                gamma,
                matrix,
            } => {
                let linear: [f64; 3] =
                    std::array::from_fn(|i| input[i].clamp(0., 1.).powf(gamma[i]));
                // La matriz va por columnas: XA YA ZA XB YB ZB XC YC ZC.
                let xyz =
                    std::array::from_fn(|k| (0..3).map(|i| matrix[3 * i + k] * linear[i]).sum());
                adapted(xyz, *white)
            }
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
    /// Espacio alternativo si no es de dispositivo.
    base: Option<Space>,
}
enum Conversion {
    Pattern(usize, Option<Space>),
    #[cfg(feature = "icc")]
    Icc(Arc<images::icc::Profile>),
    Indexed(Vec<[u8; 3]>),
    Tint(usize, TintTransform, Plate),
    Gray {
        white: [f64; 3],
        gamma: f64,
    },
    Rgb {
        white: [f64; 3],
        gamma: [f64; 3],
        matrix: [f64; 9],
    },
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
pub(in crate::native) type LastProfile = Option<(Id, Space, Color)>;

/// Solo se conserva la respuesta de la tinta negra. Un destino opcional,
/// ausente o ilegible deja disponible la simulación habitual de DeviceCMYK.
#[cfg(feature = "icc")]
pub(super) fn print_black(doc: &Document, stats: &mut Stats) -> Option<Box<[[u8; 3]; 256]>> {
    let root = doc.object(doc.index().root).ok()?;
    let intents = doc
        .resolve(root.value.dict().ok()?.opt("OutputIntents")?)
        .ok()?;
    for item in intents.array().ok()?.iter().take(16) {
        let intent = doc.resolve(item).ok()?;
        let d = intent.dict().ok()?;
        if d.opt("S").and_then(|v| v.name().ok()) != Some(b"GTS_PDFX") {
            continue;
        }
        let profile = images::icc::Profile::load(doc, d.opt("DestOutputProfile")?, stats).ok()?;
        if profile.channels() != 4 {
            return None;
        }
        let mut curve = Box::new([[255; 3]; 256]);
        for (k, rgb) in curve.iter_mut().enumerate().skip(1) {
            *rgb = profile.single(&[0, 0, 0, k as u8]).ok()?;
        }
        return Some(curve);
    }
    None
}

pub(super) fn select(
    doc: &Document,
    res: &Dict,
    key: &[u8],
    stats: &mut Stats,
    last: &mut LastProfile,
) -> Result<(Option<Space>, Color, bool)> {
    if let Ok(channels) = components(key) {
        let default = match channels {
            1 => "DefaultGray",
            3 => "DefaultRGB",
            _ => "DefaultCMYK",
        };
        if let Some(cs) = res.opt("ColorSpace") {
            let spaces = doc.resolve(cs)?;
            if let Some(space) = spaces.dict()?.opt(default) {
                // Un reemplazo incompatible no puede interpretar los operandos del dispositivo.
                if count(doc, space)? == channels {
                    return load(doc, space, stats, last);
                }
            }
        }
        return device_initial(key);
    }
    let dict = doc.resolve(res.req("ColorSpace")?)?;
    let value = dict
        .dict()?
        .get(key)
        .ok_or(Error::Pdf("espacio de color"))?;
    let value = doc.resolve(value)?;
    // Un recurso con patrón coloreado también puede expresarse como
    // [/Pattern]. No tiene componentes de un espacio de base.
    let value = match &value {
        Value::Array(a) if a.len() == 1 => doc.resolve(&a[0])?,
        _ => value,
    };
    if value.name().ok() == Some(b"Pattern") {
        return Ok((None, [0.; 3], false));
    }
    resolved(doc, value, stats, last)
}

/// Espacio de color por valor, con su color inicial. Los de dispositivo no
/// necesitan conversión y devuelven `None`.
pub(in crate::native) fn load(
    doc: &Document,
    value: &Value,
    stats: &mut Stats,
    last: &mut LastProfile,
) -> Result<(Option<Space>, Color, bool)> {
    resolved(doc, doc.resolve(value)?, stats, last)
}

fn resolved(
    doc: &Document,
    value: Value,
    stats: &mut Stats,
    last: &mut LastProfile,
) -> Result<(Option<Space>, Color, bool)> {
    #[cfg(not(feature = "icc"))]
    let _ = &last;
    if let Value::Name(name) = &value {
        return device_initial(name);
    }
    let items = value.array()?;
    if let [name] = items {
        return device_initial(doc.resolve(name)?.name()?);
    }
    let kind = items
        .first()
        .ok_or(Error::Pdf("espacio de color vacío"))?
        .name()?;
    let (conv, initial) = match (kind, items) {
        (b"CalCMYK", _) => return device_initial(b"DeviceCMYK"),
        #[cfg(feature = "icc")]
        (b"ICCBased", [_, profile]) => {
            let id = profile.id()?;
            if let Some((prev, space, initial)) = last.as_ref()
                && *prev == id
            {
                return Ok((Some(space.clone()), *initial, false));
            }
            let conversion = match images::icc::Profile::load(doc, profile, stats) {
                Ok(profile) => profile,
                Err(Error::Pdf("perfil ICC" | "canales del perfil ICC")) => {
                    let object = doc.object(id)?;
                    let dict = object.value.dict()?;
                    let n = dict.req("N")?.uint()?;
                    if let Some(alt) = dict.opt("Alternate").map(|v| doc.resolve(v)).transpose()?
                        && !(doc.preview() && alt == value)
                    {
                        if let Value::Array(a) = &alt
                            && !matches!(
                                a.first().and_then(|v| v.name().ok()),
                                Some(b"CalGray" | b"CalRGB" | b"Lab")
                            )
                        {
                            return Err(Error::Pdf("alternativa de perfil ICC"));
                        }
                        if count(doc, &alt)? != n {
                            return Err(Error::Pdf("componentes de perfil alternativo"));
                        }
                        return resolved(doc, alt, stats, last);
                    }
                    return device_initial(match n {
                        1 => b"DeviceGray",
                        3 => b"DeviceRGB",
                        4 => b"DeviceCMYK",
                        _ => return Err(Error::Pdf("canales ICC")),
                    });
                }
                Err(e) => return Err(e),
            };
            let initial = conversion
                .single(&[0; 4][..conversion.channels()])?
                .map(f32::from);
            let space = Space(Arc::new(Conversion::Icc(conversion)));
            *last = Some((id, space.clone(), initial));
            return Ok((Some(space), initial, false));
        }
        #[cfg(not(feature = "icc"))]
        (b"ICCBased", _) => return Err(Error::Unsupported("ICC")),
        (b"Pattern", [_, base]) => {
            let (count, space) = nested(doc, base, stats, last, SPECIAL)?;
            (Conversion::Pattern(count, space), [0.; 3])
        }
        (b"Indexed", [_, _, _, _]) => {
            let palette = images::palette::indexed(doc, &Dict::default(), items, 8, stats, last)?;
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
            if !(1..=INKS).contains(&count) {
                return Err(Error::Unsupported("número de tintas"));
            }
            let (channels, alternate) = nested(doc, base, stats, last, CIE)?;
            let base = doc.resolve(base)?;
            let fun = TintTransform {
                function: Function::load(doc, f, count, channels, stats)?,
                base: alternate,
            };
            let plate = if blank(doc, &value)? {
                Plate::None
            } else if kind == b"Separation" {
                match names.name()? {
                    b"All" => Plate::All,
                    _ if channels == 4 => Plate::process(std::slice::from_ref(&names)),
                    _ => Plate::Other,
                }
            } else if base.name().ok() == Some(b"DeviceCMYK") {
                Plate::process(names.array()?)
            } else {
                Plate::Other
            };
            charge(
                fun.function.cost() as u64,
                stats,
                doc.options().calculations,
            )?;
            let initial = tint(&fun, &plate, [1.; INKS])?;
            (Conversion::Tint(count, fun, plate), initial)
        }
        (b"CalGray" | b"CalRGB" | b"Lab", [_, spec]) => {
            let spec = doc.resolve(spec)?;
            let conversion = calibrated(doc, kind, spec.dict()?)?;
            let space = Space(Arc::new(conversion));
            let initial = space.convert(&[0.; 3][..space.channels()])?;
            return Ok((Some(space), initial, false));
        }
        _ => return Err(Error::Unsupported("espacio de color")),
    };
    Ok((Some(Space(Arc::new(conv))), initial, false))
}

// Familias que puede tener el espacio de base, según quién lo use.
const CIE: &[&[u8]] = &[b"CalGray", b"CalRGB", b"Lab", b"ICCBased"];
const SPECIAL: &[&[u8]] = &[
    b"CalGray",
    b"CalRGB",
    b"Lab",
    b"ICCBased",
    b"Indexed",
    b"Separation",
    b"DeviceN",
];

/// Número de componentes y conversión de un espacio contenido en otro.
fn nested(
    doc: &Document,
    base: &Value,
    stats: &mut Stats,
    last: &mut LastProfile,
    allowed: &[&[u8]],
) -> Result<(usize, Option<Space>)> {
    let value = doc.resolve(base)?;
    if let Value::Name(name) = &value {
        return Ok((components(name)?, None));
    }
    let kind = value
        .array()?
        .first()
        .ok_or(Error::Pdf("espacio de base"))?;
    if !allowed.contains(&kind.name()?) {
        return Err(Error::Pdf("espacio de base"));
    }
    let (space, ..) = load(doc, &value, stats, last)?;
    let space = space.ok_or(Error::Pdf("espacio de base"))?;
    Ok((space.channels(), Some(space)))
}

/// Número de componentes de un espacio, sin preparar su conversión.
pub(in crate::native) fn count(doc: &Document, space: &Value) -> Result<usize> {
    let space = doc.resolve(space)?;
    if let Value::Name(name) = &space {
        return components(name);
    }
    let items = space.array()?;
    if let [name] = items {
        return components(doc.resolve(name)?.name()?);
    }
    let [kind, detail, ..] = items else {
        return Err(Error::Pdf("espacio de color"));
    };
    match kind.name()? {
        b"ICCBased" => {
            let profile = doc.object(detail.id()?)?;
            Ok(doc.resolve(profile.value.dict()?.req("N")?)?.uint()?)
        }
        b"CalGray" | b"Indexed" | b"Separation" => Ok(1),
        b"CalRGB" | b"Lab" => Ok(3),
        b"DeviceN" => Ok(doc.resolve(detail)?.array()?.len()),
        _ => Err(Error::Unsupported("espacio de color")),
    }
}

/// Espacio de unas muestras: cualquiera salvo Pattern e Indexed. Sirve a las
/// imágenes y a la base de las paletas.
pub(in crate::native) fn sampled(
    doc: &Document,
    base: &Value,
    stats: &mut Stats,
    last: &mut LastProfile,
) -> Result<(usize, Option<Space>)> {
    let mut allowed = SPECIAL.to_vec();
    allowed.retain(|k| *k != b"Indexed");
    nested(doc, base, stats, last, &allowed)
}

/// Indica si todas las tintas son `None`, que nunca dejan marca.
pub(in crate::native) fn blank(doc: &Document, space: &Value) -> Result<bool> {
    let mut space = doc.resolve(space)?;
    // La base de una paleta no puede ser otra paleta, y menos ella misma.
    if let Value::Array(items) = &space
        && let [kind, base, ..] = items.as_slice()
        && kind.name()? == b"Indexed"
    {
        space = doc.resolve(base)?;
    }
    let Value::Array(items) = &space else {
        return Ok(false);
    };
    let [kind, names, ..] = items.as_slice() else {
        return Ok(false);
    };
    let none = |v: &Value| v.name().ok() == Some(b"None");
    Ok(match kind.name()? {
        b"Separation" => none(&doc.resolve(names)?),
        b"DeviceN" => doc.resolve(names)?.array()?.iter().all(none),
        _ => false,
    })
}

fn calibrated(doc: &Document, kind: &[u8], d: &Dict) -> Result<Conversion> {
    let entry = |key| d.opt(key).map(|v| doc.resolve(v)).transpose();
    let white = doc.resolve(d.req("WhitePoint")?)?.numbers()?;
    if white[0] <= 0. || white[1] != 1. || white[2] <= 0. {
        return Err(Error::Pdf("punto blanco"));
    }
    // BlackPoint solo orienta la adaptación al dispositivo. Aquí el negro del
    // documento se lleva al de la pantalla por su valor colorimétrico.
    if kind == b"Lab" {
        let range = entry("Range")?
            .map(|v| v.numbers())
            .transpose()?
            .unwrap_or([-100., 100., -100., 100.]);
        if range[0] > range[1] || range[2] > range[3] {
            return Err(Error::Pdf("parámetros Lab"));
        }
        return Ok(Conversion::Lab { white, range });
    }
    let valid = |gamma: &[f64]| gamma.iter().all(|g| g.is_finite() && *g > 0.);
    if kind == b"CalGray" {
        let gamma = entry("Gamma")?
            .map(|v| v.number())
            .transpose()?
            .unwrap_or(1.);
        if !valid(&[gamma]) {
            return Err(Error::Pdf("Gamma"));
        }
        return Ok(Conversion::Gray { white, gamma });
    }
    let gamma = entry("Gamma")?
        .map(|v| v.numbers())
        .transpose()?
        .unwrap_or([1.; 3]);
    if !valid(&gamma) {
        return Err(Error::Pdf("Gamma"));
    }
    let matrix = entry("Matrix")?
        .map(|v| v.numbers())
        .transpose()?
        .unwrap_or([1., 0., 0., 0., 1., 0., 0., 0., 1.]);
    Ok(Conversion::Rgb {
        white,
        gamma,
        matrix,
    })
}

pub(in crate::native) fn charge(cost: u64, stats: &mut Stats, limit: u64) -> Result<()> {
    stats.calculations = stats.calculations.saturating_add(cost);
    if stats.calculations > limit {
        return Err(Error::Limit("cálculos de tinta"));
    }
    Ok(())
}

fn tint(transform: &TintTransform, plate: &Plate, mut args: [f64; INKS]) -> Result<Color> {
    if matches!(plate, Plate::All) {
        return Ok([255. - channel(args[0]); 3]);
    }
    if matches!(plate, Plate::None) {
        return Ok([0.; 3]);
    }
    let function = &transform.function;
    if let Some(base) = &transform.base {
        return base.convert(&function.tint_components(&mut args)?[..base.channels()]);
    }
    let [r, g, b, _] = function.tint(&mut args)?;
    Ok([r, g, b].map(f32::from))
}

pub(in crate::native) fn paint(
    space: &Option<Space>,
    args: &[Value],
    stats: &mut Stats,
    limit: u64,
) -> Result<Color> {
    let Some(space) = space else {
        return color(args);
    };
    if args.len() > INKS {
        return Err(Error::Pdf("componentes de color"));
    }
    charge(space.cost(), stats, limit)?;
    let mut input = [0.; INKS];
    for (dst, v) in input.iter_mut().zip(args) {
        *dst = v.number()?;
    }
    space.convert(&input[..args.len()])
}

// Lab -> XYZ con el blanco del documento.
fn lab([l, a, b]: [f64; 3], white: [f64; 3], limits: [f64; 4]) -> Result<Color> {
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
    adapted(std::array::from_fn(|i| xyz[i] * white[i]), white)
}
// XYZ del documento -> Bradford D65 -> sRGB.
fn adapted(xyz: [f64; 3], white: [f64; 3]) -> Result<Color> {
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
    let source = mul(BRADFORD, white);
    if source.iter().any(|v| *v <= 0. || !v.is_finite()) {
        return Err(Error::Pdf("punto blanco"));
    }
    let dest = mul(BRADFORD, [0.95047, 1., 1.08883]);
    let mut cone = mul(BRADFORD, xyz);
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
