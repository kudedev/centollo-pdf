#![cfg(feature = "signatures")]
//! Los certificados salen de checks/signatures.py, que además contrasta firmas
//! reales con OpenSSL, Poppler y pyHanko. Aquí el valor de la firma es ficticio.
#[allow(dead_code)]
mod support;
use centollo_pdf::{
    Document, Error,
    write::{Certificate, Obstacle, SaveMode},
};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use support::pdf;

const RSA: &[u8] = include_bytes!("data/firma/rsa.der");
const CURVE: &[u8] = include_bytes!("data/firma/curva.der");
const ISSUER: &[u8] = include_bytes!("data/firma/emisor.der");
const CIPHER: &[u8] = include_bytes!("data/firma/cifrado.der");
const SHORT: &[u8] = include_bytes!("data/firma/corta.der");
// 23 de diciembre de 2026, 17:30:05 UTC.
const NOW: i64 = 1_798_047_005;

fn at(seconds: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds as u64)
}
fn chain(signer: &[u8]) -> Vec<Vec<u8>> {
    vec![signer.to_vec(), ISSUER.to_vec()]
}
fn blank() -> Document {
    Document::blank(200., 100.).unwrap()
}
fn sign(doc: &Document) -> Result<Vec<u8>, Error> {
    doc.prepare_signature(&chain(RSA), at(NOW))?
        .finish(&[7; 256])
}
fn position(bytes: &[u8], needle: &[u8]) -> usize {
    let found: Vec<_> = bytes
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| w == &needle)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(found.len(), 1);
    found[0]
}
/// Intervalos firmados y contenido de la firma, leídos de los bytes.
fn parts(bytes: &[u8]) -> ([usize; 3], Vec<u8>) {
    let start = position(bytes, b"/ByteRange [0 ") + 14;
    let end = start + bytes[start..].iter().position(|&b| b == b']').unwrap();
    let range: Vec<usize> = std::str::from_utf8(&bytes[start..end])
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let [before, after, rest] = range[..] else {
        panic!("{range:?}")
    };
    assert_eq!(after + rest, bytes.len());
    assert_eq!((bytes[before], bytes[after - 1]), (b'<', b'>'));
    let hex = std::str::from_utf8(&bytes[before + 1..after - 1]).unwrap();
    let raw = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    ([before, after, rest], raw)
}
fn form(fields: &str, objects: &[&str]) -> Document {
    let mut all = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << {fields} >> >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
    ];
    all.extend(objects.iter().map(|s| s.as_bytes().to_vec()));
    Document::from_bytes(pdf(&all)).unwrap()
}
fn reason(doc: &Document) -> String {
    let early = doc.check_signable().unwrap_err().to_string();
    assert_eq!(early, sign(doc).unwrap_err().to_string());
    early
}

#[test]
fn certificate_describes_its_holder() {
    let cert = Certificate::from_der(RSA).unwrap();
    assert_eq!(cert.holder(), "ESPAÑOL ESPAÑOL JUAN - 00000000T");
    assert_eq!(cert.identifier(), Some("00000000T"));
    assert_eq!(cert.issuer(), "AC Usuarios de prueba");
    assert_eq!(cert.organization(), None);
    // 2026-01-01 y 2046-01-01.
    assert_eq!(cert.validity(), [1_767_225_600, 2_398_377_600]);
    assert!(cert.qualified());
    assert_eq!(cert.obstacle(NOW), None);
    assert_eq!(cert.obstacle(1_767_225_599), Some(Obstacle::NotYetValid));
    assert_eq!(cert.obstacle(2_398_377_601), Some(Obstacle::Expired));
    let issuer = Certificate::from_der(ISSUER).unwrap();
    assert_eq!(issuer.organization(), Some("Centollo"));
    assert!(!issuer.qualified());
    assert_eq!(issuer.obstacle(NOW), Some(Obstacle::Purpose));
    let cipher = Certificate::from_der(CIPHER).unwrap();
    assert_eq!(cipher.obstacle(NOW), Some(Obstacle::Purpose));
    let short = Certificate::from_der(SHORT).unwrap();
    assert_eq!(short.obstacle(NOW), Some(Obstacle::Key));
    assert_eq!(Certificate::from_der(CURVE).unwrap().obstacle(NOW), None);
}

#[test]
fn damaged_certificates_are_rejected_without_panic() {
    for len in 0..RSA.len() {
        assert!(Certificate::from_der(&RSA[..len]).is_err());
    }
    let mut longer = RSA.to_vec();
    longer.push(0);
    assert!(Certificate::from_der(&longer).is_err());
    for i in 0..RSA.len() {
        for bit in [0x01, 0x80, 0xff] {
            let mut bytes = RSA.to_vec();
            bytes[i] ^= bit;
            if let Ok(cert) = Certificate::from_der(&bytes) {
                cert.obstacle(NOW);
            }
        }
    }
}

