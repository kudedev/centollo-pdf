#![cfg(feature = "verification")]
//! Verificación de firmas, sellos de tiempo y datos de validación, con una
//! autoridad creada en memoria. checks/validation.py lo contrasta además con
//! OpenSSL, Poppler y pyHanko.
#[path = "support/pki.rs"]
#[allow(dead_code)]
mod pki;
#[allow(dead_code)]
mod support;
use centollo_pdf::{
    Document, Error,
    write::{
        SignatureOptions,
        verify::{
            Changes, Kind, Level, Reason, Report, Request, RequestKind, Revocation, Trust, Verdict,
        },
    },
};
use pki::{Cert, DAY, Message, Ocsp, Profile};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use support::{pdf, stream};

// 23 de diciembre de 2026, 17:30:05 UTC.
const NOW: i64 = 1_798_047_005;
const YEAR: i64 = 365 * DAY;
const OCSP: &str = "http://ocsp.example/";
const CRL: &str = "http://crl.example/ca.crl";
const PARENT: &str = "http://ca.example/ca.cer";

fn at(seconds: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds as u64)
}

struct World {
    root: Cert,
    ca: Cert,
    signer: Cert,
    other: Cert,
    tsa: Cert,
}
fn authority() -> Profile<'static> {
    Profile {
        validity: [NOW - 5 * YEAR, NOW + 20 * YEAR],
        authority: true,
        usage: Some(0x06),
        ..Profile::default()
    }
}
fn person() -> Profile<'static> {
    Profile {
        validity: [NOW - YEAR, NOW + YEAR],
        usage: Some(0xc0),
        ocsp: Some(OCSP),
        crl: Some(CRL),
        parent: Some(PARENT),
        ..Profile::default()
    }
}
fn stamper() -> Profile<'static> {
    Profile {
        validity: [NOW - YEAR, NOW + 10 * YEAR],
        purposes: &[pki::STAMPING],
        ..person()
    }
}
fn world() -> World {
    let root = pki::issue("Raíz", 1, None, &authority());
    let ca = pki::issue("Emisor", 2, Some(&root), &authority());
    World {
        signer: pki::issue("Ana", 3, Some(&ca), &person()),
        other: pki::issue("Luis", 4, Some(&ca), &person()),
        tsa: pki::issue("Sellos", 5, Some(&ca), &stamper()),
        root,
        ca,
    }
}
impl World {
    fn chain(&self, signer: &Cert) -> Vec<Vec<u8>> {
        vec![signer.der.clone(), self.ca.der.clone()]
    }
    /// Confía en la raíz, con listas vigentes de los dos emisores.
    fn trust(&self, now: i64) -> Trust {
        let mut trust = self.bare(now);
        for issuer in [&self.root, &self.ca] {
            let list = pki::crl(issuer, now - DAY, now + 7 * DAY, &[]);
            trust.add_crl(&list).unwrap();
        }
        trust
    }
    fn bare(&self, now: i64) -> Trust {
        Trust::new(&[&self.root.der]).unwrap().at(at(now)).unwrap()
    }
    fn sign_with(&self, doc: &Document, signer: &Cert, options: &SignatureOptions) -> Vec<u8> {
        let pending = doc
            .prepare_signature_with(&self.chain(signer), at(NOW), options)
            .unwrap();
        let value = pki::value(signer, pending.to_sign());
        pending.finish(&value).unwrap()
    }
    fn sign(&self, doc: &Document) -> Vec<u8> {
        self.sign_with(doc, &self.signer, &SignatureOptions::default())
    }
    /// Firma con un sello de tiempo de `when`.
    fn stamped(&self, doc: &Document, when: i64) -> Vec<u8> {
        let options = SignatureOptions {
            timestamp: true,
            ..Default::default()
        };
        let pending = doc
            .prepare_signature_with(&self.chain(&self.signer), at(NOW), &options)
            .unwrap();
        let value = pki::value(&self.signer, pending.to_sign());
        let pending = pending.timestamp(&value).unwrap();
        let response = pki::stamp(&self.tsa, &[&self.tsa, &self.ca], pending.request(), when);
        pending.finish(&response).unwrap()
    }
    /// Sello de unos bytes, sin la respuesta que lo envuelve.
    fn token(&self, signed: &[u8]) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let digest = pki::octets(&Sha256::digest(signed));
        let imprint = pki::seq(&[&pki::seq(&[&pki::oid(pki::SHA256)]), &digest]);
        let query = pki::seq(&[&pki::tlv(2, &[&[1]]), &imprint, &pki::tlv(2, &[&[7]])]);
        let response = pki::stamp(&self.tsa, &[&self.tsa, &self.ca], &query, NOW);
        let (_, response, _) = pki::split(&response);
        pki::split(response).2.to_vec()
    }
    fn shield(&self, bytes: Vec<u8>, when: i64) -> Vec<u8> {
        let pending = open(bytes).prepare_timestamp().unwrap();
        let response = pki::stamp(&self.tsa, &[&self.tsa, &self.ca], pending.request(), when);
        pending.finish(&response).unwrap()
    }
}
fn open(bytes: Vec<u8>) -> Document {
    Document::from_bytes(bytes).unwrap()
}
fn blank() -> Document {
    Document::blank(200., 100.).unwrap()
}
fn check(bytes: Vec<u8>, trust: &Trust) -> Vec<Report> {
    open(bytes).verify_signatures(trust).unwrap()
}
fn one(bytes: Vec<u8>, trust: &Trust) -> Report {
    let mut reports = check(bytes, trust);
    assert_eq!(reports.len(), 1);
    reports.remove(0)
}
/// Añade una revisión con tabla propia que sustituye o crea objetos.
fn revise(mut bytes: Vec<u8>, objects: &[(u32, &str)]) -> Vec<u8> {
    let text = String::from_utf8_lossy(&bytes);
    let last = text.rfind("startxref").unwrap();
    let previous: usize = text[last + 9..]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut table = String::from("xref\n0 1\n0000000000 65535 f \n");
    let mut size = 200;
    for (id, body) in objects {
        table += &format!("{id} 1\n{:010} 00000 n \n", bytes.len());
        bytes.extend(format!("{id} 0 obj\n{body}\nendobj\n").bytes());
        size = size.max(id + 1);
    }
    let start = bytes.len();
    bytes.extend(
        format!(
            "{table}trailer\n<< /Size {size} /Root 1 0 R /Prev {previous} >>\nstartxref\n{start}\n%%EOF\n"
        )
        .bytes(),
    );
    bytes
}
fn find(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap()
}
/// Formulario con un campo de texto y los demás objetos que se indiquen.
fn form(fields: &str, catalog: &str, objects: &[&str]) -> Vec<u8> {
    let mut all = vec![
        format!(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R {fields}] >> {catalog} >>"
        )
        .into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R {fields}] >>")
            .into_bytes(),
        stream("", b"0 0 10 10 re f"),
        b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (importe) /V (10) /Rect [5 5 90 20] >>"
            .to_vec(),
    ];
    all.extend(objects.iter().map(|s| s.as_bytes().to_vec()));
    pdf(&all)
}
const VALUE: &str =
    "<< /Type /Annot /Subtype /Widget /FT /Tx /T (importe) /V (99) /Rect [5 5 90 20] >>";

#[test]
fn a_complete_chain_makes_a_valid_signature() {
    let w = world();
    let bytes = w.sign(&blank());
    let len = bytes.len();
    let report = one(bytes, &w.trust(NOW + 60));
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.level, Some(Level::Basic));
    assert_eq!(report.kind, Kind::Approval);
    assert_eq!(report.format, "ETSI.CAdES.detached");
    assert_eq!(report.field, "Firma1");
    assert_eq!(report.changes, Some(Changes::None));
    assert_eq!(report.covered, len);
    assert_eq!(report.declared, Some(NOW));
    assert_eq!((report.proven, report.timestamp), (None, None));
    assert!(report.revocation_checked);
    assert_eq!(report.signer.unwrap().holder(), "Ana");
    let chain: Vec<_> = report.chain.iter().map(|c| c.holder()).collect();
    assert_eq!(chain, ["Ana", "Emisor", "Raíz"]);
    assert!(
        check(
            blank().to_pdf_bytes(Default::default()).unwrap(),
            &w.trust(NOW)
        )
        .is_empty()
    );
}

#[test]
fn trust_and_revocation_are_never_assumed() {
    let w = world();
    let bytes = w.sign(&blank());
    let verdict = |trust: &Trust| one(bytes.clone(), trust).verdict;
    let nobody = Trust::default().at(at(NOW)).unwrap();
    assert_eq!(verdict(&nobody), Verdict::Unknown(Reason::Untrusted));
    let stranger = pki::issue("Raíz", 9, None, &authority());
    let trust = Trust::new(&[&stranger.der]).unwrap().at(at(NOW)).unwrap();
    assert_eq!(verdict(&trust), Verdict::Unknown(Reason::Untrusted));
    assert_eq!(verdict(&w.bare(NOW)), Verdict::Unknown(Reason::Revocation));
    let report = one(
        bytes.clone(),
        &w.bare(NOW).revocation(Revocation::IfAvailable),
    );
    assert_eq!(report.verdict, Verdict::Valid);
    assert!(!report.revocation_checked);
    // Una lista caducada, de otro emisor o futura no demuestra nada.
    for (issuer, issued, next) in [
        (&w.ca, NOW - 9 * DAY, NOW - DAY),
        (&w.ca, NOW + DAY, NOW + 9 * DAY),
        (&w.signer, NOW - DAY, NOW + DAY),
    ] {
        let mut trust = w.bare(NOW);
        let list = pki::crl(&w.root, NOW - DAY, NOW + DAY, &[]);
        trust.add_crl(&list).unwrap();
        trust.add_crl(&pki::crl(issuer, issued, next, &[])).unwrap();
        assert_eq!(verdict(&trust), Verdict::Unknown(Reason::Revocation));
    }
}

