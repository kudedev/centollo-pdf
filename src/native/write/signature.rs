//! Firma digital en dos pasos, para claves que no salen de su almacén. El
//! motor prepara el PDF y los bytes que hay que firmar, y después incrusta el
//! resultado. No accede a claves ni comprueba la confianza del certificado.
mod certificate;
mod der;
mod message;
use super::super::{Options, interactive::string as decode};
use super::*;
pub use certificate::{Certificate, Obstacle};
use sha2::{Digest, Sha256};
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

// Diez cifras: cubre cualquier desplazamiento que admite el escritor.
const BLANK: f64 = 9_999_999_999.;
const RANGE: &[u8] = b"/ByteRange [0 9999999999 9999999999 9999999999 ]";
const CHAIN: usize = 16;

/// Documento con el hueco de la firma reservado. Descartarlo no deja rastro.
pub struct PendingSignature {
    bytes: Vec<u8>,
    /// Cifras hexadecimales de Contents, sin los delimitadores.
    slot: Range<usize>,
    signature: Id,
    chain: Vec<Certificate>,
    key: certificate::Key,
    attributes: Vec<u8>,
    options: Options,
}

enum Place {
    /// Campo vacío que reserva el documento.
    Reserved(Id),
    /// Nombre libre para un campo invisible en la primera página.
    New(String),
}

#[derive(Default)]
struct Fields {
    /// Campos de firma sin firmar.
    empty: Vec<Id>,
    names: BTreeSet<String>,
    seen: BTreeSet<Id>,
}
impl Fields {
    /// Devuelve si la lista contiene campos. Los hijos sin nombre son
    /// apariciones de su padre.
    fn visit(&mut self, doc: &Document, list: &Value, signs: bool, depth: usize) -> Result<bool> {
        if depth > 32 {
            return Err(Error::Limit("jerarquía del formulario"));
        }
        let mut found = false;
        for item in doc.resolve(list)?.array()? {
            let id = item.id().map_err(|_| Error::Unsupported("campo directo"))?;
            if self.seen.len() >= 65536 {
                return Err(Error::Limit("campos"));
            }
            if !self.seen.insert(id) {
                return Err(Error::Pdf("campo repetido"));
            }
            let field = doc.resolve(item)?;
            let d = field.dict()?;
            let name = d.opt("T").map(|v| doc.resolve(v)).transpose()?;
            if depth > 0 && name.is_none() {
                continue;
            }
            found = true;
            if let Some(name) = name.filter(|_| depth == 0) {
                self.names.insert(decode(&name)?);
            }
            let signs = match d.opt("FT") {
                Some(kind) => doc.resolve(kind)?.name()? == b"Sig",
                None => signs,
            };
            if signs {
                if d.opt("V").is_some() {
                    return Err(Error::Unsupported("formulario firmado"));
                }
                let flags = match d.opt("Ff") {
                    Some(flags) => doc.resolve(flags)?.uint()?,
                    None => 0,
                };
                if d.opt("Lock").is_some() || d.opt("SV").is_some() || flags & 1 != 0 {
                    return Err(Error::Unsupported("campo de firma con condiciones"));
                }
            }
            let parent = match d.opt("Kids") {
                Some(kids) => self.visit(doc, kids, signs, depth + 1)?,
                None => false,
            };
            if signs && !parent {
                self.empty.push(id);
            }
        }
        Ok(found)
    }
}

fn place(doc: &Document) -> Result<Place> {
    if doc.access().is_some() {
        return Err(Error::Unsupported("escritura de PDF cifrado"));
    }
    let mut fields = Fields::default();
    if let Some(form) = revision::check_catalog(doc, false)? {
        if let Some(list) = form.opt("Fields") {
            fields.visit(doc, list, false, 0)?;
        }
        if fields.empty.is_empty()
            && let Some(flags) = form.opt("SigFlags")
            && doc.resolve(flags)?.uint()? & 3 != 0
        {
            return Err(Error::Unsupported("formulario firmado"));
        }
    }
    match fields.empty[..] {
        [] => {
            let mut free = (1..).map(|n| format!("Firma{n}"));
            Ok(Place::New(
                free.find(|name| !fields.names.contains(name))
                    .ok_or(Error::Limit("campos"))?,
            ))
        }
        [id] => Ok(Place::Reserved(id)),
        // Cada hueco corresponde a una persona: elegir uno sería adivinar.
        _ => Err(Error::Unsupported("varios campos de firma")),
    }
}

