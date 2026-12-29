use super::space;
use crate::native::{Document, Error, Result, Stats};
use centollo_syntax::{Dict, Keys, Value};

/// Prepara la tabla para los 256 posibles valores normalizados de entrada.
/// Decode se aplica a los índices antes de combinar las muestras de color.
pub(in crate::native) fn indexed(
    doc: &Document,
    d: &Dict,
    space: &[Value],
    bits: usize,
    stats: &mut Stats,
    last: &mut space::LastProfile,
) -> Result<Vec<[u8; 3]>> {
    let [kind, base, high, lookup] = space else {
        return Err(Error::Unsupported("espacio de color de imagen"));
    };
    if kind.name()? != b"Indexed" || bits > 8 {
        return Err(Error::Unsupported("espacio de color de imagen"));
    }
    let (channels, base) = space::sampled(doc, base, stats, last)?;
    let high = doc.resolve(high)?.uint()?;
    if high > 255 {
        return Err(Error::Pdf("límite de paleta"));
    }
    let data = match doc.resolve(lookup)? {
        Value::Bytes(b) => b,
        Value::Dict(dict) => {
            let o = doc.object(lookup.id()?)?;
            let src = &doc.stream(lookup.id()?, &o, "flujo de paleta")?;
            doc.decode(&dict, src, 1024)?
        }
        _ => return Err(Error::Pdf("datos de paleta")),
    };
    if data.len() < (high + 1) * channels {
        return Err(Error::Pdf("paleta incompleta"));
    }
    if let Some(base) = &base {
        let cost = base.cost().saturating_mul(high as u64 + 1);
        space::charge(cost, stats, doc.options().calculations)?;
    }
    // Convertir la tabla una sola vez. Cada byte recorre el intervalo de su
    // componente en el espacio de base (ISO 32000-2, 8.6.6.3).
    let table = (0..=high)
        .map(|index| {
            let values = &data[index * channels..][..channels];
            if let Some(base) = &base {
                let mut input = [0.; super::INKS];
                for (dst, v) in input.iter_mut().zip(values) {
                    *dst = f64::from(*v) / 255.;
                }
                return base.scaled(&input[..channels]);
            }
            Ok(match channels {
                1 => [values[0]; 3],
                3 => [values[0], values[1], values[2]],
                #[cfg(feature = "icc")]
                _ => super::icc::Profile::print()?.single(values)?,
                #[cfg(not(feature = "icc"))]
                _ => [values[0], values[1], values[2]].map(|v| 255 - v.saturating_add(values[3])),
            })
        })
        .collect::<Result<Vec<[u8; 3]>>>()?;
    let [start, end] = d
        .opt("Decode")
        .map(Value::numbers)
        .transpose()?
        .unwrap_or([0., ((1 << bits) - 1) as f64]);
    Ok((0..256)
        .map(|key| {
            let index = (start + (end - start) * key as f64 / 255.)
                .round()
                .clamp(0., high as f64);
            table[index as usize]
        })
        .collect())
}