#[test]
fn any_change_in_the_signed_bytes_is_detected() {
    let w = world();
    let bytes = w.sign(&blank());
    let trust = w.trust(NOW);
    let gap = find(&bytes, b"/Contents <") + 10;
    let end = gap + bytes[gap..].iter().position(|&b| b == b'>').unwrap();
    let range = find(&bytes, b"/ByteRange");
    let signed = |i: usize| i < gap || i > end;
    for i in (0..bytes.len())
        .filter(|&i| signed(i))
        .step_by(7)
        .chain(range..range + 40)
    {
        let mut copy = bytes.clone();
        copy[i] ^= 1;
        // Algunos cambios impiden abrir el documento o encontrar la firma.
        let Ok(doc) = Document::from_bytes(copy) else {
            continue;
        };
        for report in doc.verify_signatures(&trust).unwrap_or_default() {
            assert_ne!(report.verdict, Verdict::Valid, "byte {i}");
        }
    }
    let mut copy = bytes.clone();
    let id = find(&copy, b"/MediaBox [") + 11;
    copy[id] = b'1';
    assert_eq!(one(copy, &trust).verdict, Verdict::Invalid(Reason::Altered));
}

#[test]
fn a_damaged_message_never_panics_or_passes_as_another_signer() {
    let w = world();
    let bytes = w.sign(&blank());
    let trust = w.trust(NOW);
    let gap = find(&bytes, b"/Contents <") + 11;
    let end = gap + bytes[gap..].iter().position(|&b| b == b'>').unwrap();
    let mut wrong = 0;
    for i in gap..end {
        let mut copy = bytes.clone();
        copy[i] = if copy[i] == b'0' { b'3' } else { b'0' };
        let report = one(copy, &trust);
        // Las versiones y la lista de resúmenes del mensaje no se firman.
        if report.verdict == Verdict::Valid {
            assert_eq!(report.signer.unwrap().as_der(), w.signer.der);
        } else {
            wrong += 1;
        }
    }
    assert!(wrong * 100 > (end - gap) * 95, "{wrong} de {}", end - gap);
    // El relleno solo puede tener ceros.
    let mut copy = bytes.clone();
    copy[end - 1] = b'1';
    assert_eq!(one(copy, &trust).verdict, Verdict::Invalid(Reason::Format));
    // Un valor de otra persona no sirve aunque esté bien formado.
    let pending = blank()
        .prepare_signature(&w.chain(&w.signer), at(NOW))
        .unwrap();
    let value = pki::value(&w.other, pending.to_sign());
    let report = one(pending.finish(&value).unwrap(), &trust);
    assert_eq!(report.verdict, Verdict::Invalid(Reason::Signature));
}

/// PDF con una firma hecha a mano. `range` puede declarar otro ByteRange.
fn crafted(
    reference: &str,
    catalog: &str,
    format: &str,
    make: &dyn Fn(&[u8]) -> Vec<u8>,
    range: &dyn Fn([usize; 4]) -> [usize; 4],
) -> Vec<u8> {
    let bytes = form("6 0 R", catalog, &[AUTHOR, &unsigned(format, reference)]);
    seal(bytes, make, range)
}
const BLANK: &str = "[0000000000 0000000000 0000000000 0000000000]";
const AUTHOR: &str =
    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (autor) /V 7 0 R /Rect [0 0 0 0] >>";
/// Diccionario de firma con el hueco sin rellenar.
fn unsigned(format: &str, extra: &str) -> String {
    format!(
        "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /{format} /M (D:20261223183005+01'00') \
         {extra} /ByteRange {BLANK} /Contents <{}> >>",
        "0".repeat(8000)
    )
}
/// Firma el hueco pendiente del documento.
fn seal(
    mut bytes: Vec<u8>,
    make: &dyn Fn(&[u8]) -> Vec<u8>,
    range: &dyn Fn([usize; 4]) -> [usize; 4],
) -> Vec<u8> {
    let slot = "0".repeat(8000);
    let start = find(&bytes, slot.as_bytes()) - 1;
    let end = start + slot.len() + 2;
    let numbers = range([0, start, end, bytes.len() - end]);
    let text = numbers.map(|n| format!("{n:010}")).join(" ");
    let place = find(&bytes, BLANK.as_bytes()) + 1;
    bytes[place..place + text.len()].copy_from_slice(text.as_bytes());
    let signed = [&bytes[..start], &bytes[end..]].concat();
    let hex: String = make(&signed).iter().map(|b| format!("{b:02x}")).collect();
    bytes[start + 1..start + 1 + hex.len()].copy_from_slice(hex.as_bytes());
    bytes
}
fn same(range: [usize; 4]) -> [usize; 4] {
    range
}
fn detached(w: &World) -> impl Fn(&[u8]) -> Vec<u8> + '_ {
    use sha2::{Digest, Sha256};
    |signed| {
        pki::message(&Message {
            signer: &w.signer,
            certificates: &[&w.signer, &w.ca],
            kind: pki::data(),
            content: None,
            digest: Sha256::digest(signed).to_vec(),
            hash: pki::SHA256,
            named: Some(&w.signer),
        })
    }
}
fn permission(level: &str) -> String {
    format!(
        "/Reference [<< /Type /SigRef /TransformMethod /DocMDP \
         /TransformParams << /Type /TransformParams {level} /V /1.2 >> >>]"
    )
}
fn certified(w: &World, level: &str) -> Vec<u8> {
    let reference = permission(level);
    let catalog = "/Perms << /DocMDP 7 0 R >>";
    crafted(
        &reference,
        catalog,
        "adbe.pkcs7.detached",
        &detached(w),
        &same,
    )
}

#[test]
fn byte_ranges_must_leave_out_only_the_value() {
    let w = world();
    let trust = w.trust(NOW);
    let verdict = |range: &dyn Fn([usize; 4]) -> [usize; 4]| {
        let bytes = crafted("", "", "adbe.pkcs7.detached", &detached(&w), range);
        one(bytes, &trust).verdict
    };
    assert_eq!(verdict(&same), Verdict::Valid);
    for change in [
        |[_, a, b, c]: [usize; 4]| [1, a, b, c],
        |[z, a, b, c]: [usize; 4]| [z, a - 8, b, c],
        |[z, a, b, c]: [usize; 4]| [z, a, b + 8, c - 8],
        |[z, a, b, c]: [usize; 4]| [z, a + 1, b - 1, c],
        |[z, a, b, _]: [usize; 4]| [z, a, b, 9_999_999],
        |[z, a, _, c]: [usize; 4]| [z, a, a, c],
        |[z, _, _, _]: [usize; 4]| [z, 0, 0, 0],
    ] {
        assert_eq!(verdict(&change), Verdict::Invalid(Reason::Format));
    }
    // Dejar sin firmar el final del archivo es una revisión posterior.
    let bytes = crafted("", "", "adbe.pkcs7.detached", &detached(&w), &|[
        z,
        a,
        b,
        c,
    ]| {
        [z, a, b, c - 7]
    });
    assert_ne!(one(bytes, &trust).verdict, Verdict::Valid);
}

#[test]
fn legacy_and_unknown_formats() {
    use sha1::{Digest, Sha1};
    let w = world();
    let trust = w.trust(NOW);
    let digest = |bytes: &[u8]| Sha1::digest(bytes).to_vec();
    // El resumen SHA-1 viaja dentro del mensaje.
    let inside = |signed: &[u8]| {
        let content = digest(signed);
        pki::message(&Message {
            signer: &w.signer,
            certificates: &[&w.signer, &w.ca],
            kind: pki::data(),
            content: Some(&content),
            digest: sha2::Sha256::digest(&content).to_vec(),
            hash: pki::SHA256,
            named: None,
        })
    };
    let bytes = crafted("", "", "adbe.pkcs7.sha1", &inside, &same);
    assert_eq!(
        one(bytes.clone(), &trust).verdict,
        Verdict::Unknown(Reason::Weak)
    );
    let mut copy = bytes;
    let at = find(&copy, b"0 0 10 10 re") + 4;
    copy[at] = b'9';
    assert_eq!(one(copy, &trust).verdict, Verdict::Invalid(Reason::Altered));
    let weak = |signed: &[u8]| {
        pki::message(&Message {
            signer: &w.signer,
            certificates: &[&w.signer, &w.ca],
            kind: pki::data(),
            content: None,
            digest: digest(signed),
            hash: pki::SHA1,
            named: None,
        })
    };
    let bytes = crafted("", "", "adbe.pkcs7.detached", &weak, &same);
    assert_eq!(one(bytes, &trust).verdict, Verdict::Unknown(Reason::Weak));
    // PAdES exige que la firma nombre su certificado, y que sea el correcto.
    for named in [None, Some(&w.other)] {
        let message = |signed: &[u8]| {
            pki::message(&Message {
                signer: &w.signer,
                certificates: &[&w.signer, &w.ca],
                kind: pki::data(),
                content: None,
                digest: sha2::Sha256::digest(signed).to_vec(),
                hash: pki::SHA256,
                named,
            })
        };
        let bytes = crafted("", "", "ETSI.CAdES.detached", &message, &same);
        assert_eq!(one(bytes, &trust).verdict, Verdict::Invalid(Reason::Format));
    }
    let bytes = crafted("", "", "otro.formato", &detached(&w), &same);
    assert_eq!(
        one(bytes, &trust).verdict,
        Verdict::Unknown(Reason::Unsupported)
    );
}

#[test]
fn indefinite_lengths_are_read_as_ber() {
    let w = world();
    let message = |signed: &[u8]| {
        let whole = detached(&w)(signed);
        // Abre los tres niveles exteriores con longitud indefinida.
        let (_, body, _) = pki::split(&whole);
        let (_, kind, rest) = pki::split(body);
        let (_, inner, _) = pki::split(rest);
        let (_, data, _) = pki::split(inner);
        let end = [0; 6];
        [
            &[0x30, 0x80][..],
            &pki::oid(kind),
            &[0xa0, 0x80, 0x30, 0x80],
            data,
            &end,
        ]
        .concat()
    };
    let bytes = crafted("", "", "adbe.pkcs7.detached", &message, &same);
    let report = one(bytes, &w.trust(NOW));
    assert_eq!(report.verdict, Verdict::Valid);
    // Lleva la zona horaria de España.
    assert_eq!(report.declared, Some(NOW));
}

