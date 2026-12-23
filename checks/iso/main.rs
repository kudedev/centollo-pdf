//! Sonda de Centollo. El protocolo está en ../../README.md, apartado «Añadir un motor».
mod consultas;
use centollo_pdf::native::{Destination, Document, Error, FieldKind, Region, write::SaveMode};
use serde_json::{Map, Value, json};
use std::{env, fs, io, io::Write, panic, sync::Mutex};

fn abre(ruta: &str) -> Result<Document, Error> {
    match fs::read_to_string(format!("{ruta}.clave")) {
        Ok(clave) => Document::open_with_password(ruta, &clave),
        Err(_) => Document::open(ruta),
    }
}

fn destino(doc: &Document, d: &Option<Destination>) -> Value {
    let pagina = |id| {
        doc.page_number(id)
            .map_or_else(|e| format!("error {e}"), |n| format!("página {n}"))
    };
    match d {
        None => Value::Null,
        Some(Destination::Page(id)) => pagina(*id).into(),
        Some(Destination::Uri(u)) => format!("uri {u}").into(),
        Some(Destination::Named(n)) => match doc.named_destination(n) {
            Ok(Some(id)) => pagina(id).into(),
            _ => format!("nombre {n}").into(),
        },
    }
}

fn datos(doc: &Document) -> Value {
    let mut out = Map::new();
    let mut pon = |k: &str, v: Result<Value, Error>| {
        out.insert(
            k.into(),
            v.unwrap_or_else(|e| json!({"error": e.to_string()})),
        )
    };
    let paginas = 1..=doc.page_count().min(20);
    pon("paginas", Ok(doc.page_count().into()));
    pon(
        "tamanos",
        paginas
            .clone()
            .map(|n| doc.page_size(n).map(|s| json!(s)))
            .collect(),
    );
    pon(
        "textos",
        paginas
            .clone()
            .take(3)
            .map(|n| Ok(json!(doc.text_page(n)?.content)))
            .collect(),
    );
    pon(
        "etiquetas",
        paginas
            .clone()
            .map(|n| Ok(json!(doc.page_label(n)?)))
            .collect(),
    );
    pon("info", doc.metadata().map(|m| json!(m)));
    pon(
        "xmp",
        doc.xmp_metadata()
            .map(|m| json!(m.map(|b| String::from_utf8_lossy(&b).into_owned()))),
    );
    pon(
        "marcadores",
        doc.bookmarks().map(|l| {
            l.iter()
                .map(|b| json!([b.depth, b.title, destino(doc, &b.destination)]))
                .collect()
        }),
    );
    pon("anotaciones", doc.annotations(1).map(|l| {
        l.iter()
            .map(|a| json!({"tipo": a.kind, "limites": a.bounds, "contenido": a.contents, "autor": a.author, "destino": destino(doc, &a.destination), "visible": a.visible}))
            .collect()
    }));
    pon("campos", doc.form_fields(1).map(|l| {
        l.iter()
            .map(|c| {
                let tipo = match c.kind {
                    FieldKind::Text => "texto",
                    FieldKind::Checkbox => "casilla",
                    FieldKind::Radio => "opción",
                    FieldKind::PushButton => "botón",
                    FieldKind::List => "lista",
                    FieldKind::Combo => "desplegable",
                    FieldKind::Signature => "firma",
                    FieldKind::Unknown => "?",
                };
                json!({"nombre": c.name, "tipo": tipo, "valores": c.values, "opciones": c.choices.iter().map(|o| &o.label).collect::<Vec<_>>(),
                    "marcado": c.checked, "solo_lectura": c.read_only, "obligatorio": c.required, "multilinea": c.multiline})
            })
            .collect()
    }));
    let nombres = env::var("DESTINOS").unwrap_or_default();
    pon(
        "destinos",
        nombres
            .split(',')
            .map(|n| {
                let d = doc.named_destination(n)?;
                Ok((
                    n.to_string(),
                    d.map_or(Ok(Value::Null), |id| doc.page_number(id).map(|n| json!(n)))?,
                ))
            })
            .collect::<Result<Map<_, _>, Error>>()
            .map(Value::Object),
    );
    pon("adjuntos", doc.attachments().and_then(|l| {
        l.iter()
            .map(|a| Ok(json!({"nombre": a.name, "descripcion": a.description, "tipo": a.media_type, "datos": String::from_utf8_lossy(&doc.attachment_bytes(&a.key)?)})))
            .collect()
    }));
    pon(
        "capas",
        doc.layers().map(|l| {
            l.iter()
                .map(|c| (c.name.clone(), json!(c.visible)))
                .collect::<Map<_, _>>()
                .into()
        }),
    );
    pon("permisos", Ok(doc.access().map_or(Value::Null, |a| {
        json!({"imprimir": a.print, "imprimir_bien": a.print_high_resolution, "modificar": a.modify, "copiar": a.copy, "anotar": a.annotate,
            "rellenar": a.fill_forms, "montar": a.assemble, "propietario": a.owner})
    })));
    consultas::amplia(doc, &mut out);
    Value::Object(out)
}

