//! Traducción de los datos del motor al protocolo JSON del evaluador.
use super::*;
use centollo_pdf::native::structure::{
    ContentItem, Dict, FileOwner, Keys, Value as Pdf, decode_string,
};
use centollo_pdf::native::write::verify::{Revocation, Trust};

fn nombre(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}
fn valor(v: &Pdf) -> Value {
    match v {
        Pdf::Null => Value::Null,
        Pdf::Bool(b) => json!(b),
        Pdf::Num(n) => json!(n),
        Pdf::Name(n) => json!(nombre(n)),
        Pdf::Bytes(b) => json!(decode_string(b).ok()),
        Pdf::Ref(id) => json!([id.0, id.1]),
        Pdf::Array(a) => a.iter().map(valor).collect(),
        Pdf::Dict(d) => diccionario(d),
    }
}
fn diccionario(d: &Dict) -> Value {
    Value::Object(d.iter().map(|(k, v)| (nombre(k), valor(v))).collect())
}
/// Verifica las firmas contra la raíz de prueba que prepara run.py.
fn comprobadas(doc: &Document, raiz: &str) -> Result<Value, Error> {
    let trust = Trust::new(&[fs::read(raiz)?])?.revocation(Revocation::IfAvailable);
    Ok(doc.verify_signatures(&trust)?.iter().map(|r| {
        json!({"campo":r.field,"clase":format!("{:?}",r.kind),"formato":r.format,
            "veredicto":format!("{:?}",r.verdict),"cambios":r.changes.map(|c|format!("{c:?}")),
            "revocacion":r.revocation_checked,"hora":r.proven.is_some()})
    }).collect())
}
fn preferencias(doc: &Document) -> Result<Value, Error> {
    let d = doc.viewer_preferences()?;
    let mut p = diccionario(&d);
    if let Some(v) = d.opt("PrintScaling") {
        p["PrintScaling"] = json!(v.name()? != b"None");
    }
    if let Some(v) = d.opt("Duplex") {
        p["Duplex"] = json!(match v.name()? {
            b"Simplex" => 1,
            b"DuplexFlipShortEdge" => 2,
            b"DuplexFlipLongEdge" => 3,
            _ => 0,
        });
    }
    Ok(p)
}
fn estructura(doc: &Document, out: &mut Map<String, Value>) -> Result<(), Error> {
    let mut arbol = Vec::new();
    let mut atributos = json!({});
    let mut propiedades = json!({});
    let mut espacios = json!({});
    let mut idiomas = json!({});
    let mut abreviaturas = json!({});
    let mut revisiones = json!({});
    let mut objetos = json!({});
    for e in doc.structure_elements()? {
        let k = e.role.as_str();
        arbol.push(json!([e.depth, k, e.alternate, e.actual, e.language]));
        idiomas[k] = json!(e.effective_language);
        abreviaturas[k] = json!(e.expansion);
        espacios[k] = json!(e.namespace);
        revisiones[k] = json!([
            e.revision,
            e.attributes.iter().map(|a| a.revision).collect::<Vec<_>>()
        ]);
        for a in e.attributes {
            for (key, v) in a.values {
                atributos[k][nombre(&key)] = valor(&v);
            }
        }
        for (key, v) in e.properties {
            propiedades[k][key] = valor(&v);
        }
        let mut refs = Vec::new();
        for c in e.content {
            if let ContentItem::Object { page, object } = c {
                refs.push(json!([page.map(|p| p.0), object.0, object.1]));
            }
        }
        objetos[k] = json!(refs);
    }
    for (name, value) in [
        ("estructura", json!(arbol)),
        ("idiomas", idiomas),
        ("abreviaturas", abreviaturas),
        ("atributos", atributos),
        ("propiedades", propiedades),
        ("espacios", espacios),
        ("revisiones", revisiones),
        ("objetos", objetos),
    ] {
        out.insert(name.into(), value);
    }
    Ok(())
}
fn asociados(doc: &Document) -> Result<Value, Error> {
    let mut files = doc.associated_files()?;
    for n in 1..=doc.page_count().min(20) {
        files.extend(doc.page_associated_files(n)?);
    }
    let mut map = std::collections::BTreeMap::<_, Vec<String>>::new();
    for file in files {
        let k = match file.owner {
            FileOwner::Catalog => "Catalog",
            FileOwner::Page(_) => "Page",
            FileOwner::Annotation(..) => "Annot",
            FileOwner::XObject(_) => "XObject",
            FileOwner::MarkedContent(_) => "BDC",
            FileOwner::Structure(_) => "StructElem",
            FileOwner::Part(_) => "DPart",
        };
        if let Some(name) = file.name {
            map.entry(k).or_default().push(name);
        }
    }
    Ok(json!(map))
}
fn relacionados(doc: &Document) -> Result<Value, Error> {
    let mut out = json!({});
    for a in doc.attachments()? {
        let mut entries = Vec::new();
        for f in doc.related_files(&a.key)? {
            let obj = doc.objects()?.get(f.stream)?;
            entries.push(json!([nombre(&f.key), f.name, obj.stream.map(|r| r.len())]));
        }
        out[a.key] = json!(entries);
    }
    Ok(out)
}
pub(super) fn amplia(doc: &Document, out: &mut Map<String, Value>) {
    let mut pon = |k: &str, v: Result<Value, Error>| {
        out.insert(
            k.into(),
            v.unwrap_or_else(|e| json!({"error":e.to_string()})),
        );
    };
    pon("cajas",doc.page_boxes(1).map(|p|json!({"MediaBox":p.media,"CropBox":p.crop,"BleedBox":p.bleed,"TrimBox":p.trim,"ArtBox":p.art})));
    pon("idioma", doc.language().map(|v| json!(v)));
    pon("identificador", doc.file_identifiers().map(|v| json!(v)));
    pon("miniatura", doc.thumbnail_size(1).map(|v| json!(v)));
    pon("preferencias", preferencias(doc));
    pon(
        "firmas",
        doc.signature_info().map(|s| {
            s.iter()
                .map(|s| json!({"subfiltro":s.subfilter,"rango":s.byte_range,"motivo":s.reason}))
                .collect()
        }),
    );
    if let Ok(raiz) = env::var("RAIZ") {
        pon("comprobadas", comprobadas(doc, &raiz));
        pon("admite_firma", Ok(doc.check_signable().is_ok().into()));
        pon("admite_cambios", Ok(doc.edit().is_ok().into()));
    }
    pon(
        "articulos",
        doc.articles().map(|a| {
            a.iter()
                .map(|a| json!([a.title, a.beads.iter().map(|b| b.page).collect::<Vec<_>>()]))
                .collect()
        }),
    );
    pon(
        "partes",
        doc.document_parts().map(|p| {
            p.iter()
                .filter(|p| p.first.is_some())
                .map(|p| json!([[p.first, p.last], diccionario(&p.metadata)]))
                .collect()
        }),
    );
    pon("asociados", asociados(doc));
    pon("relacionados", relacionados(doc));
    pon(
        "fuentes_cid",
        doc.cid_descriptors(1).map(|fs| {
            fs.iter()
                .map(|f| {
                    let mut classes = json!({});
                    for class in f.classes.keys() {
                        let mut d = Map::new();
                        for key in ["Ascent", "Descent", "CapHeight", "StemV", "AvgWidth"] {
                            if let Some(v) = f.metric(class, key) {
                                d.insert(key.into(), valor(v));
                            }
                        }
                        classes[nombre(class)] = Value::Object(d);
                    }
                    json!({"recurso":nombre(&f.resource),"panose":f.panose,"clases":classes})
                })
                .collect()
        }),
    );
    if let Err(e) = estructura(doc, out) {
        out.insert("estructura".into(), json!({"error":e.to_string()}));
    }
}