#[test]
fn later_changes_are_classified() {
    let w = world();
    let trust = w.trust(NOW);
    let source = w.sign(&open(form("", "", &[])));
    let result = |objects: &[(u32, &str)]| {
        let report = one(revise(source.clone(), objects), &trust);
        (report.verdict, report.changes)
    };
    let valid = |changes| (Verdict::Valid, Some(changes));
    let modified = (Verdict::Unknown(Reason::Modified), Some(Changes::Other));
    // Un objeto que nadie usa, otro repetido y un campo rellenado.
    assert_eq!(result(&[(90, "(nada)")]), valid(Changes::None));
    assert_eq!(result(&[(5, VALUE)]), valid(Changes::Forms));
    let same = VALUE.replace("99", "10");
    assert_eq!(result(&[(5, &same)]), valid(Changes::None));
    let moved = VALUE.replace("[5 5 90 20]", "[5 5 90 30]");
    assert_eq!(result(&[(5, &moved)]), modified);
    assert_eq!(result(&[(5, "null")]), modified);
    // El contenido, los recursos y el árbol de páginas.
    let content = "<< /Length 4 >>\nstream\n0 g \nendstream";
    assert_eq!(result(&[(4, content)]), modified);
    let pages = "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 99] >>";
    assert_eq!(result(&[(2, pages)]), modified);
    let text = String::from_utf8_lossy(&source).into_owned();
    let page = |annotations: &str, extra: &str| {
        let at = text.rfind("\n3 0 obj\n").unwrap() + 9;
        let old = &text[at..at + text[at..].find("\nendobj").unwrap()];
        let list = old.find("[5 0 R").unwrap() + 6;
        format!(
            "{}{annotations}{}{extra} >>",
            &old[..list],
            &old[list..old.len() - 3]
        )
    };
    let note = "<< /Type /Annot /Subtype /Text /Rect [1 1 9 9] /Contents (nota) >>";
    let added = page(" 90 0 R", "");
    assert_eq!(
        result(&[(3, &added), (90, note)]),
        valid(Changes::Annotations)
    );
    let turned = page("", "/Rotate 90");
    assert_eq!(result(&[(3, &turned)]), modified);
    let widget = note.replace("/Text", "/Widget");
    assert_eq!(result(&[(3, &added), (90, &widget)]), modified);
}

#[test]
fn hidden_replacements_are_not_overlooked() {
    let w = world();
    let trust = w.trust(NOW);
    // La página firmada apunta a un objeto que todavía no existe.
    let mut source = form("", "", &[]);
    let at = find(&source, b"/Contents 4 0 R");
    source[at..at + 15].copy_from_slice(b"/Contents 9 0 R");
    let source = w.sign(&open(source));
    assert_eq!(one(source.clone(), &trust).verdict, Verdict::Valid);
    let content = "<< /Length 4 >>\nstream\n0 g \nendstream";
    let report = one(revise(source, &[(9, content)]), &trust);
    assert_eq!(report.verdict, Verdict::Unknown(Reason::Modified));
    let plain = w.sign(&open(form("", "", &[])));
    // Datos añadidos sin tabla: otro lector podría reconstruir el archivo.
    let mut bytes = plain.clone();
    bytes.extend(b"4 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n");
    let report = one(bytes, &trust);
    assert_ne!(report.verdict, Verdict::Valid);
    let mut bytes = plain.clone();
    bytes.extend(b"\r\n");
    assert_eq!(one(bytes, &trust).verdict, Verdict::Valid);
    // Cambiar la firma por otra que ya estaba en el archivo.
    let text = String::from_utf8_lossy(&plain).into_owned();
    let field = text.find("/T (Firma1)").unwrap();
    let start = text[..field].rfind(" 0 obj").unwrap();
    let id: u32 = text[..start].rsplit('\n').next().unwrap().parse().unwrap();
    let body = &text[start + 7..start + text[start..].find("\nendobj").unwrap()];
    let renamed = body.replace("(Firma1)", "(Otra)");
    let report = one(revise(plain.clone(), &[(id, &renamed)]), &trust);
    assert_eq!(report.verdict, Verdict::Invalid(Reason::Format));
    let bigger = body.replace("[0 0 0 0 ]", "[0 0 90 90 ]");
    assert_ne!(body, bigger);
    let report = one(revise(plain, &[(id, &bigger)]), &trust);
    assert_eq!(report.verdict, Verdict::Unknown(Reason::Modified));
}

#[test]
fn certification_limits_later_changes() {
    let w = world();
    let trust = w.trust(NOW);
    let note = "<< /Type /Annot /Subtype /Text /Rect [1 1 9 9] /Contents (nota) >>";
    let page = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R 6 0 R 90 0 R] >>";
    let changes: [&[(u32, &str)]; 3] = [&[], &[(5, VALUE)], &[(3, page), (90, note)]];
    let bad = Verdict::Invalid(Reason::Forbidden);
    for (level, expected) in [
        ("/P 1", [Verdict::Valid, bad, bad]),
        ("/P 2", [Verdict::Valid, Verdict::Valid, bad]),
        ("", [Verdict::Valid, Verdict::Valid, bad]),
        ("/P 3", [Verdict::Valid; 3]),
    ] {
        let source = certified(&w, level);
        for (objects, expected) in changes.into_iter().zip(expected) {
            let report = one(revise(source.clone(), objects), &trust);
            assert_eq!(report.kind, Kind::Certification);
            assert_eq!(report.verdict, expected, "{level} {objects:?}");
        }
    }
    // El motor tampoco añade lo que la certificación prohíbe.
    let closed = open(certified(&w, "/P 1"));
    let error = closed.check_signable().unwrap_err().to_string();
    assert!(error.contains("cerrado"), "{error}");
    let visible = SignatureOptions {
        position: Some((1, [10., 10., 80., 30.])),
        ..Default::default()
    };
    let shared = open(certified(&w, "/P 2"));
    let error = shared
        .check_signable_with(&visible)
        .unwrap_err()
        .to_string();
    assert!(error.contains("certificado"), "{error}");
    let both = w.sign_with(&shared, &w.other, &SignatureOptions::default());
    let reports = check(both, &trust);
    assert_eq!(reports[0].verdict, Verdict::Valid);
    assert_eq!(reports[0].changes, Some(Changes::Forms));
    assert_eq!(reports[1].verdict, Verdict::Valid);
    // Un sello del documento cabe incluso si no admite cambios.
    let sealed = check(w.shield(certified(&w, "/P 1"), NOW + 5), &trust);
    assert_eq!(sealed[0].verdict, Verdict::Valid);
    assert_eq!(sealed[0].changes, Some(Changes::Validation));
    assert_eq!(sealed[0].proven, Some(NOW + 5));
}

#[test]
fn field_locks_are_written_and_enforced() {
    let w = world();
    let trust = w.trust(NOW);
    let field = |lock: &str| {
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Sig /T (jefe) /Rect [0 0 0 0] /Lock {lock} >>"
        )
    };
    let bad = Verdict::Invalid(Reason::Forbidden);
    for (lock, expected) in [
        ("<< /Type /SigFieldLock /Action /All >>", bad),
        ("<< /Action /Include /Fields [(importe)] >>", bad),
        ("<< /Action /Include /Fields [(otro)] >>", Verdict::Valid),
        ("<< /Action /Exclude /Fields [(importe)] >>", Verdict::Valid),
        ("<< /Action /Exclude /Fields [(otro)] >>", bad),
        ("<< /Action /Include /Fields [] /P 1 >>", bad),
    ] {
        let source = w.sign(&open(form("6 0 R", "", &[&field(lock)])));
        find(&source, b"/TransformMethod /FieldMDP");
        assert_eq!(one(source.clone(), &trust).verdict, Verdict::Valid);
        let report = one(revise(source.clone(), &[(5, VALUE)]), &trust);
        assert_eq!(report.verdict, expected, "{lock}");
        assert_eq!(report.changes, Some(Changes::Forms));
        // Rellenar y firmar respeta el mismo bloqueo.
        #[cfg(feature = "fonts")]
        {
            let filled = open(source).with_text_field(1, 0, "99").unwrap();
            assert_eq!(filled.check_signable().is_ok(), expected == Verdict::Valid);
        }
    }
}

#[test]
fn several_people_sign_in_turn() {
    let w = world();
    let trust = w.trust(NOW);
    let slot = |title: &str| {
        format!("<< /Type /Annot /Subtype /Widget /FT /Sig /T ({title}) /Rect [0 0 0 0] >>")
    };
    let doc = open(form("6 0 R 7 0 R", "", &[&slot("Ana"), &slot("Luis")]));
    assert_eq!(doc.empty_signature_fields().unwrap(), ["Ana", "Luis"]);
    let error = doc.check_signable().unwrap_err().to_string();
    assert!(error.contains("varios campos"), "{error}");
    let choose = |name: &str| SignatureOptions {
        field: Some(name.into()),
        ..Default::default()
    };
    let first = open(w.sign_with(&doc, &w.other, &choose("Luis")));
    assert_eq!(first.empty_signature_fields().unwrap(), ["Ana"]);
    let error = first.check_signable_with(&choose("Luis")).unwrap_err();
    assert!(error.to_string().contains("ya firmado"));
    let error = first.check_signable_with(&choose("importe")).unwrap_err();
    assert!(error.to_string().contains("otro tipo"));
    let second = open(w.sign(&first));
    let third = w.sign_with(&second, &w.other, &choose("Testigo"));
    let reports = check(third, &trust);
    let summary: Vec<_> = reports
        .iter()
        .map(|r| (r.field.as_str(), r.verdict, r.changes.unwrap()))
        .collect();
    assert_eq!(
        summary,
        [
            ("Ana", Verdict::Valid, Changes::Forms),
            ("Luis", Verdict::Valid, Changes::Forms),
            ("Testigo", Verdict::Valid, Changes::None),
        ]
    );
    assert!(reports[1].covered < reports[0].covered);
}

