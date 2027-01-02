//! Optimización sin pérdida de una revisión completa. Las huellas solo sirven
//! de índice. Antes de compartir se comparan diccionarios y bytes exactos.
use super::super::filters;
use super::*;
use revision::Pending;
use std::borrow::Cow;
use std::hash::{DefaultHasher, Hasher};
use zlib_rs::{Deflate, DeflateFlush, Status};

type Aliases = BTreeMap<Id, Id>;
fn remap(v: &mut Value, aliases: &Aliases) -> bool {
    match v {
        Value::Ref(id) => {
            if let Some(&next) = aliases.get(id) {
                *id = next;
                true
            } else {
                false
            }
        }
        Value::Dict(d) => d
            .values_mut()
            .fold(false, |changed, v| remap(v, aliases) | changed),
        Value::Array(a) => a
            .iter_mut()
            .fold(false, |changed, v| remap(v, aliases) | changed),
        _ => false,
    }
}

fn category(v: &Value, stream: bool) -> Option<usize> {
    let d = v.dict().ok()?;
    if [
        "StructParent",
        "StructParents",
        "Metadata",
        "OC",
        "PieceInfo",
        "Ref",
        "OPI",
        "Alternates",
        "ID",
        "Name",
        "F",
        "AF",
        "LastModified",
    ]
    .iter()
    .any(|k| d.opt(k).is_some())
    {
        return None;
    }
    let ty = d.opt("Type").and_then(|v| v.name().ok());
    match (ty, d.opt("Subtype")?.name().ok()?, stream) {
        (Some(b"Font"), b"Type1" | b"TrueType" | b"Type0", false) => Some(0),
        (Some(b"XObject") | None, b"Image", true) => Some(usize::from(
            d.opt("SMask").is_some() || d.opt("Mask").is_some(),
        )),
        (Some(b"XObject") | None, b"Form", true) => Some(2),
        _ => None,
    }
}

fn normalized(mut v: Value, aliases: &Aliases) -> Value {
    if let Value::Dict(d) = &mut v {
        d.remove(b"Length".as_slice());
    }
    remap(&mut v, aliases);
    v
}

