//! Firma CMS (RFC 5652) con los atributos de PAdES B-B, ETSI EN 319 142-1.
//! La hora va en el diccionario de firma: la norma prohíbe repetirla aquí.
use super::{certificate::Key, der, der::Reader, *};

const DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 1];
const SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 2];
const CONTENT_TYPE: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 3];
const MESSAGE_DIGEST: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 4];
// signing-certificate-v2, RFC 5035.
const SIGNING_CERTIFICATE: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 2, 47];
/// Sello de tiempo sobre el valor de la firma, RFC 3161, apéndice A.
pub const TIMESTAMP: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 2, 14];
const SHA256: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1];
const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
const ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2];

fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    der::encode(der::SEQUENCE, parts)
}
fn oid(bytes: &[u8]) -> Vec<u8> {
    der::encode(der::OID, &[bytes])
}

/// Atributos firmados. Es lo que recibe la clave, con SHA-256 como resumen.
pub fn attributes(certificate: &Certificate, digest: &[u8]) -> Vec<u8> {
    let attribute =
        |kind: &[u8], value: &[u8]| sequence(&[&oid(kind), &der::encode(der::SET, &[value])]);
    let octets = |bytes: &[u8]| der::encode(der::OCTET_STRING, &[bytes]);
    // ESSCertIDv2 omite el algoritmo porque SHA-256 es el valor implícito.
    let reference = sequence(&[&octets(&Sha256::digest(&certificate.der))]);
    der::set(
        der::SET,
        vec![
            attribute(CONTENT_TYPE, &oid(DATA)),
            attribute(MESSAGE_DIGEST, &octets(digest)),
            attribute(SIGNING_CERTIFICATE, &sequence(&[&sequence(&[&reference])])),
        ],
    )
}

/// Comprueba la forma del valor, no su autenticidad.
pub fn check_value(key: Key, value: &[u8]) -> Result<()> {
    let wrong = Error::Pdf("valor de la firma");
    match key {
        Key::Rsa(size) if value.len() == size => Ok(()),
        Key::Rsa(_) => Err(wrong),
        Key::Curve(size) => {
            let mut file = Reader(value);
            let mut pair = file.take(der::SEQUENCE)?.inside();
            file.end()?;
            for _ in 0..2 {
                let n = pair.take(der::INTEGER)?.body;
                if n.is_empty() || n.len() > size + 1 {
                    return Err(wrong);
                }
            }
            pair.end()
        }
    }
}

/// Longitud máxima del valor que puede devolver la clave.
pub fn value_capacity(key: Key) -> usize {
    match key {
        Key::Rsa(size) => size,
        Key::Curve(size) => 2 * size + 12,
    }
}

/// `stamp` es un sello de tiempo sobre el valor, que va sin firmar.
pub fn signed_data(
    chain: &[Certificate],
    key: Key,
    attributes: &[u8],
    value: &[u8],
    stamp: Option<&[u8]>,
) -> Vec<u8> {
    let signer = &chain[0];
    let version = der::encode(der::INTEGER, &[&[1]]);
    let hash = sequence(&[&oid(SHA256)]);
    let algorithm = match key {
        Key::Rsa(_) => sequence(&[&oid(RSA), &der::encode(der::NULL, &[])]),
        Key::Curve(_) => sequence(&[&oid(ECDSA_SHA256)]),
    };
    // Dentro del mensaje la etiqueta es [0]. La firma cubre la de conjunto.
    let mut signed = attributes.to_vec();
    signed[0] = 0xa0;
    let unsigned = stamp.map(|token| {
        let set = der::encode(der::SET, &[token]);
        der::encode(0xa1, &[&sequence(&[&oid(TIMESTAMP), &set])])
    });
    let info = sequence(&[
        &version,
        &sequence(&[&signer.issuer, &signer.serial]),
        &hash,
        &signed,
        &algorithm,
        &der::encode(der::OCTET_STRING, &[value]),
        &unsigned.unwrap_or_default(),
    ]);
    let content = sequence(&[
        &version,
        &der::encode(der::SET, &[&hash]),
        &sequence(&[&oid(DATA)]),
        &der::set(0xa0, chain.iter().map(|c| c.der.clone()).collect()),
        &der::encode(der::SET, &[&info]),
    ]);
    sequence(&[&oid(SIGNED_DATA), &der::encode(0xa0, &[&content])])
}
