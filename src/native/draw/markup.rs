//! Aspecto de las anotaciones que no traen /AP. Los archivos anteriores a
//! PDF 2.0 pueden dar solo la geometría, los colores y el borde. Se escribe
//! como contenido PDF y lo pinta el mismo intérprete que el resto.
use super::*;
use centollo_raster::Point;
use std::fmt::Write;

const DRAWN: [&[u8]; 14] = [
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Stamp",
    b"Ink",
    b"FileAttachment",
];

struct Border {
    width: f64,
    dash: String,
    underline: bool,
}
struct Style {
    border: Border,
    // Sin color, o con una matriz vacía, no se deposita tinta.
    line: Option<Vec<f64>>,
    interior: Option<Vec<f64>>,
}
impl Style {
    fn paint(&self, close: bool) -> &'static str {
        let line = self.line.is_some() && self.border.width > 0.;
        match (line, self.interior.is_some(), close) {
            (true, true, _) => "b\n",
            (true, false, true) => "s\n",
            (true, false, false) => "S\n",
            (false, true, _) => "f\n",
            (false, false, _) => "n\n",
        }
    }
}
fn ink(out: &mut String, color: &[f64], stroke: bool) {
    for v in color {
        write!(out, "{v} ").unwrap();
    }
    out.push_str(match (color.len(), stroke) {
        (1, true) => "G\n",
        (1, false) => "g\n",
        (3, true) => "RG\n",
        (3, false) => "rg\n",
        (_, true) => "K\n",
        (_, false) => "k\n",
    });
}
fn draw(out: &mut String, op: &str, points: &[Point]) {
    for [x, y] in points {
        write!(out, "{x} {y} ").unwrap();
    }
    out.push_str(op);
    out.push('\n');
}
fn polyline(out: &mut String, points: &[Point]) {
    for (i, &p) in points.iter().enumerate() {
        draw(out, if i == 0 { "m" } else { "l" }, &[p]);
    }
}
fn ellipse(out: &mut String, at: impl Fn(f64, f64) -> Point) {
    const K: f64 = 0.552_284_749_8;
    draw(out, "m", &[at(1., 0.)]);
    for [a, b, c, d, e, f] in [
        [1., K, K, 1., 0., 1.],
        [-K, 1., -1., K, -1., 0.],
        [-1., -K, -K, -1., 0., -1.],
        [K, -1., 1., -K, 1., 0.],
    ] {
        draw(out, "c", &[at(a, b), at(c, d), at(e, f)]);
    }
}
// Remates de ISO 32000-2, tabla 179. `inside` es el punto contiguo de la línea.
fn ending(out: &mut String, name: &[u8], tip: Point, inside: Point, style: &Style) {
    let [dx, dy] = [tip[0] - inside[0], tip[1] - inside[1]];
    let len = dx.hypot(dy);
    if len == 0. {
        return;
    }
    let r = 3. * style.border.width.max(1.);
    let at = |s: f64, t: f64| {
        [
            tip[0] + r * (s * dx - t * dy) / len,
            tip[1] + r * (s * dy + t * dx) / len,
        ]
    };
    let (points, close): (&[[f64; 2]], bool) = match name {
        b"Square" => (&[[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]], true),
        b"Diamond" => (&[[1., 0.], [0., 1.], [-1., 0.], [0., -1.]], true),
        b"OpenArrow" => (&[[-1.732, 1.], [0., 0.], [-1.732, -1.]], false),
        b"ClosedArrow" => (&[[-1.732, 1.], [0., 0.], [-1.732, -1.]], true),
        b"ROpenArrow" => (&[[1.732, 1.], [0., 0.], [1.732, -1.]], false),
        b"RClosedArrow" => (&[[1.732, 1.], [0., 0.], [1.732, -1.]], true),
        b"Butt" => (&[[0., 1.], [0., -1.]], false),
        b"Slash" => (&[[0.5, 0.866], [-0.5, -0.866]], false),
        b"Circle" => {
            ellipse(out, at);
            return out.push_str(style.paint(true));
        }
        _ => return,
    };
    let points: Vec<_> = points.iter().map(|&[s, t]| at(s, t)).collect();
    polyline(out, &points);
    out.push_str(if close {
        style.paint(true)
    } else if style.line.is_some() {
        "S\n"
    } else {
        "n\n"
    });
}

