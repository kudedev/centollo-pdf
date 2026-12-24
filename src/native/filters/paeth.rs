//! Filtro de Paeth de PNG para muestras de un byte.
//!
//! Cada píxel espera al anterior, así que cuenta el número de pasos desde el
//! valor de la izquierda. Con los de arriba y en diagonal fijos, Paeth da el
//! de la izquierda salvo en un intervalo. Sus límites solo dependen de la fila
//! anterior: se calculan antes, de bloque en bloque, y se vectorizan solos.
use std::hint::select_unpredictable as pick;

/// Bytes de un bloque: píxeles completos de uno, tres o cuatro canales.
const BLOCK: usize = 768;

/// Para cada byte, los `wide` valores de la izquierda desde `from` dan otro
/// vecino: `low` los `near` primeros y `high` los demás. Ambos llevan ya
/// sumado el byte filtrado.
struct Cuts {
    from: [u8; BLOCK],
    near: [u8; BLOCK],
    wide: [u8; BLOCK],
    low: [u8; BLOCK],
    high: [u8; BLOCK],
}

impl Cuts {
    const EMPTY: Self = Self {
        from: [0; BLOCK],
        near: [0; BLOCK],
        wide: [0; BLOCK],
        low: [0; BLOCK],
        high: [0; BLOCK],
    };

    /// Las tres tiras tienen la misma longitud, como mucho `BLOCK`.
    #[inline(always)]
    fn fill(&mut self, row: &[u8], up: &[u8], diag: &[u8]) {
        let n = row.len();
        let (up, diag) = (&up[..n], &diag[..n]);
        let (from, near) = (&mut self.from[..n], &mut self.near[..n]);
        let wide = &mut self.wide[..n];
        let (low, high) = (&mut self.low[..n], &mut self.high[..n]);
        for i in 0..n {
            let (b, c, raw) = (up[i], diag[i], row[i]);
            // Con d = |b - c|, el intervalo va de b, sin él, hacia c y mide
            // 3d - 1. Los d + d/2 valores más próximos a b dan b y el resto, c.
            let above = b > c;
            let d = b.abs_diff(c);
            let room = if above { b } else { !b };
            let count = d.saturating_sub(1).saturating_add(d).saturating_add(d);
            let count = count.min(room);
            let same = d.saturating_add(d / 2).min(count);
            let (b_out, c_out) = (b.wrapping_add(raw), c.wrapping_add(raw));
            from[i] = if above {
                b.wrapping_sub(count)
            } else {
                b.wrapping_add(1)
            };
            near[i] = if above { count - same } else { same };
            wide[i] = count;
            low[i] = if above { c_out } else { b_out };
            high[i] = if above { b_out } else { c_out };
        }
    }
}

/// Deshace el filtro de una fila sin su selector. Las dos filas miden lo mismo,
/// un múltiplo de `N`, que divide a `BLOCK`.
pub(super) fn restore<const N: usize>(row: &mut [u8], previous: &[u8]) {
    const { assert!(N > 0 && BLOCK.is_multiple_of(N)) };
    let mut cuts = Cuts::EMPTY;
    let mut left = [0u8; N];
    // Antes del primer píxel todo es cero.
    let mut first = [0u8; BLOCK];
    let shifted = previous.len().min(BLOCK).saturating_sub(N);
    first[N..N + shifted].copy_from_slice(&previous[..shifted]);
    for (k, row) in row.chunks_mut(BLOCK).enumerate() {
        let (at, n) = (k * BLOCK, row.len());
        let diag = if k == 0 {
            &first[..n]
        } else {
            &previous[at - N..at - N + n]
        };
        cuts.fill(row, &previous[at..at + n], diag);
        let from = cuts.from.as_chunks::<N>().0;
        let near = cuts.near.as_chunks::<N>().0;
        let wide = cuts.wide.as_chunks::<N>().0;
        let low = cuts.low.as_chunks::<N>().0;
        let high = cuts.high.as_chunks::<N>().0;
        let sides = from.iter().zip(near).zip(wide).zip(low).zip(high);
        for (p, ((((from, near), wide), low), high)) in
            row.as_chunks_mut::<N>().0.iter_mut().zip(sides)
        {
            for c in 0..N {
                let place = left[c].wrapping_sub(from[c]);
                let same = left[c].wrapping_add(p[c]);
                let inside = pick(place < wide[c], high[c], same);
                left[c] = pick(place < near[c], low[c], inside);
            }
            *p = left;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::nearest;
    use super::*;

    #[test]
    fn cuts_match_the_choice_for_every_neighbor() {
        let mut cuts = Cuts::EMPTY;
        let left: Vec<u8> = (0..=255).collect();
        for up in 0..=255u8 {
            // Un bloque con todas las diagonales a la vez.
            cuts.fill(&[7; 256], &[up; 256], &left);
            for (i, &diag) in left.iter().enumerate() {
                assert!(cuts.near[i] <= cuts.wide[i]);
                for &a in &left {
                    let place = a.wrapping_sub(cuts.from[i]);
                    let got = if place < cuts.near[i] {
                        cuts.low[i]
                    } else if place < cuts.wide[i] {
                        cuts.high[i]
                    } else {
                        a.wrapping_add(7)
                    };
                    let expected = nearest(a, up, diag).wrapping_add(7);
                    assert_eq!(got, expected, "{a} {up} {diag}");
                }
            }
        }
    }

    fn check<const N: usize>() {
        let mut state = 1u32;
        let mut noise = |n: usize, mask: u8| -> Vec<u8> {
            let next = |_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 24) as u8 & mask
            };
            (0..n).map(next).collect()
        };
        let block = BLOCK / N;
        for mask in [255, 3, 0x81] {
            for pixels in [0, 1, 2, block - 1, block, block + 1, 3 * block + 5] {
                let previous = noise(N * pixels, mask);
                let mut row = noise(N * pixels, mask);
                let mut expected = row.clone();
                for i in 0..expected.len() {
                    let [left, diag] = match i.checked_sub(N) {
                        Some(j) => [expected[j], previous[j]],
                        None => [0; 2],
                    };
                    expected[i] = expected[i].wrapping_add(nearest(left, previous[i], diag));
                }
                restore::<N>(&mut row, &previous);
                assert!(row == expected, "{N} canales, {pixels} píxeles");
            }
        }
    }

    #[test]
    fn restored_rows_match_byte_by_byte() {
        check::<1>();
        check::<3>();
        check::<4>();
    }
}