#[test]
fn revocation_depends_on_the_proven_time() {
    let w = world();
    let plain = w.sign(&blank());
    let stamped = w.stamped(&blank(), NOW + 10);
    let listed = |date: i64, serial: u8, reason: Option<u8>| {
        let now = NOW + 30 * DAY;
        let mut trust = w.bare(now);
        let root = pki::crl(&w.root, now - DAY, now + DAY, &[]);
        trust.add_crl(&root).unwrap();
        let list = pki::crl(&w.ca, now - DAY, now + DAY, &[(serial, date, reason)]);
        trust.add_crl(&list).unwrap();
        trust
    };
    let revoked = Verdict::Unknown(Reason::Revoked);
    // Revocado después de firmar: solo un sello demuestra que ya existía.
    let later = listed(NOW + DAY, 3, Some(1));
    assert_eq!(one(plain.clone(), &later).verdict, revoked);
    let report = one(stamped.clone(), &later);
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.proven, Some(NOW + 10));
    assert_eq!(report.level, Some(Level::Timestamped));
    // Revocado antes de la hora que declara el propio firmante.
    let before = listed(NOW - DAY, 3, None);
    let invalid = Verdict::Invalid(Reason::Revoked);
    assert_eq!(one(plain, &before).verdict, invalid);
    assert_eq!(one(stamped.clone(), &before).verdict, invalid);
    // Una clave de sellado comprometida invalida sus sellos. Un cese no.
    for (reason, expected) in [
        (Some(1), revoked),
        (None, revoked),
        (Some(5), Verdict::Valid),
    ] {
        let report = one(stamped.clone(), &listed(NOW + DAY, 5, reason));
        assert_eq!(report.timestamp, Some(expected), "{reason:?}");
    }
    // Una revocación de la autoridad intermedia alcanza a todos.
    let mut trust = w.trust(NOW + 60);
    let list = pki::crl(&w.root, NOW, NOW + DAY, &[(2, NOW - 9 * DAY, None)]);
    trust.add_crl(&list).unwrap();
    assert_eq!(one(stamped, &trust).verdict, invalid);
}

#[test]
fn expired_certificates_need_a_timestamp() {
    let w = world();
    let now = NOW + 2 * YEAR;
    // Las listas de entonces siguen en el documento.
    let old = w.trust(NOW + 60);
    let bytes = |source: Vec<u8>| open(source).add_validation(&old).unwrap().unwrap();
    let plain = bytes(w.sign(&blank()));
    let stamped = bytes(w.stamped(&blank(), NOW + 10));
    let trust = w.trust(now);
    let report = one(plain, &trust);
    assert_eq!(report.verdict, Verdict::Unknown(Reason::Expired));
    let report = one(stamped, &trust);
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.changes, Some(Changes::Validation));
}

#[test]
fn stored_evidence_reaches_the_long_term_levels() {
    let w = world();
    let trust = w.trust(NOW + 60);
    let source = w.stamped(&blank(), NOW + 10);
    let report = one(source.clone(), &trust);
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.timestamp, Some(Verdict::Valid));
    assert_eq!(report.level, Some(Level::Timestamped));
    // Sin red ni listas externas: solo la raíz y lo que guarda el PDF.
    let alone = |now| w.bare(now);
    let stored = open(source.clone())
        .add_validation(&trust)
        .unwrap()
        .unwrap();
    assert!(stored.starts_with(&source));
    let report = one(stored.clone(), &alone(NOW + 60));
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.level, Some(Level::LongTerm));
    assert!(
        open(stored.clone())
            .validation_requests(&alone(NOW + 60))
            .unwrap()
            .is_empty()
    );
    assert!(
        open(stored.clone())
            .add_validation(&trust)
            .unwrap()
            .is_none()
    );
    let sealed = w.shield(stored, NOW + 120);
    let reports = check(sealed.clone(), &alone(NOW + 180));
    assert_eq!(reports[0].level, Some(Level::Archived));
    assert_eq!(reports[1].kind, Kind::Timestamp);
    assert_eq!(reports[1].verdict, Verdict::Valid);
    assert_eq!(reports[1].proven, Some(NOW + 120));
    // Tres años después, el firmante ha caducado y las listas también. Basta
    // con el estado actual de la autoridad de sellado.
    let reports = check(sealed.clone(), &w.trust(NOW + 3 * YEAR));
    assert_eq!(reports[0].verdict, Verdict::Valid);
    assert_eq!(reports[0].level, Some(Level::Archived));
    // Se renueva la protección antes de que caduque el sello.
    let renewed = NOW + 3 * YEAR;
    let more = open(sealed)
        .add_validation(&w.trust(renewed))
        .unwrap()
        .unwrap();
    let again = check(w.shield(more, renewed + 60), &alone(renewed + 120));
    assert!(
        again.iter().all(|r| r.verdict == Verdict::Valid),
        "{again:?}"
    );
    assert_eq!(again[0].level, Some(Level::Archived));
    // Un sello del documento también sirve como única prueba de la hora.
    let single = open(w.sign(&blank()))
        .add_validation(&trust)
        .unwrap()
        .unwrap();
    let reports = check(w.shield(single, NOW + 50), &trust);
    assert_eq!(reports[0].proven, Some(NOW + 50));
    assert_eq!(reports[0].level, Some(Level::Archived));
}

#[test]
fn incomplete_evidence_is_not_stored() {
    let w = world();
    let doc = open(w.sign(&blank()));
    for trust in [w.bare(NOW), w.bare(NOW).revocation(Revocation::Ignored)] {
        let error = doc.add_validation(&trust).unwrap_err().to_string();
        assert!(error.contains("incompletos"), "{error}");
    }
    let filled = open(form("", "", &[]));
    #[cfg(feature = "fonts")]
    {
        let filled = filled.with_text_field(1, 0, "7").unwrap();
        assert!(filled.prepare_timestamp().is_err());
    }
    assert!(filled.prepare_timestamp().is_ok());
}

#[test]
fn requests_complete_chains_and_revocation() {
    let w = world();
    // La firma solo lleva el certificado de la persona.
    let pending = blank()
        .prepare_signature(std::slice::from_ref(&w.signer.der), at(NOW))
        .unwrap();
    let value = pki::value(&w.signer, pending.to_sign());
    let doc = open(pending.finish(&value).unwrap());
    let mut trust = w.bare(NOW + 60);
    let ask = |trust: &Trust| doc.validation_requests(trust).unwrap();
    let [issuer] = &ask(&trust)[..] else { panic!() };
    assert_eq!(
        (issuer.kind, issuer.url.as_str()),
        (RequestKind::Issuer, PARENT)
    );
    assert!(issuer.body.is_empty() && issuer.content_type().is_none());
    trust.answer(issuer, &w.ca.der).unwrap();
    let requests = ask(&trust);
    let [ocsp] = &requests[..] else {
        panic!("{requests:?}")
    };
    assert_eq!((ocsp.kind, ocsp.url.as_str()), (RequestKind::Ocsp, OCSP));
    assert_eq!(ocsp.content_type(), Some("application/ocsp-request"));
    // El servicio no responde: queda la lista completa.
    let mut other = trust.clone();
    other.skip(ocsp);
    let requests = ask(&other);
    let crl: Vec<_> = requests.iter().map(|r| (r.kind, r.url.as_str())).collect();
    assert_eq!(crl, [(RequestKind::Crl, CRL)]);
    assert!(other.answer(&requests[0], b"<html>").is_err());
    assert!(ask(&other).is_empty());
    let answer = pki::ocsp(&Ocsp {
        issuer: &w.ca,
        responder: &w.ca,
        cert: &w.signer,
        revoked: None,
        issued: NOW + 30,
        next: Some(NOW + DAY),
    });
    trust.answer(ocsp, &answer).unwrap();
    trust
        .add_crl(&pki::crl(&w.root, NOW, NOW + DAY, &[]))
        .unwrap();
    assert!(ask(&trust).is_empty());
    let report = doc.verify_signatures(&trust).unwrap().remove(0);
    assert_eq!(report.verdict, Verdict::Valid);
    let copy: Vec<Request> = requests.clone();
    assert_eq!(copy, requests);
}

#[test]
fn ocsp_answers_need_an_authorized_responder() {
    let w = world();
    let bytes = w.sign(&blank());
    let responder = |serial: u8, purposes: &'static [&'static [u8]], checked: bool| {
        let unchecked: &[(&[u8], bool, &[u8])] =
            &[(&[0x2b, 6, 1, 5, 5, 7, 0x30, 1, 5], false, &[5, 0])];
        let profile = Profile {
            purposes,
            extra: if checked { &[] } else { unchecked },
            ..person()
        };
        pki::issue("Consultas", serial, Some(&w.ca), &profile)
    };
    let verdict = |responder: &Cert, revoked, issued, next| {
        let mut trust = w.bare(NOW);
        trust
            .add_crl(&pki::crl(&w.root, NOW, NOW + DAY, &[]))
            .unwrap();
        let answer = pki::ocsp(&Ocsp {
            issuer: &w.ca,
            responder,
            cert: &w.signer,
            revoked,
            issued,
            next,
        });
        trust.add_ocsp(&answer).unwrap();
        one(bytes.clone(), &trust).verdict
    };
    let missing = Verdict::Unknown(Reason::Revocation);
    let good = responder(20, &[pki::OCSP_SIGNING], false);
    assert_eq!(verdict(&good, None, NOW, Some(NOW + DAY)), Verdict::Valid);
    assert_eq!(verdict(&good, None, NOW - 60, None), Verdict::Valid);
    assert_eq!(
        verdict(&good, None, NOW - 9 * DAY, Some(NOW - DAY)),
        missing
    );
    assert_eq!(verdict(&good, None, NOW + DAY, None), missing);
    let revoked = Verdict::Invalid(Reason::Revoked);
    assert_eq!(verdict(&good, Some((NOW - 5, 1)), NOW, None), revoked);
    // Sin el uso declarado, sin poder comprobarlo o de otra autoridad.
    let server = responder(21, &[pki::SERVER], false);
    assert_eq!(verdict(&server, None, NOW, None), missing);
    let unknown = responder(22, &[pki::OCSP_SIGNING], true);
    assert_eq!(verdict(&unknown, None, NOW, None), missing);
    let stranger = pki::issue("Emisor", 23, None, &authority());
    assert_eq!(verdict(&stranger, None, NOW, None), missing);
}

#[test]
fn partial_lists_only_count_for_their_scope() {
    let w = world();
    let bytes = w.sign(&blank());
    let verdict = |scope: &[u8]| {
        let mut trust = w.bare(NOW);
        trust
            .add_crl(&pki::crl(&w.root, NOW, NOW + DAY, &[]))
            .unwrap();
        let kind: &[u8] = &[0x55, 0x1d, 28];
        let list = pki::crl_with(&w.ca, NOW, NOW + DAY, &[], &[(kind, true, scope)]);
        trust.add_crl(&list).unwrap();
        one(bytes.clone(), &trust).verdict
    };
    let point = |url: &str| {
        let name = pki::tlv(0x86, &[url.as_bytes()]);
        pki::seq(&[&pki::tlv(0xa0, &[&pki::tlv(0xa0, &[&name])])])
    };
    let missing = Verdict::Unknown(Reason::Revocation);
    assert_eq!(verdict(&point(CRL)), Verdict::Valid);
    assert_eq!(verdict(&point("http://crl.example/otra.crl")), missing);
    let only = |tag: u8| pki::seq(&[&pki::tlv(tag, &[&[0xff]])]);
    assert_eq!(verdict(&only(0x81)), Verdict::Valid);
    // Solo de autoridades, indirecta o de atributos.
    for tag in [0x82, 0x84, 0x85] {
        assert_eq!(verdict(&only(tag)), missing);
    }
}

