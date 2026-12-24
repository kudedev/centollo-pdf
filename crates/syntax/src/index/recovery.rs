//! Recuperación de lectura de un PDF pequeño con una sola revisión clásica.
//! Se recorren objetos completos desde la cabecera. Nunca se buscan cabeceras
//! de objeto dentro de flujos ni se mezclan revisiones.
use super::*;
use std::sync::OnceLock;

const MAX_BYTES: usize = 16 << 20;
const MAX_ENTRIES: usize = 100_000;
const INVALID: Error = Invalid("estructura no recuperable");

enum Repair {
    Stream(usize),
    FinalDictionary,
}
type Repairs = BTreeMap<usize, Repair>;

pub(super) struct Recovery {
    limit: usize,
    /// Un archivo pequeño, sin cifrar y con una sola revisión clásica admite
    /// primero las reparaciones que comprueban toda su estructura.
    classic: bool,
    repairs: OnceLock<Result<Repairs>>,
    /// Reconstrucción completa, que se hace una vez y solo tras un error.
    whole: OnceLock<Option<Box<Index>>>,
}

struct Layout {
    root: Id,
    entries: Vec<u64>,
    repairs: Repairs,
}

// Tabla de origen con numeración desde 1 que incluye también la fila libre
// del objeto 0. Cada fila debe confirmar el número y la generación esperados.
pub(super) fn align_rows(data: &[u8], trailer: &Dict, entries: &mut [(usize, Entry)]) {
    if !matches!(entries.first(), Some((1, Entry::Free)))
        || !(3..=MAX_ENTRIES).contains(&entries.len())
        || trailer.opt("Size").and_then(|v| v.uint().ok()) != Some(entries.len())
        || ["Prev", "XRefStm", "Encrypt"]
            .iter()
            .any(|k| trailer.opt(k).is_some())
    {
        return;
    }
    for (i, &(number, entry)) in entries.iter().enumerate().skip(1) {
        let Entry::Plain(offset, generation) = entry else {
            return;
        };
        let Some(slice) = data.get(offset..) else {
            return;
        };
        let mut cur = Cursor::new(&slice[..slice.len().min(64)]);
        if number != i + 1 || header(&mut cur).ok() != Some(Id(i as u32, generation)) {
            return;
        }
    }
    for (number, _) in entries {
        *number -= 1;
    }
}

impl Index {
    // Algunos productores escriben el entero de Length como «123endobj».
    // Solo se permite aquí, para la referencia y generación exactas. El
    // llamador comprueba que la longitud desemboca en endstream y endobj.
    pub(super) fn joined_length(&self, bytes: &[u8], id: Id) -> Result<usize> {
        let Some(Entry::Plain(offset, generation)) =
            self.entries.get(id.0 as usize).map(|&v| Slot(v).entry())
        else {
            return Err(INVALID);
        };
        let mut cur = at(bytes, offset)?;
        if generation != id.1 || header(&mut cur)? != id {
            return Err(INVALID);
        }
        let digits = cur.word()?.strip_suffix(b"endobj").ok_or(INVALID)?;
        if digits.len() > 10 || !digits.iter().all(u8::is_ascii_digit) {
            return Err(INVALID);
        }
        Cursor::new(digits).uint()
    }

    /// Habilita la recuperación de longitudes y del último diccionario.
    /// No hay coste de recorrido del fichero hasta el primer error.
    /// Lo que siga sin poder leerse se busca en el archivo entero.
    pub fn allow_stream_recovery(&mut self, size: usize, limit: usize) {
        if self.found.is_some() {
            return;
        }
        self.recovery = Some(Box::new(Recovery {
            limit,
            classic: size <= MAX_BYTES && self.single_classic && self.access().is_none(),
            repairs: OnceLock::new(),
            whole: OnceLock::new(),
        }));
        #[cfg(feature = "write")]
        {
            self.revision.repaired = true;
        }
    }

