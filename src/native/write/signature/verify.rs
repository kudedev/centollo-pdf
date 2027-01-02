//! Comprobación de las firmas de un PDF. Las raíces de confianza, la hora y los
//! datos de revocación los aporta la aplicación: el motor nunca se conecta.
//! Ningún fallo se convierte en una firma válida. Lo que no se puede decidir se
//! devuelve como [`Verdict::Unknown`], según ETSI EN 319 102-1.
mod changes;
mod cms;
pub(super) mod crypto;
mod path;
pub(super) mod stamp;
mod status;
use super::super::super::interactive::string as decode;
use super::form::{self, Rules};
use super::message::TIMESTAMP;
use super::*;
use crate::source::Bytes;
pub use changes::Changes;
use cms::{DATA, SIGNING_TIME, Signed};
use crypto::{Algorithm, Hash};
use path::Pool;
use status::{Archive, Proof, SKEW, Standing};

const SIGNATURES: usize = 128;
/// Usos que no son de firma de documentos: servidores, código, sellos y OCSP.
const OTHER_PURPOSES: [u8; 4] = [1, 3, 8, 9];

/// Causa de que una comprobación no termine bien.
#[derive(Debug)]
pub(super) enum Fault {
    /// Los datos no son los que se firmaron.
    Altered,
    /// El valor no corresponde a la clave del certificado.
    Value,
    Other(Error),
}
impl From<Error> for Fault {
    fn from(e: Error) -> Self {
        Self::Other(e)
    }
}
impl From<centollo_syntax::Error> for Fault {
    fn from(e: centollo_syntax::Error) -> Self {
        Self::Other(e.into())
    }
}
impl Fault {
    fn verdict(&self) -> Verdict {
        match self {
            Self::Altered => Verdict::Invalid(Reason::Altered),
            Self::Value => Verdict::Invalid(Reason::Signature),
            Self::Other(Error::Pdf(_)) => Verdict::Invalid(Reason::Format),
            Self::Other(_) => Verdict::Unknown(Reason::Unsupported),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reason {
    /// La firma no cumple el formato o no cubre lo que debe.
    Format,
    /// Los bytes firmados cambiaron.
    Altered,
    /// El valor no corresponde al certificado.
    Signature,
    /// Hubo cambios que la propia firma prohíbe.
    Forbidden,
    /// La revisión firmada está intacta, pero el documento abierto muestra
    /// cambios que no son de formulario ni anotaciones, o no se pudo comparar.
    Modified,
    /// La cadena no llega a una raíz de confianza.
    Untrusted,
    /// Certificado fuera de su periodo de validez en la hora comprobada.
    Expired,
    Revoked,
    /// Faltan datos de revocación.
    Revocation,
    /// El emisor no permite este uso del certificado.
    Purpose,
    /// Un certificado de la cadena impone una condición que no se cumple o que
    /// este lector no sabe comprobar.
    Constraint,
    /// SHA-1 o RSA de menos de 2048 bits.
    Weak,
    /// Algoritmo o formato que este lector no conoce.
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Valid,
    Invalid(Reason),
    /// No hay datos suficientes para darla por válida ni por falsa.
    Unknown(Reason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Approval,
    /// Firma del autor, que limita los cambios posteriores.
    Certification,
    /// Sello de tiempo del documento.
    Timestamp,
}

/// Nivel de PAdES que alcanza la firma con lo que guarda el propio PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// B-B: firma básica.
    Basic,
    /// B-T: un sello de tiempo de confianza demuestra que ya existía.
    Timestamped,
    /// B-LT: guarda los certificados y los datos de revocación que la validan.
    LongTerm,
    /// B-LTA: otro sello posterior protege esos datos.
    Archived,
}

/// Exigencia sobre el estado de revocación de cada certificado de la cadena.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Revocation {
    /// Sin datos no se da por válida.
    #[default]
    Required,
    /// Sin datos vale, y [`Report::revocation_checked`] lo indica.
    IfAvailable,
    /// Solo se comprueba la cadena.
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RequestKind {
    Ocsp,
    Crl,
    /// Certificado del emisor, para completar la cadena.
    Issuer,
}
/// Dato que falta y dirección que indica el certificado para obtenerlo. La
/// dirección puede venir de un PDF ajeno: la aplicación decide si la consulta.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Request {
    pub kind: RequestKind,
    pub url: String,
    /// Cuerpo de una petición POST. Vacío si es GET.
    pub body: Vec<u8>,
}
impl Request {
    /// Content-Type del cuerpo.
    pub fn content_type(&self) -> Option<&'static str> {
        (self.kind == RequestKind::Ocsp).then_some("application/ocsp-request")
    }
}

/// En quién confía la aplicación y qué datos aporta a la comprobación.
#[derive(Clone, Debug, Default)]
pub struct Trust {
    roots: Vec<Vec<u8>>,
    certificates: Vec<Vec<u8>>,
    crls: Vec<Vec<u8>>,
    ocsps: Vec<Vec<u8>>,
    time: Option<i64>,
    revocation: Revocation,
    answered: BTreeSet<Request>,
}
impl Trust {
    /// Raíces de confianza en DER. Sin ninguna, no hay firmas válidas.
    pub fn new<T: AsRef<[u8]>>(roots: &[T]) -> Result<Self> {
        if roots.len() > 512 {
            return Err(Error::Limit("raíces de confianza"));
        }
        let mut trust = Self::default();
        for root in roots {
            path::Node::read(root.as_ref())?;
            trust.roots.push(root.as_ref().to_vec());
        }
        Ok(trust)
    }
    /// Hora de la comprobación. Sin ella se usa la del equipo.
    pub fn at(mut self, time: SystemTime) -> Result<Self> {
        self.time = Some(epoch(time)?);
        Ok(self)
    }
    pub fn revocation(mut self, revocation: Revocation) -> Self {
        self.revocation = revocation;
        self
    }
    /// Certificado intermedio en DER. No se confía en él por sí mismo.
    pub fn add_certificate(&mut self, der: &[u8]) -> Result<()> {
        path::Node::read(der)?;
        Self::add(&mut self.certificates, der)
    }
    pub fn add_crl(&mut self, der: &[u8]) -> Result<()> {
        status::listed(der)?;
        Self::add(&mut self.crls, der)
    }
    pub fn add_ocsp(&mut self, der: &[u8]) -> Result<()> {
        status::answered(der)?;
        Self::add(&mut self.ocsps, der)
    }
    fn add(list: &mut Vec<Vec<u8>>, der: &[u8]) -> Result<()> {
        if list.iter().any(|v| v == der) {
            return Ok(());
        }
        if list.len() >= 512 {
            return Err(Error::Limit("datos de validación"));
        }
        list.push(der.to_vec());
        Ok(())
    }
    /// Incorpora la respuesta a una petición. No se vuelve a pedir aunque no
    /// sirva: la siguiente consulta propone otra vía, si existe.
    pub fn answer(&mut self, request: &Request, body: &[u8]) -> Result<()> {
        self.skip(request);
        match request.kind {
            RequestKind::Ocsp => self.add_ocsp(body),
            RequestKind::Crl => self.add_crl(body),
            RequestKind::Issuer => {
                if self.add_certificate(body).is_ok() {
                    return Ok(());
                }
                // Algunos emisores publican la cadena en un mensaje sin firmas.
                let (bytes, _) = der::first(body)?;
                for certificate in Signed::read(&bytes)?.certificates {
                    self.add_certificate(certificate)?;
                }
                Ok(())
            }
        }
    }
    /// Da una petición por fallida.
    pub fn skip(&mut self, request: &Request) {
        self.answered.insert(request.clone());
    }
}

/// Resultado de una firma o de un sello de tiempo del documento.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Report {
    /// Nombre completo del campo.
    pub field: String,
    pub kind: Kind,
    /// Valor de SubFilter.
    pub format: String,
    pub verdict: Verdict,
    pub signer: Option<Certificate>,
    /// Desde el firmante hasta la raíz, o hasta donde se pudo llegar.
    pub chain: Vec<Certificate>,
    /// Hora que escribió el firmante, sin demostrar. Segundos desde 1970.
    pub declared: Option<i64>,
    /// Hora anterior a la que existía según un sello de tiempo de confianza.
    pub proven: Option<i64>,
    /// Estado del sello que acompaña a la firma, si lo hay.
    pub timestamp: Option<Verdict>,
    /// Hay datos vigentes de revocación de toda la cadena.
    pub revocation_checked: bool,
    /// Bytes de la revisión firmada, desde el principio del archivo.
    pub covered: usize,
    /// Cambios posteriores a la firma. None si no se pudieron determinar.
    /// Conviene mostrarlos aunque la firma sea válida.
    pub changes: Option<Changes>,
    /// Solo consta en las firmas PAdES válidas.
    pub level: Option<Level>,
}

