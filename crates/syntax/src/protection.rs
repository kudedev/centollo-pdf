//! Adaptación del diccionario PDF al manejador estándar. Aquí solo se
//! interpretan los objetos del documento. La autenticación y las operaciones
//! con las claves corresponden a pdf-crypt.
use super::*;
use pdf_crypt::{CryptFilter, Dictionary, Fault, Handler, Method, Password, Permissions, Refused};

pub(super) struct Protection {
    /// Falta si la contraseña solo protege los adjuntos y no se conoce.
    handler: Option<Handler>,
    /// Permisos que declara un documento abierto sin contraseña.
    declared: Permissions,
    metadata: bool,
    strings: Method,
    streams: Method,
    dictionary: Option<Id>,
    #[cfg(feature = "write")]
    shared_file_filter: bool,
    /// Filtro de los adjuntos que no indican el suyo.
    files: Method,
}

fn integer(value: &Value) -> Result<i64> {
    let n = value.number()?;
    if n.fract() != 0. || !(i32::MIN as f64..=u32::MAX as f64).contains(&n) {
        return Err(Invalid("entero de Encrypt"));
    }
    Ok(n as i64)
}

/// Las claves que hacen falta, con sus valores indirectos resueltos, también en
/// los filtros de `CF` (ISO 32000-2, 7.3.10). Las demás no se copian.
fn direct(index: &Index, data: &[u8], d: &Dict) -> Result<Dict> {
    const KEYS: [&str; 15] = [
        "Filter",
        "V",
        "R",
        "Length",
        "P",
        "O",
        "U",
        "OE",
        "UE",
        "Perms",
        "StmF",
        "StrF",
        "EFF",
        "EncryptMetadata",
        "CF",
    ];
    let value = |v: &Value| index.resolve(data, v.clone());
    let method = |v: &Value| -> Result<Value> {
        let filter = value(v)?;
        let Value::Dict(d) = &filter else {
            return Ok(filter);
        };
        let mut out = Dict::new();
        if let Some(v) = d.opt("CFM") {
            out.insert(b"CFM".to_vec(), value(v)?);
        }
        Ok(Value::Dict(out))
    };
    let mut out = Dict::new();
    for key in KEYS {
        if let Some(v) = d.opt(key) {
            out.insert(key.into(), value(v)?);
        }
    }
    if let Some(Value::Dict(filters)) = out.get_mut(b"CF".as_slice()) {
        // Varios nombres pueden referirse al mismo filtro.
        let mut known = BTreeMap::new();
        for v in filters.values_mut() {
            *v = match &*v {
                Value::Ref(id) => match known.get(id) {
                    Some(found) => Value::clone(found),
                    None => known.entry(*id).or_insert(method(v)?).clone(),
                },
                v => method(v)?,
            };
        }
    }
    Ok(out)
}

fn fields(d: &Dict) -> Result<Dictionary> {
    let mut fields = Dictionary::default();
    let number = |name| d.opt(name).map(integer).transpose();
    let bytes = |name| {
        d.opt(name)
            .map(|v| match v {
                Value::Bytes(data) if data.len() <= 256 => Ok(data.clone()),
                _ => Err(Invalid("cadena de Encrypt")),
            })
            .transpose()
    };
    let name = |key| d.opt(key).map(|v| v.name().map(<[u8]>::to_vec)).transpose();
    fields.filter = d.req("Filter")?.name()?.to_vec();
    fields.v = number("V")?.unwrap_or_default();
    fields.r = number("R")?.unwrap_or_default();
    fields.length = number("Length")?;
    fields.p = number("P")?;
    fields.o = bytes("O")?;
    fields.u = bytes("U")?;
    fields.oe = bytes("OE")?;
    fields.ue = bytes("UE")?;
    fields.perms = bytes("Perms")?;
    fields.stm_f = name("StmF")?;
    fields.str_f = name("StrF")?;
    fields.encrypt_metadata = match d.opt("EncryptMetadata") {
        Some(Value::Bool(b)) => Some(*b),
        None => None,
        _ => return Err(Invalid("EncryptMetadata")),
    };
    if let Some(cf) = d.opt("CF") {
        for (name, value) in cf.dict()? {
            let mut item = CryptFilter::default();
            item.name = name.clone();
            item.method = value
                .dict()?
                .opt("CFM")
                .map(|v| v.name().map(<[u8]>::to_vec))
                .transpose()?;
            fields.crypt_filters.push(item);
        }
    }
    Ok(fields)
}

