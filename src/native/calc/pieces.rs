//! Lectura de un programa largo entre varios hilos.
//!
//! Fuera de los grupos `{}` el programa es una lista sin estructura. Se corta
//! tras algún espacio en el que no haya un grupo abierto ni uno a la espera de su
//! `if`, cada trozo se lee por separado y los saltos se corrigen al juntarlos.
//! Ante cualquier duda decide la lectura en serie.
use super::{Known, LONGEST, Op, parse};
use centollo_syntax::Cursor;
use std::ops::Range;

/// Texto por hilo que compensa crearlo.
const PIECE: usize = 1 << 17;

fn count(text: &[u8], byte: u8) -> usize {
    // Con 255 sumandos no desborda, y así cada vector suma muchos bytes.
    let marks = |part: &[u8]| part.iter().map(|&b| u8::from(b == byte)).sum::<u8>();
    text.chunks(255).map(|part| usize::from(marks(part))).sum()
}
/// Primer corte a partir de `at`, donde hay `depth` grupos abiertos.
fn cut(body: &[u8], at: usize, mut depth: usize) -> Option<usize> {
    let mut last = body[..at].iter().rfind(|b| !b.is_ascii_whitespace());
    for (i, b) in body.iter().enumerate().skip(at) {
        match b {
            b'{' => depth += 1,
            b'}' => depth = depth.checked_sub(1)?,
            b if b.is_ascii_whitespace() => {
                if depth == 0 && last != Some(&b'}') {
                    return Some(i);
                }
                continue;
            }
            _ => {}
        }
        last = Some(b);
    }
    Some(body.len())
}
/// Trozos en los que se puede leer por separado lo que hay entre las llaves.
fn split(body: &[u8], jobs: usize) -> Option<Vec<Range<usize>>> {
    let size = body.len().div_ceil(jobs);
    let (mut depth, mut start) = (0usize, 0);
    let mut pieces = Vec::with_capacity(jobs);
    for (i, text) in body.chunks(size).enumerate() {
        // Un comentario puede llevar llaves.
        if count(text, b'%') > 0 {
            return None;
        }
        if i > 0 {
            let end = cut(body, i * size, depth)?;
            pieces.push(start..end);
            start = end;
        }
        depth = (depth + count(text, b'{')).checked_sub(count(text, b'}'))?;
    }
    pieces.push(start..body.len());
    (depth == 0).then_some(pieces)
}
/// Operaciones del programa. Nada si es corto, si no se puede cortar o si tiene
/// algún error.
pub(super) fn read(source: &[u8], workers: usize) -> Option<Vec<Op>> {
    let jobs = workers.min(source.len() / PIECE);
    if jobs < 2 {
        return None;
    }
    let body = source.trim_ascii();
    let body = body.strip_prefix(b"{")?.strip_suffix(b"}")?;
    let pieces = split(body, jobs)?;
    let read = |piece: Range<usize>| {
        let source = &body[..piece.end];
        let mut c = Cursor::new(source);
        c.pos = piece.start;
        let mut known = Known {
            source,
            parts: vec![],
        };
        let mut out = vec![];
        parse(&mut c, 0, &mut known, &mut out).ok()?;
        // Una llave de más corta la lectura antes del final.
        c.rest().is_empty().then_some(out)
    };
    let parts: Option<Vec<_>> = std::thread::scope(|scope| {
        let read = &read;
        let mut pieces = pieces.into_iter();
        let first = pieces.next()?;
        let rest = pieces.map(|piece| {
            let job = move || read(piece);
            std::thread::Builder::new().spawn_scoped(scope, job).ok()
        });
        let rest: Vec<_> = rest.collect();
        let mut parts = vec![read(first)];
        parts.extend(rest.into_iter().map(|job| job?.join().ok()?));
        parts.into_iter().collect()
    });
    let mut parts = parts?.into_iter();
    let mut all = parts.next()?;
    let total = all.len() + parts.as_slice().iter().map(Vec::len).sum::<usize>();
    if total >= LONGEST {
        return None;
    }
    all.reserve_exact(total - all.len());
    for part in parts {
        let base = all.len();
        all.extend(part.into_iter().map(|op| match op {
            Op::Jump(to) => Op::Jump(to + base),
            Op::Skip(to) => Op::Skip(to + base),
            op => op,
        }));
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::calc::Program;

    fn long(steps: &[&str], count: usize) -> String {
        let body: Vec<_> = (0..count).map(|i| steps[i * i % steps.len()]).collect();
        [" { 0 0 0\n", &body.join("\n"), " } \n"].concat()
    }

    #[test]
    fn pieces_give_the_same_operations_as_one_reader() {
        let steps = [
            "2 copy dup mul exch dup mul add 4 lt { 2 copy mul 1.98 mul 3 1 roll } if",
            "dup 3 gt { pop { 1 } if 2 }\n{ 5 exch { 2 } { 3 } ifelse } ifelse 1 add",
            "dup dup mul 2316 add 3 2 roll add 3739 mod",
        ];
        for count in [4000, 9000] {
            let text = long(&steps, count);
            let expected = Program::parse(text.as_bytes()).unwrap().0;
            for workers in [2, 3, 7, 16] {
                let read = read(text.as_bytes(), workers).unwrap();
                assert!(read == expected, "{count} {workers}");
            }
        }
    }

    #[test]
    fn doubtful_programs_are_left_to_one_reader() {
        let step = "2 copy dup mul exch dup mul add 4 lt { pop } if";
        let good = long(&[step], 9000);
        assert!(read(good.as_bytes(), 4).is_some());
        assert!(read(good.as_bytes(), 1).is_none());
        assert!(read(&good.as_bytes()[..1000], 4).is_none());
        for (from, to) in [
            ("{ pop } if 2", "{ pop } if % { 2"),
            ("{ pop } if 2", "{ pop } 2"),
            ("{ pop } if 2", "{ pop if 2"),
            ("{ pop } if 2", "{ pop } if } { 2"),
            ("{ pop } if 2", "{ pop } if palabra 2"),
        ] {
            let middle = good.len() / 2;
            let at = middle + good[middle..].find("{ pop } if").unwrap();
            // El salto de línea que sigue a cada paso hace de espacio.
            let text = [&good[..at], to, &good[at + from.len()..]].concat();
            assert!(read(text.as_bytes(), 4).is_none(), "{to}");
        }
    }
}