/// Bytes iniciales de un documento abierto, sin copiarlos.
struct Prefix(Arc<Bytes>, usize);
impl AsRef<[u8]> for Prefix {
    fn as_ref(&self) -> &[u8] {
        &self.0[..self.1]
    }
}

fn epoch(time: SystemTime) -> Result<i64> {
    seconds(time).ok_or(Error::Pdf("hora de la comprobación"))
}

/// Segundos desde 1970 de una fecha PDF completa, ISO 32000-2, 7.9.4.
fn moment(text: &str) -> Option<i64> {
    let text = text.strip_prefix("D:")?;
    let (digits, zone) = text.split_at_checked(14)?;
    let time = certificate::seconds(0x18, format!("{digits}Z").as_bytes()).ok()?;
    let (east, zone) = match zone.as_bytes().first() {
        None | Some(b'Z') => return Some(time),
        Some(b'+') => (true, &zone[1..]),
        Some(b'-') => (false, &zone[1..]),
        _ => return None,
    };
    let zone: Vec<i64> = zone
        .split('\'')
        .filter(|v| !v.is_empty())
        .map(|v| v.parse().ok().filter(|n| (0..60).contains(n)))
        .collect::<Option<_>>()?;
    let offset = zone.first()? * 3600 + zone.get(1).unwrap_or(&0) * 60;
    Some(if east { time - offset } else { time + offset })
}