/// Texto descifrado. Hay productores que cifran un texto vacío como el vector
/// inicial solo, sin el bloque de relleno.
fn clear(result: std::result::Result<Vec<u8>, pdf_crypt::Error>, len: usize) -> Option<Vec<u8>> {
    match result {
        Err(e) if len == 16 && matches!(e.fault, Fault::Short { .. }) => Some(Vec::new()),
        result => result.ok(),
    }
}

impl Protection {
    pub(super) fn open(
        index: &Index,
        data: &[u8],
        entry: &Value,
        file_id: &[u8],
        password: &str,
        view: bool,
    ) -> Result<Self> {
        if password.len() > 4096 {
            return Err(Limit("contraseña"));
        }
        let dictionary = entry.id().ok();
        let value = index.resolve(data, entry.clone())?;
        let value = direct(index, data, value.dict()?)?;
        let fields = fields(&value)?;
        // El adjunto hereda StmF salvo que EFF indique otro filtro.
        let eff = value.opt("EFF").map(Value::name).transpose()?;
        #[cfg(feature = "write")]
        let shared_file_filter = eff.is_none_or(|eff| Some(eff) == fields.stm_f.as_deref());
        let identity = |name: &Option<Vec<u8>>| name.as_deref().is_none_or(|n| n == b"Identity");
        let handler = match Handler::open(&fields, file_id, &Password(password).encodings()) {
            Ok(handler) => Some(handler),
            // Si textos y contenidos no se cifran, la página se puede mostrar
            // sin la contraseña, que solo hace falta para los adjuntos.
            Err(Refused::Password)
                if view
                    && password.is_empty()
                    && matches!(fields.v, 4 | 5)
                    && identity(&fields.stm_f)
                    && identity(&fields.str_f) =>
            {
                None
            }
            Err(why) => {
                return Err(match why {
                    Refused::Password => Error::Password,
                    Refused::Malformed(_) => Invalid("Encrypt"),
                    _ => Unsupported("manejador de cifrado"),
                });
            }
        };
        let Some(handler) = handler else {
            return Ok(Self {
                handler: None,
                declared: Permissions::from_p(fields.p.unwrap_or_default(), fields.r),
                metadata: false,
                strings: Method::Identity,
                streams: Method::Identity,
                dictionary,
                #[cfg(feature = "write")]
                shared_file_filter,
                files: Method::Identity,
            });
        };
        if !handler.faults().is_empty() {
            return Err(Invalid("permisos de Encrypt"));
        }
        if matches!(handler.streams(), Method::Unknown(_))
            || matches!(handler.strings(), Method::Unknown(_))
        {
            return Err(Unsupported("filtro de cifrado"));
        }
        let files = eff.map_or_else(|| handler.streams().clone(), |eff| handler.named(eff));
        Ok(Self {
            declared: handler.permissions(),
            metadata: handler.encrypts_metadata(),
            strings: handler.strings().clone(),
            streams: handler.streams().clone(),
            handler: Some(handler),
            dictionary,
            #[cfg(feature = "write")]
            shared_file_filter,
            files,
        })
    }

    pub(super) fn permissions(&self) -> Access {
        let owner = self.handler.as_ref().is_some_and(Handler::owner);
        let allows = |p| owner || self.declared.contains(p);
        Access {
            owner,
            copy: allows(Permissions::COPY),
            print: allows(Permissions::PRINT),
            print_high_resolution: allows(Permissions::PRINT) && allows(Permissions::PRINT_HIGH),
            modify: allows(Permissions::MODIFY),
            annotate: allows(Permissions::ANNOTATE),
            fill_forms: allows(Permissions::FILL_FORMS) || allows(Permissions::ANNOTATE),
            assemble: allows(Permissions::ASSEMBLE) || allows(Permissions::MODIFY),
        }
    }

