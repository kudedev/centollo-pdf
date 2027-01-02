//! Lo que la apertura anota del historial de revisiones para escribir otra,
//! y el cifrado que declaran sus tráileres (ISO 32000-2, 7.5.5, 7.5.6 y
//! 7.5.8). Lee el índice directamente: es quien lo anota.
use centollo_syntax::{Dict, Index, Result};
use std::io::Write;

fn decode(_: &Dict, bytes: &[u8], _: usize) -> Result<Vec<u8>> {
    Ok(bytes.into())
}
fn strict(data: &[u8]) -> Index {
    Index::open(data, decode, 64).unwrap()
}
fn viewed(data: &[u8]) -> Index {
    let table = |d: &Dict, s: &[u8], limit: usize, _: usize| decode(d, s, limit);
    Index::open_for_rendering(data, decode, 64, table, &|_, _, _, _| false, "").unwrap()
}

/// Un documento que se escribe revisión a revisión, de la más antigua a la
/// última. Su catálogo es el objeto 1.
struct Draft {
    data: Vec<u8>,
    root: usize,
    prev: Option<usize>,
}
impl Draft {
    fn new() -> Self {
        let mut data = b"%PDF-1.7\n".to_vec();
        let root = data.len();
        writeln!(data, "1 0 obj\n<< /Type /Catalog >>\nendobj").unwrap();
        Self {
            data,
            root,
            prev: None,
        }
    }
    fn link(&self) -> String {
        self.prev.map_or(String::new(), |p| format!("/Prev {p}"))
    }
    fn close(&mut self, at: usize) {
        writeln!(self.data, "startxref\n{at}\n%%EOF").unwrap();
        self.prev = Some(at);
    }
    /// Añade una revisión con tabla clásica y esas claves en su tráiler.
    fn classic(mut self, keys: &str) -> Self {
        let (at, root, link) = (self.data.len(), self.root, self.link());
        writeln!(
            self.data,
            "xref\n1 1\n{root:010} 00000 n \ntrailer\n<< {keys} {link} >>"
        )
        .unwrap();
        self.close(at);
        self
    }
    /// Escribe un flujo de referencias, el objeto 9, con esas claves en su
    /// diccionario. Devuelve su posición.
    fn table(&mut self, keys: &str) -> usize {
        let at = self.data.len();
        writeln!(
            self.data,
            "9 0 obj\n<< /Type /XRef /W [1 4 1] /Index [1 1] /Length 6 {keys} >>\nstream"
        )
        .unwrap();
        self.data.push(1);
        self.data.extend((self.root as u32).to_be_bytes());
        self.data.push(0);
        writeln!(self.data, "\nendstream\nendobj").unwrap();
        at
    }
    /// Añade una revisión con un flujo de referencias.
    fn stream(mut self, keys: &str) -> Self {
        let at = self.table(&format!("{keys} {}", self.link()));
        self.close(at);
        self
    }
    /// Añade una revisión con tabla clásica y un flujo que la completa.
    fn hybrid(mut self, keys: &str) -> Self {
        let extra = self.table(WHOLE);
        self.classic(&format!("{keys} /XRefStm {extra}"))
    }
}
const WHOLE: &str = "/Size 2 /Root 1 0 R";

#[test]
fn the_closing_says_where_the_table_is_and_whether_it_can_be_extended() {
    let plain = Draft::new().classic(WHOLE);
    let revision = |data: &[u8]| {
        let index = strict(data);
        let r = index.revision();
        (r.startxref, r.repaired, r.exact)
    };
    let table = plain.prev.unwrap();
    assert_eq!(revision(&plain.data), (table, false, true));
    // Una copia de lectura no se amplía, y tampoco un cierre sin su `%%EOF`.
    assert!(viewed(&plain.data).revision().repaired);
    let cut = plain.data.len() - b"%%EOF\n".len();
    assert_eq!(revision(&plain.data[..cut]), (table, true, false));
    // El cierre es exacto si acaba el archivo y cabe en sus últimos 1.024 bytes.
    let closing = plain.data.len()
        - plain
            .data
            .windows(9)
            .rposition(|w| w == b"startxref")
            .unwrap();
    let padded = |n: usize| [&plain.data[..], &b"\n".repeat(n - closing)].concat();
    assert_eq!(revision(&padded(1024)), (table, false, true));
    assert_eq!(revision(&padded(1025)), (table, false, false));
    let followed = [&plain.data[..], b"1 0 obj\n"].concat();
    assert_eq!(revision(&followed), (table, false, false));
}

#[test]
fn the_revisions_are_counted_and_the_largest_size_is_kept() {
    let revision = |data: &[u8]| {
        let index = strict(data);
        let r = index.revision();
        (r.depth, r.size, r.exact)
    };
    assert_eq!(revision(&Draft::new().classic(WHOLE).data), (1, 2, true));
    let grown = Draft::new()
        .classic("/Size 2 /Root 1 0 R")
        .classic("/Size 3 /Root 1 0 R")
        .classic("/Size 5 /Root 1 0 R");
    assert_eq!(revision(&grown.data), (3, 5, true));
    // Un Size que mengua deja objetos que unos programas ven y otros no.
    let shrunk = Draft::new()
        .classic("/Size 5 /Root 1 0 R")
        .classic("/Size 3 /Root 1 0 R");
    assert_eq!(revision(&shrunk.data), (2, 5, false));
    let equal = Draft::new().classic(WHOLE).stream(WHOLE);
    assert_eq!(revision(&equal.data), (2, 2, true));
}