/// Firma localizada en el archivo, antes de comprobarla.
struct Case {
    report: Report,
    /// Valor del campo, normalmente una referencia.
    value: Value,
    dict: Dict,
    contents: Vec<u8>,
    /// Hueco del valor, con sus delimitadores. Es lo único que no se firma.
    gap: Range<usize>,
    rules: Option<Rules>,
    /// Campos modificados después de firmar.
    touched: BTreeSet<String>,
    /// Campos que se dieron por sellos de tiempo al comparar.
    stamps: BTreeSet<String>,
    message: Option<Message>,
}
/// Lo que se sabe de una firma cuyo valor es correcto.
struct Message {
    leaf: usize,
    weak: bool,
    baseline: bool,
    value: Vec<u8>,
    tokens: Vec<Vec<u8>>,
    /// Hora del sello, si es uno.
    time: Option<i64>,
}

/// Validez de una cadena y datos que la sostienen.
struct Judgement {
    steps: Vec<usize>,
    /// Motivo y, si se conoce, instante desde el que se aplica.
    outcome: std::result::Result<(), (Reason, Option<i64>)>,
    proofs: BTreeSet<Proof>,
    /// Certificados que solo aparecen dentro de una respuesta OCSP.
    responders: BTreeSet<Vec<u8>>,
    complete: bool,
}

pub(super) struct Engine<'a> {
    doc: &'a Document,
    trust: &'a Trust,
    now: i64,
    pool: Pool,
    archive: Archive,
    requests: BTreeSet<Request>,
    /// Lo que decidió las firmas válidas con la cadena completa.
    proofs: BTreeSet<Proof>,
    certificates: BTreeSet<Vec<u8>>,
    /// Hay al menos una cadena completa.
    kept: bool,
    work: changes::Work,
}

impl<'a> Engine<'a> {
    pub fn new(doc: &'a Document, trust: &'a Trust) -> Result<Self> {
        let now = match trust.time {
            Some(time) => time,
            None => epoch(SystemTime::now())?,
        };
        let mut engine = Self {
            doc,
            trust,
            now,
            pool: Pool::default(),
            archive: Archive::default(),
            requests: BTreeSet::new(),
            proofs: BTreeSet::new(),
            certificates: BTreeSet::new(),
            kept: false,
            work: changes::Work(changes::WORK),
        };
        for root in &trust.roots {
            engine.pool.add(root, None);
        }
        engine.pool.roots = engine.pool.nodes.len();
        for certificate in &trust.certificates {
            engine.pool.add(certificate, None);
        }
        for crl in &trust.crls {
            engine.archive.add_crl(crl, None);
        }
        for ocsp in &trust.ocsps {
            engine.archive.add_ocsp(ocsp, None);
        }
        // Un almacén dañado equivale a no tenerlo.
        let _ = engine.store();
        Ok(engine)
    }
    /// Lee el almacén DSS del documento (ISO 32000-2, 12.8.4.3).
    fn store(&mut self) -> Result<()> {
        let doc = self.doc;
        let root = doc.object(doc.index().root)?;
        let Some(store) = root.value.dict()?.opt("DSS") else {
            return Ok(());
        };
        let store = doc.resolve(store)?;
        let mut budget = limits::RECORDS;
        for key in ["Certs", "CRLs", "OCSPs"] {
            let Some(list) = store.dict()?.opt(key) else {
                continue;
            };
            for item in doc.resolve(list)?.array()?.iter().take(1024) {
                let Ok(id) = item.id() else { continue };
                let Ok(object) = doc.object(id) else { continue };
                let Ok(data) = stored(doc, id, &object) else {
                    continue;
                };
                if data.len() > budget {
                    return Err(Error::Limit("almacén de validación"));
                }
                budget -= data.len();
                let end = object.stream.as_ref().map(|r| r.end);
                match key {
                    "Certs" => drop(self.pool.add(&data, end)),
                    "CRLs" => self.archive.add_crl(&data, end),
                    _ => self.archive.add_ocsp(&data, end),
                }
            }
        }
        Ok(())
    }

