//! En read-fonts 0.47, setcurrentpoint al final de flex devuelve el punto
//! local del acento y se pierde la traslación de seac. Comprobar el contorno
//! contra el acento de la propia fuente antes de reponer el desplazamiento.
//! Retirar este adaptador cuando el intérprete conserve el origen de seac.
use super::{GlyphId, Outline};
use skrifa::raw::{
    model::Error,
    ps::{
        charstring::{
            self, CharstringContext, CharstringKind, CommandSink, NopFilterSink, TransformSink,
        },
        type1::Type1Font,
    },
    types::Fixed,
};
use std::cell::Cell;

type Point = [Fixed; 2];

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

impl Step {
    fn shift(self, [dx, dy]: Point) -> Self {
        let add = |[x, y]: Point| [x.wrapping_add(dx), y.wrapping_add(dy)];
        match self {
            Self::Move(p) => Self::Move(add(p)),
            Self::Line(p) => Self::Line(add(p)),
            Self::Curve(p, q, r) => Self::Curve(add(p), add(q), add(r)),
            Self::Close => Self::Close,
        }
    }
    fn emit(self, out: &mut dyn CommandSink) {
        match self {
            Self::Move([x, y]) => out.move_to(x, y),
            Self::Line([x, y]) => out.line_to(x, y),
            Self::Curve([a, b], [c, d], [x, y]) => out.curve_to(a, b, c, d, x, y),
            Self::Close => out.close(),
        }
    }
}

struct Components<'a> {
    out: &'a mut dyn CommandSink,
    component: u8,
    accent: Vec<Step>,
}
impl Components<'_> {
    fn flush(&mut self) {
        for step in self.accent.drain(..) {
            step.emit(self.out);
        }
    }

    fn push(&mut self, step: Step) {
        if self.component == 2 && !(self.accent.is_empty() && step == Step::Close) {
            if self.accent.len() < 512 {
                self.accent.push(step);
                return;
            }
            // Un acento demasiado largo sigue el camino normal.
            self.flush();
            self.component = 3;
        }
        step.emit(self.out);
    }
}
impl CommandSink for Components<'_> {
    // El intérprete separa así los dos componentes de seac.
    fn clear_hints(&mut self) {
        // Un programa defectuoso puede repetir seac en un mismo glifo.
        self.flush();
        self.component = self.component.saturating_add(1);
    }
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.push(Step::Move([x, y]));
    }
    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.push(Step::Line([x, y]));
    }
    fn curve_to(&mut self, a: Fixed, b: Fixed, c: Fixed, d: Fixed, x: Fixed, y: Fixed) {
        self.push(Step::Curve([a, b], [c, d], [x, y]));
    }
    fn close(&mut self) {
        self.push(Step::Close);
    }
}

// Limitar también las subrutinas que se ejecutan al cotejar los acentos.
struct Probe<'a> {
    font: &'a Type1Font,
    remaining: Cell<usize>,
    flex: Cell<bool>,
}
impl Probe<'_> {
    fn visit(&self, data: &[u8]) -> Result<(), Error> {
        self.remaining.set(
            self.remaining
                .get()
                .checked_sub(data.len())
                .ok_or(Error::LimitExceeded)?,
        );
        // Final de flex, en línea o en una subrutina. Los dos pop pasan
        // las coordenadas de callothersubr a setcurrentpoint.
        const END: [u8; 8] = [12, 16, 12, 17, 12, 17, 12, 33];
        if data.windows(END.len()).any(|part| part == END) {
            self.flex.set(true);
        }
        Ok(())
    }
}
impl CharstringContext for Probe<'_> {
    fn kind(&self) -> CharstringKind {
        CharstringKind::Type1
    }
    fn subr(&self, index: i32) -> Result<&[u8], Error> {
        let data = self.font.subr(index)?;
        self.visit(data)?;
        Ok(data)
    }
    fn global_subr(&self, _: i32) -> Result<&[u8], Error> {
        Err(Error::InvalidOperation)
    }
    fn seac_components(&self, _: i32, _: i32) -> Result<[&[u8]; 2], Error> {
        Err(Error::InvalidOperation)
    }
}

fn repair(font: &Type1Font, accent: &mut [Step]) {
    use Step::{Curve, Move};
    let Some(&Move([x, y])) = accent.first() else {
        return;
    };
    if !accent
        .windows(3)
        .any(|s| matches!(s, [Curve(..), Curve(..), _]))
    {
        return;
    }
    let probe = Probe {
        font,
        remaining: Cell::new(32 << 10),
        flex: Cell::new(false),
    };
    let mut reference = Components {
        out: &mut charstring::NullSink,
        component: 2,
        accent: Vec::new(),
    };
    // Acentos de StandardEncoding, independiente de la codificación PDF.
    for code in 193..=207 {
        let Ok([_, data]) = font.seac_components(code, code) else {
            continue;
        };
        probe.flex.set(false);
        if probe.visit(data).is_err() {
            continue;
        }
        reference.component = 2;
        reference.accent.clear();
        if charstring::evaluate(&probe, None, data, &mut reference).is_err() || !probe.flex.get() {
            continue;
        }
        let other = &reference.accent;
        let Some(&Move([u, v])) = other.first() else {
            continue;
        };
        if other.len() != accent.len() {
            continue;
        }
        let by = [x.wrapping_sub(u), y.wrapping_sub(v)];
        let Some(i) = accent
            .iter()
            .zip(other)
            .position(|(&a, &b)| a != b.shift(by))
        else {
            return;
        };
        // Solo aceptar el salto exacto del sistema de la letra al del acento
        // tras dos curvas. Deben coincidir también todos los puntos restantes.
        let mut end = i;
        while end > 0 && accent[end - 1] == Step::Close {
            end -= 1;
        }
        if matches!(accent[..end], [.., Curve(..), Curve(..)]) && accent[i..] == other[i..] {
            for op in &mut accent[i..] {
                *op = op.shift(by);
            }
            return;
        }
    }
}

pub(super) fn draw(
    font: &Type1Font,
    id: GlyphId,
    ppem: Option<f32>,
    outline: &mut Outline,
) -> Result<(), Error> {
    let transform = font
        .subfont(0)
        .ok_or(Error::Malformed)?
        .transform(ppem, font.upem());
    let mut filter = NopFilterSink::new(outline);
    let mut out = TransformSink::new(&mut filter, transform);
    let mut parts = Components {
        out: &mut out,
        component: 0,
        accent: Vec::new(),
    };
    font.evaluate_charstring(id, &mut parts)?;
    repair(font, &mut parts.accent);
    parts.flush();
    out.finish();
    Ok(())
}
