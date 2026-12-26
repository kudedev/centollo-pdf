//! Concesiones de sintaxis limitadas a la vista de lectura.
use super::*;

/// Partes ilegibles que se omiten como mucho en una página.
const MAX_FAILURES: u64 = 1_000_000;
/// Bytes del contenido que se pueden volver a leer por operandos sin cerrar.
const MAX_REREAD: usize = 64 << 20;

impl Draw<'_> {
    /// Si una parte ilegible se omite en vez de dejar la página sin imagen. El
    /// texto extraído, las planchas y los mosaicos vectoriales deben ser exactos.
    pub(super) fn tolerant(&self) -> bool {
        self.doc.0.preview && !self.extracting() && self.recorded.is_none() && self.plate.is_none()
    }
    /// Pasa por alto un error del contenido en una vista tolerante. Los límites
    /// y las funciones que faltan siguen siendo errores.
    pub(super) fn forgive(&mut self, result: Result<()>) -> Result<()> {
        if !matches!(result, Err(Error::Pdf(_))) || !self.tolerant() {
            return result;
        }
        // Al cancelar, un decodificador también termina con un error.
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        self.stats.recovered += 1;
        if self.stats.recovered > MAX_FAILURES {
            return Err(Error::Limit("partes ilegibles"));
        }
        Ok(())
    }
    /// Como `forgive`, para un operador. Un trazado que no se ha podido pintar
    /// también termina, y recorta si se había pedido.
    pub(super) fn forgive_operator(&mut self, op: &[u8], result: Result<()>) -> Result<()> {
        if result.is_ok() {
            return result;
        }
        self.forgive(result)?;
        if matches!(
            op,
            b"n" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s"
        ) {
            if let Some(odd) = self.clip.take() {
                let clipped = self.canvas.clip(&self.path, odd);
                self.forgive(clipped.map_err(Error::from))?;
            }
            self.path.clear();
        }
        Ok(())
    }
    /// Dibuja un objeto que, si falla, no se vuelve a intentar.
    pub(super) fn once(
        &mut self,
        id: Option<Id>,
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let id = id.filter(|_| self.doc.0.preview);
        if id.is_some_and(|id| self.memory.is_broken(id)) && self.tolerant() {
            self.stats.recovered += 1;
            return Ok(());
        }
        let result = draw(self);
        if let Some(id) = id
            && matches!(result, Err(Error::Pdf(_)))
            && !(self.cancelled)()
        {
            self.memory.mark_broken(id);
        }
        result
    }
    /// Lee como se pueda un operando que no cumple la sintaxis, o lo salta.
    pub(super) fn repair_operand(
        &mut self,
        cur: &mut Cursor<'_>,
        start: usize,
        args: &mut Vec<Value>,
        error: Error,
    ) -> Result<()> {
        self.forgive(Err(error))?;
        self.step()?;
        self.reread += cur.pos.saturating_sub(start);
        if self.reread > MAX_REREAD {
            return Err(Error::Limit("operando"));
        }
        cur.pos = start;
        let mut spare = MAX_REREAD - self.reread;
        if let Some(value) = cur.recover_operand(&mut spare) {
            args.push(value);
        }
        self.reread = MAX_REREAD - spare;
        cur.pos = cur.pos.max(start + 1);
        Ok(())
    }
}

/// Final de una imagen en línea que no se entiende.
pub(super) fn after_image(bytes: &[u8], start: usize) -> usize {
    use centollo_syntax::space;
    let rest = &bytes[start..];
    let mark = rest.windows(3).enumerate().position(|(i, w)| {
        space(w[0]) && &w[1..] == b"EI" && rest.get(i + 3).is_none_or(|&b| space(b))
    });
    mark.map_or(bytes.len(), |i| start + i + 3)
}

#[cfg(feature = "fonts")]
pub(super) const MAX_TJ: usize = 64 << 10;

#[cfg(feature = "fonts")]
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

#[cfg(feature = "fonts")]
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
