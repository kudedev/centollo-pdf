//! Estado de revocación a partir de CRL (RFC 5280) y respuestas OCSP (RFC
//! 6960). El motor no se conecta: interpreta lo que trae el PDF o la aplicación.
use super::super::{
    certificate::{Extension, seconds},
    der,
    der::{Item, Reader},
};
use super::crypto::{Algorithm, Hash};
use super::path::{Node, OCSP_SIGNING, Pool, first, full_names};
use super::*;

const BROKEN: Error = Error::Pdf("datos de revocación");
const BASIC: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 0x30, 1, 1];
const SHA1: &[u8] = &[0x2b, 14, 3, 2, 26];
/// Diferencia admitida entre relojes, en segundos.
pub(super) const SKEW: i64 = 300;
/// Vigencia de un dato que no anuncia el siguiente.
const FRESH: i64 = 86400;

pub(super) fn time(item: &Item) -> Result<i64> {
    // RFC 5280 y RFC 6960 excluyen las fracciones de segundo. RFC 3161 no.
    let digits = match item.body.iter().position(|&b| b == b'.') {
        Some(at) if item.tag == 0x18 && item.body.ends_with(b"Z") => {
            let mut text = item.body[..at].to_vec();
            text.push(b'Z');
            return seconds(item.tag, &text);
        }
        Some(_) => return Err(BROKEN),
        None => item.body,
    };
    seconds(item.tag, digits)
}

/// Lo que declara quien informa sobre un certificado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    Good,
    /// Instante y motivo, si consta.
    Revoked(i64, Option<u8>),
}

struct List {
    raw: Vec<u8>,
    embedded: Option<usize>,
}
/// Datos de revocación disponibles.
#[derive(Default)]
pub(super) struct Archive {
    crls: Vec<List>,
    ocsps: Vec<List>,
}

/// Dato que decidió el estado, para conservarlo en el almacén DSS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Proof {
    Crl(usize),
    Ocsp(usize),
}

pub(super) struct Finding {
    pub standing: Standing,
    pub proof: Proof,
    /// Certificado delegado que firmó la respuesta, fuera de la cadena.
    pub responder: Option<Vec<u8>>,
    /// CRL que confirma ese certificado, si hizo falta.
    pub support: Option<Proof>,
}

struct Window {
    issued: i64,
    next: Option<i64>,
}
impl Window {
    /// Un estado favorable sirve para el instante pedido si se emitió antes de
    /// que el certificado caducase, porque después el emisor puede retirarlo de
    /// sus listas. Una revocación no prescribe, salvo la suspensión temporal.
    fn proves(&self, standing: Standing, at: i64, now: i64, node: &Node) -> bool {
        const HOLD: Option<u8> = Some(6);
        let current = self.issued <= node.data.validity[1]
            && (self.issued >= at || self.next.unwrap_or(self.issued + FRESH) >= at);
        let lasting = matches!(standing, Standing::Revoked(_, reason) if reason != HOLD);
        self.issued <= now + SKEW && (current || lasting)
    }
}