    /// Reconstruye referencias de una única revisión para mostrarla sin editarla.
    pub fn recover_classic(bytes: &[u8], decode: Decode, limit: usize) -> Result<Self> {
        let Layout {
            root,
            entries,
            repairs,
        } = scan(bytes, limit)?;
        Ok(Self {
            root,
            entries,
            single_classic: true,
            info: None,
            decode,
            cache: Mutex::default(),
            recovery: Some(Box::new(Recovery {
                limit,
                classic: true,
                repairs: OnceLock::from(Ok(repairs)),
                whole: OnceLock::new(),
            })),
            #[cfg(feature = "write")]
            revision: Revision {
                repaired: true,
                depth: 1,
                ..Default::default()
            },
            #[cfg(feature = "passwords")]
            protection: None,
            found: None,
        })
    }

    pub(super) fn retry_object(&self, bytes: &[u8], id: Id, error: Error) -> Result<Object> {
        let repair = self.recovery.as_ref().ok_or(error)?;
        if repair.classic
            && let Ok(object) = self.repair_object(bytes, id, error)
        {
            return Ok(object);
        }
        let whole = repair.whole.get_or_init(|| {
            let index = self.rebuilt(bytes, repair.limit).ok()?;
            Some(Box::new(index))
        });
        let object = whole.as_ref().ok_or(error)?.get(bytes, id);
        object.map_err(|_| error)
    }
    fn repair_object(&self, bytes: &[u8], id: Id, error: Error) -> Result<Object> {
        let repair = self.recovery.as_ref().ok_or(error)?;
        let Some(Entry::Plain(offset, generation)) =
            self.entries.get(id.0 as usize).map(|&v| Slot(v).entry())
        else {
            return Err(error);
        };
        if generation != id.1 {
            return Err(error);
        }
        // Algunos diccionarios contienen constantes decimales larguísimas.
        // Reintentar solo un objeto directo y completo de una vista pequeña.
        // Se conservan el tope de token y los límites de enteros y referencias.
        if matches!(error, Invalid("número")) {
            let mut cur = at(bytes, offset)?;
            if header(&mut cur)? == id
                && cur.rest().trim_ascii_start().starts_with(b"<<")
                && let Ok(value @ Value::Dict(_)) = cur.parse(0, true, true, &mut 1_000_000)
                && cur.expect(b"endobj").is_ok()
            {
                return Ok(Object {
                    value,
                    stream: None,
                    source: Some(offset..cur.pos),
                });
            }
        }
        let repairs = repair.repairs.get_or_init(|| {
            let layout = scan(bytes, repair.limit)?;
            if layout.root != self.root {
                return Err(INVALID);
            }
            Ok(layout.repairs)
        });
        let Some(repair) = repairs.as_ref().ok().and_then(|l| l.get(&offset)) else {
            return Err(error);
        };
        let mut cur = at(bytes, offset)?;
        if header(&mut cur)? != id {
            return Err(error);
        }
        let mut value = cur.value()?;
        let Value::Dict(ref mut dict) = value else {
            return Err(error);
        };
        let &Repair::Stream(len) = repair else {
            return Ok(Object {
                value,
                stream: None,
                source: Some(offset..cur.pos),
            });
        };
        dict.insert(b"Length".to_vec(), Value::Num(len as f64));
        cur.expect(b"stream")?;
        let range = stream(&mut cur, len)?;
        cur.expect(b"endobj")?;
        Ok(Object {
            value,
            stream: Some(range),
            source: Some(offset..cur.pos),
        })
    }
}

// El primer cierre debe estar en su propia línea y terminar el objeto.
// Un cierre dudoso invalida toda la recuperación, sin buscar otro candidato.
fn stream_length(cur: &mut Cursor<'_>) -> Result<usize> {
    let line = match cur.rest() {
        [13, 10, ..] => 2,
        [10 | 13, ..] => 1,
        _ => return Err(INVALID),
    };
    let data = &cur.rest()[line..];
    let end = data
        .windows(9)
        .position(|w| w == b"endstream")
        .ok_or(INVALID)?;
    let len = match &data[..end] {
        [.., 13, 10] => end - 2,
        [.., 10 | 13] => end - 1,
        [] => 0,
        _ => return Err(INVALID),
    };
    stream(cur, len)?;
    Ok(len)
}

// Falta la palabra xref. Solo admitir filas que comienzan con la entrada
// libre reservada para el objeto 0. La tabla completa se valida después.
fn starts_rows(mut cur: Cursor<'_>) -> bool {
    cur.rest().starts_with(b"0")
        && cur.uint() == Ok(0)
        && cur.uint().is_ok_and(|n| n > 0)
        && cur.uint() == Ok(0)
        && cur.uint() == Ok(65535)
        && cur.expect(b"f").is_ok()
}

