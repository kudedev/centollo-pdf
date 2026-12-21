//! Contenido vectorial de página y enlaces. Las coordenadas se expresan
//! en la vista inicial de la página, antes de cualquier nuevo giro.
use super::super::{interactive::bounds, pages::Page};
use super::*;
use std::io::Write;

type Point = [f64; 2];
type Rect = [f64; 4];
type Color = [u8; 3];

pub(super) enum Drawing {
    #[cfg(feature = "fonts")]
    Glyphs(glyphs::Run),
    Line(Point, Point, f64, Color),
    Rectangle(Rect, Option<(f64, Color)>, Option<Color>),
    #[cfg(feature = "fonts")]
    Text(Point, String, f64, Color),
}

pub(super) enum Link {
    Page(Id),
    Url(String),
}

fn point(p: Point) -> bool {
    p.iter().all(|n| n.is_finite() && n.abs() <= 1.1e9)
}
fn positive(n: f64) -> bool {
    n > 0. && n <= 1.1e9
}

impl Editor {
    pub fn draw_line(
        &mut self,
        n: usize,
        from: Point,
        to: Point,
        width: f64,
        color: Color,
    ) -> Result<()> {
        if !point(from) || !point(to) || from == to || !positive(width) {
            return Err(Error::Size);
        }
        self.page_change(n, Mark::Draw(Drawing::Line(from, to, width, color)))
    }
    /// Contorno opcional (grosor, color) y relleno opcional en sRGB.
    pub fn draw_rect(
        &mut self,
        n: usize,
        rect: Rect,
        stroke: Option<(f64, Color)>,
        fill: Option<Color>,
    ) -> Result<()> {
        if !marks::valid(rect)
            || (stroke.is_none() && fill.is_none())
            || stroke.is_some_and(|(w, _)| !positive(w))
        {
            return Err(Error::Size);
        }
        self.page_change(n, Mark::Draw(Drawing::Rectangle(rect, stroke, fill)))
    }
    /// Texto de página seleccionable. El punto indica el inicio de la línea base.
    #[cfg(feature = "fonts")]
    pub fn draw_text(
        &mut self,
        n: usize,
        baseline: Point,
        text: &str,
        size: f64,
        color: Color,
    ) -> Result<()> {
        if !point(baseline) || !(0.01..=4096.).contains(&size) {
            return Err(Error::Size);
        }
        if text.is_empty()
            || text.len() > 4096
            || !text
                .chars()
                .all(super::super::interactive::fields::printable)
        {
            return Err(Error::Unsupported("texto de página"));
        }
        self.page_change(
            n,
            Mark::Draw(Drawing::Text(baseline, text.to_owned(), size, color)),
        )
    }
    pub fn link_to_page(&mut self, n: usize, rect: Rect, target: usize) -> Result<()> {
        if !marks::valid(rect) {
            return Err(Error::Size);
        }
        let id = self.view.page(target)?.id;
        self.page_change(n, Mark::Link(rect, Link::Page(id)))
    }
    /// Registra una URL HTTP o HTTPS como anotación sin visitar el destino.
    pub fn link_to_url(&mut self, n: usize, rect: Rect, url: &str) -> Result<()> {
        if !marks::valid(rect) {
            return Err(Error::Size);
        }
        let address = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .ok_or(Error::Pdf("esquema de enlace"))?;
        if address.is_empty()
            || address.starts_with(['/', '?', '#'])
            || url.len() > 4096
            || !url.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Error::Pdf("URL de enlace"));
        }
        self.page_change(n, Mark::Link(rect, Link::Url(url.to_owned())))
    }
}

impl Revision<'_> {
    pub(super) fn link(
        &mut self,
        page: Id,
        inv: Matrix,
        [x, y, w, h]: Rect,
        link: &Link,
    ) -> Result<Id> {
        let mut d = dict([
            ("Type", name("Annot")),
            ("Subtype", name("Link")),
            ("P", Value::Ref(page)),
            ("Rect", numbers(bounds(inv, [x, y, x + w, y + h]))),
            ("Border", numbers([0.; 3])),
            ("F", number(4)),
        ]);
        match link {
            Link::Page(target) => put(
                &mut d,
                "Dest",
                Value::Array(vec![Value::Ref(*target), name("Fit")]),
            ),
            Link::Url(url) => put(
                &mut d,
                "A",
                Value::Dict(dict([("S", name("URI")), ("URI", string(url))])),
            ),
        }
        self.add(d, None)
    }

    pub(super) fn draw_commands(
        &mut self,
        page: &mut Page,
        draw: &Drawing,
        ops: &mut Vec<u8>,
    ) -> Result<bool> {
        let Matrix([a, b, c, d, e, f]) = page.matrix.inverse().ok_or(Error::Size)?;
        writeln!(ops, "q {a} {b} {c} {d} {e} {f} cm")?;
        let color = |rgb: Color| rgb.map(|c| f64::from(c) / 255.);
        let changed = match draw {
            #[cfg(feature = "fonts")]
            Drawing::Glyphs(run) => {
                run.write(self, page, ops)?;
                true
            }
            Drawing::Line([x, y], [u, v], width, ink) => {
                let [r, g, b] = color(*ink);
                writeln!(ops, "{r} {g} {b} RG {width} w {x} {y} m {u} {v} l S")?;
                false
            }
            Drawing::Rectangle([x, y, w, h], stroke, fill) => {
                if let Some((width, ink)) = stroke {
                    let [r, g, b] = color(*ink);
                    writeln!(ops, "{r} {g} {b} RG {width} w")?;
                }
                if let Some(ink) = fill {
                    let [r, g, b] = color(*ink);
                    writeln!(ops, "{r} {g} {b} rg")?;
                }
                let paint = match (stroke, fill) {
                    (Some(_), Some(_)) => "B",
                    (None, _) => "f",
                    _ => "S",
                };
                writeln!(ops, "{x} {y} {w} {h} re {paint}")?;
                false
            }
            #[cfg(feature = "fonts")]
            Drawing::Text([x, y], text, size, ink) => {
                let font = self.font()?;
                let mut fonts = match page.resources.opt("Font") {
                    Some(v) => self.document.resolve(v)?.dict()?.clone(),
                    None => Dict::new(),
                };
                let mut idx = 0;
                let label = loop {
                    let key = format!("CenText{idx}");
                    if fonts.opt(&key).is_none_or(|v| *v == Value::Ref(font)) {
                        break key;
                    }
                    idx += 1;
                };
                put(&mut fonts, &label, Value::Ref(font));
                put(&mut page.resources, "Font", Value::Dict(fonts));
                let [r, g, b] = color(*ink);
                write!(
                    ops,
                    "{r} {g} {b} rg BT /{label} {size} Tf 1 0 0 -1 {x} {y} Tm "
                )?;
                encode::value(ops, &Value::Bytes(text.chars().map(|c| c as u8).collect()))?;
                ops.extend_from_slice(b" Tj ET\n");
                true
            }
        };
        ops.extend_from_slice(b"Q\n");
        Ok(changed)
    }
}
