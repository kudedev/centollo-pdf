//! Serializa el diccionario de protección que proporciona pdf-crypt.
//! El manejador de la biblioteca se ocupa de las claves y de cada operación.
use super::{Dict, Error, Id, Keys, Result, Value};
use pdf_crypt::{Handler, Ivs, Password, Permissions, Protection};

pub struct ProtectedOutput {
    handler: Handler,
    ivs: Ivs,
    dictionary: Dict,
}
const FAILED: Error = Error::Invalid("protección de salida");

impl ProtectedOutput {
    pub fn new(owner: &str, user: &str, print: bool, copy: bool) -> Result<Self> {
        if owner == user
            || [owner, user].iter().any(|s| {
                !(8..=127).contains(&s.len())
                    || s.trim().is_empty()
                    || !s.bytes().all(|c| (32..=126).contains(&c))
            })
        {
            return Err(Error::Invalid("contraseñas de salida"));
        }
        let owner = Password(owner).prepared().map_err(|_| FAILED)?;
        let user = Password(user).prepared().map_err(|_| FAILED)?;
        let mut policy = Protection::DEFAULT;
        policy.owner = Some(&owner);
        policy.user = Some(&user);
        policy.permissions = Permissions::ACCESSIBILITY;
        if print {
            policy.permissions = policy
                .permissions
                .union(Permissions::PRINT)
                .union(Permissions::PRINT_HIGH);
        }
        if copy {
            policy.permissions = policy.permissions.union(Permissions::COPY);
        }
        let (handler, f) = Handler::create(&policy).map_err(|_| FAILED)?;
        if f.r != 6 || f.v != 5 {
            return Err(FAILED);
        }
        let mut filters = Dict::new();
        for filter in f.crypt_filters {
            filters.insert(
                filter.name,
                Value::Dict(Dict::from([
                    (b"CFM".to_vec(), Value::Name(filter.method.ok_or(FAILED)?)),
                    (b"Length".to_vec(), Value::Num(32.)),
                    (b"AuthEvent".to_vec(), Value::Name(b"DocOpen".to_vec())),
                ])),
            );
        }
        let bytes = |x: Option<Vec<u8>>| x.map(Value::Bytes).ok_or(FAILED);
        let dictionary = Dict::from([
            (b"Filter".to_vec(), Value::Name(f.filter)),
            (b"V".to_vec(), Value::Num(f.v as f64)),
            (b"R".to_vec(), Value::Num(f.r as f64)),
            (
                b"Length".to_vec(),
                Value::Num(f.length.ok_or(FAILED)? as f64),
            ),
            (b"P".to_vec(), Value::Num(f.p.ok_or(FAILED)? as f64)),
            (b"O".to_vec(), bytes(f.o)?),
            (b"U".to_vec(), bytes(f.u)?),
            (b"OE".to_vec(), bytes(f.oe)?),
            (b"UE".to_vec(), bytes(f.ue)?),
            (b"Perms".to_vec(), bytes(f.perms)?),
            (b"EncryptMetadata".to_vec(), Value::Bool(true)),
            (b"StmF".to_vec(), Value::Name(f.stm_f.ok_or(FAILED)?)),
            (b"StrF".to_vec(), Value::Name(f.str_f.ok_or(FAILED)?)),
            (b"CF".to_vec(), Value::Dict(filters)),
        ]);
        Ok(Self {
            handler,
            ivs: Ivs::new(),
            dictionary,
        })
    }

    pub fn dictionary(self) -> Dict {
        self.dictionary
    }
    pub fn protect(&self, id: Id, value: &mut Value) -> Result<()> {
        protect_value(&self.handler, &self.ivs, id, value)
    }
    pub fn stream(&self, id: Id, data: &[u8]) -> Result<Vec<u8>> {
        self.handler
            .encrypt_stream((id.0, id.1), data, None, &self.ivs)
            .map_err(|_| FAILED)
    }
}
pub(super) fn protect_value(handler: &Handler, ivs: &Ivs, id: Id, value: &mut Value) -> Result<()> {
    match value {
        Value::Bytes(b) => {
            *b = handler
                .encrypt_string((id.0, id.1), b, ivs)
                .map_err(|_| FAILED)?
        }
        Value::Array(values) => {
            for v in values {
                protect_value(handler, ivs, id, v)?;
            }
        }
        Value::Dict(d) => {
            if matches!(
                d.opt("Type").and_then(|v| v.name().ok()),
                Some(b"Sig" | b"DocTimeStamp" | b"XRef" | b"ObjStm")
            ) || d.opt("ByteRange").is_some()
            {
                return Err(Error::Unsupported(
                    "objeto firmado o estructural en copia protegida",
                ));
            }
            for v in d.values_mut() {
                protect_value(handler, ivs, id, v)?;
            }
        }
        _ => {}
    }
    Ok(())
}