#[test]
fn chains_respect_every_constraint() {
    let w = world();
    let verdict = |ca: &Profile, leaf: &Profile| {
        let ca = pki::issue("Emisor", 12, Some(&w.root), ca);
        let leaf = pki::issue("Eva", 13, Some(&ca), leaf);
        let pending = blank()
            .prepare_signature(&[leaf.der.clone(), ca.der.clone()], at(NOW))
            .unwrap();
        let value = pki::value(&leaf, pending.to_sign());
        let trust = w.bare(NOW).revocation(Revocation::Ignored);
        one(pending.finish(&value).unwrap(), &trust).verdict
    };
    let ok = authority();
    assert_eq!(verdict(&ok, &person()), Verdict::Valid);
    let unknown = |reason| Verdict::Unknown(reason);
    let not_authority = Profile {
        authority: false,
        ..ok.clone()
    };
    assert_eq!(
        verdict(&not_authority, &person()),
        unknown(Reason::Constraint)
    );
    let no_issue = Profile {
        usage: Some(0x80),
        ..ok.clone()
    };
    assert_eq!(verdict(&no_issue, &person()), unknown(Reason::Constraint));
    let expired = Profile {
        validity: [NOW - YEAR, NOW - 1],
        ..ok.clone()
    };
    assert_eq!(verdict(&expired, &person()), unknown(Reason::Expired));
    // Restricciones de nombres y extensiones críticas desconocidas.
    let names: &[(&[u8], bool, &[u8])] = &[(&[0x55, 0x1d, 30], true, &[0x30, 0])];
    let names = Profile {
        extra: names,
        ..ok.clone()
    };
    assert_eq!(verdict(&names, &person()), unknown(Reason::Constraint));
    let critical: &[(&[u8], bool, &[u8])] = &[(&[0x2a, 3, 4, 5], true, &[5, 0])];
    let strange = Profile {
        extra: critical,
        ..person()
    };
    assert_eq!(verdict(&ok, &strange), unknown(Reason::Constraint));
    let server = Profile {
        purposes: &[pki::SERVER],
        ..person()
    };
    assert_eq!(verdict(&ok, &server), unknown(Reason::Purpose));
    // Una autoridad con límite cero no puede tener otra debajo.
    let last = Profile {
        limit: Some(0),
        ..ok.clone()
    };
    assert_eq!(verdict(&last, &person()), Verdict::Valid);
    let top = pki::issue("Tope", 14, Some(&w.root), &last);
    let below = pki::issue("Debajo", 15, Some(&top), &ok);
    let leaf = pki::issue("Eva", 16, Some(&below), &person());
    let chain = [leaf.der.clone(), below.der, top.der];
    let pending = blank().prepare_signature(&chain, at(NOW)).unwrap();
    let value = pki::value(&leaf, pending.to_sign());
    let trust = w.bare(NOW).revocation(Revocation::Ignored);
    let report = one(pending.finish(&value).unwrap(), &trust);
    assert_eq!(report.verdict, unknown(Reason::Constraint));
}

#[test]
fn crossed_authorities_do_not_loop() {
    let w = world();
    let a = Cert {
        key: 31,
        ..pki::issue("A", 31, None, &authority())
    };
    let b = Cert {
        key: 32,
        ..pki::issue("B", 32, None, &authority())
    };
    let crossed = [
        pki::issue("A", 31, Some(&b), &authority()),
        pki::issue("B", 32, Some(&a), &authority()),
    ];
    let leaf = pki::issue("Eva", 33, Some(&a), &person());
    let mut chain = vec![leaf.der.clone(), a.der, b.der];
    chain.extend(crossed.map(|c| c.der));
    let pending = blank().prepare_signature(&chain, at(NOW)).unwrap();
    let value = pki::value(&leaf, pending.to_sign());
    let report = one(pending.finish(&value).unwrap(), &w.trust(NOW));
    assert_eq!(report.verdict, Verdict::Unknown(Reason::Untrusted));
}

#[test]
fn timestamps_must_answer_the_request() {
    let w = world();
    let doc = blank();
    let options = SignatureOptions {
        timestamp: true,
        ..Default::default()
    };
    let prepare = || {
        let pending = doc
            .prepare_signature_with(&w.chain(&w.signer), at(NOW), &options)
            .unwrap();
        let value = pki::value(&w.signer, pending.to_sign());
        (pending, value)
    };
    // El valor se comprueba antes de pedir el sello.
    let (pending, mut value) = prepare();
    *value.last_mut().unwrap() ^= 1;
    assert!(matches!(pending.timestamp(&value), Err(Error::Pdf(_))));
    let attempt = |change: &dyn Fn(&[u8]) -> Vec<u8>| {
        let (pending, value) = prepare();
        let pending = pending.timestamp(&value).unwrap();
        let response = change(pending.request());
        pending.finish(&response)
    };
    let stamp = |cert: &Cert, query: &[u8]| pki::stamp(cert, &[cert, &w.ca], query, NOW + 5);
    assert!(attempt(&|q| stamp(&w.tsa, q)).is_ok());
    // Otro número, otro resumen, un certificado sin el uso y un rechazo.
    let flip = |q: &[u8], from_end: usize| {
        let mut q = q.to_vec();
        let at = q.len() - from_end;
        q[at] ^= 1;
        q
    };
    assert!(attempt(&|q| stamp(&w.tsa, &flip(q, 5))).is_err());
    assert!(attempt(&|q| stamp(&w.tsa, &flip(q, 30))).is_err());
    assert!(attempt(&|q| stamp(&w.other, q)).is_err());
    assert!(attempt(&|_| vec![0x30, 5, 0x30, 3, 2, 1, 2]).is_err());
    assert!(attempt(&|_| b"<html>".to_vec()).is_err());
    let good = |q: &[u8]| stamp(&w.tsa, q);
    for len in [0, 1, 40, 200] {
        assert!(attempt(&|q| good(q)[..len].to_vec()).is_err());
    }
    // Sin red queda una firma básica.
    let (pending, value) = prepare();
    let bytes = pending.timestamp(&value).unwrap().without().unwrap();
    let report = one(bytes, &w.trust(NOW));
    assert_eq!(
        (report.verdict, report.level),
        (Verdict::Valid, Some(Level::Basic))
    );
    // Un sello de una autoridad ajena no demuestra la hora.
    let foreign = pki::issue(
        "Ajena",
        40,
        None,
        &Profile {
            usage: Some(0xc0),
            ..stamper()
        },
    );
    let bytes = attempt(&|q| pki::stamp(&foreign, &[&foreign], q, NOW + 5)).unwrap();
    let report = one(bytes, &w.trust(NOW));
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.timestamp, Some(Verdict::Unknown(Reason::Untrusted)));
    assert_eq!((report.proven, report.level), (None, Some(Level::Basic)));
    // Sin reserva no hay sitio para el sello.
    let pending = doc.prepare_signature(&w.chain(&w.signer), at(NOW)).unwrap();
    let value = pki::value(&w.signer, pending.to_sign());
    let pending = pending.timestamp(&value).unwrap();
    let response = stamp(&w.tsa, pending.request());
    assert!(matches!(pending.finish(&response), Err(Error::Limit(_))));
}

#[test]
fn damaged_validation_data_is_ignored() {
    let w = world();
    let trust = w.trust(NOW + 60);
    let stored = open(w.stamped(&blank(), NOW + 10));
    let stored = stored.add_validation(&trust).unwrap().unwrap();
    let start = find(&stored, b"/Type /DSS");
    for i in (0..stored.len()).step_by(11) {
        let mut copy = stored.clone();
        copy[i] = copy[i].wrapping_add(85);
        if let Ok(doc) = Document::from_bytes(copy) {
            let _ = doc.verify_signatures(&w.bare(NOW + 60));
            let _ = doc.validation_requests(&w.bare(NOW + 60));
        }
    }
    let mut copy = stored.clone();
    copy[start + 8] = b'X';
    assert_eq!(one(copy, &trust).verdict, Verdict::Valid);
    for list in [
        pki::crl(&w.ca, NOW, NOW + DAY, &[(3, NOW, Some(1))]),
        w.signer.der.clone(),
    ] {
        for i in 0..list.len() {
            for bit in [1, 0x80, 0xff] {
                let mut copy = list.clone();
                copy[i] ^= bit;
                let mut trust = w.bare(NOW);
                let _ = trust.add_crl(&copy);
                let _ = trust.add_ocsp(&copy);
                let _ = trust.add_certificate(&copy);
            }
        }
    }
}

#[cfg(feature = "fonts")]
#[test]
fn visible_signatures_show_their_text() {
    use centollo_pdf::write::Image;
    let w = world();
    let trust = w.trust(NOW);
    for turn in [0, 90, 180, 270] {
        let mut source = form("", "", &[]);
        let page = find(&source, b"/Parent 2 0 R /Contents");
        // La tabla sigue siendo válida porque la página es lo último que se lee.
        let turned = format!(
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R] /Rotate {turn} >>"
        );
        assert!(page > 0);
        source = revise(source, &[(3, &turned)]);
        let doc = open(source);
        let options = SignatureOptions {
            position: Some((1, [20., 30., 70., 40.])),
            text: Some("Conforme: Ñandú €\nsegunda línea bastante larga".into()),
            image: Some(Image::rgb(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap()),
            reason: Some("Aprobación".into()),
            location: Some("Madrid".into()),
            ..Default::default()
        };
        let signed = open(w.sign_with(&doc, &w.signer, &options));
        let report = signed.verify_signatures(&trust).unwrap().remove(0);
        assert_eq!(report.verdict, Verdict::Valid);
        let info = signed.signature_info().unwrap();
        assert_eq!(info[0].reason.as_deref(), Some("Aprobación"));
        // Se dibuja en su caja y en ningún otro lugar.
        let [a, b] = [&doc, &signed].map(|d| d.renderer().render(1, 200).unwrap());
        let mut inside = 0;
        for ((x, y, one), (.., two)) in a.enumerate_pixels().zip(b.enumerate_pixels()) {
            if one != two {
                let (x, y) = (f64::from(x), f64::from(y));
                assert!(
                    (19. ..91.).contains(&x) && (29. ..71.).contains(&y),
                    "{turn}: {x} {y}"
                );
                inside += 1;
            }
        }
        assert!(inside > 300, "{turn}: {inside}");
        // Quien firma después no invalida la anterior.
        let both = w.sign_with(&signed, &w.other, &SignatureOptions::default());
        assert!(
            check(both, &trust)
                .iter()
                .all(|r| r.verdict == Verdict::Valid)
        );
    }
}

