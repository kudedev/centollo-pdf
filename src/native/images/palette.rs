use super::*;

/// Prepara la tabla para los 256 posibles valores normalizados de entrada.
/// Decode se aplica a los índices antes de combinar las muestras de color.
pub(in crate::native) fn indexed(
    doc: &Document,
    d: &Dict,
    space: &[Value],
    bits: usize,
) -> Result<Vec<[u8; 3]>> {
    let [kind, base, high, lookup] = space else {
        return Err(Error::Unsupported("espacio de color de imagen"));
    };
    if kind.name()? != b"Indexed" || bits > 8 {
        return Err(Error::Unsupported("espacio de color de imagen"));
    }
    let channels = match doc.resolve(base)?.name()? {
        b"DeviceGray" => 1,
        b"DeviceRGB" => 3,
        b"DeviceCMYK" => 4,
        _ => return Err(Error::Unsupported("base de paleta")),
    };
    let high = doc.resolve(high)?.uint()?;
    if high > 255 {
        return Err(Error::Pdf("límite de paleta"));
    }
    let data = match doc.resolve(lookup)? {
        Value::Bytes(b) => b,
        Value::Dict(dict) => {
            let o = doc.object(lookup.id()?)?;
            let src = &doc.stream(lookup.id()?, &o, "flujo de paleta")?;
            filters::decode(&dict, src, 1024)?
        }
        _ => return Err(Error::Pdf("datos de paleta")),
    };
    if data.len() < (high + 1) * channels {
        return Err(Error::Pdf("paleta incompleta"));
    }
    let [start, end] = d
        .opt("Decode")
        .map(Value::numbers)
        .transpose()?
        .unwrap_or([0., ((1 << bits) - 1) as f64]);
    (0..256)
        .map(|key| {
            let index = (start + (end - start) * key as f64 / 255.)
                .round()
                .clamp(0., high as f64) as usize;
            let values = &data[index * channels..];
            Ok(match channels {
                1 => [values[0]; 3],
                3 => [values[0], values[1], values[2]],
                #[cfg(feature = "icc")]
                _ => super::icc::Profile::print()?.single(&values[..4])?,
                #[cfg(not(feature = "icc"))]
                _ => [values[0], values[1], values[2]].map(|v| 255 - v.saturating_add(values[3])),
            })
        })
        .collect()
}