#[test]
fn the_newest_trailer_decides_each_key_and_those_of_the_table_are_left_out() {
    let keys = |data: &[u8]| {
        let index = strict(data);
        let trailer = &index.revision().trailer;
        let texts = trailer
            .iter()
            .map(|(key, value)| format!("{} {value:?}", String::from_utf8_lossy(key)));
        texts.collect::<Vec<_>>()
    };
    let mixed = Draft::new()
        .classic("/Size 2 /Root 1 0 R /Info 1 0 R /Old 1 /Same 1")
        .stream("/Size 2 /Root 1 0 R /Same 2 /Middle 2 /DecodeParms << /Columns 6 >>")
        .hybrid("/Size 2 /Root 1 0 R /Same 3 /New 3");
    assert_eq!(
        keys(&mixed.data),
        [
            "Middle Num(2.0)",
            "New Num(3.0)",
            "Old Num(1.0)",
            "Same Num(3.0)"
        ]
    );
    assert_eq!(keys(&Draft::new().classic(WHOLE).data), [""; 0]);
}

#[test]
fn only_a_last_revision_in_a_stream_asks_for_another_stream() {
    let stream = |draft: Draft| strict(&draft.data).revision().stream;
    assert!(!stream(Draft::new().classic(WHOLE)));
    assert!(stream(Draft::new().stream(WHOLE)));
    assert!(stream(Draft::new().classic(WHOLE).stream(WHOLE)));
    assert!(!stream(Draft::new().stream(WHOLE).classic(WHOLE)));
}

#[test]
fn a_trailer_with_more_than_one_reading_is_not_exact() {
    let exact = |draft: Draft| strict(&draft.data).revision().exact;
    type Revision = fn(Draft, &str) -> Draft;
    for add in [Draft::classic as Revision, Draft::stream] {
        assert!(exact(add(Draft::new(), WHOLE)));
        // Una clave repetida: unos programas leen la primera y otros la última.
        assert!(!exact(add(Draft::new(), "/Size 2 /Root 1 0 R /Size 2")));
        assert!(!exact(add(
            add(Draft::new(), "/Size 2 /Size 2"),
            "/Size 2 /Root 1 0 R"
        )));
        // El catálogo y un Size de solo cifras se exigen en la última
        // revisión y no en las anteriores.
        assert!(exact(add(add(Draft::new(), "/Size 2.0"), WHOLE)));
        assert!(!exact(add(add(Draft::new(), WHOLE), "/Size 2")));
        assert!(!exact(add(Draft::new(), "/Size 2.0 /Root 1 0 R")));
    }
}

#[test]
fn an_empty_revision_that_names_the_previous_trailer_cannot_be_extended() {
    let mut draft = Draft::new().classic(WHOLE);
    let trailer = draft
        .data
        .windows(7)
        .rposition(|w| w == b"trailer")
        .unwrap();
    let at = draft.data.len();
    writeln!(
        draft.data,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {trailer} >>\nstartxref\n{at}\n%%EOF"
    )
    .unwrap();
    let index = strict(&draft.data);
    assert!(index.revision().repaired);
    assert_eq!(index.revision().depth, 2);
    assert!(index.get(&draft.data, index.root).is_ok());
}

#[cfg(feature = "passwords")]
#[test]
fn every_revision_declares_the_cipher_of_the_last_one() {
    use centollo_syntax::Error::{self, Invalid};
    let opened = |draft: Draft| Index::open(&draft.data, decode, 64).map(|_| ()).err();
    const CHANGED: Option<Error> = Some(Invalid("cambio de cifrado entre revisiones"));
    let last = "/Size 2 /Root 1 0 R /Encrypt 3 0 R /ID [(uno) (dos)]";
    for (old, expected) in [
        ("/Size 2 /Encrypt 4 0 R /ID [(uno) (dos)]", CHANGED),
        ("/Size 2 /Encrypt 3 0 R /ID [(otro) (dos)]", CHANGED),
        ("/Size 2 /Encrypt 3 0 R", CHANGED),
        (
            "/Size 2 /Encrypt 3 0 R /ID (uno)",
            Some(Invalid("ID de documento")),
        ),
        (
            "/Size 2 /Encrypt 3 0 R /ID [1 2]",
            Some(Invalid("ID de documento")),
        ),
    ] {
        assert_eq!(
            opened(Draft::new().classic(old).classic(last)),
            expected,
            "{old}"
        );
    }
    // Solo cuenta la primera cadena del identificador. Con el mismo cifrado
    // en las dos, lo que falla es leerlo: el objeto 3 no existe.
    let same = opened(
        Draft::new()
            .classic("/Size 2 /Encrypt 3 0 R /ID [(uno) (otra)]")
            .classic(last),
    );
    assert!(same.is_some() && same != CHANGED, "{same:?}");
    let alone = opened(Draft::new().classic(last));
    assert_eq!(same, alone);
    assert_eq!(
        opened(
            Draft::new()
                .classic("/Size 2 /Encrypt 3 0 R /ID [(uno) (dos)]")
                .classic("/Size 2 /Root 1 0 R")
        ),
        Some(Invalid("falta Encrypt en la última revisión"))
    );
}