impl Archive {
    pub fn add_crl(&mut self, raw: &[u8], embedded: Option<usize>) {
        Self::add(&mut self.crls, raw, embedded);
    }
    pub fn add_ocsp(&mut self, raw: &[u8], embedded: Option<usize>) {
        Self::add(&mut self.ocsps, raw, embedded);
    }
    fn add(list: &mut Vec<List>, raw: &[u8], embedded: Option<usize>) {
        if let Some(old) = list.iter_mut().find(|v| v.raw == raw) {
            old.embedded = first(old.embedded, embedded);
        } else if list.len() < 1024 {
            let raw = raw.to_vec();
            list.push(List { raw, embedded });
        }
    }
    pub fn embedded(&self, proof: Proof) -> Option<usize> {
        match proof {
            Proof::Crl(i) => self.crls[i].embedded,
            Proof::Ocsp(i) => self.ocsps[i].embedded,
        }
    }
    pub fn bytes(&self, proof: Proof) -> &[u8] {
        match proof {
            Proof::Crl(i) => &self.crls[i].raw,
            Proof::Ocsp(i) => &self.ocsps[i].raw,
        }
    }
    /// Estado del certificado en `at` según lo firmado por su emisor. Una
    /// revocación prevalece sobre cualquier otro dato, y la más antigua sobre
    /// las demás.
    pub fn standing(
        &self,
        pool: &Pool,
        node: &Node,
        issuer: &Node,
        at: i64,
        now: i64,
    ) -> Option<Finding> {
        let mut good: Option<Finding> = None;
        let mut bad: Option<(i64, Finding)> = None;
        // Los datos ilegibles o de otro emisor se descartan sin más.
        let ocsps = self.ocsps.iter().enumerate().filter_map(|(i, item)| {
            let found = ocsp(&item.raw, self, pool, node, issuer, at, now);
            found.ok().flatten().map(|v| (Proof::Ocsp(i), v))
        });
        let crls = self.crls.iter().enumerate().filter_map(|(i, item)| {
            let found = crl(&item.raw, node, issuer, at, now);
            found
                .ok()
                .flatten()
                .map(|v| (Proof::Crl(i), (v, None, None)))
        });
        for (proof, (standing, responder, support)) in ocsps.chain(crls) {
            let finding = Finding {
                standing,
                proof,
                responder,
                support,
            };
            if let Standing::Revoked(date, _) = standing {
                if bad.as_ref().is_none_or(|(old, _)| date < *old) {
                    bad = Some((date, finding));
                }
                continue;
            }
            // Entre dos datos favorables, el que ya guarda el PDF.
            if good.as_ref().is_none_or(|old| {
                self.embedded(proof).is_some() && self.embedded(old.proof).is_none()
            }) {
                good = Some(finding);
            }
        }
        bad.map(|(_, finding)| finding).or(good)
    }
}

fn signed_by(issuer: &Node, algorithm: &Item, body: &[u8], signature: &[u8]) -> Result<bool> {
    let algorithm = Algorithm::read(algorithm, None)?;
    if algorithm.hash == Hash::Sha1 || issuer.key.weak() {
        return Ok(false);
    }
    issuer.key.verify(algorithm, &[body], signature)
}

/// Límites declarados de una CRL. Una lista parcial no prueba que el resto esté
/// en vigor: solo sirve si el certificado apunta al mismo punto de distribución.
fn in_scope(value: &[u8], node: &Node) -> Result<bool> {
    let mut point = Reader(value).take(der::SEQUENCE)?.inside();
    if let Some(name) = point.maybe(0xa0)? {
        let Some(names) = full_names(&name)? else {
            return Ok(false);
        };
        if !names
            .iter()
            .any(|n| node.crl_names.iter().any(|m| m == n.raw))
        {
            return Ok(false);
        }
    }
    while let Some(limit) = point.next()? {
        let set = limit.body != [0];
        match limit.tag {
            0x81 if set && node.authority => return Ok(false),
            0x82 if set && !node.authority => return Ok(false),
            0x81 | 0x82 => {}
            // Motivos parciales, lista indirecta o de atributos.
            _ if set => return Ok(false),
            _ => {}
        }
    }
    Ok(true)
}