    /// Localiza las firmas y lo que cubre cada una.
    fn cases(&self) -> Result<Vec<Case>> {
        let Some(form) = form::form(self.doc)? else {
            return Ok(vec![]);
        };
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for field in form::read(self.doc, &form)? {
            if !field.signs || !field.leaf {
                continue;
            }
            let Some(value) = field.dict.opt("V") else {
                continue;
            };
            if out.len() >= SIGNATURES {
                return Err(Error::Limit("firmas del documento"));
            }
            let holder = value.id().ok().or(field.id);
            let dict = match self.doc.resolve(value)? {
                Value::Dict(d) => d,
                Value::Null => continue,
                _ => Dict::new(),
            };
            let text = |key: &str| {
                let v = self.doc.resolve(dict.opt(key)?).ok()?;
                decode(&v).ok()
            };
            let format = dict.opt("SubFilter").and_then(|v| v.name().ok());
            let format = String::from_utf8_lossy(format.unwrap_or_default()).into_owned();
            let stamp = format == "ETSI.RFC3161";
            let mut case = Case {
                value: value.clone(),
                report: Report {
                    kind: if stamp {
                        Kind::Timestamp
                    } else {
                        kind(self.doc, value).unwrap_or(Kind::Approval)
                    },
                    field: field.name,
                    format,
                    verdict: Verdict::Valid,
                    signer: None,
                    chain: vec![],
                    declared: text("M").as_deref().and_then(moment).filter(|_| !stamp),
                    proven: None,
                    timestamp: None,
                    revocation_checked: false,
                    covered: 0,
                    changes: None,
                    level: None,
                },
                dict,
                contents: vec![],
                gap: 0..0,
                rules: None,
                touched: BTreeSet::new(),
                stamps: BTreeSet::new(),
                message: None,
            };
            // Una firma pertenece a un solo campo.
            let located = holder
                .filter(|&id| seen.insert(id))
                .ok_or(Error::Pdf("campo de firma"));
            if let Err(fault) = located.and_then(|id| self.locate(&mut case, id)) {
                case.report.verdict = Fault::Other(fault).verdict();
                // Las posiciones de un archivo reparado no son las originales.
                if self.doc.inner.repaired {
                    case.report.verdict = Verdict::Unknown(Reason::Unsupported);
                }
            }
            out.push(case);
        }
        Ok(out)
    }
    /// ByteRange debe empezar en el principio del archivo y dejar fuera solo
    /// Contents. Cualquier otro hueco permitiría añadir datos sin firmar.
    fn locate(&self, case: &mut Case, holder: Id) -> Result<()> {
        const WRONG: Error = Error::Pdf("ByteRange de la firma");
        let bytes: &[u8] = self.doc.bytes();
        let range = self.doc.resolve(case.dict.req("ByteRange")?)?;
        let range = range.array()?;
        let [zero, before, after, rest] = range else {
            return Err(WRONG);
        };
        let (before, after) = (before.uint()?, after.uint()?);
        let end = after.checked_add(rest.uint()?).ok_or(WRONG)?;
        let object = self.doc.object(holder)?;
        let source = object.source.ok_or(WRONG)?;
        if zero.uint()? != 0
            || before >= after
            || end > bytes.len()
            || before < source.start
            || after > source.end
            || bytes[before] != b'<'
            || bytes[after - 1] != b'>'
        {
            return Err(WRONG);
        }
        let digits = &bytes[before + 1..after - 1];
        let (pairs, []) = digits.as_chunks::<2>() else {
            return Err(WRONG);
        };
        let digit = |b: u8| char::from(b).to_digit(16).map(|n| n as u8);
        case.contents = pairs
            .iter()
            .map(|&[a, b]| Some(digit(a)? << 4 | digit(b)?))
            .collect::<Option<_>>()
            .ok_or(WRONG)?;
        let declared = self.contents(case, holder)?;
        if !matches!(&declared, Value::Bytes(v) if *v == case.contents) {
            return Err(WRONG);
        }
        case.gap = before..after;
        case.report.covered = end;
        Ok(())
    }
    // Contents nunca se cifra (ISO 32000-2, 7.6.2).
    fn contents(&self, case: &Case, _holder: Id) -> Result<Value> {
        if self.doc.access().is_none() {
            return Ok(case.dict.req("Contents")?.clone());
        }
        #[cfg(feature = "passwords")]
        {
            let index = self.doc.index();
            let raw = index.encrypted_object(self.doc.bytes(), _holder)?;
            Ok(raw.value.dict()?.req("Contents")?.clone())
        }
        #[cfg(not(feature = "passwords"))]
        Err(Error::Unsupported("firma de un PDF cifrado"))
    }
    /// Compara el documento con la revisión firmada y lee sus permisos.
    fn compare(&mut self, case: &mut Case) -> Result<()> {
        let value = &case.value;
        let end = case.report.covered;
        let whole = end == self.doc.bytes().len();
        let old = if whole {
            self.doc.clone()
        } else if self.doc.inner.repaired || self.doc.access().is_some() {
            return Err(Error::Unsupported("revisión firmada"));
        } else {
            let prefix = Prefix(self.doc.bytes().clone(), end);
            let old = Document::from_snapshot(prefix, self.doc.options().clone())
                .map_err(|_| Error::Unsupported("revisión firmada"))?;
            if old.inner.repaired || old.index().revision().repaired {
                return Err(Error::Unsupported("revisión firmada"));
            }
            old
        };
        // La revisión firmada ya debe contener la firma en ese mismo campo.
        let form = form::form(&old)?.ok_or(Error::Pdf("firma sin campo"))?;
        let field = form::read(&old, &form)?
            .into_iter()
            .find(|f| f.signs && f.name == case.report.field && f.dict.opt("V") == Some(value))
            .ok_or(Error::Pdf("firma sin campo"))?;
        if case.report.kind != Kind::Timestamp {
            case.report.kind = kind(&old, value)?;
        }
        let mut rules = Rules::default();
        rules
            .add(&old, &field.dict, &case.dict)
            .map_err(|_| Error::Unsupported("permisos de la firma"))?;
        case.rules = Some(rules);
        if whole {
            case.report.changes = Some(Changes::None);
        } else {
            let difference = changes::compare(&old, self.doc, &mut self.work)
                .map_err(|_| Error::Unsupported("cambios del documento"))?;
            case.report.changes = Some(difference.level);
            case.touched = difference.fields;
            case.stamps = difference.stamps;
        }
        Ok(())
    }

