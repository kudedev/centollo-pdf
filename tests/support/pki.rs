//! Autoridad de certificación en miniatura, con claves P-256 fijas. Sirve para
//! probar revocaciones, caducidades y sellos sin claves guardadas en el
//! repositorio. checks/validation.py contrasta lo mismo con otros programas.
use p256::ecdsa::{Signature, SigningKey, signature::hazmat::PrehashSigner};
use sha1::Sha1;
use sha2::{Digest, Sha256};

pub const DAY: i64 = 86400;
const RSADSI: [u8; 6] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d];
pub const SHA256: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1];
pub const SHA1: &[u8] = &[0x2b, 14, 3, 2, 26];
pub const STAMPING: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 3, 8];
pub const OCSP_SIGNING: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 3, 9];
pub const SERVER: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 3, 1];

pub fn tlv(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let mut out = vec![tag];
    match body.len() {
        n @ 0..=127 => out.push(n as u8),
        n @ 128..=255 => out.extend([0x81, n as u8]),
        n => {
            assert!(n < 65536);
            out.extend([0x82, (n >> 8) as u8, n as u8]);
        }
    }
    out.extend(body);
    out
}
pub fn seq(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, parts)
}
pub fn oid(bytes: &[u8]) -> Vec<u8> {
    tlv(6, &[bytes])
}
fn rsadsi(tail: &[u8]) -> Vec<u8> {
    oid(&[&RSADSI[..], tail].concat())
}
pub fn octets(bytes: &[u8]) -> Vec<u8> {
    tlv(4, &[bytes])
}
fn bits(bytes: &[u8]) -> Vec<u8> {
    tlv(3, &[&[0], bytes])
}
fn flag() -> Vec<u8> {
    tlv(1, &[&[0xff]])
}
/// Etiqueta, contenido y resto de un elemento.
pub fn split(bytes: &[u8]) -> (u8, &[u8], &[u8]) {
    let (head, len) = match bytes[1] {
        n @ 0..=127 => (2, usize::from(n)),
        0x81 => (3, usize::from(bytes[2])),
        0x82 => (4, usize::from(bytes[2]) << 8 | usize::from(bytes[3])),
        n => panic!("{n}"),
    };
    (bytes[0], &bytes[head..head + len], &bytes[head + len..])
}

/// GeneralizedTime de un instante.
pub fn time(at: i64) -> Vec<u8> {
    let (mut days, rest) = (at.div_euclid(DAY), at.rem_euclid(DAY));
    let leap = |y: i64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let mut year = 1970;
    while days >= 365 + i64::from(leap(year)) {
        days -= 365 + i64::from(leap(year));
        year += 1;
    }
    let feb = 28 + i64::from(leap(year));
    let mut month = 1;
    for len in [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < len {
            break;
        }
        days -= len;
        month += 1;
    }
    let text = format!(
        "{year:04}{month:02}{:02}{:02}{:02}{:02}Z",
        days + 1,
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    );
    tlv(0x18, &[text.as_bytes()])
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
fn sign(n: u8, data: &[u8]) -> Vec<u8> {
    let value: Signature = key(n).sign_prehash(&Sha256::digest(data)).unwrap();
    value.to_der().as_bytes().to_vec()
}
fn ecdsa() -> Vec<u8> {
    seq(&[&oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2])])
}
fn point(n: u8) -> Vec<u8> {
    let key = key(n);
    key.verifying_key().to_sec1_point(false).as_bytes().to_vec()
}
/// Cuerpo, algoritmo y firma, como en un certificado o una CRL.
fn sealed(body: &[u8], signer: u8) -> Vec<u8> {
    seq(&[body, &ecdsa(), &bits(&sign(signer, body))])
}
pub fn name(common: &str) -> Vec<u8> {
    let part = seq(&[&oid(&[0x55, 4, 3]), &tlv(0x0c, &[common.as_bytes()])]);
    seq(&[&tlv(0x31, &[&part])])
}

#[derive(Clone)]
pub struct Cert {
    pub der: Vec<u8>,
    pub name: Vec<u8>,
    pub issuer: Vec<u8>,
    pub serial: u8,
    pub key: u8,
}
#[derive(Clone, Default)]
pub struct Profile<'a> {
    pub validity: [i64; 2],
    pub authority: bool,
    pub limit: Option<u8>,
    /// Bits de keyUsage: 0xc0 firma, 0x06 emite certificados y CRL.
    pub usage: Option<u8>,
    pub purposes: &'a [&'a [u8]],
    pub ocsp: Option<&'a str>,
    pub crl: Option<&'a str>,
    pub parent: Option<&'a str>,
    /// Extensiones añadidas tal cual: tipo, crítica y contenido.
    pub extra: &'a [(&'a [u8], bool, &'a [u8])],
}

