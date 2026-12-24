//! Mensajes CMS firmados (RFC 5652), tal como aparecen en una firma de PDF y en
//! un sello de tiempo. Solo se leen: la validez se decide en otros módulos.
use super::super::{
    der,
    der::{Item, Reader},
};
use super::crypto::{Algorithm, Hash, PublicKey};
use super::*;

const BROKEN: Error = Error::Pdf("mensaje de la firma");
const SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 2];
pub(super) const DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 1];
const CONTENT_TYPE: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 3];
const MESSAGE_DIGEST: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 4];
pub(super) const SIGNING_TIME: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 5];
const SIGNING_CERTIFICATE: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 2, 12];
const SIGNING_CERTIFICATE_V2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 2, 47];
// adbe-revocationInfoArchival, ISO 32000-2, 12.8.3.3.2.
const REVOCATION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x2f, 1, 1, 8];
// Respuesta OCSP dentro de los datos de revocación, RFC 5940.
const OCSP_RESPONSE: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 16, 2];

pub(super) struct Signed<'a> {
    pub kind: &'a [u8],
    pub content: Option<&'a [u8]>,
    pub certificates: Vec<&'a [u8]>,
    pub crls: Vec<&'a [u8]>,
    pub ocsps: Vec<&'a [u8]>,
    pub signers: Vec<Signer<'a>>,
}

pub(super) struct Attribute<'a> {
    pub kind: &'a [u8],
    pub values: Vec<Item<'a>>,
}

enum Owner<'a> {
    /// Emisor y número de serie, con sus etiquetas.
    Serial(&'a [u8], &'a [u8]),
    KeyId(&'a [u8]),
}

pub(super) struct Signer<'a> {
    owner: Owner<'a>,
    pub hash: Hash,
    algorithm: Algorithm,
    pub value: &'a [u8],
    /// Atributos firmados completos, con la etiqueta [0].
    raw: Option<&'a [u8]>,
    pub signed: Vec<Attribute<'a>>,
    pub unsigned: Vec<Attribute<'a>>,
}

fn attributes<'a>(item: &Item<'a>) -> Result<Vec<Attribute<'a>>> {
    let mut list = item.inside();
    let mut out: Vec<Attribute> = Vec::new();
    while let Some(attribute) = list.next()? {
        let mut attribute = attribute.inside();
        let kind = attribute.take(der::OID)?.body;
        let mut values = Vec::new();
        let mut set = attribute.take(der::SET)?.inside();
        while let Some(value) = set.next()? {
            values.push(value);
        }
        out.push(Attribute { kind, values });
    }
    Ok(out)
}

/// Único valor de un atributo. Repetirlo haría ambigua la firma.
pub(super) fn only<'a, 'b>(list: &'b [Attribute<'a>], kind: &[u8]) -> Result<Option<&'b Item<'a>>> {
    let mut found = list.iter().filter(|a| a.kind == kind);
    match (found.next(), found.next()) {
        (None, _) => Ok(None),
        (Some(Attribute { values, .. }), None) if values.len() == 1 => Ok(values.first()),
        _ => Err(BROKEN),
    }
}

impl<'a> Signed<'a> {
    /// Los bytes deben tener ya longitudes definidas. Véase `der::first`.
    pub fn read(bytes: &'a [u8]) -> Result<Self> {
        let mut file = Reader(bytes);
        let mut info = file.take(der::SEQUENCE)?.inside();
        file.end()?;
        if info.take(der::OID)?.body != SIGNED_DATA {
            return Err(BROKEN);
        }
        let mut data = info.take(0xa0)?.inside().take(der::SEQUENCE)?.inside();
        data.take(der::INTEGER)?;
        data.take(der::SET)?;
        let mut content = data.take(der::SEQUENCE)?.inside();
        let kind = content.take(der::OID)?.body;
        let content = match content.maybe(0xa0)? {
            Some(v) => Some(v.inside().take(der::OCTET_STRING)?.body),
            None => None,
        };
        let mut out = Self {
            kind,
            content,
            certificates: vec![],
            crls: vec![],
            ocsps: vec![],
            signers: vec![],
        };
        if let Some(list) = data.maybe(0xa0)? {
            let mut list = list.inside();
            while let Some(item) = list.next()? {
                // Las demás alternativas son certificados de atributos.
                if item.tag == der::SEQUENCE {
                    out.certificates.push(item.raw);
                }
            }
        }
        if let Some(list) = data.maybe(0xa1)? {
            let mut list = list.inside();
            while let Some(item) = list.next()? {
                if item.tag == der::SEQUENCE {
                    out.crls.push(item.raw);
                } else if item.tag == 0xa1 {
                    let mut other = item.inside();
                    if other.take(der::OID)?.body == OCSP_RESPONSE {
                        out.ocsps.push(other.take(der::SEQUENCE)?.raw);
                    }
                }
            }
        }
        let mut list = data.take(der::SET)?.inside();
        while let Some(item) = list.next()? {
            out.signers.push(Signer::read(&item)?);
        }
        if out.certificates.len() > 256 || out.crls.len() + out.ocsps.len() > 1024 {
            return Err(Error::Limit("datos de la firma"));
        }
        for signer in &out.signers {
            if let Some(archive) = only(&signer.signed, REVOCATION)? {
                let mut archive = archive.inside();
                for (tag, list) in [(0xa0, &mut out.crls), (0xa1, &mut out.ocsps)] {
                    if let Some(items) = archive.maybe(tag)? {
                        let mut items = items.inside().take(der::SEQUENCE)?.inside();
                        while let Some(item) = items.next()? {
                            list.push(item.raw);
                        }
                    }
                }
            }
        }
        Ok(out)
    }
    /// PDF exige un solo firmante por mensaje (ISO 32000-2, 12.8.3.4.3).
    pub fn signer(&self) -> Result<&Signer<'a>> {
        match &self.signers[..] {
            [signer] => Ok(signer),
            _ => Err(Error::Pdf("firmantes del mensaje")),
        }
    }
}

