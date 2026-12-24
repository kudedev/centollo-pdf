//! Lectura de marcas sueltas a partir de sus operadores.
use centollo_raster::{Matrix, Speck, Specks};
use centollo_syntax::{Cursor, space};

/// Qué operadores pintan con el color de la serie.
#[derive(Clone, Copy, PartialEq)]
pub struct Kinds {
    pub strokes: bool,
    pub fills: bool,
    /// Los trazos no acaban en redondo. Sin longitud no pintan nada
    /// (ISO 32000-2, 8.5.3.2).
    pub silent: bool,
}
/// Marca en coordenadas de la superficie.
enum Shape {
    Nothing,
    Dot([f64; 2]),
    Rect([f64; 2], [f64; 2]),
}
/// Marcas que se leen antes de situarlas.
const GROUP: usize = 256;
/// Grupo de marcas leídas. Su orden no importa.
pub struct Group {
    dots: [[f64; 2]; GROUP],
    rects: [[[f64; 2]; 2]; GROUP],
    used: [usize; 2],
    /// Operadores de todas.
    pub count: u64,
}
impl Default for Group {
    fn default() -> Self {
        Self {
            dots: [[0.; 2]; GROUP],
            rects: [[[0.; 2]; 2]; GROUP],
            used: [0; 2],
            count: 0,
        }
    }
}
impl Group {
    /// Añade a `list` las que aún no estén tapadas en la máscara.
    pub fn place(&self, mask: &Specks, list: &mut Vec<Speck>) {
        mask.place_dots(&self.dots[..self.used[0]], list);
        for &[p, q] in &self.rects[..self.used[1]] {
            list.extend(mask.rect(p, q).filter(|&speck| !mask.covered(speck)));
        }
    }
    fn push(&mut self, shape: Shape) {
        match shape {
            Shape::Nothing => {}
            Shape::Dot(p) => {
                self.dots[self.used[0]] = p;
                self.used[0] += 1;
            }
            Shape::Rect(p, q) => {
                self.rects[self.used[1]] = [p, q];
                self.used[1] += 1;
            }
        }
    }
}