fn extension(kind: &[u8], critical: bool, value: &[u8]) -> Vec<u8> {
    let critical = if critical { flag() } else { vec![] };
    seq(&[&oid(kind), &critical, &octets(value)])
}
fn link(url: &str) -> Vec<u8> {
    tlv(0x86, &[url.as_bytes()])
}
/// Emite un certificado. Sin emisor, se firma a sí mismo.
pub fn issue(title: &str, serial: u8, issuer: Option<&Cert>, p: &Profile) -> Cert {
    let subject = name(title);
    let (parent, signer) = match issuer {
        Some(c) => (c.name.clone(), c.key),
        None => (subject.clone(), serial),
    };
    let curve = [
        oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1]),
        oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7]),
    ]
    .concat();
    let mut list = Vec::new();
    if p.authority {
        let limit = p.limit.map(|n| tlv(2, &[&[n]])).unwrap_or_default();
        list.extend(extension(&[0x55, 0x1d, 19], true, &seq(&[&flag(), &limit])));
    }
    if let Some(usage) = p.usage {
        list.extend(extension(&[0x55, 0x1d, 15], true, &tlv(3, &[&[1, usage]])));
    }
    if !p.purposes.is_empty() {
        let kinds: Vec<_> = p.purposes.iter().flat_map(|k| oid(k)).collect();
        list.extend(extension(&[0x55, 0x1d, 37], true, &seq(&[&kinds])));
    }
    if let Some(url) = p.crl {
        let point = tlv(0xa0, &[&tlv(0xa0, &[&link(url)])]);
        list.extend(extension(
            &[0x55, 0x1d, 31],
            false,
            &seq(&[&seq(&[&point])]),
        ));
    }
    let mut access = Vec::new();
    for (kind, url) in [(1, p.ocsp), (2, p.parent)] {
        if let Some(url) = url {
            let kind = oid(&[0x2b, 6, 1, 5, 5, 7, 0x30, kind]);
            access.extend(seq(&[&kind, &link(url)]));
        }
    }
    if !access.is_empty() {
        let kind = [0x2b, 6, 1, 5, 5, 7, 1, 1];
        list.extend(extension(&kind, false, &seq(&[&access])));
    }
    for (kind, critical, value) in p.extra {
        list.extend(extension(kind, *critical, value));
    }
    let body = seq(&[
        &tlv(0xa0, &[&tlv(2, &[&[2]])]),
        &tlv(2, &[&[serial]]),
        &ecdsa(),
        &parent,
        &seq(&[&time(p.validity[0]), &time(p.validity[1])]),
        &subject,
        &seq(&[&seq(&[&curve]), &bits(&point(serial))]),
        &tlv(0xa3, &[&seq(&[&list])]),
    ]);
    Cert {
        der: sealed(&body, signer),
        name: subject,
        issuer: parent,
        serial,
        key: serial,
    }
}

/// CRL con los certificados revocados: número, fecha y motivo.
pub fn crl(issuer: &Cert, issued: i64, next: i64, revoked: &[(u8, i64, Option<u8>)]) -> Vec<u8> {
    crl_with(issuer, issued, next, revoked, &[])
}
pub fn crl_with(
    issuer: &Cert,
    issued: i64,
    next: i64,
    revoked: &[(u8, i64, Option<u8>)],
    extra: &[(&[u8], bool, &[u8])],
) -> Vec<u8> {
    let mut entries = Vec::new();
    for &(serial, date, reason) in revoked {
        let reason = reason.map(|r| {
            let value = extension(&[0x55, 0x1d, 21], false, &tlv(10, &[&[r]]));
            seq(&[&value])
        });
        let reason = reason.unwrap_or_default();
        entries.extend(seq(&[&tlv(2, &[&[serial]]), &time(date), &reason]));
    }
    if !entries.is_empty() {
        entries = seq(&[&entries]);
    }
    let mut list = Vec::new();
    for (kind, critical, value) in extra {
        list.extend(extension(kind, *critical, value));
    }
    if !list.is_empty() {
        list = tlv(0xa0, &[&seq(&[&list])]);
    }
    let body = seq(&[
        &tlv(2, &[&[1]]),
        &ecdsa(),
        &issuer.name,
        &time(issued),
        &time(next),
        &entries,
        &list,
    ]);
    sealed(&body, issuer.key)
}