impl<'a> Signer<'a> {
    fn read(item: &Item<'a>) -> Result<Self> {
        let mut info = item.inside();
        info.take(der::INTEGER)?;
        let owner = match info.maybe(0x80)? {
            Some(id) => Owner::KeyId(id.body),
            None => {
                let mut id = info.take(der::SEQUENCE)?.inside();
                Owner::Serial(id.take(der::SEQUENCE)?.raw, id.take(der::INTEGER)?.raw)
            }
        };
        let hash = Hash::read(&info.take(der::SEQUENCE)?)?;
        let signed = info.maybe(0xa0)?;
        let algorithm = Algorithm::read(&info.take(der::SEQUENCE)?, Some(hash))?;
        let value = info.take(der::OCTET_STRING)?.body;
        let unsigned = info.maybe(0xa1)?;
        Ok(Self {
            owner,
            hash,
            algorithm,
            value,
            raw: signed.as_ref().map(|v| v.raw),
            signed: signed
                .as_ref()
                .map(attributes)
                .transpose()?
                .unwrap_or_default(),
            unsigned: unsigned
                .as_ref()
                .map(attributes)
                .transpose()?
                .unwrap_or_default(),
        })
    }
    pub fn owns(&self, certificate: &path::Node) -> bool {
        match self.owner {
            Owner::Serial(issuer, serial) => {
                certificate.data.issuer == issuer && certificate.data.serial == serial
            }
            Owner::KeyId(id) => certificate.key_id.as_deref() == Some(id),
        }
    }
    /// La referencia firmada al certificado impide sustituirlo por otro con la
    /// misma clave. Devuelve si existe.
    pub fn names(&self, certificate: &path::Node) -> Result<bool> {
        for (kind, implicit) in [
            (SIGNING_CERTIFICATE_V2, Hash::Sha256),
            (SIGNING_CERTIFICATE, Hash::Sha1),
        ] {
            let Some(value) = only(&self.signed, kind)? else {
                continue;
            };
            let mut ids = value.inside().take(der::SEQUENCE)?.inside();
            let mut first = ids.take(der::SEQUENCE)?.inside();
            let hash = match first.maybe(der::SEQUENCE)? {
                Some(v) if kind == SIGNING_CERTIFICATE_V2 => {
                    Hash::from_oid(v.inside().take(der::OID)?.body)?
                }
                Some(_) => return Err(BROKEN),
                None => implicit,
            };
            let expected = first.take(der::OCTET_STRING)?.body;
            if hash.digest(&[&certificate.data.der]) != expected {
                return Err(Error::Pdf("certificado distinto del firmado"));
            }
            return Ok(true);
        }
        Ok(false)
    }
    /// Comprueba el resumen del contenido y el valor. `digest` calcula el
    /// resumen de lo que se firma con el algoritmo del mensaje.
    pub fn check(
        &self,
        kind: &[u8],
        digest: impl FnOnce(Hash) -> Vec<u8>,
        plain: &[&[u8]],
        key: &PublicKey,
    ) -> std::result::Result<(), Fault> {
        let valid = match self.raw {
            Some(raw) => {
                let content_type = only(&self.signed, CONTENT_TYPE)?.ok_or(BROKEN)?;
                let declared = only(&self.signed, MESSAGE_DIGEST)?.ok_or(BROKEN)?;
                if content_type.tag != der::OID
                    || content_type.body != kind
                    || declared.tag != der::OCTET_STRING
                {
                    return Err(BROKEN.into());
                }
                if declared.body != digest(self.hash) {
                    return Err(Fault::Altered);
                }
                // La firma cubre los atributos con la etiqueta de conjunto.
                key.verify(self.algorithm, &[&[der::SET], &raw[1..]], self.value)?
            }
            // Sin atributos firmados, la clave firma directamente el contenido.
            None if kind == DATA => key.verify(self.algorithm, plain, self.value)?,
            None => return Err(BROKEN.into()),
        };
        if valid { Ok(()) } else { Err(Fault::Value) }
    }
}