    pub(super) fn strings(&self, id: Id, value: &mut Value) -> Result<()> {
        if self.dictionary == Some(id) || matches!(self.strings, Method::Identity | Method::None) {
            return Ok(());
        }
        let handler = self.handler.as_ref().ok_or(Error::Password)?;
        match value {
            Value::Bytes(b) => {
                *b = clear(handler.decrypt_string((id.0, id.1), b), b.len())
                    .ok_or(Invalid("cadena cifrada"))?;
            }
            Value::Array(values) => {
                for v in values {
                    self.strings(id, v)?;
                }
            }
            Value::Dict(d) => {
                let ty = d.opt("Type").and_then(|v| v.name().ok());
                if ty == Some(b"XRef") {
                    return Ok(());
                }
                let signature =
                    matches!(ty, Some(b"Sig" | b"DocTimeStamp")) || d.opt("ByteRange").is_some();
                for (key, v) in d {
                    if !(signature && key == b"Contents") {
                        self.strings(id, v)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Método del filtro Crypt de un flujo, que debe ser el primero
    /// (ISO 32000-2, 7.4.10).
    fn named(&self, d: &Dict) -> Result<Option<Method>> {
        let filter = match d.opt("Filter") {
            Some(Value::Array(a)) => a.first(),
            v => v,
        };
        if filter.and_then(|v| v.name().ok()) != Some(b"Crypt") {
            return Ok(None);
        }
        let parameters = match d.opt("DecodeParms") {
            Some(Value::Array(a)) => a.first(),
            v => v,
        };
        let name = match parameters {
            Some(Value::Dict(d)) => d.opt("Name").map(Value::name).transpose()?,
            _ => None,
        };
        let name = name.unwrap_or(b"Identity");
        Ok(Some(match &self.handler {
            Some(handler) => handler.named(name),
            None if name == b"Identity" => Method::Identity,
            None => return Err(Error::Password),
        }))
    }

    pub(super) fn stream<'a>(
        &self,
        id: Id,
        d: &Dict,
        data: &'a [u8],
        limit: usize,
    ) -> Result<std::borrow::Cow<'a, [u8]>> {
        let ty = d.opt("Type").and_then(|v| v.name().ok());
        let own = self.named(d)?;
        if ty == Some(b"XRef") || own.is_none() && ty == Some(b"Metadata") && !self.metadata {
            return Ok(data.into());
        }
        let file = ty == Some(b"EmbeddedFile");
        if file && !self.permissions().copy {
            return Err(Unsupported("copia de adjuntos no autorizada"));
        }
        // Sin contraseña no se sabe si el adjunto está cifrado.
        if file && own.is_none() && self.handler.is_none() {
            return Err(Error::Password);
        }
        let method = match &own {
            Some(method) => method,
            None if file => &self.files,
            None => &self.streams,
        };
        match method {
            Method::Identity | Method::None => return Ok(data.into()),
            Method::Unknown(_) => return Err(Unsupported("filtro de cifrado")),
            _ => {}
        }
        if data.len() > limit {
            return Err(Limit("flujo cifrado"));
        }
        let handler = self.handler.as_ref().ok_or(Error::Password)?;
        let plain = handler.decrypt_stream((id.0, id.1), data, Some(method));
        Ok(clear(plain, data.len())
            .ok_or(Invalid("flujo cifrado"))?
            .into())
    }
}

#[cfg(feature = "write")]
impl Protection {
    pub(super) fn preserved_reference(&self) -> Result<Id> {
        if !self.permissions().modify {
            return Err(Unsupported("modificación no permitida"));
        }
        self.dictionary
            .ok_or(Unsupported("diccionario de cifrado directo"))
    }
    pub(super) fn output_reference(&self) -> Result<Id> {
        let p = self.permissions();
        if !(p.modify || p.fill_forms || p.annotate)
            || !self.shared_file_filter
            || !self.metadata
            || !matches!(self.strings, Method::Aes128 | Method::Aes256)
            || self.strings != self.streams
        {
            return Err(Unsupported("protección no editable"));
        }
        self.dictionary
            .ok_or(Unsupported("diccionario de cifrado directo"))
    }
    pub(super) fn protect_change(
        &self,
        id: Id,
        value: &mut Value,
        data: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>> {
        if self.output_reference()? == id {
            return Err(Unsupported("modificación de Encrypt"));
        }
        let handler = self.handler.as_ref().ok_or(Error::Password)?;
        let ivs = pdf_crypt::Ivs::new();
        super::protected_output::protect_value(handler, &ivs, id, value)?;
        let Some(data) = data else {
            return Ok(None);
        };
        let Value::Dict(dict) = value else {
            return Err(Invalid("flujo sin diccionario"));
        };
        // El escritor genera sus propios flujos. No aceptar una petición de
        // filtro de cifrado distinta de la que autenticó el lector.
        if dict
            .opt("Filter")
            .is_some_and(|v| !matches!(v.name().ok(), Some(b"FlateDecode" | b"DCTDecode")))
        {
            return Err(Unsupported("filtro de revisión protegida"));
        }
        let bytes = handler
            .encrypt_stream((id.0, id.1), data, None, &ivs)
            .map_err(|_| Invalid("flujo protegido"))?;
        dict.insert(b"Length".to_vec(), Value::Num(bytes.len() as f64));
        Ok(Some(bytes))
    }
}