impl Draw<'_> {
    fn values(&self, v: &Value) -> Result<Vec<f64>> {
        let v = self.doc.resolve(v)?;
        v.array()?
            .iter()
            .map(|n| Ok(self.doc.resolve(n)?.number()?))
            .collect()
    }
    fn points(&self, v: &Value) -> Result<Vec<Point>> {
        Ok(self.values(v)?.as_chunks::<2>().0.to_vec())
    }
    // Cada par de coordenadas genera un operador m o l. Comprobar el
    // presupuesto antes de expandir referencias que repiten la misma lista.
    fn ink_list(&self, out: &mut String, list: &Value) -> Result<()> {
        let list = self.memory.resolve(self.doc, list)?;
        let paths = list.array()?;
        let mut left = self
            .doc
            .options()
            .operations
            .saturating_sub(self.stats.operations);
        for (i, path) in paths.iter().enumerate() {
            if i.is_multiple_of(64) && (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            let values = self.memory.resolve(self.doc, path)?;
            let n = values.array()?.len() / 2;
            left = left
                .checked_sub(n as u64)
                .ok_or(Error::Limit("operaciones"))?;
        }
        for path in paths {
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            let values = self.memory.resolve(self.doc, path)?;
            let (pairs, rest) = values.array()?.as_chunks::<2>();
            for (i, point) in pairs.iter().enumerate() {
                if i.is_multiple_of(4096) && (self.cancelled)() {
                    return Err(Error::Cancelled);
                }
                let x = self.doc.resolve(&point[0])?.number()?;
                let y = self.doc.resolve(&point[1])?.number()?;
                draw(out, if i == 0 { "m" } else { "l" }, &[[x, y]]);
            }
            if let [odd] = rest {
                self.doc.resolve(odd)?.number()?;
            }
        }
        Ok(())
    }
    // Ausente: el valor predeterminado. Una matriz vacía: transparente.
    fn tint(&self, d: &Dict, key: &str, default: Option<&[f64]>) -> Result<Option<Vec<f64>>> {
        let Some(v) = d.opt(key) else {
            return Ok(default.map(<[f64]>::to_vec));
        };
        let color = self.values(v)?;
        match color.len() {
            0 => Ok(None),
            1 | 3 | 4 => Ok(Some(color)),
            _ => Err(Error::Pdf("color")),
        }
    }
    fn border(&self, d: &Dict) -> Result<Border> {
        let mut border = Border {
            width: 1.,
            dash: String::new(),
            underline: false,
        };
        let mut dash = None;
        if let Some(v) = d.opt("BS") {
            let style = self.doc.resolve(v)?;
            let style = style.dict()?;
            if let Some(v) = style.opt("W") {
                border.width = self.doc.resolve(v)?.number()?;
            }
            match style.opt("S").and_then(|v| v.name().ok()) {
                Some(b"D") => {
                    dash = Some(match style.opt("D") {
                        Some(v) => self.values(v)?,
                        None => vec![3.],
                    })
                }
                Some(b"U") => border.underline = true,
                _ => {}
            }
        } else if let Some(v) = d.opt("Border") {
            // Algunos productores escriben [] para un enlace sin borde.
            match self.doc.resolve(v)?.array()? {
                [] => border.width = 0.,
                [_, _, width, rest @ ..] => {
                    border.width = self.doc.resolve(width)?.number()?;
                    dash = rest.first().map(|v| self.values(v)).transpose()?;
                }
                _ => return Err(Error::Pdf("Border")),
            }
        }
        if let Some(dash) = dash
            && dash.iter().all(|v| *v >= 0.)
            && dash.iter().any(|v| *v > 0.)
        {
            for v in dash {
                write!(border.dash, "{v} ").unwrap();
            }
        }
        Ok(border)
    }
    /// Pinta la anotación a partir de sus propias claves. Los tipos que no
    /// tienen dibujo propio, como Popup o Watermark, no dejan marca.
    pub(super) fn markup(&mut self, kind: &[u8], d: &Dict, rect: [f64; 4]) -> Result<()> {
        if !DRAWN.contains(&kind) {
            return Ok(());
        }
        let style = Style {
            border: self.border(d)?,
            line: self.tint(d, "C", Some(&[0.]))?,
            interior: self.tint(d, "IC", None)?,
        };
        let mut out = String::new();
        let width = style.border.width;
        writeln!(out, "{width} w [{}] 0 d", style.border.dash).unwrap();
        for (color, stroke) in [(&style.line, true), (&style.interior, false)] {
            if let Some(color) = color {
                ink(&mut out, color, stroke);
            }
        }
        let mut multiply = false;
        let array = |key| d.opt(key).map(|v| self.points(v)).transpose();
        match kind {
            b"Link" => {
                let [x, y, a, b] = rect;
                if width > 0. && style.line.is_some() {
                    if style.border.underline {
                        polyline(&mut out, &[[x, y], [a, y]]);
                    } else {
                        polyline(&mut out, &[[x, y], [a, y], [a, b], [x, b], [x, y]]);
                    }
                    out.push_str("S\n");
                }
            }
            b"Square" | b"Circle" => {
                // El trazo queda dentro de la figura.
                let [x, y, a, b] = self.inner(d, rect)?;
                let w = width.max(0.) / 2.;
                let (x, y, a, b) = (x + w, y + w, a - w, b - w);
                if x < a && y < b {
                    if kind == b"Square" {
                        polyline(&mut out, &[[x, y], [a, y], [a, b], [x, b]]);
                    } else {
                        ellipse(&mut out, |s, t| {
                            [(x + a + s * (a - x)) / 2., (y + b + t * (b - y)) / 2.]
                        });
                    }
                    out.push_str(style.paint(true));
                }
            }
            b"Line" => {
                if let [p, q] = array("L")?.unwrap_or_default()[..] {
                    self.dimension(&mut out, d, [p, q], &style)?;
                }
            }
            b"Polygon" | b"PolyLine" | b"Ink" => {
                let closed = kind == b"Polygon";
                let mut ends = None;
                if let Some(path) = d.opt("Path") {
                    // Dos coordenadas por recta y seis por curva (PDF 2.0).
                    let path = self.doc.resolve(path)?;
                    for (i, part) in path.array()?.iter().enumerate() {
                        let points = self.points(part)?;
                        match points.len() {
                            1 => draw(&mut out, if i == 0 { "m" } else { "l" }, &points),
                            3 if i > 0 => draw(&mut out, "c", &points),
                            _ => return Err(Error::Pdf("Path")),
                        }
                    }
                } else if kind == b"Ink" {
                    if let Some(list) = d.opt("InkList") {
                        self.ink_list(&mut out, list)?;
                    }
                } else if let Some(points) = array("Vertices")? {
                    polyline(&mut out, &points);
                    if let [a, b, ..] = points[..]
                        && let [.., y, z] = points[..]
                    {
                        ends = Some([a, b, z, y]);
                    }
                }
                // Con un solo punto no hay línea. El operador solo la descarta.
                out.push_str(if closed {
                    style.paint(true)
                } else if style.line.is_some() && width > 0. {
                    "S\n"
                } else {
                    "n\n"
                });
                if let Some([a, b, z, y]) = ends.filter(|_| kind == b"PolyLine") {
                    self.endings(&mut out, d, [(a, b), (z, y)], &style)?;
                }
            }
            b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" => {
                // Un resalte sin color taparía el texto con el negro inicial.
                let color = self.tint(d, "C", (kind != b"Highlight").then_some(&[0.]))?;
                let quads = array("QuadPoints")?.unwrap_or_default();
                if let Some(color) = color {
                    ink(&mut out, &color, false);
                    multiply = kind == b"Highlight";
                    for quad in quads.as_chunks::<4>().0 {
                        text_mark(&mut out, kind, *quad);
                    }
                }
            }
            b"FileAttachment" => clip_icon(&mut out, rect, style.line.as_deref(), d),
            b"FreeText" => self.free_text(&mut out, d, rect, &style)?,
            #[cfg(feature = "fonts")]
            b"Stamp" => self.stamp(&mut out, d, rect)?,
            _ => {}
        }
        let number = |key| -> Result<Option<f32>> {
            let v = d.opt(key).map(|v| self.doc.resolve(v)).transpose()?;
            Ok(v.map(|v| v.number())
                .transpose()?
                .map(|v| v.clamp(0., 1.) as f32))
        };
        let stroke = number("CA")?.unwrap_or(1.);
        let fill = number("ca")?.unwrap_or(stroke);
        let blend = d.opt("BM").and_then(|v| layers::blend(v.name().ok()?).ok());
        let saved = self.state.clone();
        let clip = self.canvas.save_clip();
        self.state.stroke_opacity = stroke;
        self.state.composite.opacity = fill;
        self.state.composite.blend = blend.unwrap_or(if multiply {
            centollo_raster::Blend::Multiply
        } else {
            centollo_raster::Blend::Normal
        });
        let data = std::sync::Arc::new(out.into_bytes());
        let pool = &mut parallel::Pool::default();
        self.feed(&data, 0, &mut vec![], &label_font(), true, pool)?;
        self.path.clear();
        self.state = saved;
        self.canvas.restore_clip(clip)?;
        self.canvas.set_composite(self.state.composite.clone())?;
        Ok(())
    }
    // RD: izquierda, arriba, derecha y abajo.
    fn inner(&self, d: &Dict, [x, y, a, b]: [f64; 4]) -> Result<[f64; 4]> {
        let Some(v) = d.opt("RD") else {
            return Ok([x, y, a, b]);
        };
        let [left, top, right, bottom] = self.doc.resolve(v)?.numbers()?;
        let inner = [x + left, y + bottom, a - right, b - top];
        Ok(if inner[0] < inner[2] && inner[1] < inner[3] {
            inner
        } else {
            [x, y, a, b]
        })
    }
    fn endings(
        &self,
        out: &mut String,
        d: &Dict,
        ends: [(Point, Point); 2],
        style: &Style,
    ) -> Result<()> {
        let Some(v) = d.opt("LE") else { return Ok(()) };
        out.push_str("[] 0 d\n");
        let names = self.doc.resolve(v)?;
        // FreeText da un único nombre para el principio de la llamada.
        let names = match &names {
            Value::Array(a) => a.as_slice(),
            name => std::slice::from_ref(name),
        };
        for (name, (tip, inside)) in names.iter().zip(ends) {
            ending(out, name.name()?, tip, inside, style);
        }
        Ok(())
    }
    // Línea con sus remates y, si es una cota, sus líneas de referencia.
    fn dimension(
        &mut self,
        out: &mut String,
        d: &Dict,
        [p, q]: [Point; 2],
        style: &Style,
    ) -> Result<()> {
        let number = |key| -> Result<f64> {
            let v = d.opt(key).map(|v| self.doc.resolve(v)).transpose()?;
            Ok(v.map(|v| v.number()).transpose()?.unwrap_or(0.))
        };
        let (leader, extension, gap) = (number("LL")?, number("LLE")?, number("LLO")?);
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        let len = dx.hypot(dy);
        if len == 0. || style.line.is_none() || style.border.width <= 0. {
            return Ok(());
        }
        // L da los extremos de las líneas de referencia. Si LL es positivo,
        // salen hacia la derecha de la línea, que queda a la izquierda de L.
        let side = if leader < 0. { 1. } else { -1. };
        let away = |[x, y]: Point, n: f64| [x + side * n * dy / len, y - side * n * dx / len];
        // Sin líneas de referencia, L son los extremos de la propia línea.
        let height = if leader == 0. { 0. } else { leader.abs() + gap };
        if leader != 0. {
            for end in [p, q] {
                polyline(out, &[away(end, gap), away(end, height + extension)]);
            }
        }
        let (p, q) = (away(p, height), away(q, height));
        #[cfg(feature = "fonts")]
        let gap = self.caption(out, d, [p, q], style)?;
        #[cfg(not(feature = "fonts"))]
        let gap: Option<[f64; 2]> = None;
        if let Some([from, to]) = gap {
            let at = |s: f64| [p[0] + s * dx / len, p[1] + s * dy / len];
            polyline(out, &[p, at(from.clamp(0., len))]);
            polyline(out, &[at(to.clamp(0., len)), q]);
        } else {
            polyline(out, &[p, q]);
        }
        out.push_str("S\n");
        self.endings(out, d, [(p, q), (q, p)], style)
    }
    fn free_text(
        &mut self,
        out: &mut String,
        d: &Dict,
        rect: [f64; 4],
        style: &Style,
    ) -> Result<()> {
        // DA da el tamaño y el color, que también usa el borde. C es el fondo.
        let mut size = 0.;
        let mut color = vec![0.];
        if let Some(da) = d.opt("DA") {
            let da = self.doc.resolve(da)?;
            let Value::Bytes(da) = &da else {
                return Err(Error::Pdf("DA"));
            };
            let mut args = vec![];
            for word in da.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty()) {
                match word {
                    b"Tf" => size = args.last().copied().unwrap_or(0.),
                    b"g" | b"rg" | b"k" if matches!(args.len(), 1 | 3 | 4) => color = args.clone(),
                    _ => {
                        let number = std::str::from_utf8(word).ok().and_then(|w| w.parse().ok());
                        if let Some(v) = number.filter(|v: &f64| v.is_finite()) {
                            args.push(v);
                            continue;
                        }
                    }
                }
                args.clear();
            }
        }
        let size = if size > 0. { size } else { 12. };
        let intent = d.opt("IT").and_then(|v| v.name().ok());
        let plain = intent == Some(b"FreeTextTypeWriter")
            && d.opt("BS").is_none()
            && d.opt("Border").is_none();
        let width = if plain {
            0.
        } else {
            style.border.width.max(0.)
        };
        ink(out, &color, true);
        let mut frame = Style {
            border: Border {
                width,
                dash: String::new(),
                underline: false,
            },
            line: Some(color.clone()),
            interior: None,
        };
        if intent == Some(b"FreeTextCallout")
            && let Some(v) = d.opt("CL")
            && let points = self.points(v)?
            && let [a, b, ..] = points[..]
            && width > 0.
        {
            polyline(out, &points);
            out.push_str("S\n");
            self.endings(out, d, [(a, b), (a, b)], &frame)?;
            writeln!(out, "[{}] 0 d", style.border.dash).unwrap();
        }
        frame.interior = d.opt("C").and(style.line.clone());
        if let Some(background) = &frame.interior {
            ink(out, background, false);
        }
        let [x, y, a, b] = self.inner(d, rect)?;
        let w = width / 2.;
        let corners = [
            [x + w, y + w],
            [a - w, y + w],
            [a - w, b - w],
            [x + w, b - w],
        ];
        polyline(out, &corners);
        out.push_str(frame.paint(true));
        ink(out, &color, false);
        #[cfg(feature = "fonts")]
        self.paragraph(out, d, [x + width, y + width, a - width, b - width], size)?;
        #[cfg(not(feature = "fonts"))]
        let _ = size;
        Ok(())
    }
}