impl Revision<'_> {
    fn sign(&mut self, place: Place, signature: Id) -> Result<()> {
        let doc = self.document;
        let signature = Value::Ref(signature);
        let field = match place {
            Place::Reserved(id) => {
                put(self.update(id)?, "V", signature);
                None
            }
            Place::New(title) => {
                let page = doc.page(1)?.id;
                let field = dict([
                    ("Type", name("Annot")),
                    ("Subtype", name("Widget")),
                    ("FT", name("Sig")),
                    ("T", string(&title)),
                    ("V", signature),
                    // Se imprime y no se puede mover. Sin superficie no necesita
                    // apariencia (ISO 32000-2, 12.7.5.5).
                    ("F", number(132)),
                    ("Rect", numbers([0.; 4])),
                    ("P", Value::Ref(page)),
                ]);
                let id = Value::Ref(self.add(field, None)?);
                let mut annotations = match self.update(page)?.opt("Annots") {
                    Some(v) => doc.resolve(v)?.array()?.to_vec(),
                    None => vec![],
                };
                annotations.push(id.clone());
                put(self.update(page)?, "Annots", Value::Array(annotations));
                self.pages.insert(1);
                Some(id)
            }
        };
        let root = doc.0.index.root;
        let link = self.update(root)?.opt("AcroForm").cloned();
        let mut form = match &link {
            Some(Value::Ref(id)) => self.update(*id)?.clone(),
            Some(v) => v.dict()?.clone(),
            None => Dict::new(),
        };
        if let Some(field) = field {
            let mut fields = match form.opt("Fields") {
                Some(v) => doc.resolve(v)?.array()?.to_vec(),
                None => vec![],
            };
            fields.push(field);
            put(&mut form, "Fields", Value::Array(fields));
        }
        // Hay firmas y el archivo solo admite revisiones añadidas al final.
        put(&mut form, "SigFlags", number(3));
        if let Some(Value::Ref(id)) = link {
            *self.update(id)? = form;
        } else {
            put(self.update(root)?, "AcroForm", Value::Dict(form));
        }
        // PDF 2.0 ya define este formato. En los anteriores es una extensión
        // de ETSI, EN 319 142-1, apartado 5.6.
        if !self.pdf2 {
            let catalog = self.update(root)?;
            let mut extensions = match catalog.opt("Extensions") {
                Some(v) => doc.resolve(v)?.dict()?.clone(),
                None => Dict::new(),
            };
            if extensions.opt("ESIC").is_none() {
                let level = dict([("BaseVersion", name("1.7")), ("ExtensionLevel", number(2))]);
                put(&mut extensions, "ESIC", Value::Dict(level));
                put(catalog, "Extensions", Value::Dict(extensions));
            }
        }
        Ok(())
    }
}

/// Fecha PDF en UTC, como pide PAdES.
fn stamp(seconds: i64) -> String {
    let (days, rest) = (
        seconds.div_euclid(86400) + 719_468,
        seconds.rem_euclid(86400),
    );
    // Calendario gregoriano por eras de 400 años que empiezan en marzo.
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + i64::from(month < 3);
    let [hour, minute, second] = [rest / 3600, rest / 60 % 60, rest % 60];
    format!("D:{year:04}{month:02}{date:02}{hour:02}{minute:02}{second:02}Z")
}

// La revisión solo contiene objetos de la firma y los que enlazan con ella.
fn only(bytes: &[u8], needle: &[u8]) -> Result<usize> {
    let mut found = bytes
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| w == &needle)
        .map(|(i, _)| i);
    match (found.next(), found.next()) {
        (Some(at), None) => Ok(at),
        _ => Err(Error::Pdf("hueco de la firma")),
    }
}

impl Document {
    /// Devuelve el motivo si el documento no admite una firma. Permite avisar
    /// antes de pedir el certificado.
    pub fn check_signable(&self) -> Result<()> {
        place(self).map(drop)
    }