fn crl(raw: &[u8], node: &Node, issuer: &Node, at: i64, now: i64) -> Result<Option<Standing>> {
    let mut file = Reader(raw);
    let mut whole = file.take(der::SEQUENCE)?.inside();
    file.end()?;
    let signed = whole.take(der::SEQUENCE)?;
    let algorithm = whole.take(der::SEQUENCE)?;
    let signature = whole.take(der::BIT_STRING)?.bits()?;
    let mut body = signed.inside();
    body.maybe(der::INTEGER)?;
    if body.take(der::SEQUENCE)?.raw != algorithm.raw {
        return Err(BROKEN);
    }
    if body.take(der::SEQUENCE)?.raw != node.data.issuer || !issuer.signs_lists() {
        return Ok(None);
    }
    let issued = time(&body.next()?.ok_or(BROKEN)?)?;
    let next = match body.0.first() {
        Some(0x17 | 0x18) => Some(time(&body.next()?.ok_or(BROKEN)?)?),
        _ => None,
    };
    let revoked = body.maybe(der::SEQUENCE)?;
    if let Some(list) = body.maybe(0xa0)? {
        let mut list = list.inside().take(der::SEQUENCE)?.inside();
        while let Some(item) = list.next()? {
            let extension = Extension::read(&item)?;
            match extension.kind {
                [0x55, 0x1d, 28] if !in_scope(extension.value, node)? => return Ok(None),
                [0x55, 0x1d, 28] => {}
                _ if extension.critical => return Ok(None),
                _ => {}
            }
        }
    }
    let mut standing = Standing::Good;
    let mut list = Reader(revoked.map_or(&[], |v| v.body));
    while let Some(entry) = list.next()? {
        let mut entry = entry.inside();
        if entry.take(der::INTEGER)?.raw != node.data.serial {
            continue;
        }
        let date = time(&entry.next()?.ok_or(BROKEN)?)?;
        let mut reason = None;
        if let Some(extensions) = entry.maybe(der::SEQUENCE)? {
            let mut extensions = extensions.inside();
            while let Some(item) = extensions.next()? {
                let extension = Extension::read(&item)?;
                if extension.kind == [0x55, 0x1d, 21] {
                    reason = Reader(extension.value)
                        .next()?
                        .and_then(|v| v.body.first().copied());
                }
            }
        }
        standing = Standing::Revoked(date, reason);
        break;
    }
    let proved = (Window { issued, next }).proves(standing, at, now, node)
        && signed_by(issuer, &algorithm, signed.raw, signature)?;
    Ok(proved.then_some(standing))
}

fn names(id: &Item, node: &Node, issuer: &Node) -> Result<bool> {
    let mut id = id.inside();
    let hash = Hash::read(&id.take(der::SEQUENCE)?)?;
    let name = id.take(der::OCTET_STRING)?.body;
    let key = id.take(der::OCTET_STRING)?.body;
    Ok(id.take(der::INTEGER)?.raw == node.data.serial
        && name == hash.digest(&[&issuer.subject])
        && key == hash.digest(&[&issuer.key_bits]))
}

