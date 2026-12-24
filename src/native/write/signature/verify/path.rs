//! Cadena de certificados hasta una raíz de confianza, RFC 5280, apartado 6.
//! Lo que no se sabe interpretar impide confiar, nunca se pasa por alto.
use super::super::{
    certificate::{KEY_USAGE, Parts, QUALIFIED},
    der,
    der::{Item, Reader},
};
use super::crypto::{Algorithm, Hash, PublicKey};
use super::*;

const SUBJECT_KEY: &[u8] = &[0x55, 0x1d, 14];
const CONSTRAINTS: &[u8] = &[0x55, 0x1d, 19];
const CRL_POINTS: &[u8] = &[0x55, 0x1d, 31];
const AUTHORITY_KEY: &[u8] = &[0x55, 0x1d, 35];
const PURPOSES: &[u8] = &[0x55, 0x1d, 37];
const AUTHORITY_ACCESS: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 1, 1];
// Extensiones críticas que no cambian la decisión: nombres alternativos y
// directivas, que solo restringen si alguien exige una concreta.
const HARMLESS: [&[u8]; 3] = [&[0x55, 0x1d, 17], &[0x55, 0x1d, 18], &[0x55, 0x1d, 32]];
const ACCESS_OCSP: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 0x30, 1];
const ACCESS_ISSUER: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 0x30, 2];
const OCSP_NO_CHECK: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 0x30, 1, 5];
pub(super) const STAMPING: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 3, 8];
pub(super) const OCSP_SIGNING: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 3, 9];
const DEPTH: usize = 10;

/// Certificado con los datos que intervienen en la validación.
pub(super) struct Node {
    pub data: Certificate,
    body: Vec<u8>,
    pub subject: Vec<u8>,
    pub key: PublicKey,
    /// Bits de la clave, que identifican al emisor en OCSP.
    pub key_bits: Vec<u8>,
    algorithm: Option<Algorithm>,
    signature: Vec<u8>,
    pub authority: bool,
    limit: Option<usize>,
    usage: Option<[u8; 2]>,
    pub purposes: Option<(bool, Vec<Vec<u8>>)>,
    pub key_id: Option<Vec<u8>>,
    issuer_key: Option<Vec<u8>>,
    /// Nombres de los puntos de distribución de CRL, tal como están escritos.
    pub crl_names: Vec<Vec<u8>>,
    pub crl_urls: Vec<String>,
    pub ocsp_urls: Vec<String>,
    pub issuer_urls: Vec<String>,
    pub no_check: bool,
    /// Restricciones que este lector no aplica.
    unsupported: bool,
}

pub(super) fn url(item: &Item) -> Option<String> {
    let text = std::str::from_utf8(item.body).ok()?;
    let web = ["http://", "https://"].iter().any(|s| {
        text.get(..s.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(s))
    });
    (item.tag == 0x86 && web && text.len() <= 2048 && text.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| text.to_owned())
}

/// Nombres completos de un DistributionPointName, o None si es relativo.
pub(super) fn full_names<'a>(point: &Item<'a>) -> Result<Option<Vec<Item<'a>>>> {
    let Some(names) = point.inside().maybe(0xa0)? else {
        return Ok(None);
    };
    let mut names = names.inside();
    let mut out = Vec::new();
    while let Some(name) = names.next()? {
        out.push(name);
    }
    Ok(Some(out))
}

