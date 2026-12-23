//! Concesiones de sintaxis limitadas a la vista de lectura.
use super::*;

pub(super) const MAX_TJ: usize = 64 << 10;

/// Recuperar solo un array plano que termina en TJ. Un signo suelto entre
/// cadenas no desplaza el texto. Algunos productores repiten el espaciado
/// dentro del array. Se puede omitir si conserva exactamente el valor activo.
pub(super) fn text_array(input: &[u8], spacing: f64, end: bool) -> Result<(Value, usize, usize)> {
    let mut cur = Cursor::new(&input[..input.len().min(MAX_TJ)]);
    cur.pos = 1;
    let mut items = Vec::new();
    let mut repeated = 0;
    loop {
        cur.skip();
        if cur.rest().starts_with(b"]") {
            cur.pos += 1;
            let used = cur.pos;
            cur.expect(b"TJ")?;
            if cur.rest().is_empty() && (!end || input.len() > MAX_TJ) {
                return Err(Error::Pdf("TJ incompleto"));
            }
            return Ok((Value::Array(items), used, repeated));
        }
        if items.len() + 2 * repeated >= 8192 {
            return Err(Error::Limit("operandos"));
        }
        if matches!(cur.rest(), [b'(' | b'<', ..]) && !cur.rest().starts_with(b"<<") {
            items.push(cur.operand()?);
            continue;
        }
        match cur.word()? {
            b"+" | b"-" if matches!(items.last(), Some(Value::Bytes(_))) => {
                cur.skip();
                if !matches!(cur.rest(), [b'(' | b'<', ..]) {
                    return Err(Error::Pdf("ajuste de texto"));
                }
                items.push(Value::Num(0.));
            }
            b"Tc" if items.last() == Some(&Value::Num(spacing)) => {
                items.pop();
                repeated += 1;
            }
            word => items.push(Value::Num(centollo_syntax::number(word)?)),
        }
    }
}

/// Algunos generadores no inicializan la caja de un glifo sin contornos.
/// Exigir un programa vacío antes de sustituir la caja. El avance se conserva.
pub(super) fn empty_glyph(cur: &mut Cursor<'_>, args: &mut Vec<Value>, end: bool) -> Result<()> {
    if !end || !matches!(args.as_slice(), [Value::Num(_), Value::Num(_)]) {
        return Err(Error::Pdf("métricas Type 3"));
    }
    for token in [b"inf".as_slice(), b"-inf", b"-inf", b"d1"] {
        cur.expect(token)?;
    }
    let mut tail = *cur;
    tail.skip();
    if matches!(tail.rest().first(), Some(b'f' | b'F' | b'n')) {
        match tail.word()? {
            b"f" | b"F" | b"f*" | b"n" => tail.skip(),
            _ => return Err(Error::Pdf("glifo Type 3")),
        }
    }
    if !tail.rest().is_empty() {
        return Err(Error::Pdf("glifo Type 3"));
    }
    args.extend(std::iter::repeat_n(Value::Num(0.), 4));
    Ok(())
}