/// Palabras de texto que puede ocupar una marca de forma conocida.
const WORDS: usize = 12;
/// Texto que se consulta. El último número se lee en una palabra entera.
type Window = [u8; 8 * WORDS + 8];
#[derive(Clone, Copy, Default)]
struct Digits {
    at: usize,
    shift: u32,
    sign: f64,
}
/// Forma del texto de una marca. Las siguientes suelen repetirla: cambian las
/// cifras de sus números, pero no su cantidad ni lo que hay entre ellas.
#[derive(Default)]
struct Layout {
    len: usize,
    /// Octetos esperados, con ceros en las cifras.
    text: [u64; WORDS],
    /// Bits que deben coincidir.
    fixed: [u64; WORDS],
    /// Un seis en cada cifra: al sumarlo, solo las que pasan de nueve llegan a
    /// los bits altos.
    six: [u64; WORDS],
    numbers: [Digits; 8],
    /// Cuántos números tiene: cuatro, u ocho si da las cuatro esquinas.
    total: usize,
    stroke: bool,
    count: u64,
}
impl Layout {
    /// Aprende la forma de una marca ya leída. Los números deben ser enteros,
    /// aunque lleven un punto y ceros.
    fn learn(&mut self, mark: &[u8], count: u64) -> Option<()> {
        *self = Self::default();
        if mark.len() > 8 * WORDS {
            return None;
        }
        let mut text = [0; 8 * WORDS];
        let mut fixed = [0; 8 * WORDS];
        let mut six = [0; 8 * WORDS];
        text[..mark.len()].copy_from_slice(mark);
        fixed[..mark.len()].fill(0xff);
        let mut at = 0;
        for token in mark.split(|&c| space(c)) {
            let signed = matches!(token.first(), Some(b'-' | b'+'));
            let digits = &token[usize::from(signed)..];
            if digits
                .first()
                .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
            {
                let n = digits.iter().take_while(|c| c.is_ascii_digit()).count();
                let rest = &digits[n..];
                let whole =
                    rest.is_empty() || rest[0] == b'.' && rest[1..].iter().all(|&c| c == b'0');
                if !(1..=8).contains(&n) || !whole {
                    return None;
                }
                let at = at + usize::from(signed);
                text[at..at + n].fill(b'0');
                fixed[at..at + n].fill(0xf0);
                six[at..at + n].fill(6);
                *self.numbers.get_mut(self.total)? = Digits {
                    at,
                    shift: 64 - 8 * n as u32,
                    sign: if token[0] == b'-' { -1. } else { 1. },
                };
                self.total += 1;
            }
            at += token.len() + 1;
        }
        let words = |bytes: [u8; 8 * WORDS]| {
            let mut out = [0; WORDS];
            for (word, bytes) in out.iter_mut().zip(bytes.as_chunks::<8>().0) {
                *word = u64::from_le_bytes(*bytes);
            }
            out
        };
        (self.text, self.fixed, self.six) = (words(text), words(fixed), words(six));
        self.stroke = mark.contains(&b'S');
        self.count = count;
        self.len = mark.len();
        Some(())
    }
    /// Números de una marca con esta forma.
    #[inline(always)]
    fn read<const N: usize>(&self, window: &Window) -> Option<[f64; N]> {
        let words = window.as_chunks::<8>().0;
        // Tras la marca debe empezar otra cosa, no más blancos.
        let mut wrong = u64::from(window[self.len] <= b' ');
        let known = self.text.iter().zip(&self.six).zip(&self.fixed);
        for (word, ((text, six), fixed)) in words.iter().zip(known).take(self.len.div_ceil(8)) {
            let other = u64::from_le_bytes(*word) ^ text;
            // Con seis más, una cifra de cero a nueve no cambia sus bits altos.
            wrong |= (other | other.wrapping_add(*six)) & fixed;
        }
        if wrong != 0 {
            return None;
        }
        let mut numbers = [0.; N];
        for (number, digits) in numbers.iter_mut().zip(&self.numbers) {
            let word = u64::from_le_bytes(*window.get(digits.at..)?.first_chunk()?);
            *number = f64::from(integer(word << digits.shift)) * digits.sign;
        }
        Some(numbers)
    }
}
/// Ocho cifras ASCII. Vale cualquier octeto cuyos cuatro bits bajos sean cero
/// en lugar de los ceros iniciales.
#[inline(always)]
fn integer(word: u64) -> u32 {
    let word = word & 0x0f0f_0f0f_0f0f_0f0f;
    let pairs = word.wrapping_mul(10).wrapping_add(word >> 8);
    let high = (pairs & 0xff_0000_00ff).wrapping_mul(0x000f_4240_0000_0064);
    let low = ((pairs >> 16) & 0xff_0000_00ff).wrapping_mul(0x2710_0000_0001);
    (high.wrapping_add(low) >> 32) as u32
}

