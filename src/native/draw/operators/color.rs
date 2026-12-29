//! Color de relleno y de trazo: espacios, componentes y patrones.
use super::*;
// `color` es aquí la familia de operadores de color, no el módulo del motor.
use crate::native::color::{Space, paint, select};

impl Draw<'_> {
    /// `scn` y `SCN` con un nombre: elige un patrón, con sus componentes si el
    /// patrón no trae color.
    pub(super) fn pattern_color(&mut self, op: &[u8], a: &[Value], res: &Dict) -> Result<()> {
        let stroke = op == b"SCN";
        let (name, args) = a.split_last().ok_or(Error::Pdf("patrón"))?;
        let patterns = self.memory.resolve(self.doc, res.req("Pattern")?)?;
        let pattern = patterns
            .dict()?
            .get(name.name()?)
            .ok_or(Error::Pdf("patrón"))?;
        let mut pattern = patterns::Pattern::new(pattern, self.base);
        let space = if stroke {
            self.state.stroke_space.clone()
        } else {
            self.state.fill_space.clone()
        };
        let channels = space.as_ref().and_then(Space::pattern_channels);
        // Un patrón con color propio no usa el espacio que lo acompaña.
        let colored = channels.is_some()
            && (args.is_empty() || self.tolerant())
            && pattern.colored(self.doc)?;
        if !colored && args.len() != channels.unwrap_or(0) {
            return Err(Error::Pdf("componentes del patrón"));
        }
        if channels.is_some() && !colored {
            pattern.stencil = true;
            if self.recorded.is_some() {
                return Err(patterns::FALLBACK);
            }
            let value = pattern.value(self.doc)?;
            let dict = value.dict()?;
            if dict.req("PatternType")?.uint()? != 1 || dict.req("PaintType")?.uint()? != 2 {
                return Err(Error::Pdf("tipo de pintura del patrón"));
            }
            let color = paint(
                space.as_ref().map_or(&None, Space::underlying),
                args,
                self.stats,
                self.doc.options().calculations,
            )?;
            if stroke {
                self.state.stroke = color;
            } else {
                self.state.fill = color;
            }
        }
        if stroke {
            self.state.stroke_pattern = Some(pattern);
        } else {
            self.state.pattern = Some(pattern);
        }
        Ok(())
    }
    /// `rg`, `g`, `k`, `sc` y `scn`: color de relleno. Los tres primeros eligen
    /// además el espacio.
    pub(super) fn fill_color(&mut self, op: &[u8], a: &[Value], res: &Dict) -> Result<()> {
        if !matches!(op, b"sc" | b"scn") {
            self.state.fill_space = if res.opt("ColorSpace").is_some() {
                let key: &[u8] = match op {
                    b"g" | b"G" => b"DeviceGray",
                    b"rg" | b"RG" => b"DeviceRGB",
                    _ => b"DeviceCMYK",
                };
                select(self.doc, res, key, self.stats, &mut self.last_profile)?.0
            } else {
                None
            };
        }
        self.state.overprint.fill_ink = layers::ProcessInk::select(a, &self.state.fill_space)?;
        self.state.overprint.fill_black =
            self.state.fill_space.is_none() && a.len() == 4 && a[3].number()? >= 1.;
        self.state.fill =
            self.state
                .ink_color(false, a, self.stats, self.doc.options().calculations)?;
        self.state.pattern = None;
        Ok(())
    }
    /// `RG`, `G`, `K`, `SC` y `SCN`: lo mismo para el trazo.
    pub(super) fn stroke_color(&mut self, op: &[u8], a: &[Value], res: &Dict) -> Result<()> {
        if !matches!(op, b"SC" | b"SCN") {
            self.state.stroke_space = if res.opt("ColorSpace").is_some() {
                let key: &[u8] = match op {
                    b"g" | b"G" => b"DeviceGray",
                    b"rg" | b"RG" => b"DeviceRGB",
                    _ => b"DeviceCMYK",
                };
                select(self.doc, res, key, self.stats, &mut self.last_profile)?.0
            } else {
                None
            };
        }
        self.state.overprint.stroke_ink = layers::ProcessInk::select(a, &self.state.stroke_space)?;
        self.state.overprint.stroke_black =
            self.state.stroke_space.is_none() && a.len() == 4 && a[3].number()? >= 1.;
        self.state.stroke =
            self.state
                .ink_color(true, a, self.stats, self.doc.options().calculations)?;
        self.state.stroke_pattern = None;
        Ok(())
    }
    /// `cs` y `CS`: elige el espacio y deja su color inicial.
    pub(super) fn color_space(&mut self, op: &[u8], a: &[Value], res: &Dict) -> Result<()> {
        let key = only(a)?.name()?;
        let (space, c, black_ink) = if key == b"Pattern" {
            (None, [0.; 3], false)
        } else {
            select(self.doc, res, key, self.stats, &mut self.last_profile)?
        };
        #[cfg(feature = "icc")]
        {
            self.state.icc_samples[usize::from(op == b"CS")] = [0; 4];
        }
        #[cfg(feature = "icc")]
        let c = match &space {
            Some(s) => s.initial(self.state.intent, c)?,
            None => c,
        };
        if op == b"cs" {
            self.state.pattern = None;
            self.state.fill_space = space;
            self.state.overprint.fill_ink = self
                .state
                .fill_space
                .as_ref()
                .and_then(|s| s.process(None))
                .map(layers::ProcessInk::Color);
            self.state.overprint.fill_black = black_ink;
            self.state.fill = c;
        } else {
            self.state.stroke_pattern = None;
            self.state.stroke_space = space;
            self.state.overprint.stroke_ink = self
                .state
                .stroke_space
                .as_ref()
                .and_then(|s| s.process(None))
                .map(layers::ProcessInk::Color);
            self.state.overprint.stroke_black = black_ink;
            self.state.stroke = c;
        }
        Ok(())
    }
}
