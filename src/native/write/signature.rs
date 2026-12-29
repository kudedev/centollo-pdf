//! Firma digital en dos pasos, para claves que no salen de su almacén. El
//! motor prepara el PDF y los bytes que hay que firmar, y después incrusta el
//! resultado. No accede a claves ni comprueba la confianza del certificado.
mod appearance;
mod certificate;
mod der;
mod form;
mod message;
#[cfg(feature = "verification")]
mod preservation;
#[cfg(feature = "verification")]
pub mod verify;
use super::super::Options;
use super::*;
use appearance::Look;
pub use certificate::{Certificate, Obstacle};
use form::{Field, Rules};
#[cfg(feature = "verification")]
pub use preservation::{PendingDocumentTimestamp, PendingTimestamp};
use sha2::{Digest, Sha256};
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

// Diez cifras: cubre cualquier desplazamiento que admite el escritor.
const BLANK: f64 = 9_999_999_999.;
const RANGE: &[u8] = b"/ByteRange [0 9999999999 9999999999 9999999999 ]";
const CHAIN: usize = 16;
/// Sitio para un sello de tiempo con los certificados de su autoridad.
const STAMP: usize = 16 << 10;

/// Detalles de una firma. Los valores iniciales crean una firma invisible, o
/// usan el campo que reserve el documento.
#[derive(Clone, Default)]
pub struct SignatureOptions {
    /// Nombre completo del campo. Si no existe, se crea con ese nombre. Hace
    /// falta cuando el documento reserva varios.
    pub field: Option<String>,
    /// Página, desde 1, y caja [izquierda, arriba, ancho, alto] en puntos de la
    /// vista para una firma visible nueva. Un campo reservado conserva la suya.
    pub position: Option<(usize, [f64; 4])>,
    /// Texto de la firma visible. Sin texto ni imagen se escriben el titular y
    /// la fecha.
    pub text: Option<String>,
    pub image: Option<Image>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact: Option<String>,
    /// Reserva sitio para un sello de tiempo, que añade
    /// `PendingSignature::timestamp` con la función `verification`.
    pub timestamp: bool,
}

/// Revisión con el hueco de una firma o de un sello.
struct Slot {
    bytes: Vec<u8>,
    /// Cifras hexadecimales de Contents, sin los delimitadores.
    digits: Range<usize>,
    signature: Id,
    options: Options,
}

/// Documento con el hueco de la firma reservado. Descartarlo no deja rastro.
pub struct PendingSignature {
    slot: Slot,
    chain: Vec<Certificate>,
    key: certificate::Key,
    attributes: Vec<u8>,
}

enum Place {
    /// Campo vacío que reserva el documento.
    Reserved(Box<Field>),
    /// Nombre libre para un campo nuevo.
    New(String),
}