    /// Reserva una firma PAdES B-B invisible en una revisión añadida al final.
    /// `chain` contiene certificados X.509 en DER y empieza por el del firmante.
    /// Si el documento reserva un campo de firma, usa ese. Rechaza los que ya
    /// están firmados, cifrados o reparados y los certificados con un
    /// [`Obstacle`] en la hora indicada.
    pub fn prepare_signature(
        &self,
        chain: &[Vec<u8>],
        time: SystemTime,
    ) -> Result<PendingSignature> {
        let now = time
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|t| i64::try_from(t.as_secs()).ok())
            .filter(|&t| t < 253_402_300_800)
            .ok_or(Error::Pdf("hora de la firma"))?;
        if chain.len() > CHAIN {
            return Err(Error::Limit("cadena del certificado"));
        }
        let mut certificates: Vec<Certificate> = Vec::with_capacity(chain.len());
        for bytes in chain {
            if certificates.iter().all(|c| &c.der != bytes) {
                certificates.push(Certificate::from_der(bytes)?);
            }
        }
        let signer = certificates.first().ok_or(Error::Pdf("certificado"))?;
        let key = match (signer.obstacle(now), signer.key) {
            (None, Some(key)) => key,
            (Some(Obstacle::Expired), _) => {
                return Err(Error::Unsupported("certificado caducado"));
            }
            (Some(Obstacle::NotYetValid), _) => {
                return Err(Error::Unsupported("certificado aún sin validez"));
            }
            (Some(Obstacle::Purpose), _) => {
                return Err(Error::Unsupported("certificado sin uso de firma"));
            }
            _ => return Err(Error::Unsupported("clave del certificado")),
        };
        let place = place(self)?;
        let capacity = message::signed_data(
            &certificates,
            key,
            &message::attributes(signer, &[0; 32]),
            &vec![0; message::value_capacity(key)],
        )
        .len();
        let mut revision = Revision::new(self)?;
        revision.fields(&|| false)?;
        let signature = revision.add(
            dict([
                ("Type", name("Sig")),
                ("Filter", name("Adobe.PPKLite")),
                ("SubFilter", name("ETSI.CAdES.detached")),
                ("M", string(&stamp(now))),
                ("ByteRange", numbers([0., BLANK, BLANK, BLANK])),
                ("Contents", Value::Bytes(vec![0; capacity])),
            ]),
            None,
        )?;
        revision.sign(place, signature)?;
        let mut bytes = revision.bytes(SaveMode::Incremental)?;
        let added = &bytes[self.0.bytes.len()..];
        let range = self.0.bytes.len() + only(added, RANGE)?;
        let mut needle = b"/Contents <".to_vec();
        let start = needle.len();
        needle.resize(start + 2 * capacity, b'0');
        needle.push(b'>');
        let start = self.0.bytes.len() + only(added, &needle)? + start;
        let slot = start..start + 2 * capacity;
        let (before, after) = (slot.start - 1, slot.end + 1);
        let text = format!("/ByteRange [0 {before} {after} {}", bytes.len() - after);
        let text = format!("{text:<0$}]", RANGE.len() - 1);
        bytes[range..range + RANGE.len()].copy_from_slice(text.as_bytes());
        let mut digest = Sha256::new();
        digest.update(&bytes[..before]);
        digest.update(&bytes[after..]);
        Ok(PendingSignature {
            attributes: message::attributes(signer, &digest.finalize()),
            bytes,
            slot,
            signature,
            chain: certificates,
            key,
            options: self.0.options.clone(),
        })
    }
}

impl PendingSignature {
    /// Bytes que debe firmar la clave del certificado, con SHA-256 y PKCS#1
    /// v1.5 si es RSA o con SHA-256 y ECDSA en DER si es de curva elíptica.
    pub fn to_sign(&self) -> &[u8] {
        &self.attributes
    }
    pub fn certificate(&self) -> &Certificate {
        &self.chain[0]
    }
    /// Incrusta el valor y relee la copia. Quien tiene la clave debe comprobar
    /// el valor con la clave pública: aquí solo se revisa su forma.
    pub fn finish(mut self, value: &[u8]) -> Result<Vec<u8>> {
        message::check_value(self.key, value)?;
        let message = message::signed_data(&self.chain, self.key, &self.attributes, value);
        if 2 * message.len() > self.slot.len() {
            return Err(Error::Limit("hueco de la firma"));
        }
        const DIGITS: &[u8] = b"0123456789ABCDEF";
        for (pair, byte) in self.bytes[self.slot.clone()]
            .chunks_exact_mut(2)
            .zip(&message)
        {
            pair[0] = DIGITS[usize::from(byte >> 4)];
            pair[1] = DIGITS[usize::from(byte & 15)];
        }
        let expected = [
            0,
            self.slot.start - 1,
            self.slot.end + 1,
            self.bytes.len() - self.slot.end - 1,
        ];
        let owned = Arc::new(self.bytes);
        let reopened = Document::from_snapshot(SharedBytes(owned.clone()), self.options)?;
        let object = reopened.object(self.signature)?;
        let d = object.value.dict()?;
        if d.req("ByteRange")?.numbers::<4>()? != expected.map(|n| n as f64)
            || !matches!(d.req("Contents")?, Value::Bytes(v) if v.starts_with(&message))
        {
            return Err(Error::Pdf("firma distinta tras guardar"));
        }
        drop(reopened);
        Arc::try_unwrap(owned).map_err(|_| Error::Render)
    }
}