type Answer = (Standing, Option<Vec<u8>>, Option<Proof>);
fn ocsp(
    raw: &[u8],
    archive: &Archive,
    pool: &Pool,
    node: &Node,
    issuer: &Node,
    at: i64,
    now: i64,
) -> Result<Option<Answer>> {
    let mut file = Reader(raw);
    let mut whole = file.take(der::SEQUENCE)?.inside();
    file.end()?;
    // 0 es una respuesta correcta. Los demás valores son errores sin firmar.
    if whole.take(0x0a)?.body != [0] {
        return Ok(None);
    }
    let mut kind = whole.take(0xa0)?.inside().take(der::SEQUENCE)?.inside();
    if kind.take(der::OID)?.body != BASIC {
        return Ok(None);
    }
    let mut basic = Reader(kind.take(der::OCTET_STRING)?.body)
        .take(der::SEQUENCE)?
        .inside();
    let signed = basic.take(der::SEQUENCE)?;
    let algorithm = basic.take(der::SEQUENCE)?;
    let signature = basic.take(der::BIT_STRING)?.bits()?;
    let certificates = basic.maybe(0xa0)?;
    let mut body = signed.inside();
    body.maybe(0xa0)?;
    let responder = body.next()?.ok_or(BROKEN)?;
    let produced = time(&body.next()?.ok_or(BROKEN)?)?;
    let mut answers = body.take(der::SEQUENCE)?.inside();
    let mut found = None;
    while let Some(answer) = answers.next()? {
        let mut answer = answer.inside();
        if !names(&answer.take(der::SEQUENCE)?, node, issuer)? {
            continue;
        }
        let status = answer.next()?.ok_or(BROKEN)?;
        let standing = match status.tag {
            0x80 => Standing::Good,
            0xa1 => {
                let mut info = status.inside();
                let date = time(&info.next()?.ok_or(BROKEN)?)?;
                let reason = info.maybe(0xa0)?;
                let reason = reason.and_then(|v| v.body.last().copied());
                Standing::Revoked(date, reason)
            }
            _ => return Ok(None),
        };
        let issued = time(&answer.next()?.ok_or(BROKEN)?)?;
        let next = match answer.maybe(0xa0)? {
            Some(v) => Some(time(&v.inside().next()?.ok_or(BROKEN)?)?),
            None => None,
        };
        if produced <= now + SKEW && (Window { issued, next }).proves(standing, at, now, node) {
            found = Some(standing);
        }
        break;
    }
    let Some(standing) = found else {
        return Ok(None);
    };
    let answers_as = |node: &Node| match responder.tag {
        0xa1 => responder.body == node.subject,
        0xa2 => {
            let id = responder.inside().take(der::OCTET_STRING);
            id.is_ok_and(|id| id.body == Hash::Sha1.digest(&[&node.key_bits]))
        }
        _ => false,
    };
    if answers_as(issuer) {
        return Ok(
            signed_by(issuer, &algorithm, signed.raw, signature)?.then_some((standing, None, None))
        );
    }
    // El emisor puede delegar en otro certificado que haya firmado él mismo.
    let mut candidates = Vec::new();
    if let Some(list) = certificates {
        let mut list = list.inside().take(der::SEQUENCE)?.inside();
        while let Some(item) = list.next()? {
            candidates.push(item.raw);
        }
    }
    for bytes in candidates.into_iter().take(16) {
        let Ok(delegate) = Node::read(bytes) else {
            continue;
        };
        if delegate.data.issuer == issuer.subject
            && answers_as(&delegate)
            && delegate.serves(OCSP_SIGNING)
            && !delegate.unsupported()
            && delegate.valid(produced)
            && issuer.issued(&delegate).unwrap_or(false)
            && signed_by(&delegate, &algorithm, signed.raw, signature)?
        {
            // Sin la marca de no comprobarlo, su estado debe constar en una CRL.
            let support = archive.crls.iter().position(|list| {
                matches!(
                    crl(&list.raw, &delegate, issuer, produced, now),
                    Ok(Some(Standing::Good))
                )
            });
            if delegate.no_check || support.is_some() {
                let support = support.filter(|_| !delegate.no_check).map(Proof::Crl);
                let known = pool.nodes.iter().any(|n| n.data.der == bytes);
                return Ok(Some((standing, (!known).then(|| bytes.to_vec()), support)));
            }
        }
    }
    Ok(None)
}

/// Consulta OCSP de un certificado. SHA-1 solo sirve aquí para nombrar al
/// emisor y es el resumen que entienden todos los servicios (RFC 5019).
pub(super) fn request(node: &Node, issuer: &Node) -> Vec<u8> {
    let sequence = |parts: &[&[u8]]| der::encode(der::SEQUENCE, parts);
    let octets = |bytes: &[u8]| der::encode(der::OCTET_STRING, &[bytes]);
    let algorithm = sequence(&[
        &der::encode(der::OID, &[SHA1]),
        &der::encode(der::NULL, &[]),
    ]);
    let id = sequence(&[
        &algorithm,
        &octets(&Hash::Sha1.digest(&[&issuer.subject])),
        &octets(&Hash::Sha1.digest(&[&issuer.key_bits])),
        &node.data.serial,
    ]);
    sequence(&[&sequence(&[&sequence(&[&sequence(&[&id])])])])
}
/// Forma mínima de una CRL, antes de guardarla.
pub(super) fn listed(raw: &[u8]) -> Result<()> {
    let mut file = Reader(raw);
    let mut whole = file.take(der::SEQUENCE)?.inside();
    file.end()?;
    whole.take(der::SEQUENCE)?;
    whole.take(der::SEQUENCE)?;
    whole.take(der::BIT_STRING)?.bits().map(drop)
}
/// Forma mínima de una respuesta, antes de guardarla.
pub(super) fn answered(raw: &[u8]) -> Result<()> {
    let mut file = Reader(raw);
    let mut whole = file.take(der::SEQUENCE)?.inside();
    file.end()?;
    match whole.take(0x0a)?.body {
        [0] => whole.take(0xa0).map(drop),
        _ => Err(Error::Unsupported("respuesta OCSP sin resultado")),
    }
}
