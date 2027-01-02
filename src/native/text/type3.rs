//! En una fuente Type 3 los caracteres son flujos PDF independientes.
//! La matriz del glifo se aplica después del escalado de texto.
use super::*;
use skrifa::raw::ps::{PredefinedEncoding, agl};
pub(in crate::native) struct Programs {
    pub matrix: Matrix,
    pub resources: Option<Dict>,
    /// Un carácter por código.
    pub chars: Vec<Character>,
}
pub(in crate::native) struct Character {
    pub id: Option<Id>,
    pub width: f64,
    pub text: String,
}
impl Programs {
    pub(super) fn load(doc: &Document, d: &Dict) -> Result<Self> {
        let matrix = Matrix(doc.resolve(d.req("FontMatrix")?)?.numbers()?);
        let first = d.req("FirstChar")?.uint()?;
        let last = d.req("LastChar")?.uint()?;
        let widths = doc.resolve(d.req("Widths")?)?;
        let widths = widths.array()?;
        if first > last || last > 255 || widths.len() != last - first + 1 {
            return Err(Error::Pdf("anchuras Type 3"));
        }
        let resources = d
            .opt("Resources")
            .map(|v| doc.resolve(v)?.dict().cloned().map_err(Error::from))
            .transpose()?;
        let procedures = doc.resolve(d.req("CharProcs")?)?;
        let procedures = procedures.dict()?;
        let enc = doc.resolve(d.req("Encoding")?)?;
        let mut names = HashMap::<u8, Vec<u8>>::new();
        let base = match &enc {
            Value::Dict(dict) => {
                if let Some(changes) = dict.opt("Differences") {
                    let mut code = 256;
                    for v in doc.resolve(changes)?.array()? {
                        if matches!(v, Value::Num(_)) {
                            code = v.uint()?;
                        } else {
                            let key =
                                u8::try_from(code).map_err(|_| Error::Pdf("código Type 3"))?;
                            names.insert(key, v.name()?.to_vec());
                            code += 1;
                        }
                    }
                }
                dict.opt("BaseEncoding").map(Value::name).transpose()?
            }
            _ => Some(enc.name()?),
        };
        let map = unicode_mapping(doc, d, false)?;
        let listed = listed(procedures);
        let mut chars = Vec::with_capacity(256);
        for code in 0..=255u8 {
            // Un código fuera de Widths no avanza, pero puede tener glifo.
            let width = usize::from(code).checked_sub(first);
            let width = width.and_then(|i| widths.get(i));
            let width = width.map_or(Ok(0.), Value::number)?;
            let name = match names.get(&code) {
                Some(name) => name.as_slice(),
                None if base == Some(b"MacExpertEncoding") => {
                    encoding::expert(code).unwrap_or(".notdef").as_bytes()
                }
                None if matches!(base, None | Some(b"StandardEncoding"))
                    || (32..=126).contains(&code) =>
                {
                    PredefinedEncoding::Standard.name(code).as_bytes()
                }
                None => {
                    let named = listed.get(&character(base, code));
                    named.copied().unwrap_or(b".notdef")
                }
            };
            let id = procedures
                .get(name)
                .or_else(|| procedures.opt(".notdef"))
                .map(Value::id)
                .transpose()?;
            let text = map
                .lookup(u64::from(code), &mut [0; 4])
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let inferred: String = std::str::from_utf8(name)
                        .ok()
                        .into_iter()
                        .flat_map(agl::name_to_chars)
                        .collect();
                    if inferred.is_empty() {
                        unicode(code, false).to_string()
                    } else {
                        inferred
                    }
                });
            chars.push(Character {
                id,
                width: width * matrix.0[0],
                text,
            });
        }
        Ok(Self {
            matrix,
            resources,
            chars,
        })
    }
}

/// Nombres de CharProcs por carácter, para los códigos de WinAnsiEncoding y
/// MacRomanEncoding. Un mismo carácter puede tener varios nombres.
fn listed(procedures: &Dict) -> HashMap<char, &[u8]> {
    let named = procedures.keys().filter_map(|name| {
        let ch = agl::name_to_char(std::str::from_utf8(name).ok()?)?;
        Some((ch, name.as_slice()))
    });
    named.collect()
}
fn character(base: Option<&[u8]>, code: u8) -> char {
    use skrifa::raw::tables::name::MacRomanMapping;
    if base == Some(b"MacRomanEncoding") {
        MacRomanMapping.decode(code)
    } else {
        unicode(code, false)
    }
}
