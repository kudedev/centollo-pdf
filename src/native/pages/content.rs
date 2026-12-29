//! Contenido de una página para los lectores estrictos: la edición y la
//! búsqueda de archivos asociados. El dibujo lee los flujos por su cuenta.
use super::super::filters;
use super::{Document, Error, Keys, Page, Result, Value};
use centollo_syntax::Cursor;

/// Los operandos pueden estar repartidos entre varios flujos de Contents.
pub(in crate::native) fn decoded(
    doc: &Document,
    page: &Page,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let opts = doc.options();
    let limit = opts
        .surface_bytes
        .min(usize::try_from(opts.decoded_bytes).unwrap_or(usize::MAX));
    let mut bytes = Vec::new();
    for &id in &page.contents {
        if cancel() {
            return Err(Error::Cancelled);
        }
        // La unión de dos flujos equivale a un blanco, igual que al dibujar.
        if !bytes.is_empty() {
            bytes.push(b'\n');
        }
        let obj = doc.object(id)?;
        let dict = obj.value.dict()?;
        if dict.opt("F").is_some() || dict.opt("UseCMap").is_some() {
            return Err(Error::Unsupported("flujo de página externo"));
        }
        let raw = doc.stream(id, &obj, "contenido")?;
        let mut stopped = false;
        let result = filters::visit(dict, &raw, limit.saturating_sub(bytes.len()), |part| {
            stopped = cancel();
            if stopped {
                return Err(centollo_syntax::Error::Incomplete);
            }
            if part.len() > limit.saturating_sub(bytes.len()) {
                return Err(centollo_syntax::Error::Limit("contenido editable"));
            }
            bytes
                .try_reserve(part.len())
                .map_err(|_| centollo_syntax::Error::Limit("contenido editable"))?;
            bytes.extend_from_slice(part);
            Ok(())
        });
        if stopped {
            return Err(Error::Cancelled);
        }
        result?;
    }
    Ok(bytes)
}

/// Junta en `args`, que llega vacío, los operandos de la instrucción siguiente
/// y deja el cursor delante de la palabra de su operador. Devuelve dónde
/// empieza la instrucción: en su primer operando o, si no lleva ninguno, en el
/// operador. Da `None` si el contenido se acaba antes, y entonces los operandos
/// que hubiera sueltos se quedan en `args`.
pub(in crate::native) fn operands(
    cur: &mut Cursor<'_>,
    args: &mut Vec<Value>,
) -> Result<Option<usize>> {
    let mut start = cur.pos;
    loop {
        cur.skip();
        let Some(&first) = cur.rest().first() else {
            return Ok(None);
        };
        if args.is_empty() {
            start = cur.pos;
        }
        if !matches!(
            first,
            b'0'..=b'9' | b'+' | b'-' | b'.' | b'/' | b'(' | b'[' | b'<'
        ) {
            return Ok(Some(start));
        }
        if args.len() >= 1024 {
            return Err(Error::Limit("operandos"));
        }
        args.push(cur.operand()?);
    }
}