fn scan(bytes: &[u8], limit: usize) -> Result<Layout> {
    if bytes.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let limit = limit.min(MAX_ENTRIES);
    let mut entries = Vec::<u64>::new();
    let mut repairs = Repairs::new();
    let mut cur = Cursor::new(bytes);
    cur.pos = bytes[..bytes.len().min(1024)]
        .windows(5)
        .position(|w| w == b"%PDF-")
        .ok_or(INVALID)?;
    loop {
        cur.skip();
        if cur.rest().starts_with(b"xref") || cur.rest().starts_with(b"trailer") || starts_rows(cur)
        {
            break;
        }
        let offset = cur.pos;
        let Id(n, generation) = header(&mut cur)?;
        let i = n as usize;
        if i == 0
            || i >= limit
            || entries
                .get(i)
                .is_some_and(|&v| !matches!(Slot(v).entry(), Entry::Missing))
        {
            return Err(INVALID);
        }
        if i >= entries.len() {
            entries.resize(i + 1, 0);
        }
        entries[i] = Slot::new(Entry::Plain(offset, generation))?.0;
        let value = cur.value()?;
        cur.skip();
        // El último diccionario puede terminar justo en la tabla. No se
        // confunde con un flujo, cuyo cierre siempre se comprueba aparte.
        if cur.rest().starts_with(b"xref")
            && matches!(&value, Value::Dict(d) if d.opt("Length").is_none())
        {
            repairs.insert(offset, Repair::FinalDictionary);
            break;
        }
        if cur.rest().starts_with(b"stream") {
            let d = value.dict()?;
            if matches!(
                d.opt("Type").and_then(|t| t.name().ok()),
                Some(b"XRef" | b"ObjStm")
            ) {
                return Err(INVALID);
            }
            cur.expect(b"stream")?;
            let start = cur;
            let declared = d.opt("Length").and_then(|v| v.uint().ok());
            if declared.is_none_or(|len| stream(&mut cur, len).is_err()) {
                cur = start;
                let len = stream_length(&mut cur)?;
                repairs.insert(offset, Repair::Stream(len));
            }
        }
        cur.expect(b"endobj")?;
    }
    if !cur.rest().starts_with(b"trailer") {
        if !starts_rows(cur) {
            cur.expect(b"xref")?;
        }
        let mut rows = 0usize;
        loop {
            cur.skip();
            if cur.rest().starts_with(b"trailer") {
                cur.expect(b"trailer")?;
                break;
            }
            let first = cur.uint()?;
            let count = cur.uint()?;
            if first.saturating_add(count) > limit || rows.saturating_add(count) > limit {
                return Err(INVALID);
            }
            rows += count;
            for i in first..first + count {
                // Una sección puede anunciar filas sobrantes al final.
                cur.skip();
                if i >= entries.len() && cur.rest().starts_with(b"trailer") {
                    break;
                }
                // Los desplazamientos y generaciones pueden estar dañados.
                // Una referencia libre nunca debe reactivar un objeto borrado.
                cur.uint()?;
                cur.uint()?;
                match cur.word()? {
                    b"n" => {}
                    b"f" if entries
                        .get(i)
                        .is_none_or(|&v| matches!(Slot(v).entry(), Entry::Missing)) => {}
                    _ => return Err(INVALID),
                }
            }
        }
    } else {
        cur.expect(b"trailer")?;
    }
    let trailer = cur.value()?;
    let t = trailer.dict()?;
    if ["Encrypt", "Prev", "XRefStm"]
        .iter()
        .any(|k| t.contains_key(k.as_bytes()))
    {
        return Err(INVALID);
    }
    let root = t.req("Root")?.id()?;
    let suffix = cur.rest().trim_ascii();
    let suffix = suffix.strip_suffix(b"%%EOF").unwrap_or(suffix).trim_ascii();
    if !suffix.is_empty()
        && !suffix
            .strip_prefix(b"startxref")
            .is_some_and(|n| n.trim_ascii().iter().all(u8::is_ascii_digit))
    {
        return Err(INVALID);
    }
    Ok(Layout {
        root,
        entries,
        repairs,
    })
}