/// Formulario, campos y condiciones de un documento al que se puede añadir una
/// revisión sin invalidar lo que ya está firmado.
struct Outline {
    fields: Vec<Field>,
    rules: Rules,
    signed: bool,
}
impl Outline {
    fn read(doc: &Document) -> Result<Self> {
        if doc.access().is_some() {
            return Err(Error::Unsupported("escritura de PDF cifrado"));
        }
        let mut out = Self {
            fields: vec![],
            rules: Rules::default(),
            signed: false,
        };
        let form = revision::check_catalog(doc, false)?;
        let root = doc.object(doc.index().root)?;
        if let Some(permissions) = root.value.dict()?.opt("Perms") {
            // Los derechos de uso (UR3) solo los conserva quien los concedió.
            let permissions = doc.resolve(permissions)?;
            if permissions.dict()?.keys().any(|k| k != b"DocMDP") {
                return Err(Error::Unsupported("permisos o firma de documento"));
            }
        }
        let Some(form) = form else {
            return Ok(out);
        };
        out.fields = form::read(doc, &form)?;
        if out.fields.iter().any(|f| f.direct) {
            return Err(Error::Unsupported("campo directo"));
        }
        for field in out.fields.iter().filter(|f| f.signs) {
            if let Some(value) = field.dict.opt("V") {
                out.signed = true;
                let value = doc.resolve(value)?;
                out.rules.add(doc, &field.dict, value.dict()?)?;
            }
        }
        let holds = out.fields.iter().any(|f| f.signs && f.leaf);
        if !holds
            && let Some(flags) = form.opt("SigFlags")
            && doc.resolve(flags)?.uint()? & 3 != 0
        {
            return Err(Error::Unsupported("formulario firmado"));
        }
        Ok(out)
    }
    fn free(&self, prefix: &str) -> Result<String> {
        (1..=65536)
            .map(|n| format!("{prefix}{n}"))
            .find(|name| self.fields.iter().all(|f| f.name != *name))
            .ok_or(Error::Limit("campos"))
    }
    /// Elige el campo y comprueba que las firmas anteriores lo permiten.
    fn place(self, doc: &Document, options: &SignatureOptions) -> Result<Place> {
        const LOCKED: Error = Error::Unsupported("campo bloqueado por otra firma");
        if self.rules.level == Some(1) {
            return Err(Error::Unsupported("documento cerrado por su firma"));
        }
        for key in doc.edits.keys() {
            let owner = self.fields.iter().find(|f| f.widgets.contains(key));
            if owner.is_none_or(|f| self.rules.locked(&f.name)) && self.signed {
                return Err(LOCKED);
            }
        }
        let empty = |f: &&Field| f.signs && f.leaf && f.dict.opt("V").is_none();
        let chosen = match &options.field {
            Some(name) => match self.fields.iter().find(|f| f.name == *name) {
                Some(field) if empty(&field) => Some(field),
                Some(field) if field.signs && field.leaf => {
                    return Err(Error::Unsupported("campo ya firmado"));
                }
                Some(_) => return Err(Error::Unsupported("campo de otro tipo")),
                None => None,
            },
            None if options.position.is_some() => None,
            None => {
                let mut list = self.fields.iter().filter(empty);
                match (list.next(), list.next()) {
                    (field, None) => field,
                    // Cada hueco corresponde a una persona: elegir uno sería adivinar.
                    _ => return Err(Error::Unsupported("varios campos de firma")),
                }
            }
        };
        if let Some(field) = chosen {
            let flags = match field.dict.opt("Ff") {
                Some(flags) => doc.resolve(flags)?.uint()?,
                None => 0,
            };
            if field.dict.opt("SV").is_some() || flags & 1 != 0 {
                return Err(Error::Unsupported("campo de firma con condiciones"));
            }
            if self.rules.locked(&field.name) {
                return Err(LOCKED);
            }
            if options.position.is_some() {
                return Err(Error::Unsupported("posición de un campo reservado"));
            }
            return Ok(Place::Reserved(Box::new(field.clone())));
        }
        let title = match &options.field {
            Some(name) => {
                let child = |f: &Field| f.name.starts_with(&format!("{name}."));
                if name.is_empty()
                    || name.len() > 256
                    || name.contains('.')
                    || name.chars().any(char::is_control)
                    || self.fields.iter().any(child)
                {
                    return Err(Error::Pdf("nombre del campo de firma"));
                }
                name.clone()
            }
            None => self.free("Firma")?,
        };
        // Otra anotación a la vista excede lo que concede una certificación.
        if options.position.is_some() {
            if self.rules.level.is_some() {
                return Err(Error::Unsupported(
                    "firma visible en un documento certificado",
                ));
            }
            if self.rules.locked(&title) {
                return Err(LOCKED);
            }
        }
        Ok(Place::New(title))
    }
}

