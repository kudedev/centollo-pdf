//! Datos de un certificado X.509 que hacen falta para firmar y para que la
//! persona reconozca el suyo. No comprueba su cadena ni si está revocado.
use super::{
    der,
    der::{Item, Reader},
    *,
};

const BROKEN: Error = Error::Pdf("certificado");

const COMMON_NAME: &[u8] = &[0x55, 4, 3];
const IDENTIFIER: &[u8] = &[0x55, 4, 5];
const ORGANIZATION: &[u8] = &[0x55, 4, 10];
pub(super) const KEY_USAGE: &[u8] = &[0x55, 0x1d, 15];
pub(super) const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
pub(super) const EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1];
// 1.3.6.1.5.5.7.1.3, qcStatements.
pub(super) const QUALIFIED: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 1, 3];
// ETSI EN 319 412-5: certificado cualificado y sus usos.
const QC_COMPLIANCE: &[u8] = &[4, 0, 0x8e, 0x46, 1, 1];
const QC_TYPE: &[u8] = &[4, 0, 0x8e, 0x46, 1, 6];
const QC_ESIGN: &[u8] = &[4, 0, 0x8e, 0x46, 1, 6, 1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    /// Bytes del módulo.
    Rsa(usize),
    /// Bytes de cada coordenada.
    Curve(usize),
}

/// Motivo por el que un certificado no sirve para firmar un documento.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    NotYetValid,
    Expired,
    /// El emisor no permite usarlo para firmar.
    Purpose,
    /// Clave RSA de menos de 2048 bits, curva de menos de 256 o de otro tipo.
    Key,
}

#[derive(Clone, Debug)]
pub struct Certificate {
    pub(super) der: Vec<u8>,
    /// Elementos DER completos, que identifican al firmante en la firma.
    pub(super) serial: Vec<u8>,
    pub(super) issuer: Vec<u8>,
    pub(super) key: Option<Key>,
    subject: Names,
    authority: Names,
    pub(super) validity: [i64; 2],
    signs: bool,
    qualified: bool,
}

#[derive(Clone, Debug, Default)]
struct Names {
    common: Option<String>,
    identifier: Option<String>,
    organization: Option<String>,
}
impl Names {
    fn read(raw: &[u8]) -> Result<Self> {
        let mut names = Self::default();
        let mut sets = Reader(raw);
        while let Some(set) = sets.next()? {
            let mut parts = set.inside();
            while let Some(part) = parts.next()? {
                let mut part = part.inside();
                let kind = part.take(der::OID)?.body;
                let value = part.next()?.ok_or(BROKEN)?;
                let slot = match kind {
                    COMMON_NAME => &mut names.common,
                    IDENTIFIER => &mut names.identifier,
                    ORGANIZATION => &mut names.organization,
                    _ => continue,
                };
                slot.get_or_insert(text(value.tag, value.body));
            }
        }
        Ok(names)
    }
    fn label(&self) -> &str {
        [&self.common, &self.organization, &self.identifier]
            .into_iter()
            .flatten()
            .next()
            .map_or("", String::as_str)
    }
}