#[cfg(feature = "fonts")]
#[test]
fn reserved_boxes_and_wrong_options() {
    let w = world();
    let slot = "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Ana) /Rect [100 10 190 50] >>";
    let doc = open(form("6 0 R", "", &[slot]));
    let signed = open(w.sign(&doc));
    let [a, b] = [&doc, &signed].map(|d| d.renderer().render(1, 200).unwrap());
    assert!(a != b, "la caja reservada muestra titular y fecha");
    let refuse = |options: SignatureOptions| {
        let result = doc.prepare_signature_with(&w.chain(&w.signer), at(NOW), &options);
        result.err().unwrap().to_string()
    };
    let position = Some((1, [10., 10., 50., 20.]));
    let field = Some("Ana".to_owned());
    let both = SignatureOptions {
        field,
        position,
        ..Default::default()
    };
    assert!(refuse(both).contains("posición"));
    let outside = SignatureOptions {
        position: Some((1, [180., 10., 50., 20.])),
        ..Default::default()
    };
    assert!(refuse(outside).contains("región"));
    let page = SignatureOptions {
        position: Some((2, [1., 1., 5., 5.])),
        ..Default::default()
    };
    assert!(refuse(page).contains("Página"));
    let text = SignatureOptions {
        position,
        text: Some("漢字".into()),
        ..Default::default()
    };
    assert!(refuse(text).contains("texto de la firma"));
    for name in ["", "a.b", "a\nb"] {
        let named = SignatureOptions {
            field: Some(name.into()),
            ..Default::default()
        };
        assert!(refuse(named).contains("nombre del campo"), "{name:?}");
    }
}

/// Documento cerrado (P 1) con el texto en el objeto 4. `page` y `catalog`
/// completan esos diccionarios y `extra` empieza en el objeto 8.
fn closed(w: &World, catalog: &str, page: &str, fields: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    closed_with(w, catalog, page, fields, stream("", b"(100) Tj"), extra)
}
fn closed_with(
    w: &World,
    catalog: &str,
    page: &str,
    fields: &str,
    content: Vec<u8>,
    extra: &[Vec<u8>],
) -> Vec<u8> {
    let mut all = vec![
        format!(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R {fields}] >> \
             /Perms << /DocMDP 7 0 R >> {catalog} >>"
        )
        .into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R {page} >>").into_bytes(),
        content,
        b"(libre)".to_vec(),
        AUTHOR.as_bytes().to_vec(),
        unsigned("adbe.pkcs7.detached", &permission("/P 1")).into_bytes(),
    ];
    all.extend(extra.iter().cloned());
    let bytes = seal(pdf(&all), &detached(w), &same);
    assert_eq!(one(bytes.clone(), &w.trust(NOW)).verdict, Verdict::Valid);
    bytes
}
const PAGE: &str = "/Contents 4 0 R /Annots [6 0 R]";
fn replaced() -> String {
    String::from_utf8(stream("", b"(999) Tj")).unwrap()
}
#[track_caller]
fn forbidden(w: &World, bytes: Vec<u8>) {
    let report = check(bytes, &w.trust(NOW)).remove(0);
    assert_eq!(report.verdict, Verdict::Invalid(Reason::Forbidden));
}

#[test]
fn tables_with_two_readings_are_rejected() {
    let w = world();
    let source = closed(&w, "", PAGE, "", &[]);
    let original = find(&source, b"\n4 0 obj\n") + 1;
    let previous = find(&source, b"\nxref\n") + 1;
    // La tabla muestra el contenido nuevo y su suplemento, el firmado.
    let mut bytes = source.clone();
    let evil = bytes.len();
    bytes.extend(format!("4 0 obj\n{}\nendobj\n", replaced()).bytes());
    let supplement = bytes.len();
    let mut row = vec![1];
    row.extend((original as u32).to_be_bytes());
    row.extend([0, 0]);
    let dict = "/Type /XRef /Size 21 /W [1 4 2] /Index [4 1] /Root 1 0 R";
    bytes.extend(b"20 0 obj\n");
    bytes.extend(stream(dict, &row));
    bytes.extend(b"\nendobj\n");
    let start = bytes.len();
    bytes.extend(
        format!(
            "xref\n4 1\n{evil:010} 00000 n \ntrailer\n<< /Size 21 /Root 1 0 R /Prev {previous} \
             /XRefStm {supplement} >>\nstartxref\n{start}\n%%EOF\n"
        )
        .bytes(),
    );
    forbidden(&w, bytes);
    // El mismo objeto dos veces en una tabla.
    let mut bytes = source;
    let evil = bytes.len();
    bytes.extend(format!("4 0 obj\n{}\nendobj\n", replaced()).bytes());
    let start = bytes.len();
    bytes.extend(
        format!(
            "xref\n4 1\n{original:010} 00000 n \n4 1\n{evil:010} 00000 n \ntrailer\n\
             << /Size 21 /Root 1 0 R /Prev {previous} >>\nstartxref\n{start}\n%%EOF\n"
        )
        .bytes(),
    );
    forbidden(&w, bytes);
}

#[test]
fn shared_objects_are_judged_by_every_use() {
    let w = world();
    let text = replaced();
    // El almacén de validación cita la página, o su lista de contenidos.
    for (catalog, page, extra) in [
        ("/DSS << /Certs [3 0 R] >>", PAGE, vec![]),
        ("/DSS << /Certs [4 0 R] >>", PAGE, vec![]),
        ("/DSS << /VRI 3 0 R >>", PAGE, vec![]),
        (
            "/DSS << /Certs 8 0 R >>",
            "/Contents 8 0 R /Annots [6 0 R]",
            vec![b"[4 0 R]".to_vec()],
        ),
    ] {
        let source = closed(&w, catalog, page, "", &extra);
        forbidden(&w, revise(source, &[(4, &text)]));
    }
    // Lo que solo usa el almacén se puede renovar.
    let store = [
        b"<< /Certs 9 0 R >>".to_vec(),
        b"[10 0 R]".to_vec(),
        stream("", b"uno"),
    ];
    let source = closed(&w, "/DSS 8 0 R", PAGE, "", &store);
    let other = String::from_utf8(stream("", b"dos")).unwrap();
    let report = one(
        revise(
            source,
            &[(9, "[10 0 R 11 0 R]"), (10, &other), (11, &other)],
        ),
        &w.trust(NOW),
    );
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.changes, Some(Changes::Validation));
    // El contenido de la página figura también como campo de texto.
    let field = |text: &[u8]| stream("/FT /Tx /T (x)", text);
    let source = closed_with(&w, "", PAGE, "4 0 R", field(b"(100) Tj"), &[]);
    let text = String::from_utf8(field(b"(999) Tj")).unwrap();
    forbidden(&w, revise(source, &[(4, &text)]));
    // Una acción al abrir figura como campo y cambia su archivo.
    let trust = w.trust(NOW);
    let action = "<< /FT /Tx /T (x) /S /Launch /F (a) >>";
    let mut all = vec![AUTHOR.to_owned(), unsigned("adbe.pkcs7.detached", "")];
    all.push(action.into());
    let all: Vec<_> = all.iter().map(String::as_str).collect();
    let source = form("6 0 R 8 0 R", "/OpenAction 8 0 R", &all);
    let source = seal(source, &detached(&w), &same);
    assert_eq!(one(source.clone(), &trust).verdict, Verdict::Valid);
    let bytes = revise(source, &[(8, &action.replace("(a)", "(b)"))]);
    let modified = Verdict::Unknown(Reason::Modified);
    assert_eq!(one(bytes, &trust).verdict, modified);
}

#[test]
fn generations_and_order_count_as_changes() {
    let w = world();
    // La página apunta a 8 1, que no existe. Solo está 8 0.
    let page = "/Contents 8 1 R /Annots [6 0 R]";
    let source = closed(&w, "", page, "", &[b"(nada)".to_vec()]);
    let bytes = revise(source, &[(8, &replaced())]);
    let at = bytes.len() - 200 + find(&bytes[bytes.len() - 200..], b" 00000 n");
    let mut bytes = bytes;
    bytes[at..at + 6].copy_from_slice(b" 00001");
    let at = String::from_utf8_lossy(&bytes).rfind("8 0 obj").unwrap();
    bytes[at + 2] = b'1';
    forbidden(&w, bytes);
    // Dos anotaciones superpuestas intercambian su orden.
    let note = b"<< /Type /Annot /Subtype /FreeText /Rect [0 0 99 99] /DA () >>".to_vec();
    let page = "/Contents 4 0 R /Annots [6 0 R 8 0 R 9 0 R]";
    let source = closed(&w, "", page, "", &[note.clone(), note]);
    let turned = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [6 0 R 9 0 R 8 0 R] >>";
    forbidden(&w, revise(source, &[(3, turned)]));
}