impl Revision<'_> {
    /// Añade un elemento a la lista de un diccionario, allí donde esté guardada.
    /// Cambiar solo la lista deja intacto el objeto que la contiene.
    fn append(&mut self, holder: &Dict, key: &str, item: Value) -> Result<Option<Value>> {
        let doc = self.document;
        let Some(list) = holder.opt(key) else {
            return Ok(Some(Value::Array(vec![item])));
        };
        let mut items = doc.resolve(list)?.array()?.to_vec();
        items.push(item);
        let items = Value::Array(items);
        match list {
            Value::Ref(id) => {
                self.store(*id, items)?;
                Ok(None)
            }
            _ => Ok(Some(items)),
        }
    }
    /// Campo de firma nuevo en una página, visible si tiene superficie.
    fn signature_field(
        &mut self,
        title: &str,
        signature: Id,
        position: Option<(usize, [f64; 4])>,
        look: &Look,
    ) -> Result<Id> {
        let doc = self.document;
        let (number_of_page, area) = position.map_or((1, None), |(n, area)| (n, Some(area)));
        let page = doc.page(number_of_page)?;
        let mut field = dict([
            ("Type", name("Annot")),
            ("Subtype", name("Widget")),
            ("FT", name("Sig")),
            ("T", string(title)),
            ("V", Value::Ref(signature)),
            // Se imprime y no se puede mover. Sin superficie no necesita
            // apariencia (ISO 32000-2, 12.7.5.5).
            ("F", number(132)),
            ("Rect", numbers([0.; 4])),
            ("P", Value::Ref(page.id)),
        ]);
        if let Some(area) = area {
            put(&mut field, "Rect", numbers(design::rect_pdf(&page, area)?));
            let (w, h) = (area[2] / page.unit, area[3] / page.unit);
            // La caja se mide en la vista. La apariencia se gira con la página.
            let (w, h) = if page.rotation % 180 == 0 {
                (w, h)
            } else {
                (h, w)
            };
            let seal = self.seal(w, h, page.rotation, look)?;
            let normal = Value::Dict(dict([("N", Value::Ref(seal))]));
            put(&mut field, "AP", normal);
            if page.rotation != 0 {
                let turn = dict([("R", number(page.rotation as usize))]);
                put(&mut field, "MK", Value::Dict(turn));
            }
        }
        let id = self.add(field, None)?;
        let holder = doc.object(page.id)?;
        if let Some(list) = self.append(holder.value.dict()?, "Annots", Value::Ref(id))? {
            put(self.update(page.id)?, "Annots", list);
        }
        self.pages.insert(number_of_page);
        Ok(id)
    }
    /// Firma un campo reservado. Si es visible, dibuja su apariencia.
    fn reserved_field(&mut self, field: &Field, signature: Id, look: &Look) -> Result<()> {
        let doc = self.document;
        let id = field.id.ok_or(Error::Unsupported("campo directo"))?;
        put(self.update(id)?, "V", Value::Ref(signature));
        for &id in &field.widgets {
            let widget = doc.object(id)?;
            let widget = widget.value.dict()?;
            if !form::visible(doc, widget)? {
                continue;
            }
            let [x, y, a, b] = doc.resolve(widget.req("Rect")?)?.rectangle()?;
            let seal = self.seal(a - x, b - y, doc.widget_rotation(widget)?, look)?;
            let normal = Value::Dict(dict([("N", Value::Ref(seal))]));
            put(self.update(id)?, "AP", normal);
        }
        Ok(())
    }
    /// Enlaza la firma con el formulario y declara la extensión de PAdES.
    fn sign(&mut self, field: Option<Id>) -> Result<()> {
        let doc = self.document;
        let root = doc.index().root;
        let link = self.update(root)?.opt("AcroForm").cloned();
        let mut form = match &link {
            Some(Value::Ref(id)) => self.update(*id)?.clone(),
            Some(v) => v.dict()?.clone(),
            None => Dict::new(),
        };
        if let Some(field) = field
            && let Some(list) = self.append(&form.clone(), "Fields", Value::Ref(field))?
        {
            put(&mut form, "Fields", list);
        }
        // Hay firmas y el archivo solo admite revisiones añadidas al final.
        put(&mut form, "SigFlags", number(3));
        if let Some(Value::Ref(id)) = link {
            *self.update(id)? = form;
        } else {
            put(self.update(root)?, "AcroForm", Value::Dict(form));
        }
        self.declare()
    }
    /// PDF 2.0 ya define estos formatos. En los anteriores son una extensión
    /// de ETSI, EN 319 142-1, apartado 5.6.
    fn declare(&mut self) -> Result<()> {
        if self.pdf2 {
            return Ok(());
        }
        let doc = self.document;
        let catalog = self.update(doc.index().root)?;
        let mut extensions = match catalog.opt("Extensions") {
            Some(v) => doc.resolve(v)?.dict()?.clone(),
            None => Dict::new(),
        };
        if extensions.opt("ESIC").is_none() {
            let level = dict([("BaseVersion", name("1.7")), ("ExtensionLevel", number(2))]);
            put(&mut extensions, "ESIC", Value::Dict(level));
            put(catalog, "Extensions", Value::Dict(extensions));
        }
        Ok(())
    }
}

