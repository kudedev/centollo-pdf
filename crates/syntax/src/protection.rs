//! Adaptación del diccionario PDF al manejador estándar. Aquí solo se
//! interpretan los objetos del documento. La autenticación y las operaciones
//! con las claves corresponden a pdf-crypt.
use super::*;
use pdf_crypt::{CryptFilter, Dictionary, Handler, Method, Password, Permissions, Refused};

pub(super) struct Protection {
    handler: Handler,
    dictionary: Option<Id>,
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

impl Protection {
    pub(super) fn open(
        index: &Index,
        data: &[u8],
        entry: &Value,
        file_id: &[u8],
        password: &str,
    ) -> Result<Self> {
        if password.len() > 4096 {
            return Err(Limit("contraseña"));
        }
        let dictionary = entry.id().ok();
        let value = index.resolve(data, entry.clone())?;
        let fields = fields(value.dict()?)?;
        // El adjunto hereda StmF salvo que EFF indique otro filtro.
        let shared_file_filter = match value.dict()?.opt("EFF") {
            None => true,
            Some(eff) => Some(eff.name()?) == fields.stm_f.as_deref(),
        };
        let handler =
            Handler::open(&fields, file_id, &Password(password).encodings()).map_err(|why| {
                match why {
                    Refused::Password => Error::Password,
                    Refused::Malformed(_) => Invalid("Encrypt"),
                    _ => Unsupported("manejador de cifrado"),
                }
            })?;
        if !handler.faults().is_empty() {
            return Err(Invalid("permisos de Encrypt"));
        }
        if matches!(handler.streams(), Method::Unknown(_))
            || matches!(handler.strings(), Method::Unknown(_))
        {
            return Err(Unsupported("filtro de cifrado"));
        }
        let files = match value.dict()?.opt("EFF") {
            Some(eff) => handler.named(eff.name()?),
            None => handler.streams().clone(),
        };
        Ok(Self {
            handler,
            dictionary,
            shared_file_filter,
            files,
        })
    }

    pub(super) fn permissions(&self) -> Access {
        let owner = self.handler.owner();
        let allows = |p| owner || self.handler.permissions().contains(p);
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
        if self.dictionary == Some(id)
            || matches!(self.handler.strings(), Method::Identity | Method::None)
        {
            return Ok(());
        }
        match value {
            Value::Bytes(b) => {
                *b = self
                    .handler
                    .decrypt_string((id.0, id.1), b)
                    .map_err(|_| Invalid("cadena cifrada"))?;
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
        Ok(Some(self.handler.named(name.unwrap_or(b"Identity"))))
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
        if ty == Some(b"XRef")
            || own.is_none() && ty == Some(b"Metadata") && !self.handler.encrypts_metadata()
        {
            return Ok(data.into());
        }
        let file = ty == Some(b"EmbeddedFile");
        if file && !self.permissions().copy {
            return Err(Unsupported("copia de adjuntos no autorizada"));
        }
        let method = match &own {
            Some(method) => method,
            None if file => &self.files,
            None => self.handler.streams(),
        };
        match method {
            Method::Identity | Method::None => return Ok(data.into()),
            Method::Unknown(_) => return Err(Unsupported("filtro de cifrado")),
            _ => {}
        }
        if data.len() > limit {
            return Err(Limit("flujo cifrado"));
        }
        let plain = self
            .handler
            .decrypt_stream((id.0, id.1), data, Some(method))
            .map_err(|_| Invalid("flujo cifrado"))?;
        Ok(plain.into())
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
            || !self.handler.encrypts_metadata()
            || !matches!(self.handler.strings(), Method::Aes128 | Method::Aes256)
            || self.handler.strings() != self.handler.streams()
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
        let ivs = pdf_crypt::Ivs::new();
        super::protected_output::protect_value(&self.handler, &ivs, id, value)?;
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
        let bytes = self
            .handler
            .encrypt_stream((id.0, id.1), data, None, &ivs)
            .map_err(|_| Invalid("flujo protegido"))?;
        dict.insert(b"Length".to_vec(), Value::Num(bytes.len() as f64));
        Ok(Some(bytes))
    }
}