#[test]
fn signature_covers_everything_but_its_own_value() {
    let doc = blank();
    let source = doc.to_pdf_bytes(SaveMode::Incremental).unwrap();
    for (signer, value) in [
        (RSA, vec![7; 256]),
        // SEQUENCE con dos enteros de 32 bytes.
        (
            CURVE,
            [&[48, 68][..], &[2, 32], &[1; 32], &[2, 32], &[2; 32]].concat(),
        ),
    ] {
        doc.check_signable().unwrap();
        let pending = doc.prepare_signature(&chain(signer), at(NOW)).unwrap();
        let to_sign = pending.to_sign().to_vec();
        assert_eq!(to_sign[0], 0x31);
        let bytes = pending.finish(&value).unwrap();
        assert!(bytes.starts_with(&source));
        position(&bytes, b"/SubFilter /ETSI.CAdES.detached");
        position(&bytes, b"/M (D:20261223173005Z)");
        position(&bytes, b"/ESIC << /BaseVersion /1.7 /ExtensionLevel 2 >>");
        let ([before, after, _], message) = parts(&bytes);
        let digest = Sha256::new()
            .chain_update(&bytes[..before])
            .chain_update(&bytes[after..])
            .finalize();
        position(&to_sign, &digest);
        position(&to_sign, &Sha256::digest(signer));
        // El mensaje lleva los atributos con otra etiqueta, los certificados y
        // el valor. No repite la hora.
        position(&message, &to_sign[1..]);
        position(&message, signer);
        position(&message, ISSUER);
        position(&message, &value);
        let signing_time = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 5];
        assert!(!message.windows(9).any(|w| w == signing_time));
        let signed = Document::from_bytes(bytes.clone()).unwrap();
        assert_eq!(signed.page_count(), 1);
        let a = signed.renderer().render(1, 200).unwrap();
        assert!(a == doc.renderer().render(1, 200).unwrap());
        assert!(matches!(
            signed.edit(),
            Err(Error::Unsupported("formulario firmado"))
        ));
        // Se puede añadir otra firma, que conserva intacta la primera.
        let again = sign(&signed).unwrap();
        assert!(again.starts_with(&bytes));
        let fields = Document::from_bytes(again).unwrap();
        let names = fields.form_fields(1).unwrap();
        let names: Vec<_> = names.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Firma1", "Firma2"]);
    }
}

#[test]
fn value_must_match_the_key() {
    let doc = blank();
    let pending = |signer| doc.prepare_signature(&chain(signer), at(NOW)).unwrap();
    assert!(pending(RSA).finish(&[7; 255]).is_err());
    assert!(pending(RSA).finish(&[]).is_err());
    for wrong in [
        &[][..],
        &[7; 256],
        &[48, 3, 2, 1, 1],
        &[48, 7, 2, 1, 1, 2, 1, 1, 0],
    ] {
        assert!(pending(CURVE).finish(wrong).is_err());
    }
    // Un entero más largo que la curva no cabe en el hueco.
    let long = [&[48, 72][..], &[2, 34], &[1; 34], &[2, 34], &[2; 34]].concat();
    assert!(pending(CURVE).finish(&long).is_err());
}

#[test]
fn unusable_certificates_leave_the_document_alone() {
    let doc = blank();
    let fails = |chain: &[Vec<u8>], time| {
        let result = doc.prepare_signature(chain, time);
        result.err().unwrap().to_string()
    };
    assert!(fails(&chain(CIPHER), at(NOW)).contains("sin uso de firma"));
    assert!(fails(&chain(SHORT), at(NOW)).contains("clave del certificado"));
    assert!(fails(&chain(RSA), at(2_398_377_601)).contains("caducado"));
    assert!(fails(&chain(RSA), at(1_767_225_599)).contains("aún sin validez"));
    assert!(fails(&[], at(NOW)).contains("certificado"));
    assert!(fails(&vec![RSA.to_vec(); 17], at(NOW)).contains("cadena"));
    // Repetir un certificado no lo duplica en la firma.
    let twice = [RSA.to_vec(), ISSUER.to_vec(), RSA.to_vec()];
    let pending = doc.prepare_signature(&twice, at(NOW)).unwrap();
    let (_, message) = parts(&pending.finish(&[7; 256]).unwrap());
    position(&message, RSA);
}

