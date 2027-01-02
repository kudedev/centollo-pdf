//! Búsqueda en Unicode y selección sobre los cuadriláteros del documento.
use super::{Error, Point, Result, TextPage, TextSpan};
use crate::limits;
use std::ops::Range;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub ignore_accents: bool,
    pub whole_words: bool,
}

// Solo se guardan las excepciones al desplazamiento lineal de bytes.
// Un acento descompuesto, una ligadura o un espacio de varias líneas se
// seleccionan completos, incluso si se busca solo una parte de su expansión.
struct Segment {
    folded: Range<u32>,
    original: Range<u32>,
}

/// Índice normalizado reutilizable para consultas con las mismas opciones.
pub struct SearchIndex {
    options: SearchOptions,
    text: String,
    segments: Vec<Segment>,
}

impl SearchIndex {
    fn build(src: &str, options: SearchOptions) -> Result<Self> {
        if src.len() > limits::TEXT {
            return Err(Error::Limit("texto de búsqueda"));
        }
        let mut out = Self {
            options,
            text: String::new(),
            segments: Vec::new(),
        };
        let mut space = false;
        for (start, cluster) in src.grapheme_indices(true) {
            let from = out.text.len();
            let end = start + cluster.len();
            let blank = cluster.chars().all(char::is_whitespace);
            if blank {
                if space {
                    out.segments.last_mut().ok_or(Error::Render)?.original.end = end as u32;
                    continue;
                }
                out.text.push(' ');
            } else if cluster.len() == 1 {
                let b = cluster.as_bytes()[0];
                out.text.push(char::from(if options.case_sensitive {
                    b
                } else {
                    b.to_ascii_lowercase()
                }));
            } else {
                let append = |ch: char| {
                    if options.case_sensitive {
                        out.text.push(ch);
                    } else {
                        match ch {
                            'ß' | 'ẞ' => out.text.push_str("ss"),
                            'ς' => out.text.push('σ'),
                            _ => out.text.extend(ch.to_lowercase()),
                        }
                    }
                };
                if options.ignore_accents {
                    cluster
                        .nfkd()
                        .filter(|&c| !is_combining_mark(c) && c != 'ـ')
                        .for_each(append);
                } else {
                    cluster.nfkc().for_each(append);
                }
            }
            space = blank;
            let to = out.text.len();
            if to > limits::TEXT {
                return Err(Error::Limit("texto normalizado"));
            }
            if blank || cluster.len() > 1 {
                if out.segments.len() >= 1_000_000 {
                    return Err(Error::Limit("índice de búsqueda"));
                }
                out.segments.push(Segment {
                    folded: from as u32..to as u32,
                    original: start as u32..end as u32,
                });
            }
        }
        Ok(out)
    }

    fn offset(&self, byte: usize, end: bool) -> usize {
        let n = self
            .segments
            .partition_point(|s| s.folded.start as usize <= byte);
        if n == 0 {
            return byte + usize::from(end);
        }
        let last = &self.segments[n - 1];
        if byte < last.folded.end as usize {
            (if end {
                last.original.end
            } else {
                last.original.start
            }) as usize
        } else {
            last.original.end as usize + (byte - last.folded.end as usize) + usize::from(end)
        }
    }
}

impl TextPage {
    /// Busca con normalización de compatibilidad y espacios equivalentes.
    /// Los resultados son intervalos UTF-8 del contenido original.
    pub fn find_with_options(
        &self,
        query: &str,
        options: SearchOptions,
    ) -> Result<Vec<Range<usize>>> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        self.search_index(options)?.find(query)
    }

    pub fn search_index(&self, options: SearchOptions) -> Result<SearchIndex> {
        SearchIndex::build(&self.content, options)
    }
}

impl SearchIndex {
    pub fn find(&self, query: &str) -> Result<Vec<Range<usize>>> {
        let options = self.options;
        let needle = Self::build(query, options)?.text;
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let mut boundaries = self
            .text
            .split_word_bound_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(self.text.len()))
            .peekable();
        let mut is_boundary = |i| {
            while boundaries.next_if(|&offset| offset < i).is_some() {}
            boundaries.peek() == Some(&i)
        };
        let mut hits = Vec::new();
        for (i, s) in self.text.match_indices(&needle) {
            if options.whole_words && (!is_boundary(i) || !is_boundary(i + s.len())) {
                continue;
            }
            let hit = self.offset(i, false)..self.offset(i + s.len() - 1, true);
            if hits.last() != Some(&hit) {
                if hits.len() >= 500_000 {
                    return Err(Error::Limit("resultados de búsqueda"));
                }
                hits.push(hit);
            }
        }
        Ok(hits)
    }
}

impl TextPage {
    /// Busca el glifo más próximo en coordenadas de página, con tolerancia en puntos.
    pub fn hit_test(&self, point: Point, tolerance: f64) -> Option<&TextSpan> {
        if !point.iter().all(|v| v.is_finite()) || !tolerance.is_finite() || tolerance < 0. {
            return None;
        }
        let mut best = None;
        let mut distance = tolerance;
        for glyph in &self.glyphs {
            if glyph.range.is_empty() {
                continue;
            }
            let d = distance_to_quad(point, &glyph.quad);
            if d <= distance && (best.is_none() || d < distance) {
                best = Some(glyph);
                if d == 0. {
                    break;
                }
                distance = d;
            }
        }
        best
    }

    /// Incluye los dos extremos del arrastre y admite selección en sentido inverso.
    pub fn selection_between(
        &self,
        anchor: Point,
        focus: Point,
        tolerance: f64,
    ) -> Option<Range<usize>> {
        let a = &self.hit_test(anchor, tolerance)?.range;
        let b = &self.hit_test(focus, tolerance)?.range;
        Some(a.start.min(b.start)..a.end.max(b.end))
    }
}

fn distance_to_quad([x, y]: Point, quad: &[Point; 4]) -> f64 {
    let (mut positive, mut negative) = (false, false);
    let mut min = f64::INFINITY;
    for i in 0..4 {
        let [a, b] = quad[i];
        let [c, d] = quad[(i + 1) % 4];
        let (u, v) = (c - a, d - b);
        let side = u * (y - b) - v * (x - a);
        positive |= side > 0.;
        negative |= side < 0.;
        let norm = u * u + v * v;
        let t = if norm == 0. {
            0.
        } else {
            ((u * (x - a) + v * (y - b)) / norm).clamp(0., 1.)
        };
        min = min.min((x - a - t * u).hypot(y - b - t * v));
    }
    if positive != negative { 0. } else { min }
}
