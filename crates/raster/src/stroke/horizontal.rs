use super::*;

impl Canvas {
    // Un barrido por centros de muestra puede saltarse una línea horizontal
    // entera. Integrar su espesor en cada subfila y recortar en X como en fill.
    pub(super) fn horizontal(
        &mut self,
        segment: [Point; 2],
        m: Matrix,
        r: f64,
        cap: u8,
        ink: Ink,
    ) -> bool {
        self.horizontal_row(std::slice::from_ref(&segment), m, r, cap, ink)
    }

    // Los segmentos horizontales con la misma ordenada comparten los
    // límites de subfila y la integral de sus remates. Mantener el orden
    // de los trazos dentro de cada subfila, incluso cuando se solapan.
    pub(super) fn horizontal_row(
        &mut self,
        segments: &[[Point; 2]],
        m: Matrix,
        r: f64,
        cap: u8,
        ink: Ink,
    ) -> bool {
        let [[x, y], [u, _]] = segments[0];
        let [a, b, c, d, ..] = m.0;
        if !((b == 0. && c == 0.) || (a == 0. && d == 0.)) {
            return false;
        }
        let (rx, ry) = (r * (a.abs() + c.abs()), r * (b.abs() + d.abs()));
        // La aproximación por la anchura media de cada remate solo es
        // adecuada a escala subpíxel. En trazos gruesos usar el contorno.
        if !(rx.is_finite() && ry.is_finite() && ry > 0.) || (cap == 1 && rx.max(ry) > 1.) {
            return false;
        }
        let n = self.samples as f64;
        let lo = (y - ry) * n;
        let hi = (y + ry) * n;
        let start = (lo.floor() as usize).max(self.clip.1.start);
        let end = (hi.ceil() as usize).min(self.clip.1.end);
        if start >= end
            || (segments.len() == 1 && (x.max(u) + rx <= 0. || x.min(u) - rx >= self.width as f64))
        {
            return true;
        }
        let rule = queue::Rule {
            segments: segments
                .iter()
                .map(|[[a, _], [b, _]]| [a.min(*b), a.max(*b)])
                .collect(),
            edges: [lo, hi],
            y,
            radius: [rx, ry],
            cap,
            samples: n,
        };
        let color = rounded(ink);
        let Some(rule) = self.postpone_rule(rule, start..end, color) else {
            return true;
        };
        self.flush();
        for i in start..end {
            let row = &mut self.pixels[i * self.width..(i + 1) * self.width];
            rule.draw(i, &self.clip.0[i], |span, weight| {
                queue::shade(row, span, color, weight)
            });
        }
        true
    }
}