pub(super) fn deflate(
    input: &[u8],
    limit: usize,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>> {
    if limit == 0 {
        return Ok(None);
    }
    let mut codec = Deflate::new(6, true, 15);
    let mut out = Vec::new();
    let mut scratch = vec![0; limits::DEFLATED];
    loop {
        if stop() {
            return Err(Error::Cancelled);
        }
        let start = codec.total_in() as usize;
        let end = (start + limits::STEP).min(input.len());
        let flush = if end == input.len() {
            DeflateFlush::Finish
        } else {
            DeflateFlush::NoFlush
        };
        let status = codec
            .compress(&input[start..end], &mut scratch, flush)
            .map_err(|_| Error::Pdf("compresión Flate"))?;
        let size = codec.total_out() as usize;
        if size >= limit {
            return Ok(None);
        }
        let used = size - out.len();
        if start == codec.total_in() as usize && used == 0 {
            return Ok(None);
        }
        out.extend_from_slice(&scratch[..used]);
        if status == Status::StreamEnd {
            return Ok(Some(out));
        }
    }
}

// Diferencias horizontales TIFF. Solo se ensayan muestras de ocho bits
// en espacios directos sin cambio de color, dimensiones ni resolución.
fn predicted(d: &Dict, bytes: &[u8], stop: &dyn Fn() -> bool) -> Result<Option<(Dict, Vec<u8>)>> {
    if d.opt("Subtype") != Some(&name("Image")) || d.opt("BitsPerComponent") != Some(&number(8)) {
        return Ok(None);
    }
    let channels = match d.opt("ColorSpace").and_then(|v| v.name().ok()) {
        Some(b"DeviceRGB") => 3,
        Some(b"DeviceGray") => 1,
        Some(b"DeviceCMYK") => 4,
        _ => return Ok(None),
    };
    let Some(w) = d.opt("Width").and_then(|v| v.uint().ok()) else {
        return Ok(None);
    };
    let Some(h) = d.opt("Height").and_then(|v| v.uint().ok()) else {
        return Ok(None);
    };
    if !(2..=16777216).contains(&w) || (w * channels).checked_mul(h) != Some(bytes.len()) {
        return Ok(None);
    }
    let mut output = Vec::with_capacity(bytes.len());
    for row in bytes.chunks_exact(w * channels) {
        if stop() {
            return Err(Error::Cancelled);
        }
        output.extend_from_slice(&row[..channels]);
        output.extend(
            row[channels..]
                .iter()
                .zip(row)
                .map(|(c, prev)| c.wrapping_sub(*prev)),
        );
    }
    Ok(Some((
        dict([
            ("Predictor", number(2)),
            ("Colors", number(channels)),
            ("Columns", number(w)),
            ("BitsPerComponent", number(8)),
        ]),
        output,
    )))
}

fn compress(
    d: &mut Dict,
    bytes: &[u8],
    budget: usize,
    limit: usize,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>> {
    if bytes.len() < 128
        || budget < 16
        || d.opt("F").is_some()
        || d.opt("DP").is_some()
        || d.opt("DecodeParms").is_some()
        || matches!(
            d.opt("Type").and_then(|v| v.name().ok()),
            Some(b"Metadata" | b"XRef" | b"ObjStm")
        )
    {
        return Ok(None);
    }
    let decoded;
    let input = if d.opt("Filter").is_none() {
        bytes
    } else if filters::flate_only(d) && bytes.len() <= limit / 4 {
        // Evitar expandir sin límite una imagen que ya está comprimida.
        let Ok(plain) = filters::decode(d, bytes, (limit / 4).min(limits::RECODED)) else {
            return Ok(None);
        };
        decoded = plain;
        &decoded
    } else {
        return Ok(None);
    };
    let cap = (bytes.len() - 64).min(budget).min(limit / 4);
    let mut best = deflate(input, cap, stop)?;
    let mut predictor = None;
    let current = best.as_ref().map_or(cap, Vec::len);
    if input.len() <= limit / 4
        && current > input.len() / 32
        && current > 160
        && let Some((params, delta)) = predicted(d, input, stop)?
        && let Some(candidate) = deflate(&delta, current - 112, stop)?
    {
        predictor = Some(params);
        best = Some(candidate);
    }
    let Some(data) = best else { return Ok(None) };
    put(d, "Length", number(data.len()));
    put(d, "Filter", name("FlateDecode"));
    if let Some(params) = predictor {
        put(d, "DecodeParms", Value::Dict(params));
    }
    // Verificar con la misma ruta de lectura que usará el consumidor.
    let mut offset = 0;
    filters::visit(d, &data, input.len(), |part| {
        if input.get(offset..offset + part.len()) != Some(part) {
            return Err(centollo_syntax::Error::Invalid("verificación Flate"));
        }
        offset += part.len();
        Ok(())
    })?;
    if offset != input.len() {
        return Err(Error::Pdf("longitud tras compresión"));
    }
    Ok(Some(data))
}

impl Revision<'_> {
    fn source_object(&self, id: Id) -> Result<(Value, Option<&[u8]>)> {
        if let Some(item) = self.objects.get(&id) {
            return Ok((item.value.clone(), self.raw(id)));
        }
        let o = self.document.object(id)?;
        if !self.layout.is_empty() {
            organize::check_resource(&o.value)?;
        }
        Ok((o.value, o.stream.map(|r| &self.document.bytes()[r])))
    }

    fn candidates(&self, stop: &dyn Fn() -> bool) -> Result<(Vec<Id>, [Vec<Id>; 3])> {
        let mut todo = BTreeSet::new();
        let mut seen = BTreeMap::new();
        let mut candidates: [Vec<Id>; 3] = Default::default();
        let mut reachable = Vec::new();
        let mut trailer = self.document.index().revision().trailer.clone();
        put(&mut trailer, "Root", Value::Ref(self.document.index().root));
        if let Some(info) = &self.info {
            put(&mut trailer, "Info", info.clone());
        }
        encode::enqueue(&Value::Dict(trailer), &mut todo, &seen, self.next as usize)?;
        while let Some(id) = todo.pop_first() {
            if stop() {
                return Err(Error::Cancelled);
            }
            if seen.insert(id.0, (0, id.1)).is_some() {
                return Err(Error::Pdf("generaciones en conflicto"));
            }
            let (v, bytes) = self.source_object(id)?;
            if let Some(group) = category(&v, bytes.is_some()) {
                candidates[group].push(id);
            }
            encode::enqueue(&v, &mut todo, &seen, self.next as usize)?;
            reachable.push(id);
        }
        Ok((reachable, candidates))
    }

    // Las imágenes con las mismas muestras pueden venir de productores que
    // usan niveles de Flate distintos. Solo normalizar filtros sin parámetros.
    fn comparable(&self, id: Id, aliases: &Aliases) -> Result<(Value, Option<Cow<'_, [u8]>>)> {
        let (v, raw) = self.source_object(id)?;
        let mut attrs = normalized(v, aliases);
        let max = (self.document.options().surface_bytes / 4).min(limits::RECODED);
        if let (Value::Dict(d), Some(bytes)) = (&mut attrs, raw)
            && bytes.len() <= max
            && filters::flate_only(d)
            && let Ok(decoded) = filters::decode(d, bytes, max)
        {
            d.remove(b"Filter".as_slice());
            return Ok((attrs, Some(Cow::Owned(decoded))));
        }
        Ok((attrs, raw.map(Cow::Borrowed)))
    }
    fn aliases(&self, groups: [Vec<Id>; 3], stop: &dyn Fn() -> bool) -> Result<Aliases> {
        let mut aliases = Aliases::new();
        for group in groups {
            let mut index = BTreeMap::new();
            for id in group {
                if stop() {
                    return Err(Error::Cancelled);
                }
                let (attrs, data) = self.comparable(id, &aliases)?;
                let mut hash = DefaultHasher::new();
                let mut descriptor = Vec::new();
                encode::value(&mut descriptor, &attrs)?;
                hash.write(&descriptor);
                if let Some(bytes) = &data {
                    for block in bytes.chunks(limits::STEP) {
                        if stop() {
                            return Err(Error::Cancelled);
                        }
                        hash.write(block);
                    }
                }
                match index.entry(hash.finish()) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(id);
                    }
                    std::collections::btree_map::Entry::Occupied(slot) => {
                        let original = *slot.get();
                        let (prev, raw) = self.comparable(original, &aliases)?;
                        if prev == attrs && raw == data {
                            aliases.insert(id, original);
                        }
                    }
                }
            }
        }
        Ok(aliases)
    }

    pub(super) fn optimize(&mut self, stop: &dyn Fn() -> bool) -> Result<()> {
        let (reachable, groups) = self.candidates(stop)?;
        let aliases = self.aliases(groups, stop)?;
        self.optimized = true;
        // Una copia completa no necesita los contenedores ObjStm previos.
        // Evitar que sus huecos hagan crecer Size cada vez que se vuelve a guardar.
        if let Some(last) = reachable.iter().map(|id| id.0).max() {
            self.next = last + 1;
        }
        let limit = self.document.options().surface_bytes;
        for id in aliases.keys() {
            self.objects.remove(id);
            self.borrowed.remove(id);
        }
        for id in reachable {
            if stop() {
                return Err(Error::Cancelled);
            }
            if aliases.contains_key(&id) {
                continue;
            }
            let pending = self.objects.contains_key(&id);
            let (mut value, source) = self.source_object(id)?;
            let changed = !aliases.is_empty() && remap(&mut value, &aliases);
            if let Some(bytes) = source
                && let Value::Dict(d) = &mut value
            {
                let budget = if pending {
                    bytes.len()
                } else {
                    self.stream_budget
                };
                if let Some(data) = compress(d, bytes, budget, limit, stop)? {
                    if !pending {
                        self.stream_budget -= data.len();
                    }
                    self.borrowed.remove(&id);
                    self.objects.insert(
                        id,
                        Pending {
                            value,
                            data: Some(data),
                        },
                    );
                    continue;
                }
            }
            if changed {
                if let Some(item) = self.objects.get_mut(&id) {
                    item.value = value;
                } else {
                    if let Some(range) = self.document.object(id)?.stream {
                        self.borrowed.insert(id, &self.document.bytes()[range]);
                    }
                    self.store(id, value)?;
                }
            }
        }
        Ok(())
    }
}