#[test]
fn only_real_timestamps_fit_in_a_closed_document() {
    let w = world();
    let catalog = "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R 20 0 R] >> \
                   /Perms << /DocMDP 7 0 R >> >>";
    let page = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [6 0 R 20 0 R] >>";
    let empty = "<< /Type /DocTimeStamp >>";
    let named = "<< /Type /DocTimeStamp /SubFilter /ETSI.RFC3161 >>";
    let field = "<< /Type /Annot /Subtype /Widget /FT /Sig /T (x) /V 21 0 R /Rect [0 0 0 0] >>";
    let source = closed(&w, "", PAGE, "", &[]);
    for (field, value) in [
        (field.to_owned(), empty),
        // Dice ser un sello, pero no contiene ninguno.
        (field.to_owned(), named),
        // NoView oculta en pantalla y Print lo muestra en papel.
        (field.replace("[0 0 0 0]", "[0 0 99 99] /F 36"), named),
        (field.replace("/T", "/AA << /O 5 0 R >> /T"), named),
    ] {
        let objects = [(1, catalog), (3, page), (20, &*field), (21, value)];
        forbidden(&w, revise(source.clone(), &objects));
    }
    // Una firma de aprobación con el tipo de un sello.
    let value = unsigned("adbe.pkcs7.detached", "").replace("/Type /Sig", "/Type /DocTimeStamp");
    let bytes = revise(source, &[(1, catalog), (20, field), (21, &value)]);
    forbidden(&w, seal(bytes, &detached(&w), &same));
    // Un campo reservado y visible tampoco puede cambiar de aspecto.
    let reserved = field
        .replace(" /V 21 0 R", "")
        .replace("[0 0 0 0]", "[0 0 99 99]");
    let source = closed(&w, "", PAGE, "8 0 R", &[reserved.clone().into_bytes()]);
    let filled = reserved.replace("/T (x)", "/T (x) /V 21 0 R /AP << /N 22 0 R >>");
    let drawn = replaced();
    // Sí puede guardar un sello auténtico que no dibuje nada.
    let plain = reserved.replace("/T (x)", "/T (x) /V 21 0 R");
    let value = unsigned("ETSI.RFC3161", "").replace("/Type /Sig", "/Type /DocTimeStamp");
    let bytes = revise(source.clone(), &[(8, &plain), (21, &value)]);
    let bytes = seal(bytes, &|signed| w.token(signed), &same);
    let reports = check(bytes, &w.trust(NOW));
    assert_eq!(reports[0].changes, Some(Changes::Validation));
    assert!(reports.iter().all(|r| r.verdict == Verdict::Valid));
    forbidden(
        &w,
        revise(source, &[(8, &filled), (21, named), (22, &drawn)]),
    );
}

#[test]
fn locks_reach_whatever_changes_a_field() {
    let w = world();
    let trust = w.trust(NOW);
    let bad = Verdict::Invalid(Reason::Forbidden);
    let lock = "/Lock << /Type /SigFieldLock /Action /Include /Fields [(grupo.importe)] >>";
    let author = AUTHOR.replace("/T (autor)", &format!("/T (autor) {lock}"));
    let parent = "<< /FT /Tx /T (grupo) /V (100) /Kids [9 0 R 10 0 R] >>";
    let kid = "<< /Type /Annot /Subtype /Widget /T (importe) /Parent 8 0 R /F 2 /Rect [0 0 9 9] >>";
    let free = kid.replace("importe", "nota");
    let signature = unsigned("adbe.pkcs7.detached", "");
    let source = form(
        "6 0 R 8 0 R",
        "",
        &[&author, &signature, parent, kid, &free],
    );
    let source = seal(source, &detached(&w), &same);
    let shown = kid.replace("/F 2", "/F 4");
    let inherited = parent.replace("(100)", "(999)");
    let root = |extra: &str| {
        format!(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << {extra} /Fields [5 0 R 6 0 R 8 0 R] >> >>"
        )
    };
    let fields = "5 0 R 6 0 R 8 0 R";
    find(&source, format!("/Fields [{fields}]").as_bytes());
    for (objects, expected) in [
        (vec![(9, shown.clone())], bad),
        (vec![(8, inherited)], bad),
        (vec![(1, root("/NeedAppearances true"))], bad),
        (vec![(1, root("/DA (/F1 0 Tf)"))], bad),
        // Los demás campos siguen libres, y añadir recursos no cambia ninguno.
        (vec![(10, free.replace("/F 2", "/F 4"))], Verdict::Valid),
        (vec![(1, root("/DR << /Font << >> >>"))], Verdict::Valid),
        (vec![(9, kid.replace("/F 2", "/F 2 /Ff 1"))], Verdict::Valid),
    ] {
        let list: Vec<_> = objects.iter().map(|(n, s)| (*n, s.as_str())).collect();
        let report = one(revise(source.clone(), &list), &trust);
        assert_eq!(report.verdict, expected, "{objects:?}");
        assert_eq!(report.changes, Some(Changes::Forms));
    }
}

#[test]
fn a_known_revocation_never_expires() {
    let w = world();
    let source = w.sign(&blank());
    let revoked = |reason| [(3, NOW - 30 * DAY, Some(reason))];
    // La única lista está anticuada, pero ya lo daba por revocado.
    let stale = |reason, revocation| {
        let mut trust = w.bare(NOW).revocation(revocation);
        for (issuer, list) in [(&w.root, &[][..]), (&w.ca, &revoked(reason)[..])] {
            let crl = pki::crl(issuer, NOW - 9 * DAY, NOW - DAY, list);
            trust.add_crl(&crl).unwrap();
        }
        one(source.clone(), &trust)
    };
    for policy in [Revocation::Required, Revocation::IfAvailable] {
        let report = stale(1, policy);
        assert!(!matches!(report.verdict, Verdict::Valid), "{report:?}");
    }
    assert_eq!(
        stale(1, Revocation::IfAvailable).verdict,
        Verdict::Invalid(Reason::Revoked)
    );
    // Una suspensión temporal sí puede haber terminado.
    let report = stale(6, Revocation::IfAvailable);
    assert_eq!(report.verdict, Verdict::Valid);
    assert!(!report.revocation_checked);
    // Quien pide ignorarla recibe el resultado sin comprobar.
    let mut trust = w.trust(NOW).revocation(Revocation::Ignored);
    let crl = pki::crl(&w.ca, NOW - DAY, NOW + DAY, &revoked(1));
    trust.add_crl(&crl).unwrap();
    let report = one(source, &trust);
    assert_eq!(report.verdict, Verdict::Valid);
    assert!(!report.revocation_checked);
    // Una lista posterior a la caducidad que aún conserva la revocación.
    let source = w.stamped(&blank(), NOW);
    let later = NOW + 2 * YEAR;
    let judged = |list: &[_]| {
        let mut trust = w.bare(later);
        for (issuer, when, list) in [
            (&w.root, NOW, &[][..]),
            (&w.ca, NOW, &[]),
            (&w.root, later, &[]),
            (&w.ca, later, list),
        ] {
            let crl = pki::crl(issuer, when - 2 * DAY, when + 7 * DAY, list);
            trust.add_crl(&crl).unwrap();
        }
        one(source.clone(), &trust).verdict
    };
    assert_eq!(judged(&[]), Verdict::Valid);
    assert_ne!(judged(&[(3, NOW - DAY, Some(1))]), Verdict::Valid);
}

#[test]
fn hostile_files_stay_cheap() {
    let w = world();
    let trust = w.trust(NOW);
    // Una zona horaria que no es ASCII.
    let signature = unsigned("adbe.pkcs7.detached", "");
    let mut bytes = form("6 0 R", "", &[AUTHOR, &signature]);
    let at = find(&bytes, b"+01'00'");
    bytes[at] = 0xe9;
    let report = one(seal(bytes, &detached(&w), &same), &trust);
    assert_eq!((report.verdict, report.declared), (Verdict::Valid, None));
    // Una sola firma en muchos campos.
    let fields: String = (8..100).map(|n| format!("{n} 0 R ")).collect();
    let mut all = vec![AUTHOR.to_owned(), signature];
    all.extend((8..100).map(|n| format!("<< /FT /Sig /T (s{n}) /V 7 0 R >>")));
    let all: Vec<_> = all.iter().map(String::as_str).collect();
    let bytes = form(&format!("6 0 R {fields}"), "", &all);
    let reports = check(seal(bytes, &detached(&w), &same), &trust);
    assert_eq!(reports[0].verdict, Verdict::Valid);
    let wrong = Verdict::Invalid(Reason::Format);
    assert!(reports[1..].iter().all(|r| r.verdict == wrong));
    // Un título nuevo en la información del documento.
    let bytes = revise(w.sign(&blank()), &[(90, "<< /Title (Otro) >>")]);
    let text = String::from_utf8(bytes[bytes.len() - 120..].to_vec()).unwrap();
    let text = text.replace("/Root 1 0 R", "/Info 90 0 R /Root 1 0 R");
    let bytes = [&bytes[..bytes.len() - 120], text.as_bytes()].concat();
    assert_eq!(one(bytes, &trust).changes, Some(Changes::Validation));
}

#[track_caller]
fn changes(bytes: Vec<u8>, trust: &Trust) -> Option<Changes> {
    check(bytes, trust).remove(0).changes
}

/// Añade un objeto que nadie usa y altera el texto de su tabla y su cierre.
fn altered(source: &[u8], edit: impl Fn(String) -> String) -> Vec<u8> {
    let bytes = revise(source.to_vec(), &[(90, "(nada)")]);
    let at = source.len() + find(&bytes[source.len()..], b"\nxref\n") + 1;
    let tail = String::from_utf8(bytes[at..].to_vec()).unwrap();
    [&bytes[..at], edit(tail).as_bytes()].concat()
}