    /// Comprueba el contenido y el valor de la firma.
    fn message(&mut self, case: &mut Case) -> std::result::Result<Message, Fault> {
        const WRONG: Error = Error::Pdf("mensaje de la firma");
        let bytes: &[u8] = self.doc.bytes();
        let parts = [
            &bytes[..case.gap.start],
            &bytes[case.gap.end..case.report.covered],
        ];
        let digest = |hash: Hash| hash.digest(&parts);
        let at = Some(case.gap.end);
        if case.report.format == "adbe.x509.rsa_sha1" {
            return self.legacy(case, &parts);
        }
        // El hueco se rellena con ceros. Otros datos estarían sin firmar.
        let (message, rest) = der::first(&case.contents)?;
        if rest.iter().any(|&b| b != 0) {
            return Err(WRONG.into());
        }
        if case.report.kind == Kind::Timestamp {
            let token = &case.contents[..case.contents.len() - rest.len()];
            let stamp = stamp::check(token, digest, &mut self.pool, at)?;
            return Ok(Message {
                leaf: stamp.signer,
                weak: stamp.weak,
                baseline: false,
                value: vec![],
                tokens: vec![],
                time: Some(stamp.time),
            });
        }
        let pades = case.report.format == "ETSI.CAdES.detached";
        let hashed = case.report.format == "adbe.pkcs7.sha1";
        if !pades && !hashed && case.report.format != "adbe.pkcs7.detached" {
            return Err(Error::Unsupported("formato de firma").into());
        }
        let signed = Signed::read(&message)?;
        // adbe.pkcs7.sha1 firma el resumen, que viaja dentro del mensaje.
        let inner = hashed.then(|| digest(Hash::Sha1));
        if signed.kind != DATA || signed.content.is_some() != hashed {
            return Err(WRONG.into());
        }
        if signed.content != inner.as_deref() {
            return Err(Fault::Altered);
        }
        let signer = signed.signer()?;
        let mut leaf = None;
        for bytes in &signed.certificates {
            let index = self.pool.add(bytes, at);
            leaf = leaf.or(index.filter(|&i| signer.owns(&self.pool.nodes[i])));
        }
        let inside = leaf.is_some();
        for crl in &signed.crls {
            self.archive.add_crl(crl, at);
        }
        for ocsp in &signed.ocsps {
            self.archive.add_ocsp(ocsp, at);
        }
        let leaf = leaf
            .or_else(|| self.pool.nodes.iter().position(|n| signer.owns(n)))
            .ok_or(Error::Unsupported("certificado del firmante ausente"))?;
        let node = &self.pool.nodes[leaf];
        case.report.signer = Some(node.data.clone());
        match &inner {
            Some(inner) => signer.check(DATA, |h| h.digest(&[inner]), &[inner], &node.key)?,
            None => signer.check(DATA, digest, &parts, &node.key)?,
        }
        let named = signer.names(node)?;
        if pades && !named {
            return Err(Error::Pdf("firma sin referencia al certificado").into());
        }
        let time = cms::only(&signer.signed, SIGNING_TIME)?
            .map(status::time)
            .transpose()?;
        // PAdES reserva la hora al diccionario y prohíbe Cert.
        let baseline = pades
            && inside
            && time.is_none()
            && case.report.declared.is_some()
            && case.dict.opt("Cert").is_none()
            && signer.hash != Hash::Sha1;
        case.report.declared = case.report.declared.or(time);
        let mut tokens = Vec::new();
        for attribute in signer.unsigned.iter().filter(|a| a.kind == TIMESTAMP) {
            tokens.extend(attribute.values.iter().map(|v| v.raw));
        }
        // Basta uno. El límite evita que un archivo pida cientos de cadenas.
        let tokens = tokens.into_iter().take(8).map(<[u8]>::to_vec).collect();
        Ok(Message {
            leaf,
            weak: signer.hash == Hash::Sha1 || hashed || node.key.weak(),
            baseline,
            value: signer.value.to_vec(),
            tokens,
            time: None,
        })
    }
    /// Formato anterior a CMS: un valor PKCS#1 y los certificados en Cert.
    fn legacy(&mut self, case: &mut Case, parts: &[&[u8]]) -> std::result::Result<Message, Fault> {
        let certificates = self.doc.resolve(case.dict.req("Cert")?)?;
        let list = match &certificates {
            Value::Array(list) => list.as_slice(),
            one => std::slice::from_ref(one),
        };
        let mut leaf = None;
        for item in list.iter().take(64) {
            let Value::Bytes(bytes) = self.doc.resolve(item)? else {
                return Err(Error::Pdf("certificado de la firma").into());
            };
            let index = self.pool.add(&bytes, Some(case.gap.end));
            // El primero es el del firmante.
            leaf = leaf.or(Some(index.ok_or(Error::Pdf("certificado de la firma"))?));
        }
        let leaf = leaf.ok_or(Error::Pdf("certificado de la firma"))?;
        let value = der::Reader(&case.contents).take(der::OCTET_STRING)?.body;
        let node = &self.pool.nodes[leaf];
        case.report.signer = Some(node.data.clone());
        for hash in Hash::ALL {
            if node.key.verify(Algorithm::pkcs1(hash), parts, value)? {
                return Ok(Message {
                    leaf,
                    weak: hash == Hash::Sha1 || node.key.weak(),
                    baseline: false,
                    value: value.to_vec(),
                    tokens: vec![],
                    time: None,
                });
            }
        }
        // Sin el resumen original no se distingue qué falló.
        Err(Fault::Altered)
    }

