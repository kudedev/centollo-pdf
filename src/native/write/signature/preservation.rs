//! Sellos de tiempo y datos de validación que alargan la vida de una firma:
//! PAdES B-T, B-LT y B-LTA. El motor prepara cada petición y comprueba la
//! respuesta. La aplicación se encarga de la red.
use super::verify::{Engine, Trust, crypto::PublicKey, stamp::Query};
use super::*;

/// Firma con su valor, a la espera del sello de tiempo.
pub struct PendingTimestamp {
    pending: PendingSignature,
    value: Vec<u8>,
    query: Query,
}
/// Documento con el hueco de un sello de tiempo que lo cubre entero.
pub struct PendingDocumentTimestamp {
    slot: Slot,
    query: Query,
}

impl PendingSignature {
    /// Comprueba el valor con la clave pública y prepara la petición del sello
    /// (PAdES B-T). Requiere [`SignatureOptions::timestamp`].
    pub fn timestamp(self, value: &[u8]) -> Result<PendingTimestamp> {
        message::check_value(self.key, value)?;
        if !PublicKey::of(&self.chain[0])?.signed(&self.attributes, value)? {
            return Err(Error::Pdf("valor de la firma"));
        }
        let query = Query::new(&Sha256::digest(value))?;
        Ok(PendingTimestamp {
            pending: self,
            value: value.to_vec(),
            query,
        })
    }
}
impl PendingTimestamp {
    /// Cuerpo de la petición POST, con tipo `application/timestamp-query`.
    pub fn request(&self) -> &[u8] {
        &self.query.bytes
    }
    /// Comprueba el sello de la respuesta y lo incrusta con la firma. La
    /// confianza en su autoridad se decide al verificar.
    pub fn finish(self, response: &[u8]) -> Result<Vec<u8>> {
        let token = self.query.token(response)?;
        self.pending.embed(&self.value, Some(&token))
    }
    /// Guarda la firma sin sello, por ejemplo si no hay red.
    pub fn without(self) -> Result<Vec<u8>> {
        self.pending.embed(&self.value, None)
    }
}
impl PendingDocumentTimestamp {
    /// Cuerpo de la petición POST, con tipo `application/timestamp-query`.
    pub fn request(&self) -> &[u8] {
        &self.query.bytes
    }
    pub fn finish(self, response: &[u8]) -> Result<Vec<u8>> {
        let token = self.query.token(response)?;
        self.slot.fill(&token)
    }
}

impl Document {
    /// Reserva un sello de tiempo del documento. Después de
    /// [`Document::add_validation`] protege los datos guardados (PAdES B-LTA).
    /// Cabe incluso en un documento cerrado: no cuenta como cambio.
    pub fn prepare_timestamp(&self) -> Result<PendingDocumentTimestamp> {
        let outline = Outline::read(self)?;
        self.settled()?;
        let title = outline.free("Sello")?;
        let mut revision = Revision::new(self)?;
        let signature = revision.add(
            dict([
                ("Type", name("DocTimeStamp")),
                ("Filter", name("Adobe.PPKLite")),
                ("SubFilter", name("ETSI.RFC3161")),
                ("ByteRange", numbers([0., BLANK, BLANK, BLANK])),
                ("Contents", Value::Bytes(vec![0; STAMP])),
            ]),
            None,
        )?;
        let look = Look::Default(String::new());
        let field = revision.signature_field(&title, signature, None, &look)?;
        revision.sign(Some(field))?;
        let slot = Slot::reserve(revision, signature, STAMP)?;
        let query = Query::new(&slot.digest())?;
        Ok(PendingDocumentTimestamp { slot, query })
    }

    /// Guarda en el PDF los certificados y los datos de revocación que validan
    /// sus firmas (PAdES B-LT). Devuelve None si ya los contiene y un error si
    /// ninguna firma se puede validar por completo con lo que aporta `trust`.
    pub fn add_validation(&self, trust: &Trust) -> Result<Option<Vec<u8>>> {
        Outline::read(self)?;
        self.settled()?;
        let mut engine = Engine::new(self, trust)?;
        engine.run()?;
        let Some([certificates, crls, ocsps]) = engine.evidence() else {
            return Err(Error::Unsupported("datos de validación incompletos"));
        };
        if certificates.is_empty() && crls.is_empty() && ocsps.is_empty() {
            return Ok(None);
        }
        let mut revision = Revision::new(self)?;
        let root = self.index().root;
        let link = revision.update(root)?.opt("DSS").cloned();
        let mut store = match &link {
            Some(v) => self.resolve(v)?.dict()?.clone(),
            None => dict([("Type", name("DSS"))]),
        };
        for (key, items) in [("Certs", certificates), ("CRLs", crls), ("OCSPs", ocsps)] {
            if items.is_empty() {
                continue;
            }
            let mut list = match store.opt(key) {
                Some(v) => self.resolve(v)?.array()?.to_vec(),
                None => vec![],
            };
            for item in items {
                list.push(Value::Ref(revision.add(Dict::new(), Some(item))?));
            }
            put(&mut store, key, Value::Array(list));
        }
        if let Some(Value::Ref(id)) = link {
            *revision.update(id)? = store;
        } else {
            let id = revision.add(store, None)?;
            put(revision.update(root)?, "DSS", Value::Ref(id));
        }
        revision.declare()?;
        revision.bytes(SaveMode::Incremental).map(Some)
    }
    /// Los cambios de formulario de la vista se perderían sin avisar.
    fn settled(&self) -> Result<()> {
        if self.edits.is_empty() {
            Ok(())
        } else {
            Err(Error::Unsupported("cambios de formulario sin guardar"))
        }
    }
}