/// Gira la primera página y cambia el primer campo de texto. Guarda cada cambio como revisión añadida y como archivo nuevo.
fn guarda(doc: &Document, ruta: &str) -> Result<String, Error> {
    if doc.access().is_some() {
        let clave = fs::read_to_string(format!("{ruta}.clave")).unwrap_or_default();
        for (sufijo, modo) in [("inc", SaveMode::Incremental), ("todo", SaveMode::Full)] {
            let bytes = doc.rotate_protected_page(1, 90, modo, &clave)?;
            fs::write(format!("{ruta}.giro-{sufijo}.pdf"), bytes)?;
        }
        return Ok("ok".into());
    }
    let campo = doc
        .form_fields(1)?
        .into_iter()
        .find(|c| c.kind == FieldKind::Text);
    for (sufijo, modo) in [
        ("inc", SaveMode::Incremental),
        ("todo", SaveMode::Optimized),
    ] {
        let mut e = doc.edit()?;
        e.rotate_page(1, 90)?;
        e.save_copy(format!("{ruta}.giro-{sufijo}.pdf"), modo)?;
        if let Some(c) = &campo {
            let mut e = doc.edit()?;
            e.set_text(1, c.annotation, "Nuevo")?;
            e.save_copy(format!("{ruta}.campo-{sufijo}.pdf"), modo)?;
        }
    }
    Ok("ok".into())
}

fn atiende(ruta: &str) -> Result<String, Error> {
    let doc = abre(ruta)?;
    if env::var_os("DATOS").is_some() {
        return Ok(format!("ok\t{}", datos(&doc)));
    }
    if env::var_os("GUARDA").is_some() {
        return guarda(&doc, ruta);
    }
    let [w, h] = doc.page_size(1)?;
    let mut r = doc.renderer();
    r.set_annotations(true);
    let (width, height) = ((w * 2.).round() as u32, (h * 2.).round() as u32);
    let img = r.region(
        1,
        2.,
        Region {
            x: 0,
            y: 0,
            width,
            height,
        },
    )?;
    if env::var_os("RESUMEN").is_some() {
        let mut h = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&img.as_raw(), &mut h);
        return Ok(format!("ok\t{:016x}", std::hash::Hasher::finish(&h)));
    }
    let mut f = fs::File::create(format!("{ruta}.motor.ppm"))?;
    write!(f, "P6\n{} {}\n255\n", img.width(), img.height())?;
    f.write_all(img.as_raw().as_ref())?;
    Ok("ok".into())
}

fn main() {
    panic::set_hook(Box::new(|_| {}));
    let rutas: Vec<String> = io::stdin().lines().map_while(Result::ok).collect();
    let cola = Mutex::new(rutas.iter());
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let Some(ruta) = cola.lock().unwrap().next() else {
                        break;
                    };
                    let linea = match panic::catch_unwind(|| atiende(ruta)) {
                        Ok(Ok(linea)) => linea,
                        Ok(Err(e)) => {
                            let clase = match e {
                                Error::Unsupported(_) => "no_admitido",
                                Error::Pdf(_) => "incorrecto",
                                Error::Limit(_) => "limite",
                                _ => "otro",
                            };
                            format!("error\t{clase}\t{e}")
                        }
                        Err(_) => "error\tpanico\tel motor entró en pánico".into(),
                    };
                    println!("{ruta}\t{linea}");
                }
            });
        }
    });
}