    /// Valida la cadena en el instante `at`. `made` es la hora de un sello, que
    /// tolera una revocación posterior si no compromete la clave.
    fn judge(&mut self, leaf: usize, at: i64, made: Option<i64>) -> Judgement {
        let route = self.pool.route(leaf, at);
        let mut out = Judgement {
            steps: route.steps,
            outcome: route.outcome.map_err(|reason| (reason, None)),
            proofs: BTreeSet::new(),
            responders: BTreeSet::new(),
            complete: false,
        };
        let node = &self.pool.nodes[leaf];
        if out.outcome.is_err() {
            if let Some(&last) = out.steps.last()
                && let last = &self.pool.nodes[last]
                && !last.self_issued()
            {
                let request = |url: &String| Request {
                    kind: RequestKind::Issuer,
                    url: url.clone(),
                    body: vec![],
                };
                let pending = last.issuer_urls.iter().map(request);
                let pending: Vec<_> = pending
                    .filter(|r| !self.trust.answered.contains(r))
                    .collect();
                self.requests.extend(pending);
            }
            return out;
        }
        out.outcome = match node.data.obstacle(at) {
            _ if node.unsupported() => Err((Reason::Constraint, None)),
            Some(Obstacle::Key) if node.key.weak() => Err((Reason::Weak, None)),
            Some(Obstacle::Key) => Err((Reason::Unsupported, None)),
            Some(Obstacle::Purpose) => Err((Reason::Purpose, None)),
            _ if made.is_none() && !signs_documents(node) => Err((Reason::Purpose, None)),
            Some(Obstacle::Expired) => Err((Reason::Expired, Some(node.data.validity[1]))),
            Some(Obstacle::NotYetValid) => Err((Reason::Expired, None)),
            None => Ok(()),
        };
        if out.outcome.is_err() {
            return out;
        }
        if self.trust.revocation == Revocation::Ignored {
            return out;
        }
        out.complete = true;
        for pair in out.steps.windows(2) {
            let [node, issuer] = [pair[0], pair[1]].map(|i| &self.pool.nodes[i]);
            let found = self
                .archive
                .standing(&self.pool, node, issuer, at, self.now);
            let Some(finding) = found else {
                out.complete = false;
                self.requests.extend(needed(self.trust, node, issuer));
                if self.trust.revocation == Revocation::Required && out.outcome.is_ok() {
                    out.outcome = Err((Reason::Revocation, None));
                }
                continue;
            };
            if let Standing::Revoked(date, reason) = finding.standing {
                // 0, 1, 2 y 10: sin especificar o con una clave comprometida.
                let harmless = made.is_some_and(|made| date > made)
                    && reason.is_some_and(|r| !matches!(r, 0 | 1 | 2 | 10));
                if date <= at && !harmless {
                    out.outcome = Err((Reason::Revoked, Some(date)));
                    return out;
                }
            }
            out.proofs.insert(finding.proof);
            out.proofs.extend(finding.support);
            out.responders.extend(finding.responder);
        }
        out
    }
    /// Lugar del archivo donde termina el último dato que sostiene la cadena, o
    /// None si alguno no está en el PDF.
    fn kept(&self, judgement: &Judgement) -> Option<usize> {
        if !judgement.complete {
            return None;
        }
        let steps = judgement.steps.iter().filter(|&&i| !self.pool.trusted(i));
        let mut last = 0;
        for at in steps
            .map(|&i| self.pool.embedded[i])
            .chain(judgement.proofs.iter().map(|&p| self.archive.embedded(p)))
        {
            last = last.max(at?);
        }
        Some(last)
    }
    /// Conserva lo que hizo falta para validar, por si se guarda en el PDF.
    fn keep(&mut self, judgement: &Judgement) {
        self.kept = true;
        self.proofs.extend(&judgement.proofs);
        self.certificates
            .extend(judgement.responders.iter().cloned());
        for &step in &judgement.steps {
            if self.pool.embedded[step].is_none() {
                self.certificates
                    .insert(self.pool.nodes[step].data.der.clone());
            }
        }
    }

