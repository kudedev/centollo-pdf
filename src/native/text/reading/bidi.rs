//! Aproximación del orden lógico a partir de líneas en orden visual.
//! Se aplica a posiciones ya ordenadas, nunca a la extracción literal.
use super::{Range, TextPage, TextSpan};
use unicode_bidi::{BidiClass, ParagraphBidiInfo, bidi_class};

struct Unit {
    bytes: Range<usize>,
    glyphs: Range<usize>,
}

fn rtl(c: char) -> bool {
    matches!(bidi_class(c), BidiClass::R | BidiClass::AL)
}

impl TextPage {
    pub(super) fn logical(self) -> Self {
        if self.content.is_ascii() || !self.content.chars().any(rtl) {
            return self;
        }
        let mut output = Self::default();
        let mut start = 0;
        let mut i = 0;
        while i < self.glyphs.len() {
            let first = i;
            let mut end = self.glyphs[i].range.end;
            i += 1;
            while i < self.glyphs.len() {
                let r = &self.glyphs[i].range;
                if r.start >= end && self.content[end..r.start].contains('\n') {
                    break;
                }
                end = r.end;
                i += 1;
            }
            let line = self.glyphs[first].range.start;
            output.content.push_str(&self.content[start..line]);
            if self.content[line..end].chars().any(rtl) {
                output.logical_line(&self, first..i);
            } else {
                output.content.push_str(&self.content[line..end]);
                output
                    .glyphs
                    .extend(self.glyphs[first..i].iter().map(|g| TextSpan {
                        range: g.range.clone(),
                        quad: g.quad,
                    }));
            }
            start = end;
        }
        output.content.push_str(&self.content[start..]);
        output
    }

    fn logical_line(&mut self, src: &Self, span: Range<usize>) {
        // Una unidad por glifo, ligadura o sustitución ActualText. Si una
        // marca combinante ocupa otro glifo, se mueve junto con su base.
        let mut units: Vec<Unit> = Vec::new();
        let mut representatives = String::new();
        let mut at = src.glyphs[span.start].range.start;
        for i in span {
            let range = &src.glyphs[i].range;
            if range.start < at {
                if let Some(last) = units.last_mut() {
                    last.glyphs.end = i + 1;
                }
                continue;
            }
            if at < range.start {
                representatives.push(' ');
                units.push(Unit {
                    bytes: at..range.start,
                    glyphs: i..i,
                });
            }
            let ch = src.content[range.clone()].chars().next().unwrap_or(' ');
            if bidi_class(ch) == BidiClass::NSM
                && let Some(last) = units.last_mut()
                && !last.glyphs.is_empty()
            {
                last.bytes.end = range.end;
                last.glyphs.end = i + 1;
            } else {
                representatives.push(ch);
                units.push(Unit {
                    bytes: range.clone(),
                    glyphs: i..i + 1,
                });
            }
            at = range.end;
        }
        let bidi = ParagraphBidiInfo::new(&representatives, None);
        let levels: Vec<_> = representatives
            .char_indices()
            .map(|(i, _)| bidi.levels[i])
            .collect();
        for index in ParagraphBidiInfo::reorder_visual(&levels) {
            let part = &units[index];
            let start = self.content.len();
            self.content.push_str(&src.content[part.bytes.clone()]);
            for g in &src.glyphs[part.glyphs.clone()] {
                let translate = |n: usize| start + (n - part.bytes.start);
                self.glyphs.push(TextSpan {
                    range: translate(g.range.start)..translate(g.range.end),
                    quad: g.quad,
                });
            }
        }
    }
}
