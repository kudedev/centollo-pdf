//! Mapas de caracteres Unicode predefinidos. Los rangos verticales
//! sustituyen entradas del mapa horizontal de su misma colección.
use super::*;
use std::sync::LazyLock;

pub(super) struct Map {
    data: &'static [u8],
    vertical: bool,
    utf16: bool,
}

fn unpack(bytes: &[u8], limit: usize) -> Option<Vec<u8>> {
    let d = Dict::from([(b"Filter".to_vec(), Value::Name(b"FlateDecode".to_vec()))]);
    filters::decode(&d, bytes, limit).ok()
}

/// El lector, el compositor y el generador de subconjuntos comparten
/// una única descompresión durante la vida del proceso.
pub(in crate::native) fn font_bytes() -> Result<&'static [u8]> {
    static DATA: LazyLock<Option<Vec<u8>>> = LazyLock::new(|| {
        unpack(
            include_bytes!("../../../assets/cjk/DroidSansFallbackFull.ttf.z"),
            5 << 20,
        )
    });
    DATA.as_deref().ok_or(Error::Pdf("fuente CJK"))
}

pub(super) fn fallback() -> Result<ScalerFont> {
    static FONT: LazyLock<Option<skrifa::Font>> =
        LazyLock::new(|| skrifa::Font::new(font_bytes().ok()?, 0));
    let face = FONT.as_ref().ok_or(Error::Pdf("fuente CJK"))?.clone();
    Ok(ScalerFont::force_unhinted(face, Some(1.)))
}

macro_rules! table {
    ($name:literal) => {{
        static DATA: LazyLock<Option<Vec<u8>>> = LazyLock::new(|| {
            unpack(
                include_bytes!(concat!("../../../assets/cjk/", $name, ".z")),
                1 << 20,
            )
        });
        DATA.as_deref().ok_or(Error::Pdf("tabla CJK"))?
    }};
}

impl Map {
    pub fn load(name: &[u8]) -> Result<Self> {
        let (base, vertical) = if let Some(base) = name.strip_suffix(b"-V") {
            (base, true)
        } else {
            (
                name.strip_suffix(b"-H")
                    .ok_or(Error::Unsupported("codificación CID"))?,
                false,
            )
        };
        let data = match base {
            b"UniGB-UTF16" => table!("UniGB-UTF16"),
            b"UniGB-UCS2" => table!("UniGB-UCS2"),
            b"UniCNS-UTF16" => table!("UniCNS-UTF16"),
            b"UniCNS-UCS2" => table!("UniCNS-UCS2"),
            b"UniJIS-UTF16" => table!("UniJIS-UTF16"),
            b"UniJIS-UCS2" => table!("UniJIS-UCS2"),
            b"UniKS-UTF16" => table!("UniKS-UTF16"),
            b"UniKS-UCS2" => table!("UniKS-UCS2"),
            _ => return Err(Error::Unsupported("codificación CID")),
        };
        Ok(Self {
            data,
            vertical,
            utf16: base.ends_with(b"UTF16"),
        })
    }

    pub fn decode(&self, first: u16, remaining: &mut &[u8]) -> Result<(u16, char)> {
        let mut code = u32::from(first);
        let ch = if self.utf16 && (0xd800..=0xdbff).contains(&first) {
            let (tail, rest) = remaining
                .split_first_chunk::<2>()
                .ok_or(Error::Pdf("UTF-16 incompleto"))?;
            *remaining = rest;
            let second = u16::from_be_bytes(*tail);
            code = (code << 16) | u32::from(second);
            char::decode_utf16([first, second])
                .next()
                .and_then(|v| v.ok())
        } else {
            char::from_u32(code)
        }
        .ok_or(Error::Pdf("carácter CJK"))?;
        let (length, rows) = self
            .data
            .split_first_chunk::<4>()
            .ok_or(Error::Pdf("cabecera CMap"))?;
        let (h, v) = rows
            .split_at_checked(u32::from_be_bytes(*length) as usize)
            .ok_or(Error::Pdf("rangos CMap"))?;
        let cid = if self.vertical { lookup(v, code) } else { None }.or_else(|| lookup(h, code));
        Ok((cid.unwrap_or(0), ch))
    }
}

fn lookup(data: &[u8], code: u32) -> Option<u16> {
    let (rows, _) = data.as_chunks::<8>();
    let first = |r: &[u8; 8]| u32::from_be_bytes([r[0], r[1], r[2], r[3]]);
    let pos = rows.partition_point(|r| first(r) <= code).checked_sub(1)?;
    let r = &rows[pos];
    let delta = u16::try_from(code - first(r)).ok()?;
    if delta > u16::from_be_bytes([r[4], r[5]]) {
        return None;
    }
    u16::from_be_bytes([r[6], r[7]]).checked_add(delta)
}