// Los vértices van en sentido antihorario desde la base del texto. Muchos
// programas escriben primero el borde superior y luego el inferior, los dos en
// el sentido de la lectura. Se distinguen por la dirección del segundo borde.
fn text_mark(out: &mut String, kind: &[u8], [p, q, r, s]: [Point; 4]) {
    let sub = |a: Point, b: Point| [a[0] - b[0], a[1] - b[1]];
    let (u, v) = (sub(q, p), sub(s, r));
    let [a, b, c, d] = if u[0] * v[0] + u[1] * v[1] > 0. {
        [r, s, q, p]
    } else {
        [p, q, r, s]
    };
    // Punto a una fracción de la anchura y de la altura.
    let at = |x: f64, y: f64| {
        let mix = |a: Point, b: Point, t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
        mix(mix(a, b, x), mix(d, c, x), y)
    };
    let size = |[x, y]: Point| x.hypot(y);
    let (length, height) = (size(sub(b, a)), size(sub(d, a)));
    if !(length > 0. && height > 0.) {
        return;
    }
    let thick = (height / 16.).clamp(0.5, 2.) / height;
    let mut band = |low: f64, high: f64| {
        polyline(out, &[at(0., low), at(1., low), at(1., high), at(0., high)]);
        out.push_str("f\n");
    };
    match kind {
        b"Highlight" => band(0., 1.),
        b"Underline" => band(0., thick),
        b"StrikeOut" => band(0.5 - thick / 2., 0.5 + thick / 2.),
        _ => {
            // Onda con lados a 45 grados, como una franja de grosor constante.
            let wave = height / 12.;
            let n = ((length / wave).round() as usize).clamp(2, 4096);
            let crest = |i: usize, up: f64| {
                let y = if i.is_multiple_of(2) { 0. } else { 1. / 12. };
                at(i as f64 / n as f64, y + up)
            };
            let mut points: Vec<_> = (0..=n).map(|i| crest(i, 0.)).collect();
            points.extend((0..=n).rev().map(|i| crest(i, thick)));
            polyline(out, &points);
            out.push_str("f\n");
        }
    }
}