impl Node {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let data = Certificate::from_der(bytes)?;
        let parts = Parts::read(bytes)?;
        let [inner, outer] = parts.algorithms;
        if inner != outer {
            return Err(Error::Pdf("algoritmo del certificado"));
        }
        let algorithm = Reader(inner).take(der::SEQUENCE)?;
        let key_bits = {
            let mut info = parts.key.inside();
            info.take(der::SEQUENCE)?;
            info.take(der::BIT_STRING)?.bits()?.to_vec()
        };
        let mut node = Self {
            data,
            body: parts.body.to_vec(),
            subject: parts.subject.raw.to_vec(),
            key: PublicKey::read(&parts.key)?,
            key_bits,
            // Un algoritmo desconocido solo impide usar esta cadena.
            algorithm: Algorithm::read(&algorithm, None).ok(),
            signature: parts.signature.to_vec(),
            authority: false,
            limit: None,
            usage: None,
            purposes: None,
            key_id: None,
            issuer_key: None,
            crl_names: vec![],
            crl_urls: vec![],
            ocsp_urls: vec![],
            issuer_urls: vec![],
            no_check: false,
            unsupported: false,
        };
        let mut seen = BTreeSet::new();
        for extension in &parts.extensions {
            if !seen.insert(extension.kind) {
                return Err(Error::Pdf("extensión repetida del certificado"));
            }
            let mut value = Reader(extension.value);
            match extension.kind {
                SUBJECT_KEY => node.key_id = Some(value.take(der::OCTET_STRING)?.body.to_vec()),
                AUTHORITY_KEY => {
                    let id = value.take(der::SEQUENCE)?.inside().maybe(0x80)?;
                    node.issuer_key = id.map(|v| v.body.to_vec());
                }
                CONSTRAINTS => {
                    let mut value = value.take(der::SEQUENCE)?.inside();
                    node.authority = value.maybe(der::BOOLEAN)?.is_some_and(|v| v.body != [0]);
                    node.limit = value.maybe(der::INTEGER)?.map(|v| match v.body {
                        [n @ 0..=127] => usize::from(*n),
                        _ => usize::MAX,
                    });
                }
                KEY_USAGE => {
                    let bits = value.take(der::BIT_STRING)?.body;
                    let bit = |n| bits.get(n).copied().unwrap_or(0);
                    node.usage = Some([bit(1), bit(2)]);
                }
                PURPOSES => {
                    let mut value = value.take(der::SEQUENCE)?.inside();
                    let mut list = Vec::new();
                    while let Some(kind) = value.next()? {
                        list.push(kind.body.to_vec());
                    }
                    node.purposes = Some((extension.critical, list));
                }
                CRL_POINTS => node.points(&value.take(der::SEQUENCE)?)?,
                AUTHORITY_ACCESS => {
                    let mut value = value.take(der::SEQUENCE)?.inside();
                    while let Some(access) = value.next()? {
                        let mut access = access.inside();
                        let kind = access.take(der::OID)?.body;
                        let list = match kind {
                            ACCESS_OCSP => &mut node.ocsp_urls,
                            ACCESS_ISSUER => &mut node.issuer_urls,
                            _ => continue,
                        };
                        list.extend(access.next()?.as_ref().and_then(url));
                    }
                }
                OCSP_NO_CHECK => node.no_check = true,
                // Restricciones de nombres (30) y de directivas (36).
                [0x55, 0x1d, 30 | 36] => node.unsupported = true,
                QUALIFIED => {}
                kind => node.unsupported |= extension.critical && !HARMLESS.contains(&kind),
            }
        }
        Ok(node)
    }
    fn points(&mut self, list: &Item) -> Result<()> {
        let mut list = list.inside();
        while let Some(point) = list.next()? {
            let mut point = point.inside();
            let Some(names) = point.maybe(0xa0)? else {
                continue;
            };
            for name in full_names(&names)?.unwrap_or_default() {
                self.crl_names.push(name.raw.to_vec());
                self.crl_urls.extend(url(&name));
            }
        }
        Ok(())
    }
    pub fn valid(&self, at: i64) -> bool {
        (self.data.validity[0]..=self.data.validity[1]).contains(&at)
    }
    fn signs(&self, byte: usize, bit: u8) -> bool {
        self.usage.is_none_or(|bits| bits[byte] & bit != 0)
    }
    /// cRLSign.
    pub fn signs_lists(&self) -> bool {
        self.signs(0, 0x02)
    }
    /// Sirve para el uso indicado: el emisor lo declara expresamente.
    pub fn serves(&self, purpose: &[u8]) -> bool {
        self.purposes
            .as_ref()
            .is_some_and(|(_, list)| list.iter().any(|v| v == purpose))
    }
    /// Firmó otro certificado, una CRL o una respuesta OCSP.
    pub fn issued(&self, other: &Self) -> Result<bool> {
        let algorithm = other
            .algorithm
            .ok_or(Error::Unsupported("algoritmo de firma"))?;
        self.key.verify(algorithm, &[&other.body], &other.signature)
    }
    fn may_issue(&self, other: &Self) -> bool {
        self.subject == other.data.issuer
            && match (&other.issuer_key, &self.key_id) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
    pub fn self_issued(&self) -> bool {
        self.subject == self.data.issuer
    }
    fn weak_link(&self) -> bool {
        self.algorithm.is_none_or(|a| a.hash == Hash::Sha1)
    }
}