pub struct Ocsp<'a> {
    pub issuer: &'a Cert,
    pub responder: &'a Cert,
    pub cert: &'a Cert,
    pub revoked: Option<(i64, u8)>,
    pub issued: i64,
    pub next: Option<i64>,
}
pub fn ocsp(o: &Ocsp) -> Vec<u8> {
    let id = seq(&[
        &seq(&[&oid(SHA1), &tlv(5, &[])]),
        &octets(&Sha1::digest(&o.issuer.name)),
        &octets(&Sha1::digest(point(o.issuer.key))),
        &tlv(2, &[&[o.cert.serial]]),
    ]);
    let status = match o.revoked {
        None => tlv(0x80, &[]),
        Some((at, reason)) => {
            let reason = tlv(0xa0, &[&tlv(10, &[&[reason]])]);
            tlv(0xa1, &[&time(at), &reason])
        }
    };
    let next = o.next.map(|t| tlv(0xa0, &[&time(t)])).unwrap_or_default();
    let body = seq(&[
        &tlv(0xa1, &[&o.responder.name]),
        &time(o.issued),
        &seq(&[&seq(&[&id, &status, &time(o.issued), &next])]),
    ]);
    let certificates = tlv(0xa0, &[&seq(&[&o.responder.der])]);
    let value = bits(&sign(o.responder.key, &body));
    let basic = seq(&[&body, &ecdsa(), &value, &certificates]);
    let kind = oid(&[0x2b, 6, 1, 5, 5, 7, 0x30, 1, 1]);
    let response = seq(&[&kind, &octets(&basic)]);
    seq(&[&tlv(10, &[&[0]]), &tlv(0xa0, &[&response])])
}

fn attribute(kind: &[u8], value: &[u8]) -> Vec<u8> {
    seq(&[kind, &tlv(0x31, &[value])])
}
/// Mensaje firmado con los atributos habituales.
pub struct Message<'a> {
    pub signer: &'a Cert,
    pub certificates: &'a [&'a Cert],
    /// Tipo de contenido y, si viaja dentro, sus bytes.
    pub kind: Vec<u8>,
    pub content: Option<&'a [u8]>,
    pub digest: Vec<u8>,
    pub hash: &'a [u8],
    /// Certificado que nombran los atributos.
    pub named: Option<&'a Cert>,
}
pub fn data() -> Vec<u8> {
    rsadsi(&[1, 7, 1])
}
pub fn message(m: &Message) -> Vec<u8> {
    let mut attributes = vec![
        attribute(&rsadsi(&[1, 9, 3]), &m.kind),
        attribute(&rsadsi(&[1, 9, 4]), &octets(&m.digest)),
    ];
    if let Some(named) = m.named {
        let id = seq(&[&octets(&Sha256::digest(&named.der))]);
        let value = seq(&[&seq(&[&id])]);
        attributes.push(attribute(&rsadsi(&[1, 9, 16, 2, 47]), &value));
    }
    attributes.sort();
    let attributes = attributes.concat();
    let signed = tlv(0x31, &[&attributes]);
    // Con SHA-1 en el resumen, la firma declara también SHA-1.
    let (algorithm, value) = if m.hash == SHA1 {
        let value: Signature = key(m.signer.key)
            .sign_prehash(&{
                let digest = Sha1::digest(&signed);
                digest.to_vec()
            })
            .unwrap();
        let algorithm = seq(&[&oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 1])]);
        (algorithm, value.to_der().as_bytes().to_vec())
    } else {
        (ecdsa(), sign(m.signer.key, &signed))
    };
    let info = seq(&[
        &tlv(2, &[&[1]]),
        &seq(&[&m.signer.issuer, &tlv(2, &[&[m.signer.serial]])]),
        &seq(&[&oid(m.hash)]),
        &tlv(0xa0, &[&attributes]),
        &algorithm,
        &octets(&value),
    ]);
    let content = m
        .content
        .map(|v| tlv(0xa0, &[&octets(v)]))
        .unwrap_or_default();
    let certificates: Vec<_> = m.certificates.iter().flat_map(|c| c.der.clone()).collect();
    let signed = seq(&[
        &tlv(2, &[&[3]]),
        &tlv(0x31, &[&seq(&[&oid(m.hash)])]),
        &seq(&[&m.kind, &content]),
        &tlv(0xa0, &[&certificates]),
        &tlv(0x31, &[&info]),
    ]);
    seq(&[&rsadsi(&[1, 7, 2]), &tlv(0xa0, &[&signed])])
}

/// Respuesta de una autoridad de sellado a una petición.
pub fn stamp(authority: &Cert, chain: &[&Cert], query: &[u8], at: i64) -> Vec<u8> {
    let (_, query, _) = split(query);
    let (_, _, rest) = split(query);
    let (_, _, tail) = split(rest);
    let imprint = &rest[..rest.len() - tail.len()];
    let (tag, nonce, _) = split(tail);
    assert_eq!(tag, 2);
    let info = seq(&[
        &tlv(2, &[&[1]]),
        &oid(&[0x2a, 3, 4]),
        imprint,
        &tlv(2, &[&[9]]),
        &time(at),
        &tlv(2, &[nonce]),
    ]);
    let token = message(&Message {
        signer: authority,
        certificates: chain,
        kind: rsadsi(&[1, 9, 16, 1, 4]),
        content: Some(&info),
        digest: Sha256::digest(&info).to_vec(),
        hash: SHA256,
        named: Some(authority),
    });
    seq(&[&seq(&[&tlv(2, &[&[0]])]), &token])
}
/// Firma con la clave de un certificado, en DER.
pub fn value(cert: &Cert, data: &[u8]) -> Vec<u8> {
    sign(cert.key, data)
}