// Un clip para cualquier adjunto. C es el fondo del icono.
fn clip_icon(out: &mut String, [x, y, a, b]: [f64; 4], color: Option<&[f64]>, d: &Dict) {
    if let Some(color) = color.filter(|_| d.opt("C").is_some()) {
        ink(out, color, false);
        polyline(out, &[[x, y], [a, y], [a, b], [x, b]]);
        out.push_str("f\n");
    }
    let side = (a - x).min(b - y) / 24.;
    let (left, low) = ((x + a) / 2. - 12. * side, (y + b) / 2. - 12. * side);
    writeln!(
        out,
        "q {side} 0 0 {side} {left} {low} cm 0.3 G 1.6 w 1 J [] 0 d \
         16.5 8 m 16.5 16.5 l 16.5 22.5 7.5 22.5 7.5 16.5 c 7.5 6 l \
         7.5 1.5 13.8 1.5 13.8 6 c 13.8 15.5 l 13.8 18 10.4 18 10.4 15.5 c 10.4 8 l S Q"
    )
    .unwrap();
}

/// Recursos con una Helvetica llamada Label para los textos que escribe el motor.
pub(super) fn label_font() -> Dict {
    let name = |v: &[u8]| Value::Name(v.to_vec());
    let font = Dict::from([
        (b"Type".to_vec(), name(b"Font")),
        (b"Subtype".to_vec(), name(b"Type1")),
        (b"BaseFont".to_vec(), name(b"Helvetica")),
        (b"Encoding".to_vec(), name(b"WinAnsiEncoding")),
    ]);
    let fonts = Dict::from([(b"Label".to_vec(), Value::Dict(font))]);
    Dict::from([(b"Font".to_vec(), Value::Dict(fonts))])
}

