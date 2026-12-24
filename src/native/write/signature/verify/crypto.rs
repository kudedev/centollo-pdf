//! Resúmenes y firmas con clave pública. Aquí nunca entra una clave privada.
use super::super::{
    certificate::{EC, Parts, RSA},
    der,
    der::{Item, Reader},
};
use super::*;
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use rsa::BoxedUint;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};

const RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 10];
const MGF1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 8];
const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7];
const P384: &[u8] = &[0x2b, 0x81, 4, 0, 34];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}
impl Hash {
    pub const ALL: [Self; 4] = [Self::Sha256, Self::Sha384, Self::Sha512, Self::Sha1];

    pub fn from_oid(oid: &[u8]) -> Result<Self> {
        Ok(match oid {
            [0x2b, 14, 3, 2, 26] => Self::Sha1,
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1] => Self::Sha256,
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 2] => Self::Sha384,
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 3] => Self::Sha512,
            _ => return Err(Error::Unsupported("resumen de la firma")),
        })
    }
    /// Lee un AlgorithmIdentifier.
    pub fn read(item: &Item) -> Result<Self> {
        Self::from_oid(item.inside().take(der::OID)?.body)
    }
    pub fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut digest = D::new();
            for part in parts {
                digest.update(part);
            }
            digest.finalize().to_vec()
        }
        match self {
            Self::Sha1 => run::<Sha1>(parts),
            Self::Sha256 => run::<Sha256>(parts),
            Self::Sha384 => run::<Sha384>(parts),
            Self::Sha512 => run::<Sha512>(parts),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Pkcs1,
    /// Bytes de la sal.
    Pss(usize),
    Ecdsa,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Algorithm {
    scheme: Scheme,
    pub hash: Hash,
}
impl Algorithm {
    pub fn pkcs1(hash: Hash) -> Self {
        Self {
            scheme: Scheme::Pkcs1,
            hash,
        }
    }
    /// En CMS el resumen puede declararse aparte. En ese caso debe coincidir.
    pub fn read(item: &Item, declared: Option<Hash>) -> Result<Self> {
        const WRONG: Error = Error::Unsupported("algoritmo de firma");
        let mut parts = item.inside();
        let oid = parts.take(der::OID)?.body;
        let (scheme, hash) = match oid {
            RSA => (Scheme::Pkcs1, declared.ok_or(WRONG)?),
            // Algunos programas repiten aquí el tipo de la clave.
            EC => (Scheme::Ecdsa, declared.ok_or(WRONG)?),
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, kind] if *kind != 10 => {
                let hash = match kind {
                    5 => Hash::Sha1,
                    11 => Hash::Sha256,
                    12 => Hash::Sha384,
                    13 => Hash::Sha512,
                    _ => return Err(WRONG),
                };
                (Scheme::Pkcs1, hash)
            }
            [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 1] => (Scheme::Ecdsa, Hash::Sha1),
            [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, kind] => {
                let hash = match kind {
                    2 => Hash::Sha256,
                    3 => Hash::Sha384,
                    4 => Hash::Sha512,
                    _ => return Err(WRONG),
                };
                (Scheme::Ecdsa, hash)
            }
            RSA_PSS => Self::pss(&mut parts)?,
            _ => return Err(WRONG),
        };
        if declared.is_some_and(|d| d != hash) {
            return Err(Error::Pdf("resumen de la firma"));
        }
        Ok(Self { scheme, hash })
    }
    // RFC 4055. Los valores que faltan son SHA-1 y veinte bytes de sal.
    fn pss(parts: &mut Reader) -> Result<(Scheme, Hash)> {
        let mut list = parts.take(der::SEQUENCE)?.inside();
        let mut hash = Hash::Sha1;
        let mut mask = Hash::Sha1;
        let mut salt = 20;
        if let Some(v) = list.maybe(0xa0)? {
            hash = Hash::read(&v.inside().take(der::SEQUENCE)?)?;
        }
        if let Some(v) = list.maybe(0xa1)? {
            let mut v = v.inside().take(der::SEQUENCE)?.inside();
            if v.take(der::OID)?.body != MGF1 {
                return Err(Error::Unsupported("máscara de RSA-PSS"));
            }
            mask = Hash::read(&v.take(der::SEQUENCE)?)?;
        }
        if let Some(v) = list.maybe(0xa2)? {
            salt = match v.inside().take(der::INTEGER)?.body {
                [n] => usize::from(*n),
                [0, n] => usize::from(*n),
                _ => return Err(Error::Unsupported("sal de RSA-PSS")),
            };
        }
        if mask != hash {
            return Err(Error::Unsupported("máscara de RSA-PSS"));
        }
        Ok((Scheme::Pss(salt), hash))
    }
}

