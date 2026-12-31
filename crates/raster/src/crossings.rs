//! Cruces de un trazado con una subfila y los intervalos que dejan dentro del
//! recorte.
use super::*;

pub(super) type Span = [f64; 2];
#[derive(Clone, PartialEq)]
pub(super) enum Row {
    One(Span),
    Many(Vec<Span>),
}
impl Row {
    // Solo al componer: dos intervalos que caen en la misma columna
    // suman coberturas. Pintarlos por separado oscurece dos veces el fondo.
    pub(super) fn covered(&self) -> impl Iterator<Item = Span> + '_ {
        let mut it = self.spans().iter().copied().filter(|s| s[0] < s[1]);
        let mut current = it.next();
        std::iter::from_fn(move || {
            loop {
                let [a, b] = current.take()?;
                current = it.next();
                if let Some([c, d]) = current
                    && b.floor() == c.floor()
                {
                    let split = b.floor();
                    current = Some([c - (b - a.max(split)), d]);
                    if a < split {
                        return Some([a, split]);
                    }
                } else {
                    return Some([a, b]);
                }
            }
        })
    }
    pub(super) fn spans(&self) -> &[Span] {
        match self {
            Self::One(s) => std::slice::from_ref(s),
            Self::Many(s) => s,
        }
    }
}
#[derive(Default)]
pub(super) struct Crossings {
    pub(super) first: [(f64, i32); 2],
    pub(super) len: usize,
    pub(super) extra: Vec<(f64, i32)>,
}
impl Crossings {
    pub(super) fn push(&mut self, x: f64, sign: i32) {
        if self.len < 2 {
            self.first[self.len] = (x, sign)
        } else {
            if self.len == 2 {
                self.extra.extend_from_slice(&self.first)
            }
            self.extra.push((x, sign))
        }
        self.len += 1;
    }
    #[inline]
    pub(super) fn intersect(&mut self, row: &Row, odd: bool) -> Row {
        self.intersect_in(row, odd, &mut Vec::new())
    }
    #[inline]
    pub(super) fn intersect_in(&mut self, row: &Row, odd: bool, spans: &mut Vec<Span>) -> Row {
        let len = std::mem::take(&mut self.len);
        if len == 0 {
            return Row::One([0.; 2]);
        }
        if len == 2 && odd && self.first[0].1 & 1 == 0 && self.first[1].1 & 1 == 0 {
            return Row::One([0.; 2]);
        }
        if len == 2
            && let Row::One([l, r]) = *row
        {
            let a = self.first[0].0;
            let b = self.first[1].0;
            return Row::One([l.max(a.min(b)), r.min(a.max(b))]);
        }
        self.intersect_many(row, odd, spans, len)
    }
    pub(super) fn sorted(&mut self, len: usize) -> &[(f64, i32)] {
        let edges = if len <= 2 {
            &mut self.first[..len]
        } else {
            &mut self.extra[..]
        };
        order(edges);
        edges
    }
    fn intersect_many(&mut self, row: &Row, odd: bool, spans: &mut Vec<Span>, len: usize) -> Row {
        let edges = self.sorted(len);
        let (mut winding, mut start, mut index) = (0i32, 0f64, 0usize);
        spans.clear();
        let clip = row.spans();
        for &(x, n) in edges.iter() {
            let before = winding;
            winding = if odd { winding ^ (n & 1) } else { winding + n };
            if before == 0 {
                start = x
            }
            if winding == 0 && start < x {
                while index < clip.len() && clip[index][1] <= start {
                    index += 1
                }
                for &[lo, hi] in &clip[index..] {
                    if lo >= x {
                        break;
                    }
                    let a = start.max(lo);
                    let b = x.min(hi);
                    if a < b {
                        spans.push([a, b])
                    }
                }
            }
        }
        self.extra.clear();
        match spans.as_slice() {
            [] => Row::One([0.; 2]),
            [s] => Row::One(*s),
            _ => Row::Many(std::mem::take(spans)),
        }
    }
}

/// Ordena los cruces de una fila. Los de un texto o un trazo llegan casi en
/// orden y a cada uno le bastan unos pocos pasos. Los demás, como siempre.
fn order(edges: &mut [(f64, i32)]) {
    let mut left = 64 + 2 * edges.len();
    for i in 1..edges.len() {
        let edge = edges[i];
        let mut place = i;
        while place > 0 && edges[place - 1].0 > edge.0 {
            edges[place] = edges[place - 1];
            place -= 1;
        }
        edges[place] = edge;
        match left.checked_sub(i - place) {
            Some(rest) => left = rest,
            None => return edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0)),
        }
    }
}

impl Canvas {
    pub(super) fn crossings(&mut self, path: &Path) -> Result<()> {
        self.crossings_in(path, self.clip.1.clone())
    }
    pub(super) fn crossings_in(&mut self, path: &Path, band: std::ops::Range<usize>) -> Result<()> {
        if self.rows.is_empty() {
            self.rows
                .resize_with(self.height * self.samples, Crossings::default);
        }
        self.active = batch::scan(
            path,
            self.samples,
            self.samples,
            self.height,
            &band,
            0,
            batch::CROSSINGS,
            &mut self.rows,
        )?;
        Ok(())
    }
}