/// Lector de los números y operadores de una marca. Cualquier otra cosa la
/// deja al intérprete general.
pub struct Reader<'a> {
    bytes: &'a [u8],
    pub at: usize,
    layout: Layout,
    /// Marcas que han aprovechado las formas aprendidas, menos lo que costó
    /// aprenderlas.
    credit: i32,
}
/// Coste de aprender una forma, en marcas.
const LEARN: i32 = 8;
impl<'a> Reader<'a> {
    /// Empieza en la primera marca, tras los blancos que haya.
    pub fn new(bytes: &'a [u8]) -> Self {
        let mut input = Self {
            bytes,
            at: 0,
            layout: Layout::default(),
            credit: 4 * LEARN,
        };
        let _ = input.gap();
        input
    }
    /// Consume al menos un blanco.
    #[inline]
    fn gap(&mut self) -> Option<()> {
        if !space(*self.bytes.get(self.at)?) {
            return None;
        }
        self.at += 1;
        while self.bytes.get(self.at).is_some_and(|&c| space(c)) {
            self.at += 1;
        }
        Some(())
    }
    /// Número seguido de un blanco. Los enteros de hasta siete cifras se
    /// convierten de una vez.
    #[inline]
    fn number(&mut self) -> Option<f64> {
        if let Some(&word) = self.bytes[self.at..].first_chunk::<8>() {
            let word = u64::from_le_bytes(word);
            const HIGH: u64 = 0x8080_8080_8080_8080;
            // El bit alto señala los octetos que no son cifras.
            let other = (word.wrapping_add(0x4646_4646_4646_4646)
                | word.wrapping_sub(0x3030_3030_3030_3030))
                & HIGH;
            let digits = other.trailing_zeros() as usize / 8;
            if (1..8).contains(&digits) && space((word >> (8 * digits)) as u8) {
                self.at += digits;
                self.gap()?;
                return Some(f64::from(integer(word << (64 - 8 * digits))));
            }
        }
        let mut cur = Cursor::new(&self.bytes[self.at..]);
        let n = cur.short_number()?;
        self.at += cur.pos;
        self.gap()?;
        Some(n)
    }
    #[inline]
    fn point(&mut self) -> Option<[f64; 2]> {
        Some([self.number()?, self.number()?])
    }
    /// Operador seguido de un blanco.
    #[inline]
    fn word(&mut self, word: &[u8]) -> Option<()> {
        if !self.bytes[self.at..].starts_with(word) {
            return None;
        }
        self.at += word.len();
        self.gap()
    }
    fn fill(&mut self) -> Option<()> {
        match self.bytes.get(self.at + 1)? {
            b'*' => self.word(b"f*"),
            _ => self.word(b"f").or_else(|| self.word(b"F")),
        }
    }
    /// Si empieza al menos con `n` marcas.
    pub fn starts(&mut self, m: Matrix, kinds: Kinds, n: usize) -> bool {
        (0..n).all(|_| self.mark(m, kinds).is_some())
    }
    /// Llena un grupo. Devuelve `false` si lo que sigue no es una marca.
    pub fn group(&mut self, m: Matrix, kinds: Kinds, group: &mut Group) -> bool {
        group.used = [0; 2];
        group.count = 0;
        loop {
            if self.layout.len > 0 {
                let before = group.used;
                match (self.layout.stroke, self.layout.total) {
                    (true, _) if kinds.silent => group.count += self.silent(),
                    (true, _) => self.dots(m, group),
                    (_, 4) => self.rects(m, kinds, group, |[a, b, w, h]| {
                        Some([[a, b], [a + w, b + h]])
                    }),
                    _ => self.rects(m, kinds, group, |[a, b, c, d, e, f, g, h]| {
                        corners([[a, b], [c, d], [e, f], [g, h]])
                    }),
                }
                let [dots, rects] = group.used;
                let read = dots + rects - before[0] - before[1];
                group.count += read as u64 * self.layout.count;
                self.credit = self.credit.saturating_add(read as i32);
            }
            if group.used[0].max(group.used[1]) == GROUP {
                return true;
            }
            let start = self.at;
            let Some((count, shape)) = self.mark(m, kinds) else {
                self.at = start;
                return false;
            };
            group.push(shape);
            group.count += count;
            self.layout.len = 0;
            if self.credit >= LEARN {
                self.credit -= LEARN;
                let _ = self.layout.learn(&self.bytes[start..self.at], count);
            }
        }
    }
    #[inline(always)]
    fn window(&self) -> Option<&Window> {
        self.bytes[self.at..].first_chunk()
    }
    /// Pasa los trazos que no pintan. Devuelve cuántos operadores tenían.
    fn silent(&mut self) -> u64 {
        let mut n = 0;
        while n < 16 * GROUP as u64
            && let Some([a, b, c, d]) = self.window().and_then(|text| self.layout.read(text))
            && [a, b] == [c, d]
        {
            n += 1;
            self.at += self.layout.len;
        }
        self.credit = self.credit.saturating_add(n as i32);
        n * self.layout.count
    }
    fn dots(&mut self, m: Matrix, group: &mut Group) {
        let mut used = group.used[0];
        while used < GROUP
            && let Some([a, b, c, d]) = self.window().and_then(|text| self.layout.read(text))
            && let Some(p) = dot(m, [a, b], [c, d])
        {
            group.dots[used] = p;
            used += 1;
            self.at += self.layout.len;
        }
        group.used[0] = used;
    }
    fn rects<const N: usize>(
        &mut self,
        m: Matrix,
        kinds: Kinds,
        group: &mut Group,
        ends: impl Fn([f64; N]) -> Option<[[f64; 2]; 2]>,
    ) {
        let mut used = group.used[1];
        while used < GROUP
            && let Some(numbers) = self.window().and_then(|text| self.layout.read(text))
            && let Some([p, q]) = ends(numbers)
            && let Some(Shape::Rect(p, q)) = rectangle(m, p, q, kinds)
        {
            group.rects[used] = [p, q];
            used += 1;
            self.at += self.layout.len;
        }
        group.used[1] = used;
    }
    /// Lee una marca completa. Devuelve también cuántos operadores tiene.
    #[inline]
    fn mark(&mut self, m: Matrix, kinds: Kinds) -> Option<(u64, Shape)> {
        let p = self.point()?;
        if !matches!(self.bytes.get(self.at)?, b'm') {
            let size = self.point()?;
            self.word(b"re")?;
            self.fill()?;
            let q = [p[0] + size[0], p[1] + size[1]];
            return Some((2, rectangle(m, p, q, kinds)?));
        }
        self.word(b"m")?;
        let q = self.point()?;
        self.word(b"l")?;
        if self.bytes.get(self.at) == Some(&b'S') {
            self.word(b"S")?;
            if !kinds.strokes {
                return None;
            }
            let shape = match kinds.silent {
                true if p == q => Shape::Nothing,
                true => return None,
                false => Shape::Dot(dot(m, p, q)?),
            };
            return Some((3, shape));
        }
        let r = self.point()?;
        self.word(b"l")?;
        let s = self.point()?;
        self.word(b"l")?;
        let [p, r] = corners([p, q, r, s])?;
        let mut count = 5;
        if self.bytes.get(self.at) == Some(&b'h') {
            self.word(b"h")?;
            count += 1;
        }
        self.fill()?;
        Some((count, rectangle(m, p, r, kinds)?))
    }
}
/// Centro de un trazo de extremos redondos. Con menos de un treintaidosavo de
/// píxel de largo es un punto.
#[inline(always)]
fn dot(m: Matrix, p: [f64; 2], q: [f64; 2]) -> Option<[f64; 2]> {
    let [a, b] = [m.map(p), m.map(q)];
    if (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) > 1. / 32. {
        return None;
    }
    Some([(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.])
}
/// Dos vértices opuestos, si los cuatro forman un rectángulo.
#[inline(always)]
fn corners([p, q, r, s]: [[f64; 2]; 4]) -> Option<[[f64; 2]; 2]> {
    let rectangle =
        q == [p[0], r[1]] && s == [r[0], p[1]] || q == [r[0], p[1]] && s == [p[0], r[1]];
    rectangle.then_some([p, r])
}
/// `None` si la máscara no lo representaría bien.
#[inline]
fn rectangle(m: Matrix, p: [f64; 2], q: [f64; 2], kinds: Kinds) -> Option<Shape> {
    let [_, b, c, ..] = m.0;
    let [p, q] = [m.map(p), m.map(q)];
    let [w, h] = [(p[0] - q[0]).abs(), (p[1] - q[1]).abs()];
    // Más estrecho que una muestra podría perderse entero.
    let fits = |side: f64| (0.125..=8.).contains(&side);
    if !kinds.fills || b != 0. || c != 0. || !fits(w) || !fits(h) {
        return None;
    }
    Some(Shape::Rect(p, q))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lee marcas hasta la primera que no lo es, con o sin formas aprendidas.
    fn read(text: &[u8], kinds: Kinds, learn: bool) -> (Vec<[f64; 5]>, u64, usize) {
        let mut input = Reader::new(text);
        if !learn {
            input.credit = i32::MIN;
        }
        let (mut group, mut count, mut marks) = (Group::default(), 0, Vec::new());
        let m = Matrix([0.01, 0., 0., -0.01, 7., 900.]);
        loop {
            let more = input.group(m, kinds, &mut group);
            count += group.count;
            marks.extend(
                group.dots[..group.used[0]]
                    .iter()
                    .map(|p| [0., p[0], p[1], 0., 0.]),
            );
            let rects = &group.rects[..group.used[1]];
            marks.extend(rects.iter().map(|[p, q]| [1., p[0], p[1], q[0], q[1]]));
            if !more {
                break;
            }
        }
        marks.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (marks, count, input.at)
    }
    fn series(n: usize, mark: impl Fn(usize) -> String) -> String {
        (0..n).map(mark).collect()
    }

    #[test]
    fn learned_layouts_read_the_same_marks() {
        let all = Kinds {
            strokes: true,
            fills: true,
            silent: false,
        };
        let silent = Kinds {
            silent: true,
            ..all
        };
        // Al pasar de 9996 a 10008 cambia el número de cifras.
        let dots = series(900, |i| {
            format!("{0} 500. m {0}.0 +500 l S\n", 9900 + 12 * i)
        });
        let squares = series(700, |i| format!("-{0}.00 -71 34 34 re\nf*\r\n", 90 + i));
        let corners = series(600, |i| {
            let [a, b] = [i * 7, i * 7 + 34];
            format!("{a} 20 m {b} 20 l {b} 54 l {a} 54 l h f\n")
        });
        let mixed = series(500, |i| match i % 3 {
            0 => format!("{i} 1.5 m {i} 1.5 l S\n"),
            1 => format!("{i} .5 30 30 re f\n"),
            _ => format!("{i} 5 m {i} 5 l S "),
        });
        // Un blanco de más tras una marca no pertenece a su forma.
        let gaps = series(300, |i| {
            let gap = if i % 50 == 49 { "\n\n" } else { "\n" };
            format!("{0} 7 m {0} 7 l S{gap}", 100 + i)
        });
        for text in [&dots, &squares, &corners, &mixed, &gaps] {
            for tail in ["", "0 0 m 1 1 l B\n", "12345 7 m 12345 7 l 4 w ", "1a 7 "] {
                let text = format!("{text}{tail}");
                let expected = read(text.as_bytes(), all, false);
                assert!(expected.0.len() >= 300);
                assert_eq!(expected.2, text.len() - tail.len());
                assert_eq!(read(text.as_bytes(), all, true), expected);
                let expected = read(text.as_bytes(), silent, false);
                assert_eq!(read(text.as_bytes(), silent, true), expected);
            }
        }
        // Casi todas repiten la forma anterior.
        let mut input = Reader::new(dots.as_bytes());
        while input.group(Matrix::default(), all, &mut Group::default()) {}
        assert!(input.credit > 800);
        // Con remate recto y sin longitud solo cuentan como operadores.
        assert_eq!(
            read(dots.as_bytes(), silent, true),
            (Vec::new(), 2700, dots.len())
        );
        let long = dots.replacen("+500 l", "+501 l", 1);
        assert_eq!(read(long.as_bytes(), silent, true).2, 0);
    }

    #[test]
    fn layouts_reject_any_other_byte() {
        let kinds = Kinds {
            strokes: true,
            fills: true,
            silent: false,
        };
        let good = "1200 71 m 1200.0 71 l S\n".repeat(20);
        let at = 24 * 10;
        for i in 0..24 {
            for byte in 0..=255u8 {
                let mut text = good.clone().into_bytes();
                text[at + i] = byte;
                let found = read(&text, kinds, true);
                assert_eq!(found, read(&text, kinds, false), "{i} {byte}");
            }
        }
    }
}
