//! Valores indirectos en claves que se leen en su sitio. Cualquier valor de un
//! diccionario o de un array puede ser una referencia (ISO 32000-2, 7.3.10).
//! Los flujos y los diccionarios conservan la suya, que los identifica.
use super::*;

/// Claves cuyo valor es un número, un nombre, una cadena, un booleano o un
/// array de ellos, en orden.
const SIMPLE: [&[u8]; 138] = [
    b"AIS",
    b"AS",
    b"AuthEvent",
    b"BBox",
    b"BC",
    b"BM",
    b"Background",
    b"BaseEncoding",
    b"BaseFont",
    b"BaseState",
    b"BitsPerComponent",
    b"BitsPerCoordinate",
    b"BitsPerFlag",
    b"BitsPerSample",
    b"BlackIs1",
    b"BlackPoint",
    b"Border",
    b"Bounds",
    b"C",
    b"C0",
    b"C1",
    b"CA",
    b"CIDToGIDMap",
    b"CL",
    b"ColorTransform",
    b"Colors",
    b"Columns",
    b"Coords",
    b"Count",
    b"CropBox",
    b"D",
    b"DA",
    b"DW",
    b"DW2",
    b"DamagedRowsBeforeError",
    b"Decode",
    b"Differences",
    b"Domain",
    b"EarlyChange",
    b"Encode",
    b"EncodedByteAlign",
    b"EndOfBlock",
    b"EndOfLine",
    b"Extend",
    b"F",
    b"FT",
    b"Ff",
    b"Filter",
    b"FirstChar",
    b"Flags",
    b"FontBBox",
    b"FontMatrix",
    b"FontName",
    b"FormType",
    b"FunctionType",
    b"Gamma",
    b"H",
    b"Height",
    b"I",
    b"IC",
    b"IT",
    b"ImageMask",
    b"InkList",
    b"Interpolate",
    b"K",
    b"L",
    b"LC",
    b"LE",
    b"LJ",
    b"LL",
    b"LLE",
    b"LLO",
    b"LW",
    b"LastChar",
    b"ML",
    b"Mask",
    b"Matrix",
    b"Matte",
    b"MaxLen",
    b"MediaBox",
    b"MissingWidth",
    b"N",
    b"Name",
    b"OP",
    b"OPM",
    b"Open",
    b"Opt",
    b"Order",
    b"Ordering",
    b"P",
    b"PaintType",
    b"PatternType",
    b"Predictor",
    b"Q",
    b"QuadPoints",
    b"R",
    b"RD",
    b"RI",
    b"Range",
    b"Rect",
    b"Registry",
    b"Rotate",
    b"Rows",
    b"S",
    b"SA",
    b"SM",
    b"SMaskInData",
    b"ShadingType",
    b"Size",
    b"StructParent",
    b"StructParents",
    b"Subtype",
    b"Supplement",
    b"Sy",
    b"T",
    b"TI",
    b"TK",
    b"TM",
    b"TU",
    b"TilingType",
    b"Title",
    b"Type",
    b"UserUnit",
    b"V",
    b"VE",
    b"Vertices",
    b"VerticesPerRow",
    b"W",
    b"W2",
    b"WMode",
    b"WhitePoint",
    b"Width",
    b"Widths",
    b"XHeight",
    b"XStep",
    b"YStep",
    b"ca",
    b"op",
];

#[derive(Clone, Copy, PartialEq)]
enum Want {
    /// Conserva la referencia.
    Nothing,
    /// Un espacio de color por nombre. El array conserva su referencia, que
    /// permite reutilizarlo.
    Scalar,
    Simple,
    /// También diccionarios, como los parámetros de un filtro.
    Dictionary,
}
impl Want {
    fn of(key: &[u8]) -> Self {
        match key {
            b"ColorSpace" | b"CS" => Self::Scalar,
            b"DecodeParms" | b"DP" => Self::Dictionary,
            _ if SIMPLE.binary_search(&key).is_ok() => Self::Simple,
            _ => Self::Nothing,
        }
    }
}

/// Memoria de un valor, en múltiplos aproximados de lo que ocupa un número.
fn weight(value: &Value) -> usize {
    1 + match value {
        Value::Array(a) => a.iter().map(weight).sum(),
        Value::Dict(d) => d.iter().map(|(key, v)| key.len() / 32 + weight(v)).sum(),
        Value::Name(s) | Value::Bytes(s) => s.len() / 32,
        _ => 0,
    }
}

impl Index {
    /// Sustituye las referencias a valores sencillos por su valor.
    pub fn inline(&self, bytes: &[u8], value: &mut Value) {
        self.replace(bytes, value, Want::Nothing, 0, &mut (1 << 20));
    }
    fn replace(&self, bytes: &[u8], value: &mut Value, want: Want, depth: usize, left: &mut usize) {
        if depth > 16 || *left == 0 {
            return;
        }
        match value {
            Value::Dict(d) => {
                for (key, v) in d {
                    if matches!(v, Value::Ref(_) | Value::Array(_) | Value::Dict(_)) {
                        let want = match (want, Want::of(key)) {
                            // Los espacios de color de los recursos.
                            (Want::Scalar, Want::Nothing) => Want::Scalar,
                            (_, own) => own,
                        };
                        self.replace(bytes, v, want, depth + 1, left);
                    }
                }
            }
            Value::Array(a) => {
                // Un array que empieza por un nombre es un espacio de color.
                let want = match want {
                    Want::Nothing if matches!(a.first(), Some(Value::Name(_))) => Want::Simple,
                    Want::Scalar => Want::Simple,
                    want => want,
                };
                for v in a {
                    if matches!(v, Value::Ref(_) | Value::Array(_) | Value::Dict(_)) {
                        self.replace(bytes, v, want, depth + 1, left);
                    }
                }
            }
            Value::Ref(id) if want != Want::Nothing => {
                if let Some(v) = self.simple(bytes, *id, want) {
                    // Límite para valores que se repiten unos dentro de otros o
                    // en muchos sitios. Al agotarlo ya no se lee ninguno más.
                    *left = left.saturating_sub(weight(&v));
                    if *left > 0 {
                        *value = v;
                        if matches!(value, Value::Array(_) | Value::Dict(_)) {
                            self.replace(bytes, value, want, depth + 1, left);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn simple(&self, bytes: &[u8], mut id: Id, want: Want) -> Option<Value> {
        for _ in 0..32 {
            if self.undefined(id) {
                return Some(Value::Null);
            }
            if want != Want::Dictionary && self.starts_dictionary(bytes, id) {
                return None;
            }
            let object = self.get(bytes, id).ok()?;
            match object.value {
                Value::Ref(next) => id = next,
                _ if object.stream.is_some() => return None,
                Value::Dict(_) if want != Want::Dictionary => return None,
                Value::Array(_) if want == Want::Scalar => return None,
                value => return Some(value),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys_are_sorted() {
        assert!(super::SIMPLE.is_sorted());
    }
}
