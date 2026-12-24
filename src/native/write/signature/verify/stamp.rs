//! Sellos de tiempo de RFC 3161. La petición y la respuesta viajan por la red
//! que elija la aplicación.
use super::super::{der, der::Reader};
use super::cms::Signed;
use super::crypto::Hash;
use super::path::STAMPING;
use super::*;

const BROKEN: Error = Error::Pdf("sello de tiempo");
const TOKEN: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 1, 4];
const SHA256: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1];

/// Contenido de un sello cuya firma ya se comprobó.
#[derive(Debug)]
pub(super) struct Stamp {
    pub time: i64,
    /// Certificado de la autoridad de sellado.
    pub signer: usize,
    pub weak: bool,
    nonce: Option<Vec<u8>>,
}

/// Comprueba el sello sobre unos datos. La confianza se decide aparte.
pub(super) fn check(
    token: &[u8],
    digest: impl Fn(Hash) -> Vec<u8>,
    pool: &mut path::Pool,
    embedded: Option<usize>,
) -> std::result::Result<Stamp, Fault> {
    let (bytes, _) = der::first(token)?;
    let signed = Signed::read(&bytes)?;
    let content = signed
        .content
        .filter(|_| signed.kind == TOKEN)
        .ok_or(BROKEN)?;
    let mut info = Reader(content).take(der::SEQUENCE)?.inside();
    info.take(der::INTEGER)?;
    info.take(der::OID)?;
    let mut imprint = info.take(der::SEQUENCE)?.inside();
    let hash = Hash::read(&imprint.take(der::SEQUENCE)?)?;
    if imprint.take(der::OCTET_STRING)?.body != digest(hash) {
        return Err(Fault::Altered);
    }
    info.take(der::INTEGER)?;
    let time = status::time(&info.take(0x18)?)?;
    info.maybe(der::SEQUENCE)?;
    info.maybe(der::BOOLEAN)?;
    let nonce = info.maybe(der::INTEGER)?.map(|v| v.raw.to_vec());
    let signer = signed.signer()?;
    let mut owner = None;
    for bytes in &signed.certificates {
        let index = pool.add(bytes, embedded);
        owner = owner.or(index.filter(|&i| signer.owns(&pool.nodes[i])));
    }
    let owner = owner
        .or_else(|| pool.nodes.iter().position(|n| signer.owns(n)))
        .ok_or(Error::Pdf("certificado del sello de tiempo"))?;
    let node = &pool.nodes[owner];
    signer.check(TOKEN, |h| h.digest(&[content]), &[content], &node.key)?;
    // RFC 3161, 2.3 y 2.4.2: el certificado solo sirve para sellar, la
    // extensión es crítica y el sello nombra el certificado que lo firmó.
    let exclusive = matches!(&node.purposes, Some((true, list)) if list.len() == 1);
    if !signer.names(node)? || !exclusive || !node.serves(STAMPING) {
        return Err(Error::Pdf("certificado del sello de tiempo").into());
    }
    Ok(Stamp {
        time,
        signer: owner,
        weak: hash == Hash::Sha1 || signer.hash == Hash::Sha1 || node.key.weak(),
        nonce,
    })
}

/// Petición de sello para un resumen SHA-256, con un número que no se repite.
pub(in super::super) struct Query {
    pub bytes: Vec<u8>,
    digest: Vec<u8>,
    nonce: Vec<u8>,
}
impl Query {
    pub fn new(digest: &[u8]) -> Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|e| std::io::Error::other(e.to_string()))?;
        // Entero positivo con la codificación más corta.
        random[0] = random[0] & 0x7f | 0x40;
        let nonce = der::encode(der::INTEGER, &[&random]);
        let algorithm = der::encode(
            der::SEQUENCE,
            &[
                &der::encode(der::OID, &[SHA256]),
                &der::encode(der::NULL, &[]),
            ],
        );
        let imprint = der::encode(
            der::SEQUENCE,
            &[&algorithm, &der::encode(der::OCTET_STRING, &[digest])],
        );
        let bytes = der::encode(
            der::SEQUENCE,
            &[
                &der::encode(der::INTEGER, &[&[1]]),
                &imprint,
                &nonce,
                // Pide que el sello incluya su certificado.
                &der::encode(der::BOOLEAN, &[&[0xff]]),
            ],
        );
        Ok(Self {
            bytes,
            digest: digest.to_vec(),
            nonce,
        })
    }
    /// Extrae el sello de la respuesta y comprueba que corresponde a la petición.
    pub fn token(&self, response: &[u8]) -> Result<Vec<u8>> {
        let (bytes, _) = der::first(response)?;
        let mut whole = Reader(&bytes).take(der::SEQUENCE)?.inside();
        let status = whole.take(der::SEQUENCE)?.inside().take(der::INTEGER)?;
        // Concedido, o concedido con cambios que se comprueban a continuación.
        if !matches!(status.body, [0 | 1]) {
            return Err(Error::Unsupported("sello de tiempo denegado"));
        }
        let token = whole.take(der::SEQUENCE)?.raw;
        let mut pool = path::Pool::default();
        let digest = |hash| match hash {
            Hash::Sha256 => self.digest.clone(),
            _ => vec![],
        };
        let stamp = check(token, digest, &mut pool, None).map_err(|fault| match fault {
            Fault::Other(error) => error,
            Fault::Altered | Fault::Value => BROKEN,
        })?;
        if stamp.nonce.as_ref() != Some(&self.nonce) {
            return Err(BROKEN);
        }
        Ok(token.to_vec())
    }
}