#[cfg(feature = "fonts")]
mod text {
    use super::*;

    // La fuente local solo cubre WinAnsi. Lo demás se marca con un signo.
    fn encode(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| match c {
                '€' => 0x80,
                '…' => 0x85,
                '‘' => 0x91,
                '’' => 0x92,
                '“' => 0x93,
                '”' => 0x94,
                '•' => 0x95,
                '–' => 0x96,
                '—' => 0x97,
                '™' => 0x99,
                '\t' => b' ',
                c if crate::native::interactive::fields::printable(c) => c as u8,
                _ => b'?',
            })
            .collect()
    }
    fn show(out: &mut String, text: &[u8]) {
        out.push('<');
        for b in text {
            write!(out, "{b:02x}").unwrap();
        }
        out.push_str("> Tj\n");
    }
    impl Draw<'_> {
        // Anchura con tamaño uno. El modo invisible avanza sin pintar.
        fn measure(&mut self, text: &[u8]) -> Result<f64> {
            let res = label_font();
            let saved = self.state.text.clone();
            self.operator(b"BT", &[], &res)?;
            let font = [Value::Name(b"Label".to_vec()), Value::Num(1.)];
            self.operator(b"Tf", &font, &res)?;
            self.operator(b"Tr", &[Value::Num(3.)], &res)?;
            self.operator(b"Tj", &[Value::Bytes(text.to_vec())], &res)?;
            let width = self.state.text.cursor.0[4];
            self.operator(b"ET", &[], &res)?;
            self.state.text = saved;
            Ok(width)
        }
        /// Texto de Contents dentro de una caja, con saltos entre palabras.
        pub(super) fn paragraph(
            &mut self,
            out: &mut String,
            d: &Dict,
            [x, y, a, b]: [f64; 4],
            size: f64,
        ) -> Result<()> {
            let Some(v) = d.opt("Contents") else {
                return Ok(());
            };
            let text = crate::native::interactive::string(&self.doc.resolve(v)?)?;
            let pad = 2.;
            let room = (a - x - 2. * pad) / size;
            if room <= 0. || b <= y {
                return Ok(());
            }
            let space = self.measure(b" ")?;
            let most = ((b - y) / size).ceil() as usize + 1;
            let mut rows: Vec<(Vec<u8>, f64)> = vec![];
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            for line in text.split('\n') {
                let mut row = (vec![], 0.);
                for word in line.split(' ') {
                    let word = encode(word);
                    let width = self.measure(&word)?;
                    if !row.0.is_empty() && row.1 + space + width > room {
                        rows.push(std::mem::take(&mut row));
                    } else if !row.0.is_empty() {
                        row.0.push(b' ');
                        row.1 += space;
                    }
                    row.0.extend(word);
                    row.1 += width;
                    if rows.len() > most {
                        break;
                    }
                }
                rows.push(row);
                // Lo que queda bajo la caja no se ve.
                if rows.len() > most {
                    break;
                }
            }
            let align = match d.opt("Q").map(Value::uint).transpose()? {
                Some(1) => 0.5,
                Some(2) => 1.,
                _ => 0.,
            };
            let (w, h) = (a - x, b - y);
            writeln!(out, "{x} {y} {w} {h} re W n BT /Label {size} Tf").unwrap();
            for (i, (row, width)) in rows.iter().enumerate() {
                let left = x + pad + (room - width) * size * align;
                let base = b - pad - size * (0.8 + 1.15 * i as f64);
                writeln!(out, "1 0 0 1 {left} {base} Tm").unwrap();
                show(out, row);
            }
            out.push_str("ET\n");
            Ok(())
        }
        /// Rótulo de una línea con Cap. Devuelve el tramo que ocupa en ella.
        pub(super) fn caption(
            &mut self,
            out: &mut String,
            d: &Dict,
            [p, q]: [Point; 2],
            style: &Style,
        ) -> Result<Option<[f64; 2]>> {
            const SIZE: f64 = 9.;
            let (true, Some(v)) = (d.opt("Cap") == Some(&Value::Bool(true)), d.opt("Contents"))
            else {
                return Ok(None);
            };
            let text = crate::native::interactive::string(&self.doc.resolve(v)?)?;
            let text = encode(text.lines().next().unwrap_or_default());
            let width = self.measure(&text)? * SIZE;
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let len = dx.hypot(dy);
            // Un rótulo más largo que la línea va encima de ella.
            let top = d.opt("CP").and_then(|v| v.name().ok()) == Some(b"Top") || width + 4. > len;
            let [along, up] = match d.opt("CO") {
                Some(v) => self.doc.resolve(v)?.numbers()?,
                None => [0.; 2],
            };
            let rise = if top {
                style.border.width / 2. + 2.
            } else {
                -0.36 * SIZE
            };
            let (s, t) = (len / 2. - width / 2. + along, rise + up);
            let (cos, sin) = (dx / len, dy / len);
            let [x, y] = [p[0] + s * cos - t * sin, p[1] + s * sin + t * cos];
            if let Some(color) = &style.line {
                ink(out, color, false);
            }
            writeln!(
                out,
                "BT /Label {SIZE} Tf {cos} {sin} {} {cos} {x} {y} Tm",
                -sin
            )
            .unwrap();
            show(out, &text);
            out.push_str("ET\n");
            if let Some(color) = &style.interior {
                ink(out, color, false);
            }
            Ok((!top && up == 0.).then_some([s - 2., s + width + 2.]))
        }
        /// Marco con el nombre del sello, separado en palabras.
        pub(super) fn stamp(
            &mut self,
            out: &mut String,
            d: &Dict,
            [x, y, a, b]: [f64; 4],
        ) -> Result<()> {
            let name = d
                .opt("Name")
                .and_then(|v| v.name().ok())
                .unwrap_or(b"Draft");
            let mut label = String::new();
            for c in String::from_utf8_lossy(name).chars() {
                if c.is_uppercase() && !label.is_empty() {
                    label.push(' ');
                }
                label.extend(c.to_uppercase());
            }
            let color = self.tint(d, "C", Some(&[0.7, 0.1, 0.1]))?;
            let Some(color) = color else { return Ok(()) };
            let label = encode(&label);
            let natural = self.measure(&label)?;
            let (w, h) = (a - x, b - y);
            let line = (w.min(h) * 0.06).max(0.5);
            ink(out, &color, true);
            ink(out, &color, false);
            let (l, t) = (line / 2., line);
            writeln!(out, "{line} w [] 0 d").unwrap();
            writeln!(out, "{} {} {} {} re S", x + l, y + l, w - t, h - t).unwrap();
            if natural > 0. {
                // Cabe a lo ancho sin pasar de dos tercios de la altura.
                let size = (0.86 * w / natural).min(0.66 * h);
                let left = (x + a - natural * size) / 2.;
                let base = (y + b) / 2. - 0.36 * size;
                writeln!(out, "BT /Label {size} Tf {left} {base} Td").unwrap();
                show(out, &label);
                out.push_str("ET\n");
            }
            Ok(())
        }
    }
}