// Sin caracteres de control: el nombre lo elige quien emite el certificado.
fn text(tag: u8, bytes: &[u8]) -> String {
    let raw = match tag {
        0x1e => {
            let units: Vec<_> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        0x14 => bytes.iter().map(|&b| char::from(b)).collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    raw.chars().filter(|c| !c.is_control()).take(256).collect()
}

// Segundos desde 1970. UTCTime y GeneralizedTime terminan siempre en Z.
pub(super) fn seconds(tag: u8, text: &[u8]) -> Result<i64> {
    let (year, rest) = match (tag, text.len()) {
        (0x17, 13) => text.split_at(2),
        (0x18, 15) => text.split_at(4),
        _ => return Err(BROKEN),
    };
    let number = |digits: &[u8]| {
        digits.iter().try_fold(0i64, |n, b| {
            b.is_ascii_digit()
                .then(|| n * 10 + i64::from(b - b'0'))
                .ok_or(BROKEN)
        })
    };
    let mut year = number(year)?;
    if tag == 0x17 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let mut part = [0; 5];
    for (n, digits) in part.iter_mut().zip(rest.as_chunks::<2>().0) {
        *n = number(digits)?;
    }
    let [month, day, hour, minute, second] = part;
    if rest[10] != b'Z'
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(BROKEN);
    }
    // Días del calendario gregoriano, con el año contado desde marzo.
    let shifted = year - i64::from(month < 3);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = 365 * shifted + shifted / 4 - shifted / 100 + shifted / 400 + day_of_year - 719_468;
    Ok(days * 86400 + hour * 3600 + minute * 60 + second)
}

fn key(info: &mut Reader) -> Result<Option<Key>> {
    let kind = info.take(der::SEQUENCE)?.inside().take(der::OID)?.body;
    let bits = info.take(der::BIT_STRING)?.body;
    let key = bits.split_first().ok_or(BROKEN)?.1;
    Ok(match kind {
        EC => {
            let (form, point) = key.split_first().ok_or(BROKEN)?;
            let size = point.len() / if *form == 4 { 2 } else { 1 };
            (size >= 32).then_some(Key::Curve(size))
        }
        RSA => {
            let modulus = Reader(key)
                .take(der::SEQUENCE)?
                .inside()
                .take(der::INTEGER)?
                .body;
            let size = modulus.len() - modulus.iter().take_while(|&&b| b == 0).count();
            (size >= 256).then_some(Key::Rsa(size))
        }
        _ => None,
    })
}

// La persona firma en su nombre solo si el emisor lo declara para firmas. Un
// certificado cualificado sin tipos equivale a uno de firma.
fn qualified(statements: &[u8]) -> Result<bool> {
    let (mut compliant, mut signs) = (false, None);
    let mut list = Reader(statements).take(der::SEQUENCE)?.inside();
    while let Some(statement) = list.next()? {
        let mut statement = statement.inside();
        match statement.take(der::OID)?.body {
            QC_COMPLIANCE => compliant = true,
            QC_TYPE => {
                let mut kinds = statement.take(der::SEQUENCE)?.inside();
                let signs = signs.get_or_insert(false);
                while let Some(kind) = kinds.next()? {
                    *signs |= kind.body == QC_ESIGN;
                }
            }
            _ => {}
        }
    }
    Ok(compliant && signs.unwrap_or(true))
}

pub(super) struct Extension<'a> {
    pub kind: &'a [u8],
    #[cfg(feature = "verification")]
    pub critical: bool,
    pub value: &'a [u8],
}

/// Elementos de un certificado, sin interpretar los que solo usa quien lo valida.
pub(super) struct Parts<'a> {
    /// Lo que firma el emisor, con su etiqueta.
    #[cfg(feature = "verification")]
    pub body: &'a [u8],
    pub serial: Item<'a>,
    pub issuer: Item<'a>,
    pub validity: [i64; 2],
    pub subject: Item<'a>,
    pub key: Item<'a>,
    pub extensions: Vec<Extension<'a>>,
    /// Algoritmo declarado dentro de lo firmado y fuera. Deben coincidir.
    #[cfg(feature = "verification")]
    pub algorithms: [&'a [u8]; 2],
    #[cfg(feature = "verification")]
    pub signature: &'a [u8],
}
impl<'a> Parts<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > limits::CERTIFICATE {
            return Err(Error::Limit("certificado"));
        }
        let mut file = Reader(bytes);
        let mut whole = file.take(der::SEQUENCE)?.inside();
        file.end()?;
        let signed = whole.take(der::SEQUENCE)?;
        let _outer = whole.take(der::SEQUENCE)?.raw;
        let _signature = whole.take(der::BIT_STRING)?.bits()?;
        whole.end()?;
        let mut body = signed.inside();
        body.maybe(0xa0)?;
        let serial = body.take(der::INTEGER)?;
        let _inner = body.take(der::SEQUENCE)?.raw;
        let issuer = body.take(der::SEQUENCE)?;
        let mut dates = body.take(der::SEQUENCE)?.inside();
        let mut validity = [0; 2];
        for date in &mut validity {
            let item = dates.next()?.ok_or(BROKEN)?;
            *date = seconds(item.tag, item.body)?;
        }
        let subject = body.take(der::SEQUENCE)?;
        let key = body.take(der::SEQUENCE)?;
        body.maybe(0x81)?;
        body.maybe(0x82)?;
        let mut extensions = Vec::new();
        if let Some(list) = body.maybe(0xa3)? {
            let mut list = list.inside().take(der::SEQUENCE)?.inside();
            while let Some(item) = list.next()? {
                extensions.push(Extension::read(&item)?);
            }
        }
        Ok(Self {
            #[cfg(feature = "verification")]
            body: signed.raw,
            serial,
            issuer,
            validity,
            subject,
            key,
            extensions,
            #[cfg(feature = "verification")]
            algorithms: [_inner, _outer],
            #[cfg(feature = "verification")]
            signature: _signature,
        })
    }
}
impl<'a> Extension<'a> {
    pub fn read(item: &Item<'a>) -> Result<Self> {
        let mut item = item.inside();
        let kind = item.take(der::OID)?.body;
        let _critical = item.maybe(der::BOOLEAN)?.is_some_and(|v| v.body != [0]);
        Ok(Self {
            kind,
            #[cfg(feature = "verification")]
            critical: _critical,
            value: item.take(der::OCTET_STRING)?.body,
        })
    }
}