#[test]
fn additions_need_a_single_reading() {
    let w = world();
    let trust = w.trust(NOW);
    let source = closed(&w, "", PAGE, "", &[]);
    let previous = find(&source, b"\nxref\n") + 1;
    let same = one(altered(&source, |t| t), &trust);
    assert_eq!(same.verdict, Verdict::Valid);
    assert_eq!(same.changes, Some(Changes::None));
    // Un comentario normal, como el que escriben algunos programas.
    let noted = |t: String| t.replace("startxref", "%Programa 1.0\nstartxref");
    assert_eq!(one(altered(&source, noted), &trust).verdict, Verdict::Valid);
    // Daños que este motor tolera y otros reparan leyendo todo el archivo.
    for (old, new) in [
        ("%%EOF\n", "%%EOF\n".to_owned() + &" ".repeat(2000)),
        ("%%EOF\n", "%%EOF\nbasura\n".to_owned()),
        // Con esto hay programas que muestran la revisión anterior.
        ("%%EOF\n", " %%EOF\n".to_owned()),
        ("%%EOF\n", "%%EOF \n".to_owned()),
        ("%%EOF\n", "%%EOF\n%\n".to_owned()),
        ("\n%%EOF", " %%EOF".to_owned()),
        ("%%EOF\n", String::new()),
        ("startxref", "%4 0 obj\nstartxref".to_owned()),
        (" 00000 n ", " 0 n".to_owned()),
        ("/Size 200", String::new()),
        ("/Size 200", "/Size 200.5".to_owned()),
        ("/Size 200", "/Size 3".to_owned()),
        (
            "/Root 1 0 R",
            "/Root 90 0 R /Root 1 0 R /Size 200".to_owned(),
        ),
        (&format!("/Prev {previous}"), format!("/Prev {previous}.0")),
    ] {
        let bytes = altered(&source, |t| {
            assert!(t.contains(old), "{old}");
            t.replace(old, &new)
        });
        let report = one(bytes, &trust);
        let bad = Verdict::Invalid(Reason::Forbidden);
        assert_eq!(report.verdict, bad, "{old:?} {new:.30?}");
    }
    // Objetos que ninguna tabla cita, sueltos o dentro de una cadena.
    let evil = format!("\n4 0 obj\n{}\nendobj\n", replaced());
    let loose = [source.as_slice(), evil.as_bytes()].concat();
    forbidden(&w, revise(loose, &[(90, "(nada)")]));
    let inside = format!("({evil})");
    forbidden(&w, revise(source.clone(), &[(90, &inside)]));
    // La última clave es la firmada, pero otros leen la primera.
    let page = format!("<< /Contents 90 0 R /Type /Page /Parent 2 0 R {PAGE} >>");
    forbidden(&w, revise(source.clone(), &[(3, &page), (90, &replaced())]));
    // Lo mismo con un objeto repetido dentro de un flujo.
    let good = format!("<< /Type /Page /Parent 2 0 R {PAGE} >>");
    let packed = |numbers: [u32; 2], second: &str| {
        let mut bytes = source.clone();
        let head = format!("{} 0 {} {} ", numbers[0], numbers[1], good.len() + 1);
        let dict = format!("/Type /ObjStm /N 2 /First {}", head.len());
        let block = bytes.len();
        bytes.extend(b"94 0 obj\n");
        bytes.extend(stream(&dict, format!("{head}{good} {second}").as_bytes()));
        bytes.extend(b"\nendobj\n");
        let start = bytes.len();
        let mut rows = vec![2, 0, 0, 0, 94, 0];
        for place in [block, start] {
            rows.push(1);
            rows.extend((place as u32).to_be_bytes());
            rows.push(0);
        }
        let dict = format!(
            "/Type /XRef /Size 96 /W [1 4 1] /Index [3 1 94 2] /Root 1 0 R /Prev {previous}"
        );
        bytes.extend(b"95 0 obj\n");
        bytes.extend(stream(&dict, &rows));
        bytes.extend(format!("\nendobj\nstartxref\n{start}\n%%EOF\n").bytes());
        bytes
    };
    assert_eq!(changes(packed([3, 90], "1"), &trust), Some(Changes::None));
    forbidden(&w, packed([3, 3], "1"));
    forbidden(&w, packed([3, 90], "<< /A 1 /A 2 >>"));
}

#[test]
fn doubtful_signed_revisions_are_not_compared() {
    let w = world();
    let trust = w.trust(NOW);
    let extra = [b"[4 0 R 9 0 R] x".to_vec(), stream("", b"(100) Tj")];
    let damaged = "/Contents 8 0 R /Annots [6 0 R]";
    let twice = "/Contents 9 0 R /Contents 4 0 R /Annots [6 0 R]";
    for page in [damaged, twice] {
        let bytes = revise(closed(&w, "", page, "", &extra), &[(9, &replaced())]);
        let report = one(bytes, &trust);
        assert_eq!(report.verdict, Verdict::Unknown(Reason::Modified), "{page}");
        assert_eq!(report.changes, None);
    }
    // Un objeto dañado que nadie usa no estorba.
    let bytes = closed(&w, "", PAGE, "", &extra[..1]);
    let report = one(revise(bytes, &[(90, "(nada)")]), &trust);
    assert_eq!(report.verdict, Verdict::Valid);
    // Size no puede empezar a mostrar un objeto ya firmado.
    let signature = unsigned("adbe.pkcs7.detached", "");
    let bytes = form("6 0 R", "", &[AUTHOR, &signature, "(oculto)"]);
    let bytes = String::from_utf8(bytes).unwrap();
    let bytes = bytes.replace("/Size 9", "/Size 8").into_bytes();
    let bytes = seal(bytes, &detached(&w), &same);
    let level = changes(revise(bytes, &[(90, "(nada)")]), &trust);
    assert_eq!(level, Some(Changes::Other));
}

#[test]
fn a_field_or_a_note_may_be_something_else() {
    let w = world();
    let trust = w.trust(NOW);
    let resources = |r: &str| format!("{PAGE} /Resources << {r} >>");
    // El campo es también el diccionario XObject de la página, que dibuja /V.
    let field = b"<< /FT /Tx /T (x) /V 9 0 R >>".to_vec();
    let extra = [field, stream("", b"(100) Tj")];
    let page = resources("/XObject 8 0 R");
    let bytes = closed(&w, "", &page, "8 0 R", &extra);
    forbidden(&w, revise(bytes, &[(9, &replaced())]));
    // El diccionario de fuentes parece una nota y la fuente, su emergente.
    let font = "<< /Subtype /Type1 /BaseFont /Helvetica >>";
    let extra = [
        b"<< /Subtype /Text /Parent 9 0 R >>".to_vec(),
        font.as_bytes().to_vec(),
    ];
    let bytes = closed(&w, "", &resources("/Font 8 0 R"), "", &extra);
    let level = changes(revise(bytes, &[(9, &font.replace("Helv", "X"))]), &trust);
    assert_eq!(level, Some(Changes::Other));
    // Una nota auténtica con su ventana.
    let note = "<< /Type /Annot /Subtype /Text /Rect [1 1 9 9] /Popup 9 0 R >>";
    let popup = "<< /Type /Annot /Subtype /Popup /Rect [1 1 9 9] /Parent 8 0 R >>";
    let extra = [note, popup].map(|v| v.as_bytes().to_vec());
    let page = "/Contents 4 0 R /Annots [6 0 R 8 0 R 9 0 R]";
    let bytes = closed(&w, "", page, "", &extra);
    let (note, popup) = (note.replace("1 1", "2 2"), popup.replace("1 1", "2 2"));
    let level = changes(revise(bytes, &[(8, &note), (9, &popup)]), &trust);
    assert_eq!(level, Some(Changes::Annotations));
}

#[test]
fn ordinary_forms_can_still_be_filled() {
    let w = world();
    let trust = w.trust(NOW);
    let field = "<< /Subtype /Widget /FT /Tx /T (x) /V (10) /AP 9 0 R /Rect [5 5 90 20] >>";
    let look = b"<< /N 10 0 R >>".to_vec();
    let page = "/Contents 4 0 R /Annots [6 0 R 8 0 R]";
    // La apariencia se reescribe en su sitio y otro botón oculta el campo.
    for action in ["/Hide /T 8 0 R", "/JavaScript /JS (x) /Next << /T 8 0 R >>"] {
        let extra = [
            field.as_bytes().to_vec(),
            look.clone(),
            stream("", b"(10) Tj"),
            format!("<< /S {action} >>").into_bytes(),
            b"<< /FT /Btn /T (b) /A 11 0 R >>".to_vec(),
        ];
        let bytes = closed(&w, "", page, "8 0 R 12 0 R", &extra);
        let filled = field.replace("(10)", "(99)");
        let level = changes(revise(bytes, &[(8, &filled), (10, &replaced())]), &trust);
        assert_eq!(level, Some(Changes::Forms), "{action}");
    }
    // Un campo bloqueado que nombra una fuente todavía sin definir.
    let catalog = |fonts: &str| {
        format!(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R 8 0 R] \
             /NeedAppearances true /DR << /Font << {fonts} >> >> >> >>"
        )
    };
    let lock = "/Lock << /Type /SigFieldLock /Action /All >> /Rect";
    let objects = [
        catalog(""),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /Annots [6 0 R 8 0 R] >>".to_owned(),
        "null".to_owned(),
        "null".to_owned(),
        AUTHOR.replace("/Rect", lock),
        unsigned("adbe.pkcs7.detached", ""),
        "<< /Subtype /Widget /FT /Tx /T (x) /V (1) /DA (/F9 12 Tf) /Rect [5 5 90 20] >>".to_owned(),
    ];
    let bytes = pdf(&objects.map(String::into_bytes));
    let bytes = seal(bytes, &detached(&w), &same);
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>";
    for (name, verdict) in [
        ("/F9 90 0 R", Verdict::Invalid(Reason::Forbidden)),
        ("/F8 90 0 R", Verdict::Valid),
    ] {
        let objects = [(1, catalog(name)), (90, font.to_owned())];
        let objects = objects.each_ref().map(|(n, body)| (*n, body.as_str()));
        let report = one(revise(bytes.clone(), &objects), &trust);
        assert_eq!(report.verdict, verdict, "{name}");
        assert_eq!(report.changes, Some(Changes::Forms));
    }
}

#[test]
fn metadata_may_hang_from_a_reference_stream() {
    let w = world();
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut rows = vec![0; 6];
    let place = |rows: &mut Vec<u8>, at: usize| {
        rows.push(1);
        rows.extend((at as u32).to_be_bytes());
        rows.push(0);
    };
    for (i, body) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>",
        "<< /Type /Page /Parent 2 0 R >>",
        "<< /Title (Uno) >>",
    ]
    .iter()
    .enumerate()
    {
        place(&mut rows, bytes.len());
        bytes.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
    }
    let start = bytes.len();
    place(&mut rows, start);
    let dict = "/Type /XRef /Size 6 /W [1 4 1] /Root 1 0 R /Info 4 0 R";
    bytes.extend(b"5 0 obj\n");
    bytes.extend(stream(dict, &rows));
    bytes.extend(format!("\nendobj\nstartxref\n{start}\n%%EOF\n").bytes());
    let signed = w.sign(&open(bytes));
    let report = one(revise(signed, &[(4, "<< /Title (Dos) >>")]), &w.trust(NOW));
    assert_eq!(report.verdict, Verdict::Valid);
    assert_eq!(report.changes, Some(Changes::Validation));
}