/// El primero de dos lugares, si hay alguno.
pub(super) fn first(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    a.into_iter().chain(b).min()
}

/// Certificados conocidos. Las raíces de confianza ocupan los primeros lugares.
#[derive(Default)]
pub(super) struct Pool {
    pub nodes: Vec<Node>,
    /// Lugar del PDF donde termina el elemento que los contiene, si los guarda.
    pub embedded: Vec<Option<usize>>,
    pub roots: usize,
}

pub(super) struct Route {
    /// Índices desde el firmante hasta la raíz o hasta donde se pudo llegar.
    pub steps: Vec<usize>,
    pub outcome: std::result::Result<(), Reason>,
}

struct Search<'a> {
    pool: &'a Pool,
    at: i64,
    checks: usize,
    steps: Vec<usize>,
    longest: Vec<usize>,
    /// Motivo más preciso entre las cadenas que casi sirven.
    reason: Reason,
}

impl Pool {
    pub fn add(&mut self, bytes: &[u8], embedded: Option<usize>) -> Option<usize> {
        if let Some(at) = self.nodes.iter().position(|n| n.data.der == bytes) {
            self.embedded[at] = first(self.embedded[at], embedded);
            return Some(at);
        }
        if self.nodes.len() >= 1024 {
            return None;
        }
        // Un certificado ilegible no participa en ninguna cadena.
        self.nodes.push(Node::read(bytes).ok()?);
        self.embedded.push(embedded);
        Some(self.nodes.len() - 1)
    }
    pub fn trusted(&self, index: usize) -> bool {
        index < self.roots
    }
    /// Busca una cadena válida en el instante indicado.
    pub fn route(&self, leaf: usize, at: i64) -> Route {
        let mut search = Search {
            pool: self,
            at,
            checks: 256,
            steps: vec![leaf],
            longest: vec![leaf],
            reason: Reason::Untrusted,
        };
        if self.trusted(leaf) || search.climb() {
            return Route {
                steps: search.steps,
                outcome: Ok(()),
            };
        }
        Route {
            steps: search.longest,
            outcome: Err(search.reason),
        }
    }
}

impl Search<'_> {
    fn climb(&mut self) -> bool {
        let current = &self.pool.nodes[self.steps[self.steps.len() - 1]];
        if self.steps.len() > self.longest.len() {
            self.longest.clone_from(&self.steps);
        }
        if self.steps.len() >= DEPTH {
            return false;
        }
        // Los intermedios que se emiten a sí mismos no cuentan para el límite.
        let below = self.steps[1..]
            .iter()
            .filter(|&&i| !self.pool.nodes[i].self_issued())
            .count();
        for (index, parent) in self.pool.nodes.iter().enumerate() {
            if self.steps.contains(&index) || !parent.may_issue(current) {
                continue;
            }
            if self.checks == 0 {
                return false;
            }
            self.checks -= 1;
            if !parent.issued(current).unwrap_or(false) {
                continue;
            }
            let root = self.pool.trusted(index);
            // Una raíz de la primera versión de X.509 no declara que lo es.
            let authority = parent.authority || root && parent.usage.is_none();
            if !authority
                || !parent.signs(0, 0x04)
                || parent.limit.is_some_and(|limit| below > limit)
                || parent.unsupported
            {
                self.reason = Reason::Constraint;
                continue;
            }
            if current.weak_link() || parent.key.weak() {
                self.reason = Reason::Weak;
                continue;
            }
            if !root && !parent.valid(self.at) {
                self.reason = Reason::Expired;
                continue;
            }
            self.steps.push(index);
            if root || self.climb() {
                return true;
            }
            self.steps.pop();
        }
        false
    }
}

impl Node {
    /// Extensión crítica del propio firmante que no se sabe interpretar.
    pub fn unsupported(&self) -> bool {
        self.unsupported
    }
}