impl Certificate {
    pub fn from_der(bytes: &[u8]) -> Result<Self> {
        let parts = Parts::read(bytes)?;
        // Sin la extensión KeyUsage el emisor no limita el uso de la clave.
        let (mut signs, mut is_qualified) = (true, false);
        for extension in &parts.extensions {
            match extension.kind {
                // digitalSignature o contentCommitment (nonRepudiation).
                KEY_USAGE => {
                    let bits = Reader(extension.value).take(der::BIT_STRING)?.body;
                    signs = bits.get(1).is_some_and(|b| b & 0xc0 != 0);
                }
                QUALIFIED => is_qualified = qualified(extension.value)?,
                _ => {}
            }
        }
        Ok(Self {
            serial: parts.serial.raw.to_vec(),
            issuer: parts.issuer.raw.to_vec(),
            key: key(&mut parts.key.inside())?,
            subject: Names::read(parts.subject.body)?,
            authority: Names::read(parts.issuer.body)?,
            validity: parts.validity,
            signs,
            qualified: is_qualified,
            der: bytes.to_vec(),
        })
    }
    /// Certificado completo en DER.
    pub fn as_der(&self) -> &[u8] {
        &self.der
    }

    /// Nombre del titular tal como lo escribió el emisor.
    pub fn holder(&self) -> &str {
        self.subject.label()
    }
    /// Número de identidad, sin el prefijo de ETSI EN 319 412-1 (IDCES-).
    pub fn identifier(&self) -> Option<&str> {
        let id = self.subject.identifier.as_deref()?;
        Some(match id.split_once('-') {
            Some((kind, rest))
                if kind.len() == 5
                    && kind.bytes().all(|b| b.is_ascii_uppercase())
                    && !rest.is_empty() =>
            {
                rest
            }
            _ => id,
        })
    }
    pub fn organization(&self) -> Option<&str> {
        self.subject.organization.as_deref()
    }
    pub fn issuer(&self) -> &str {
        self.authority.label()
    }
    /// Inicio y final de la validez, en segundos desde 1970.
    pub fn validity(&self) -> [i64; 2] {
        self.validity
    }
    /// El emisor lo declara cualificado para firma electrónica según eIDAS.
    /// Es una declaración: no se contrasta con las listas de confianza.
    pub fn qualified(&self) -> bool {
        self.qualified
    }
    /// Motivo para no firmar con él en el instante indicado, si lo hay.
    pub fn obstacle(&self, now: i64) -> Option<Obstacle> {
        if self.key.is_none() {
            Some(Obstacle::Key)
        } else if !self.signs {
            Some(Obstacle::Purpose)
        } else if now < self.validity[0] {
            Some(Obstacle::NotYetValid)
        } else if now > self.validity[1] {
            Some(Obstacle::Expired)
        } else {
            None
        }
    }
}
