//! Subconjunto de DER que usan los certificados y las firmas: etiquetas de un
//! byte y longitudes definidas con la codificación más corta.
use super::{Error, Result};

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;

const BROKEN: Error = Error::Pdf("codificación del certificado");

pub struct Item<'a> {
    pub tag: u8,
    pub body: &'a [u8],
    /// Etiqueta, longitud y contenido.
    pub raw: &'a [u8],
}
impl<'a> Item<'a> {
    pub fn inside(&self) -> Reader<'a> {
        Reader(self.body)
    }
    /// Contenido de una cadena de bits formada por bytes completos.
    pub fn bits(&self) -> Result<&'a [u8]> {
        match self.body {
            [0, rest @ ..] => Ok(rest),
            _ => Err(BROKEN),
        }
    }
}

pub struct Reader<'a>(pub &'a [u8]);
impl<'a> Reader<'a> {
    pub fn next(&mut self) -> Result<Option<Item<'a>>> {
        let all = self.0;
        let &[tag, first, ref rest @ ..] = all else {
            return if all.is_empty() {
                Ok(None)
            } else {
                Err(BROKEN)
            };
        };
        let (mut head, mut len) = (2, usize::from(first));
        if first >= 128 {
            let size = rest.get(..usize::from(first & 127)).ok_or(BROKEN)?;
            head += size.len();
            len = size.iter().take(4).fold(0, |n, &b| n << 8 | usize::from(b));
            if !(1..=4).contains(&size.len()) || size[0] == 0 || len < 128 {
                return Err(BROKEN);
            }
        }
        if tag & 31 == 31 || len > all.len() - head {
            return Err(BROKEN);
        }
        let (raw, tail) = all.split_at(head + len);
        self.0 = tail;
        Ok(Some(Item {
            tag,
            body: &raw[head..],
            raw,
        }))
    }
    pub fn take(&mut self, tag: u8) -> Result<Item<'a>> {
        self.next()?.filter(|v| v.tag == tag).ok_or(BROKEN)
    }
    /// Consume el elemento solo si lleva la etiqueta pedida.
    pub fn maybe(&mut self, tag: u8) -> Result<Option<Item<'a>>> {
        if self.0.first() == Some(&tag) {
            self.next()
        } else {
            Ok(None)
        }
    }
    pub fn end(&self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(BROKEN)
        }
    }
}

pub fn encode(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(len + 6);
    out.push(tag);
    if len < 128 {
        out.push(len as u8);
    } else {
        let size = len.to_be_bytes();
        let size = &size[size.iter().position(|&b| b != 0).unwrap_or(0)..];
        out.push(128 | size.len() as u8);
        out.extend_from_slice(size);
    }
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// DER ordena los elementos de un conjunto por su codificación.
pub fn set(tag: u8, mut items: Vec<Vec<u8>>) -> Vec<u8> {
    items.sort();
    encode(tag, &items.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

/// Primer elemento de un mensaje y lo que le sigue. Algunos programas escriben
/// longitudes indefinidas y cadenas troceadas (BER). Solo se reescribe el
/// elemento que las contiene: el resto conserva los bytes que alguien firmó.
#[cfg(feature = "verification")]
pub fn first(bytes: &[u8]) -> Result<(std::borrow::Cow<'_, [u8]>, &[u8])> {
    let (len, rewritten) = rewrite(bytes, 0)?;
    let (item, rest) = bytes.split_at(len);
    Ok((rewritten.map_or(item.into(), Into::into), rest))
}

#[cfg(feature = "verification")]
fn rewrite(bytes: &[u8], depth: usize) -> Result<(usize, Option<Vec<u8>>)> {
    let &[tag, first, ..] = bytes else {
        return Err(BROKEN);
    };
    if tag & 31 == 31 || depth > 32 {
        return Err(BROKEN);
    }
    let compound = tag & 0x20 != 0;
    let mut at = 2;
    let end = match first {
        0x80 if compound => None,
        0..=0x7f => Some(at + usize::from(first)),
        0x81..=0x84 => {
            let size = bytes.get(2..2 + usize::from(first & 127)).ok_or(BROKEN)?;
            at += size.len();
            Some(at + size.iter().fold(0, |n, &b| n << 8 | usize::from(b)))
        }
        _ => return Err(BROKEN),
    };
    if end.is_some_and(|end| end > bytes.len()) {
        return Err(BROKEN);
    }
    if !compound {
        return Ok((end.ok_or(BROKEN)?, None));
    }
    // Una cadena de octetos troceada equivale a la unión de sus partes.
    let pieces = tag == 0x24;
    let mut changed = pieces || end.is_none();
    let mut parts = Vec::new();
    let len = loop {
        match end {
            Some(end) if at == end => break end,
            None if bytes[at..].starts_with(&[0, 0]) => break at + 2,
            _ => {}
        }
        let inner = &bytes[at..end.unwrap_or(bytes.len())];
        let (len, new) = rewrite(inner, depth + 1)?;
        changed |= new.is_some();
        parts.push(new.map_or(std::borrow::Cow::Borrowed(&inner[..len]), Into::into));
        at += len;
    };
    if !changed {
        return Ok((len, None));
    }
    if pieces {
        let bodies = parts
            .iter()
            .map(|p| Ok(Reader(p).take(OCTET_STRING)?.body))
            .collect::<Result<Vec<_>>>()?;
        return Ok((len, Some(encode(OCTET_STRING, &bodies))));
    }
    let parts: Vec<_> = parts.iter().map(|p| p.as_ref()).collect();
    Ok((len, Some(encode(tag, &parts))))
}