#[test]
fn existing_fields_are_kept_and_names_do_not_clash() {
    let doc = form(
        "/Fields [4 0 R 5 0 R] /DA (/Helv 0 Tf)",
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (nombre) /V (Ana) /Rect [5 5 90 20] >>",
            "<< /FT /Tx /T (Firma1) >>",
        ],
    );
    let signed = Document::from_bytes(sign(&doc).unwrap()).unwrap();
    let fields = signed.form_fields(1).unwrap();
    let names: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["nombre", "Firma2"]);
    assert_eq!(fields[0].values, ["Ana"]);
}

#[test]
fn pending_form_edits_are_signed_with_the_document() {
    let doc = form(
        "/Fields [4 0 R]",
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (acepto) /Rect [5 5 20 20] \
           /AP << /N << /Si 5 0 R /Off 5 0 R >> >> /AS /Off >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 15 15] /Length 0 >>\nstream\n\nendstream",
        ],
    );
    let doc = doc.with_button(1, 0, true).unwrap();
    let bytes = sign(&doc).unwrap();
    let ([before, ..], _) = parts(&bytes);
    let signed = Document::from_bytes(bytes).unwrap();
    assert!(signed.form_fields(1).unwrap()[0].checked);
    assert!(before as u64 > doc.source_len());
}

#[test]
fn a_reserved_field_receives_the_signature() {
    let field = "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Trabajador) /Rect [5 5 90 40] >>";
    let bytes = sign(&form("/SigFlags 1 /Fields [4 0 R]", &[field])).unwrap();
    let signed = Document::from_bytes(bytes).unwrap();
    let fields = signed.form_fields(1).unwrap();
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, "Trabajador");
    // El tipo se hereda y las apariciones sin nombre no son campos.
    let nested = form(
        "/Fields [5 0 R]",
        &[
            "<< /Type /Annot /Subtype /Widget /Parent 6 0 R /Rect [5 5 90 40] >>",
            "<< /FT /Sig /T (Partes) /Kids [6 0 R] >>",
            "<< /T (Empresa) /Parent 5 0 R /Kids [4 0 R] >>",
        ],
    );
    let bytes = sign(&nested).unwrap();
    let at = position(&bytes, b"\n6 0 obj\n<< /Kids");
    assert!(bytes[at..at + 120].windows(3).any(|w| w == b"/V "));
}

#[test]
fn ambiguous_or_restricted_documents_are_refused() {
    let widget = |extra: &str| {
        format!("<< /Type /Annot /Subtype /Widget /FT /Sig /T (a) /Rect [5 5 90 40] {extra} >>")
    };
    let two = form(
        "/Fields [4 0 R 5 0 R]",
        &[&widget(""), "<< /FT /Sig /T (b) >>"],
    );
    assert!(reason(&two).contains("varios campos de firma"));
    for extra in ["/SV << /Ff 1 >>", "/Ff 1"] {
        let doc = form("/Fields [4 0 R]", &[&widget(extra)]);
        assert!(reason(&doc).contains("condiciones"), "{extra}");
    }
    // Un bloqueo se acepta al firmar. El de otra firma se respeta.
    let lock = form(
        "/Fields [4 0 R]",
        &[&widget("/Lock << /Action /Include /Fields [(x)] >>")],
    );
    position(&sign(&lock).unwrap(), b"/TransformMethod /FieldMDP");
    let broken = form("/Fields [4 0 R]", &[&widget("/Lock << /Action /Otra >>")]);
    assert!(sign(&broken).is_err());
    let closed = "/V << /Type /Sig >> /Lock << /Action /All /P 1 >>";
    let closed = form("/Fields [4 0 R]", &[&widget(closed)]);
    assert!(reason(&closed).contains("documento cerrado"));
    let rights = [
        b"<< /Type /Catalog /Pages 2 0 R /Perms << /UR3 4 0 R >> >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R >>".to_vec(),
        b"<< /Type /Sig >>".to_vec(),
    ];
    let rights = Document::from_bytes(pdf(&rights)).unwrap();
    assert!(reason(&rights).contains("permisos"));
    let flags = form("/SigFlags 3 /Fields []", &["null"]);
    assert!(reason(&flags).contains("formulario firmado"));
    let xfa = form("/XFA (x) /Fields []", &["null"]);
    assert!(reason(&xfa).contains("XFA"));
    let cycle = form(
        "/Fields [4 0 R]",
        &["<< /T (a) /Kids [5 0 R] >>", "<< /T (b) /Kids [4 0 R] >>"],
    );
    assert!(sign(&cycle).is_err());
    #[cfg(feature = "passwords")]
    {
        let locked = include_bytes!("data/standard-r4.pdf").to_vec();
        let doc = Document::from_bytes(locked).unwrap();
        assert!(reason(&doc).contains("cifrado"));
    }
}