/// Segundos desde 1970, antes del año 10000.
fn seconds(time: SystemTime) -> Option<i64> {
    let time = time.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(time.as_secs())
        .ok()
        .filter(|&t| t < 253_402_300_800)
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

impl Slot {
    /// Completa la revisión de un diccionario de firma ya añadido.
    fn reserve(revision: Revision, signature: Id, capacity: usize) -> Result<Self> {
        let doc = revision.document;
        let source = doc.bytes().len();
        let options = doc.options().clone();
        let mut bytes = revision.bytes(SaveMode::Incremental)?;
        let added = &bytes[source..];
        let range = source + only(added, RANGE)?;
        let mut needle = b"/Contents <".to_vec();
        let start = needle.len();
        needle.resize(start + 2 * capacity, b'0');
        needle.push(b'>');
        let start = source + only(added, &needle)? + start;
        let digits = start..start + 2 * capacity;
        let (before, after) = (digits.start - 1, digits.end + 1);
        let text = format!("/ByteRange [0 {before} {after} {}", bytes.len() - after);
        let text = format!("{text:<0$}]", RANGE.len() - 1);
        bytes[range..range + RANGE.len()].copy_from_slice(text.as_bytes());
        Ok(Self {
            bytes,
            digits,
            signature,
            options,
        })
    }
    /// Resumen de todo el archivo menos el hueco.
    fn digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(&self.bytes[..self.digits.start - 1]);
        digest.update(&self.bytes[self.digits.end + 1..]);
        digest.finalize().into()
    }
    /// Incrusta el mensaje y relee la copia.
    fn fill(mut self, message: &[u8]) -> Result<Vec<u8>> {
        if 2 * message.len() > self.digits.len() {
            return Err(Error::Limit("hueco de la firma"));
        }
        const DIGITS: &[u8] = b"0123456789ABCDEF";
        for (pair, byte) in self.bytes[self.digits.clone()]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(message)
        {
            pair[0] = DIGITS[usize::from(byte >> 4)];
            pair[1] = DIGITS[usize::from(byte & 15)];
        }
        let expected = [
            0,
            self.digits.start - 1,
            self.digits.end + 1,
            self.bytes.len() - self.digits.end - 1,
        ];
        let owned = Arc::new(self.bytes);
        let reopened = Document::from_snapshot(SharedBytes(owned.clone()), self.options)?;
        let object = reopened.object(self.signature)?;
        let d = object.value.dict()?;
        if d.req("ByteRange")?.numbers::<4>()? != expected.map(|n| n as f64)
            || !matches!(d.req("Contents")?, Value::Bytes(v) if v.starts_with(message))
        {
            return Err(Error::Pdf("firma distinta tras guardar"));
        }
        drop(reopened);
        Arc::try_unwrap(owned).map_err(|_| Error::Render)
    }
}

/// Condiciones que el firmante acepta al usar un campo con Lock.
fn lock_reference(doc: &Document, lock: &Value) -> Result<Value> {
    let lock = doc.resolve(lock)?;
    let lock = lock.dict()?;
    form::Lock::read(doc, lock)?;
    let mut parameters = dict([
        ("Type", name("TransformParams")),
        ("Action", lock.req("Action")?.clone()),
        ("V", name("1.2")),
    ]);
    if let Some(list) = lock.opt("Fields") {
        let items = doc.resolve(list)?;
        let items = items.array()?.iter().map(|v| doc.resolve(v));
        let items = items.collect::<Result<_>>()?;
        put(&mut parameters, "Fields", Value::Array(items));
    }
    Ok(Value::Array(vec![Value::Dict(dict([
        ("Type", name("SigRef")),
        ("TransformMethod", name("FieldMDP")),
        ("TransformParams", Value::Dict(parameters)),
        ("DigestMethod", name("SHA256")),
        ("Data", Value::Ref(doc.index().root)),
    ]))]))
}

impl Document {
    /// Devuelve el motivo si el documento no admite una firma. Permite avisar
    /// antes de pedir el certificado.
    pub fn check_signable(&self) -> Result<()> {
        self.check_signable_with(&SignatureOptions::default())
    }
    /// Como [`Document::check_signable`], con el campo y la posición elegidos.
    pub fn check_signable_with(&self, options: &SignatureOptions) -> Result<()> {
        Outline::read(self)?.place(self, options).map(drop)
    }
    /// Nombres de los campos de firma sin firmar que reserva el documento.
    pub fn empty_signature_fields(&self) -> Result<Vec<String>> {
        let Some(form) = form::form(self)? else {
            return Ok(vec![]);
        };
        let fields = form::read(self, &form)?.into_iter();
        Ok(fields
            .filter(|f| f.signs && f.leaf && f.dict.opt("V").is_none())
            .map(|f| f.name)
            .collect())
    }