#[derive(Clone, Debug)]
pub(in super::super) enum PublicKey {
    Rsa { modulus: Vec<u8>, exponent: Vec<u8> },
    P256(Vec<u8>),
    P384(Vec<u8>),
    Other,
}
impl PublicKey {
    pub fn of(certificate: &Certificate) -> Result<Self> {
        Self::read(&Parts::read(&certificate.der)?.key)
    }
    /// Comprueba un valor con el algoritmo que usa el motor al firmar.
    pub fn signed(&self, data: &[u8], value: &[u8]) -> Result<bool> {
        let scheme = match self {
            Self::Rsa { .. } => Scheme::Pkcs1,
            _ => Scheme::Ecdsa,
        };
        let hash = Hash::Sha256;
        self.verify(Algorithm { scheme, hash }, &[data], value)
    }
    /// Lee un SubjectPublicKeyInfo.
    pub fn read(item: &Item) -> Result<Self> {
        let mut info = item.inside();
        let mut algorithm = info.take(der::SEQUENCE)?.inside();
        let kind = algorithm.take(der::OID)?.body;
        let bits = info.take(der::BIT_STRING)?.bits()?;
        Ok(match kind {
            RSA | RSA_PSS => {
                let mut pair = Reader(bits).take(der::SEQUENCE)?.inside();
                let mut number = || Ok::<_, Error>(pair.take(der::INTEGER)?.body.to_vec());
                Self::Rsa {
                    modulus: number()?,
                    exponent: number()?,
                }
            }
            EC => match algorithm.maybe(der::OID)?.map(|v| v.body) {
                Some(P256) => Self::P256(bits.to_vec()),
                Some(P384) => Self::P384(bits.to_vec()),
                _ => Self::Other,
            },
            _ => Self::Other,
        })
    }
    /// RSA de menos de 2048 bits ya no protege una firma.
    pub fn weak(&self) -> bool {
        match self {
            Self::Rsa { modulus, .. } => modulus.iter().skip_while(|&&b| b == 0).count() < 256,
            _ => false,
        }
    }
    /// Devuelve si el valor corresponde a los datos y a esta clave.
    pub(super) fn verify(
        &self,
        algorithm: Algorithm,
        data: &[&[u8]],
        value: &[u8],
    ) -> Result<bool> {
        let digest = algorithm.hash.digest(data);
        Ok(match (self, algorithm.scheme) {
            (Self::Rsa { modulus, exponent }, Scheme::Pkcs1 | Scheme::Pss(_)) => {
                let number = |bytes: &[u8]| {
                    let start = bytes.iter().take_while(|&&b| b == 0).count();
                    BoxedUint::from_be_slice_vartime(&bytes[start..])
                };
                let key = rsa::PublicKey::new(number(modulus), number(exponent))
                    .map_err(|_| Error::Unsupported("clave RSA"))?;
                match algorithm.scheme {
                    Scheme::Pss(salt) => pss(key, salt, algorithm.hash, &digest, value),
                    _ => match algorithm.hash {
                        Hash::Sha1 => key.pkcs1v15_verify_prehash::<Sha1>(&digest, value),
                        Hash::Sha256 => key.pkcs1v15_verify_prehash::<Sha256>(&digest, value),
                        Hash::Sha384 => key.pkcs1v15_verify_prehash::<Sha384>(&digest, value),
                        Hash::Sha512 => key.pkcs1v15_verify_prehash::<Sha512>(&digest, value),
                    }
                    .is_ok(),
                }
            }
            (Self::P256(point), Scheme::Ecdsa) => {
                use p256::ecdsa::{Signature, VerifyingKey};
                let key = VerifyingKey::from_sec1_bytes(point)
                    .map_err(|_| Error::Pdf("clave de curva elíptica"))?;
                Signature::from_der(value).is_ok_and(|v| key.verify_prehash(&digest, &v).is_ok())
            }
            (Self::P384(point), Scheme::Ecdsa) => {
                use p384::ecdsa::{Signature, VerifyingKey};
                let key = VerifyingKey::from_sec1_bytes(point)
                    .map_err(|_| Error::Pdf("clave de curva elíptica"))?;
                Signature::from_der(value).is_ok_and(|v| key.verify_prehash(&digest, &v).is_ok())
            }
            (Self::Other, _) => return Err(Error::Unsupported("tipo de clave pública")),
            _ => false,
        })
    }
}

fn pss(key: rsa::PublicKey, salt: usize, hash: Hash, digest: &[u8], value: &[u8]) -> bool {
    use rsa::pss::{Signature, VerifyingKey};
    let Ok(value) = Signature::try_from(value) else {
        return false;
    };
    match hash {
        Hash::Sha1 => {
            VerifyingKey::<Sha1>::new_with_salt_len(key, salt).verify_prehash(digest, &value)
        }
        Hash::Sha256 => {
            VerifyingKey::<Sha256>::new_with_salt_len(key, salt).verify_prehash(digest, &value)
        }
        Hash::Sha384 => {
            VerifyingKey::<Sha384>::new_with_salt_len(key, salt).verify_prehash(digest, &value)
        }
        Hash::Sha512 => {
            VerifyingKey::<Sha512>::new_with_salt_len(key, salt).verify_prehash(digest, &value)
        }
    }
    .is_ok()
}
