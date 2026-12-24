//! Recuperación de tablas de glifos TrueType solo en la copia de visualización.
//! No se modifican los índices de glifo ni la información de composición.
use super::Document;
use skrifa::raw::{FontRef, types::Tag};
use std::ops::Range;

fn read_u16(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

// Se aceptan solo tablas independientes del directorio y de las demás tablas.
fn table(font: &FontRef<'_>, name: &[u8; 4], len: usize) -> Option<Range<usize>> {
    let entries = font.table_directory().table_records();
    let tag = Tag::new(name);
    let entry = entries.iter().position(|t| t.tag() == tag)?;
    let start = entries[entry].offset() as usize;
    let end = start.checked_add(entries[entry].length() as usize)?;
    if start < 12 + 16 * entries.len() || end > len || end == start {
        return None;
    }
    for (i, t) in entries.iter().enumerate() {
        if i == entry {
            continue;
        }
        let other = t.offset() as usize;
        if t.tag() == tag || (other < end && other.checked_add(t.length() as usize)? > start) {
            return None;
        }
    }
    Some(start..end)
}

pub(super) fn restore(doc: &Document, bytes: &mut [u8]) -> Option<()> {
    let font = FontRef::new(bytes).ok()?;
    let head = table(&font, b"head", bytes.len())?;
    let maxp = table(&font, b"maxp", bytes.len())?;
    let count = read_u16(&bytes[maxp], 4)?;
    let format = read_u16(&bytes[head.clone()], 50)?;
    let loca = table(&font, b"loca", bytes.len())?;
    // En formato largo se requieren exactamente n + 1 desplazamientos.
    // Nunca reinterpretar una tabla corta declarada como tal.
    if format == 0 || count == 0 || loca.len() != (count + 1) * 4 {
        return None;
    }
    let glyf = table(&font, b"glyf", bytes.len())?;
    let index = bytes[loca.clone()].as_chunks::<4>().0;
    let offset = |i: usize| u32::from_be_bytes(index[i]) as usize;
    if (0..=count).any(|i| offset(i) > glyf.len()) {
        return None;
    }
    if (0..count).all(|i| offset(i) <= offset(i + 1)) {
        if format != 1 && offset(0) == 0 && offset(count) > 0 {
            bytes[head.start + 50..head.start + 52].copy_from_slice(&1u16.to_be_bytes());
        }
        return Some(());
    }
    if format != 1 {
        return None;
    }
    let needed = glyf.len() + count * size_of::<(usize, usize)>();
    if needed > doc.0.options.surface_bytes {
        return None;
    }
    let _reservation = doc.reserve(needed).ok()?;
    // Subconjuntos con glifos almacenados en orden físico distinto al de
    // sus identificadores. Reconstruir cada longitud con el corte siguiente
    // en orden físico y reempaquetar los contornos en orden de GID.
    let mut sorted = Vec::new();
    sorted.try_reserve_exact(count).ok()?;
    let sparse = offset(count) == 0;
    let end = if sparse { glyf.len() } else { offset(count) };
    for i in 0..count {
        let at = offset(i);
        if at > end {
            return None;
        }
        // Una tabla dispersa usa cero para las entradas ausentes.
        // Solo el GID 0 puede ocupar el primer intervalo en ese caso.
        if (sparse && at == 0 && i != 0) || (at == offset(i + 1) && !(sparse && i == 0)) {
            continue;
        }
        sorted.push((at, i));
    }
    sorted.sort_unstable();
    let mut limit = end;
    for (at, _) in sorted.iter_mut().rev() {
        let length = limit.checked_sub(*at)?;
        if length < 10 {
            return None;
        }
        limit = *at;
        *at = length;
    }
    if limit != 0 {
        return None;
    }
    sorted.sort_unstable_by_key(|&(_, i)| i);
    let mut data = Vec::new();
    data.try_reserve_exact(end).ok()?;
    for (length, i) in &mut sorted {
        let start = offset(*i);
        data.extend_from_slice(bytes[glyf.clone()].get(start..start + *length)?);
        *length = data.len();
    }
    let mut next = sorted.into_iter().peekable();
    let mut pos = 0;
    for (i, row) in bytes[loca].as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *row = u32::to_be_bytes(pos);
        if let Some((end, _)) = next.next_if(|&(_, id)| id == i) {
            pos = end as u32;
        }
    }
    bytes[glyf.start..glyf.start + end].copy_from_slice(&data);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(dead_code)]
    mod support {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
    }

    // Directorio mínimo. Las tres formas se distinguen por su primer byte.
    fn example(index: [u32; 5], format: u16) -> Vec<u8> {
        let mut bytes = vec![0; 180];
        bytes[..6].copy_from_slice(&[0, 1, 0, 0, 0, 4]);
        for (row, (tag, start, len)) in bytes[12..76].as_chunks_mut::<16>().0.iter_mut().zip([
            (b"head", 76u32, 54u32),
            (b"maxp", 132, 6),
            (b"loca", 140, 20),
            (b"glyf", 160, 36),
        ]) {
            row[..4].copy_from_slice(tag);
            row[8..12].copy_from_slice(&start.to_be_bytes());
            row[12..].copy_from_slice(&len.to_be_bytes());
        }
        bytes[126..128].copy_from_slice(&format.to_be_bytes());
        bytes[136..138].copy_from_slice(&4u16.to_be_bytes());
        for (row, v) in bytes[140..160].as_chunks_mut::<4>().0.iter_mut().zip(index) {
            row.copy_from_slice(&v.to_be_bytes());
        }
        bytes.resize(196, 0);
        for (i, chunk) in bytes[160..].as_chunks_mut::<12>().0.iter_mut().enumerate() {
            chunk.fill(i as u8 + 1);
        }
        bytes
    }
    #[test]
    fn rebuilds_unsorted_and_sparse_locations_without_changing_glyph_ids() {
        let doc = Document::from_bytes(support::scene(&[b""], false)).unwrap();
        let mut b = example([24, 24, 12, 0, 36], 1);
        restore(&doc, &mut b).unwrap();
        assert_eq!(b[140..160], example([0, 0, 12, 24, 36], 1)[140..160]);
        assert_eq!([b[160], b[172], b[184]], [3, 2, 1]);
        let mut sparse = example([0, 12, 0, 24, 0], 1);
        restore(&doc, &mut sparse).unwrap();
        assert_eq!(sparse, example([0, 12, 24, 24, 36], 1));
        let mut wrong = example([0, 12, 12, 24, 36], 256);
        restore(&doc, &mut wrong).unwrap();
        assert_eq!(wrong, example([0, 12, 12, 24, 36], 1));
    }
    #[test]
    fn refuses_ambiguous_offsets_and_overlapping_tables_without_writes() {
        let doc = Document::from_bytes(support::scene(&[b""], false)).unwrap();
        let mut overlap = example([24, 24, 12, 0, 36], 1);
        overlap[68..72].copy_from_slice(&156u32.to_be_bytes());
        for mut b in [
            overlap,
            example([125, 12, 0, 24, 36], 1),
            example([0, 12, 10, 24, 36], 1),
            example([0, 24, 12, 24, 36], 1),
        ] {
            let original = b.clone();
            assert_eq!(restore(&doc, &mut b), None);
            assert_eq!(original, b);
        }
    }
}