    pub fn run(&mut self) -> Result<Vec<Report>> {
        let mut cases = self.cases()?;
        for case in &mut cases {
            if case.report.verdict != Verdict::Valid {
                continue;
            }
            match self.message(case) {
                Ok(message) => {
                    case.report.signer = Some(self.pool.nodes[message.leaf].data.clone());
                    case.message = Some(message);
                    // Comparar cuesta más que comprobar: solo si vale la pena.
                    if let Err(Error::Pdf(_)) = self.compare(case) {
                        case.report.verdict = Verdict::Invalid(Reason::Format);
                        case.message = None;
                    }
                }
                Err(fault) => case.report.verdict = fault.verdict(),
            }
        }
        // Lo que parecía un sello y no lo es cuenta como otra firma.
        let false_stamps: BTreeSet<_> = cases
            .iter()
            .filter(|c| matches!(c.report.verdict, Verdict::Invalid(_)))
            .map(|c| c.report.field.clone())
            .collect();
        for case in &mut cases {
            if !case.stamps.is_disjoint(&false_stamps) {
                case.report.changes = case.report.changes.max(Some(Changes::Forms));
            }
        }
        // Los sellos del documento se validan del más reciente al más antiguo:
        // cada uno demuestra que lo anterior existía en su hora.
        let mut order: Vec<_> = (0..cases.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(cases[i].report.covered));
        let mut stamps: Vec<Shield> = Vec::new();
        for i in order.iter().copied() {
            let case = &mut cases[i];
            let Some(Message {
                leaf,
                weak,
                time: Some(time),
                ..
            }) = case.message
            else {
                continue;
            };
            let shield = proof(&stamps, case.report.covered).copied();
            let limit = shield.map_or(self.now, |s| s.time);
            let mut judgement = self.judge(leaf, limit, Some(time));
            // Sin comprobar el sello que da la hora, tampoco lo está este.
            judgement.complete &= shield.is_none_or(|s| s.complete);
            case.report.verdict = case.changed().unwrap_or(Verdict::Valid);
            let trusted = stamped(&judgement, weak, time, limit);
            if case.report.verdict == Verdict::Valid {
                case.report.verdict = trusted;
            }
            self.describe(&mut case.report, &judgement);
            if trusted == Verdict::Valid {
                case.report.proven = Some(time);
                stamps.push(Shield {
                    time,
                    start: case.gap.start,
                    kept: self.kept(&judgement),
                    complete: judgement.complete,
                });
                if judgement.complete {
                    self.keep(&judgement);
                }
            }
        }
        for case in &mut cases {
            let Some(message) = &case.message else {
                continue;
            };
            if message.time.is_some() {
                continue;
            }
            let shield = proof(&stamps, case.report.covered).copied();
            let limit = shield.map_or(self.now, |s| s.time);
            // Un sello propio demuestra una hora anterior.
            let mut own: Option<(i64, Judgement)> = None;
            for token in &message.tokens {
                let digest = |hash: Hash| hash.digest(&[&message.value]);
                let at = Some(case.gap.end);
                let verdict = match stamp::check(token, digest, &mut self.pool, at) {
                    Ok(stamp) => {
                        let judgement = self.judge(stamp.signer, limit, Some(stamp.time));
                        let verdict = stamped(&judgement, stamp.weak, stamp.time, limit);
                        if verdict == Verdict::Valid
                            && own.as_ref().is_none_or(|(time, _)| stamp.time < *time)
                        {
                            own = Some((stamp.time, judgement));
                        }
                        verdict
                    }
                    Err(fault) => fault.verdict(),
                };
                if case.report.timestamp != Some(Verdict::Valid) {
                    case.report.timestamp = Some(verdict);
                }
            }
            let at = own.as_ref().map_or(limit, |(time, _)| limit.min(*time));
            case.report.proven = (own.is_some() || shield.is_some()).then_some(at);
            let judgement = self.judge(message.leaf, at, None);
            let trust = match judgement.outcome {
                _ if message.weak => Verdict::Unknown(Reason::Weak),
                Ok(()) => Verdict::Valid,
                // El propio firmante dice haber firmado cuando ya no podía.
                Err((reason @ (Reason::Expired | Reason::Revoked), Some(date)))
                    if case.report.declared.is_some_and(|d| d > date) =>
                {
                    Verdict::Invalid(reason)
                }
                Err((reason, _)) => Verdict::Unknown(reason),
            };
            case.report.verdict = case.changed().unwrap_or(trust);
            self.describe(&mut case.report, &judgement);
            // La hora que se dio por buena depende de estos sellos.
            case.report.revocation_checked &=
                own.as_ref().is_none_or(|(_, s)| s.complete) && shield.is_none_or(|s| s.complete);
            if trust != Verdict::Valid {
                continue;
            }
            // El sello del que depende la hora también necesita sus datos.
            let base = match &own {
                Some((_, stamp)) => self.kept(stamp),
                None => shield.and_then(|s| s.kept),
            };
            let signed = self.kept(&judgement);
            if judgement.complete {
                self.keep(&judgement);
                if let Some((_, stamp)) = own.as_ref().filter(|(_, stamp)| stamp.complete) {
                    self.keep(stamp);
                }
            }
            if case.report.verdict != Verdict::Valid || !message.baseline {
                continue;
            }
            let protects = |end: usize| {
                stamps
                    .iter()
                    .any(|s| s.start >= end.max(case.report.covered))
            };
            case.report.level = Some(match (signed, base) {
                _ if case.report.proven.is_none() => Level::Basic,
                (Some(signed), Some(base)) if protects(signed.max(base)) => Level::Archived,
                // El único sello cubre los datos de la firma y ninguno los suyos.
                (Some(signed), _) if own.is_none() && protects(signed) => Level::Archived,
                (Some(_), Some(_)) => Level::LongTerm,
                _ => Level::Timestamped,
            });
        }
        Ok(cases.into_iter().map(|case| case.report).collect())
    }
    /// Certificados, CRL y respuestas OCSP que faltan en el PDF, o None si
    /// ninguna firma se validó con la cadena completa.
    pub fn evidence(self) -> Option<[Vec<Vec<u8>>; 3]> {
        if !self.kept {
            return None;
        }
        let mut out = [self.certificates.into_iter().collect(), vec![], vec![]];
        for proof in self.proofs {
            if self.archive.embedded(proof).is_none() {
                let at = if matches!(proof, Proof::Crl(_)) { 1 } else { 2 };
                out[at].push(self.archive.bytes(proof).to_vec());
            }
        }
        Some(out)
    }
    fn describe(&self, report: &mut Report, judgement: &Judgement) {
        let steps = judgement.steps.iter();
        report.chain = steps.map(|&i| self.pool.nodes[i].data.clone()).collect();
        report.revocation_checked = judgement.complete;
    }
}