    /// Reserva una firma PAdES B-B en una revisión añadida al final, con las
    /// opciones iniciales de [`SignatureOptions`].
    pub fn prepare_signature(
        &self,
        chain: &[Vec<u8>],
        time: SystemTime,
    ) -> Result<PendingSignature> {
        self.prepare_signature_with(chain, time, &SignatureOptions::default())
    }

    /// Reserva una firma PAdES en una revisión añadida al final. `chain`
    /// contiene certificados X.509 en DER y empieza por el del firmante. Admite
    /// documentos ya firmados si sus firmas lo permiten. Rechaza los cifrados o
    /// reparados y los certificados con un [`Obstacle`] en la hora indicada.
    pub fn prepare_signature_with(
        &self,
        chain: &[Vec<u8>],
        time: SystemTime,
        options: &SignatureOptions,
    ) -> Result<PendingSignature> {
        let now = seconds(time).ok_or(Error::Pdf("hora de la firma"))?;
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
        let place = Outline::read(self)?.place(self, options)?;
        let mut capacity = message::signed_data(
            &certificates,
            key,
            &message::attributes(signer, &[0; 32]),
            &vec![0; message::value_capacity(key)],
            None,
        )
        .len();
        if options.timestamp {
            capacity += STAMP;
        }
        let mut revision = Revision::new(self)?;
        revision.fields(&|| false)?;
        let mut signature = dict([
            ("Type", name("Sig")),
            ("Filter", name("Adobe.PPKLite")),
            ("SubFilter", name("ETSI.CAdES.detached")),
            ("M", string(&stamp(now))),
            ("ByteRange", numbers([0., BLANK, BLANK, BLANK])),
            ("Contents", Value::Bytes(vec![0; capacity])),
        ]);
        for (key, value) in [
            ("Reason", &options.reason),
            ("Location", &options.location),
            ("ContactInfo", &options.contact),
        ] {
            if let Some(value) = value {
                if value.len() > 4096 {
                    return Err(Error::Limit("datos de la firma"));
                }
                put(&mut signature, key, string(value));
            }
        }
        if let Place::Reserved(field) = &place
            && let Some(lock) = field.dict.opt("Lock")
        {
            put(&mut signature, "Reference", lock_reference(self, lock)?);
        }
        let signature = revision.add(signature, None)?;
        let look = match (&options.text, &options.image) {
            (None, None) => {
                let date = stamp(now);
                let part = |range: Range<usize>| &date[range];
                Look::Default(format!(
                    "Firmado digitalmente por\n{}\n{}-{}-{} {}:{} UTC",
                    signer.holder(),
                    part(2..6),
                    part(6..8),
                    part(8..10),
                    part(10..12),
                    part(12..14)
                ))
            }
            (text, image) => {
                let text = text.as_deref().unwrap_or_default();
                if text.len() > 4096 {
                    return Err(Error::Limit("texto de la firma visible"));
                }
                Look::Chosen(text, image.as_ref())
            }
        };
        let field = match place {
            Place::Reserved(field) => {
                revision.reserved_field(&field, signature, &look)?;
                None
            }
            Place::New(title) => {
                Some(revision.signature_field(&title, signature, options.position, &look)?)
            }
        };
        revision.sign(field)?;
        let slot = Slot::reserve(revision, signature, capacity)?;
        Ok(PendingSignature {
            attributes: message::attributes(signer, &slot.digest()),
            slot,
            chain: certificates,
            key,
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
    pub fn finish(self, value: &[u8]) -> Result<Vec<u8>> {
        message::check_value(self.key, value)?;
        self.embed(value, None)
    }
    fn embed(self, value: &[u8], stamp: Option<&[u8]>) -> Result<Vec<u8>> {
        let message = message::signed_data(&self.chain, self.key, &self.attributes, value, stamp);
        self.slot.fill(&message)
    }
}
