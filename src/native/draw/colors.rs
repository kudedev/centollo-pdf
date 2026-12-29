//! El color del relleno y del trazo en el estado gráfico. Los espacios de
//! color están en `color`.
use super::*;
use crate::native::color::{Intent, paint};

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
            if let Some(space) = space
                && let Some(profile) = space.profile()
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
        if let Some(space) = space
            && let Some(profile) = space.profile()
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