/// Sello del documento en el que se confía.
#[derive(Clone, Copy)]
struct Shield {
    time: i64,
    /// Principio de su hueco: protege todo lo anterior.
    start: usize,
    kept: Option<usize>,
    /// Consta la revocación de su cadena y la de los sellos de los que depende.
    complete: bool,
}
/// El sello más antiguo que protege los bytes hasta `end`.
fn proof(stamps: &[Shield], end: usize) -> Option<&Shield> {
    let after = stamps.iter().filter(|s| s.start >= end);
    after.min_by_key(|s| s.time)
}
fn stamped(judgement: &Judgement, weak: bool, time: i64, limit: i64) -> Verdict {
    match judgement.outcome {
        _ if weak => Verdict::Unknown(Reason::Weak),
        // Un sello no puede ser posterior a la hora en que se comprueba.
        _ if time > limit + SKEW => Verdict::Unknown(Reason::Expired),
        Ok(()) => Verdict::Valid,
        Err((reason, _)) => Verdict::Unknown(reason),
    }
}
/// Un certificado que el emisor reserva a otros usos no firma documentos.
fn signs_documents(node: &path::Node) -> bool {
    node.purposes.as_ref().is_none_or(|(_, list)| {
        list.iter().any(|kind| {
            !matches!(kind.as_slice(), [0x2b, 6, 1, 5, 5, 7, 3, n] if OTHER_PURPOSES.contains(n))
        })
    })
}
/// Consultas que darían el estado del certificado. La lista completa del emisor
/// solo se pide cuando no queda ninguna consulta individual.
fn needed(trust: &Trust, node: &path::Node, issuer: &path::Node) -> Vec<Request> {
    if trust.revocation == Revocation::Ignored {
        return vec![];
    }
    let list = |kind, urls: &[String], body: &[u8]| {
        let requests = urls.iter().map(|url| Request {
            kind,
            url: url.clone(),
            body: body.to_vec(),
        });
        let mut requests: Vec<_> = requests.collect();
        requests.retain(|r| !trust.answered.contains(r));
        // Una vía cada vez: las demás son alternativas de la misma.
        requests.truncate(1);
        requests
    };
    let ocsp = match node.ocsp_urls.is_empty() {
        true => vec![],
        false => list(
            RequestKind::Ocsp,
            &node.ocsp_urls,
            &status::request(node, issuer),
        ),
    };
    if ocsp.is_empty() {
        list(RequestKind::Crl, &node.crl_urls, &[])
    } else {
        ocsp
    }
}
/// Contenido de un flujo del almacén, sin sus filtros.
fn stored(doc: &Document, id: Id, object: &centollo_syntax::Object) -> Result<Vec<u8>> {
    let raw = doc.stream(id, object, "almacén de validación")?;
    Ok(super::super::super::filters::decode(
        object.value.dict()?,
        &raw,
        limits::RECORD,
    )?)
}

/// La certificación es la firma que el catálogo cita en Perms.
fn kind(doc: &Document, value: &Value) -> Result<Kind> {
    let root = doc.object(doc.index().root)?;
    let certifies = match root.value.dict()?.opt("Perms") {
        Some(permissions) => doc.resolve(permissions)?.dict()?.opt("DocMDP") == Some(value),
        None => false,
    };
    Ok(if certifies && value.id().is_ok() {
        Kind::Certification
    } else {
        Kind::Approval
    })
}

impl Case {
    /// Veredicto que imponen los cambios posteriores, si no se admiten.
    fn changed(&self) -> Option<Verdict> {
        let (Some(level), Some(rules)) = (self.report.changes, &self.rules) else {
            return Some(Verdict::Unknown(Reason::Modified));
        };
        let allowed = match rules.level {
            Some(1) => Changes::Validation,
            Some(2) => Changes::Forms,
            Some(_) => Changes::Annotations,
            None => Changes::Other,
        };
        if level > allowed || self.touched.iter().any(|name| rules.locked(name)) {
            Some(Verdict::Invalid(Reason::Forbidden))
        } else if level == Changes::Other {
            Some(Verdict::Unknown(Reason::Modified))
        } else {
            None
        }
    }
}

impl Document {
    /// Comprueba cada firma y cada sello de tiempo del documento. Solo devuelve
    /// un error si no se puede leer el formulario que los contiene.
    pub fn verify_signatures(&self, trust: &Trust) -> Result<Vec<Report>> {
        Engine::new(self, trust)?.run()
    }
    /// Consultas que faltan para completar cadenas y estados de revocación. Tras
    /// incorporar las respuestas pueden aparecer otras: se repite hasta que la
    /// lista quede vacía.
    pub fn validation_requests(&self, trust: &Trust) -> Result<Vec<Request>> {
        let mut engine = Engine::new(self, trust)?;
        engine.run()?;
        Ok(engine.requests.into_iter().collect())
    }
}
