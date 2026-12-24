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
