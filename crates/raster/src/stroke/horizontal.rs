use super::*;

// Integral de la semielipse unitaria entre dos alturas normalizadas.
// Así, el remate de un trazo fino conserva su área al promediar cada franja.
fn semicircle(y: f64) -> f64 {
    let v = y.clamp(-1., 1.);
    0.5 * (v * (1. - v * v).sqrt() + v.asin())
}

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
        self.flush();
        let col = rounded(ink);
        for i in start..end {
            let top = lo.max(i as f64);
            let bottom = hi.min((i + 1) as f64);
            let weight = bottom - top;
            if weight <= 0. {
                continue;
            }
            let extra = match cap {
                1 => {
                    let f = |v: f64| semicircle((v / n - y) / ry);
                    rx * ((f(bottom) - f(top)) * ry * n / weight).clamp(0., 1.)
                }
                2 => rx,
                _ => 0.,
            };
            let dst = &mut self.pixels[i * self.width..(i + 1) * self.width];
            for [l, h] in self.clip.0[i].covered() {
                for &[[left, _], [right, _]] in segments {
                    let (left, right) = (left.min(right), left.max(right));
                    let x = l.max(left - extra);
                    let u = h.min(right + extra);
                    if x >= u {
                        continue;
                    }
                    if weight >= 1. {
                        paint(dst, x, u, col);
                        continue;
                    }
                    let first = x.floor() as usize;
                    let last = u.ceil() as usize;
                    for (offset, p) in dst[first..last].iter_mut().enumerate() {
                        let px = (first + offset) as f64;
                        mix(p, col, weight * (u.min(px + 1.) - x.max(px)));
                    }
                }
            }
        }
        true
    }
}
