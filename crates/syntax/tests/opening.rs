//! La apertura del índice, parte por parte: la cabecera y el cierre del
//! archivo, las filas de una tabla clásica y el historial de revisiones
//! (ISO 32000-2, 7.5.2, 7.5.4 y 7.5.5).
use centollo_syntax::{Dict, Error, Id, Index, Result, Value};
use std::io::Write;

fn decode(_: &Dict, bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    assert!(bytes.len() <= limit);
    Ok(bytes.into())
}
/// Lo que da abrir el índice con sitio para `limit` objetos: su catálogo, o
/// el error.
fn opened(data: &[u8], limit: usize) -> std::result::Result<Id, Error> {
    Index::open(data, decode, limit).map(|index| index.root)
}
/// Documento de una revisión: lo que haya delante de la cabecera, el
/// catálogo en el objeto 1, las secciones de la tabla y lo que siga al cierre.
/// En las secciones, `@` es la posición del catálogo.
fn document(before: &str, sections: &str, after: &str) -> Vec<u8> {
    let mut data = format!("{before}%PDF-1.7\n").into_bytes();
    let root = data.len();
    writeln!(data, "1 0 obj\n<< /Type /Catalog >>\nendobj").unwrap();
    let table = data.len();
    let sections = sections.replace('@', &format!("{root:010}"));
    write!(
        data,
        "xref\n{sections}trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n{after}"
    )
    .unwrap();
    data
}
const TABLE: &str = "0 2\n0000000000 65535 f \n@ 00000 n \n";

#[test]
fn the_header_is_looked_for_in_the_first_1024_bytes() {
    assert_eq!(opened(&document("", TABLE, ""), 8), Ok(Id(1, 0)));
    // Con 1.019 bytes delante, la cabecera acaba justo en el 1.024.
    let padded = |n: usize| document(&" ".repeat(n), TABLE, "");
    assert_eq!(opened(&padded(1019), 8), Ok(Id(1, 0)));
    assert_eq!(opened(&padded(1020), 8), Err(Error::Invalid("cabecera")));
    let mut other = document("", TABLE, "");
    other[1] = b'p';
    assert_eq!(opened(&other, 8), Err(Error::Invalid("cabecera")));
    assert_eq!(opened(b"", 8), Err(Error::Invalid("cabecera")));
}

#[test]
fn the_last_startxref_of_the_last_64_kib_closes_the_file() {
    // Lo que hay desde `startxref` hasta el final, sin el relleno.
    let plain = document("", TABLE, "");
    let closing = plain.len() - plain.windows(9).rposition(|w| w == b"startxref").unwrap();
    let padded = |n: usize| document("", TABLE, &"\n".repeat(n - closing));
    assert_eq!(opened(&padded(65536), 8), Ok(Id(1, 0)));
    assert_eq!(opened(&padded(65537), 8), Err(Error::Invalid("startxref")));
    assert_eq!(
        opened(b"%PDF-1.7\n1 0 obj\nnull\nendobj\n", 8),
        Err(Error::Invalid("startxref"))
    );
    // De dos cierres, vale el último.
    let table = plain.windows(4).position(|w| w == b"xref").unwrap();
    let twice = |first: usize, last: usize| {
        let mut data = plain[..table].to_vec();
        let sections = TABLE.replace('@', &format!("{:010}", 9));
        write!(
            data,
            "xref\n{sections}trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{first}\n%%EOF\nstartxref\n{last}\n%%EOF\n"
        )
        .unwrap();
        data
    };
    assert_eq!(opened(&twice(0, table), 8), Ok(Id(1, 0)));
    assert!(opened(&twice(table, 0), 8).is_err());
}

#[test]
fn a_classic_table_is_rejected_by_its_rows_and_by_its_size() {
    for (sections, expected) in [
        (
            "0 2\n0000000000 65535 f \n@ 00000 x \n",
            Err(Error::Invalid("entrada de referencias")),
        ),
        (
            "0 2\n0000000000 65535 f \n@ 65536 n \n",
            Err(Error::Invalid("generación")),
        ),
        // La generación de una fila libre no se guarda.
        ("0 2\n0000000000 65536 f \n@ 00000 n \n", Ok(Id(1, 0))),
        // Y una fila libre no es un objeto, diga lo que diga su posición.
        ("0 2\n@ 00000 f \n@ 00000 n \n", Ok(Id(1, 0))),
    ] {
        assert_eq!(
            opened(&document("", sections, ""), 8),
            expected,
            "{sections}"
        );
    }
    // Una fila libre no es un objeto aunque dé la posición de uno.
    let free = document("", "0 2\n0000000000 65535 f \n@ 00000 f \n", "");
    let index = Index::open(&free, decode, 8).unwrap();
    assert!(index.get(&free, Id(1, 0)).is_err());
    let used = document("", TABLE, "");
    assert!(
        Index::open(&used, decode, 8)
            .unwrap()
            .get(&used, Id(1, 0))
            .is_ok()
    );
    // Ni una sección ni la suma de todas pasan del tope de objetos.
    let plain = document("", TABLE, "");
    assert_eq!(opened(&plain, 2), Ok(Id(1, 0)));
    assert_eq!(opened(&plain, 1), Err(Error::Limit("referencias")));
    let twice = document("", &TABLE.repeat(2), "");
    let thrice = document("", &TABLE.repeat(3), "");
    assert_eq!(opened(&twice, 4), Ok(Id(1, 0)));
    assert_eq!(opened(&thrice, 4), Err(Error::Limit("referencias")));
    assert_eq!(opened(&thrice, 6), Ok(Id(1, 0)));
    // Tampoco una sección sin filas que empiece más allá.
    let beyond = document("", &format!("{TABLE}9 0\n"), "");
    assert_eq!(opened(&beyond, 9), Ok(Id(1, 0)));
    assert_eq!(opened(&beyond, 8), Err(Error::Limit("referencias")));
    // Y quien abre no puede pedir más de ocho millones de objetos.
    let most = |start: usize| document("", &format!("{TABLE}{start} 1\n@ 00000 f \n"), "");
    assert_eq!(opened(&most(7_999_999), usize::MAX), Ok(Id(1, 0)));
    assert_eq!(
        opened(&most(8_000_000), usize::MAX),
        Err(Error::Limit("referencias"))
    );
}

/// Documento con `count` revisiones, cada una con su tabla y con lo que se
/// le diga en el tráiler. La más antigua es la 0.
fn history(count: usize, trailer: impl Fn(usize) -> String) -> Vec<u8> {
    let mut data = b"%PDF-1.7\n".to_vec();
    let root = data.len();
    writeln!(data, "1 0 obj\n<< /Type /Catalog >>\nendobj").unwrap();
    let mut prev = None;
    for n in 0..count {
        let table = data.len();
        let link = prev.map_or(String::new(), |p| format!("/Prev {p}"));
        writeln!(
            data,
            "xref\n1 1\n{root:010} 00000 n \ntrailer\n<< /Size 2 {} {link} >>\nstartxref\n{table}\n%%EOF",
            trailer(n)
        )
        .unwrap();
        prev = Some(table);
    }
    data
}

#[test]
fn revisions_are_followed_up_to_1024_and_never_twice() {
    let rooted = |_| "/Root 1 0 R".to_string();
    assert_eq!(opened(&history(1024, rooted), 8), Ok(Id(1, 0)));
    assert_eq!(
        opened(&history(1025, rooted), 8),
        Err(Error::Invalid("historial de referencias"))
    );
    // Una revisión que se da a sí misma por anterior.
    let mut data = history(1, rooted);
    let table = data.windows(4).position(|w| w == b"xref").unwrap();
    let end = data.windows(2).rposition(|w| w == b">>").unwrap();
    data.splice(end..end, format!("/Prev {table} ").bytes());
    assert_eq!(
        opened(&data, 8),
        Err(Error::Invalid("historial de referencias"))
    );
}

#[test]
fn the_newest_revision_that_names_them_decides_the_catalog_and_the_information() {
    let info = |data: &[u8]| Index::open(data, decode, 8).unwrap().info;
    // Las dos revisiones los nombran: valen los de la última.
    let both = history(2, |n| format!("/Root {} 0 R /Info {} 0 R", n + 1, n + 5));
    assert_eq!(opened(&both, 8), Ok(Id(2, 0)));
    assert_eq!(info(&both), Some(Value::Ref(Id(6, 0))));
    // Solo los nombra la más antigua.
    let old = history(2, |n| ["/Root 1 0 R /Info 5 0 R", ""][n].to_string());
    assert_eq!(opened(&old, 8), Ok(Id(1, 0)));
    assert_eq!(info(&old), Some(Value::Ref(Id(5, 0))));
    // Ninguna nombra el catálogo.
    assert_eq!(
        opened(&history(2, |_| String::new()), 8),
        Err(Error::Invalid("catálogo"))
    );
    assert_eq!(info(&history(1, |_| "/Root 1 0 R".to_string())), None);
}

#[test]
fn an_empty_revision_only_reaches_the_table_that_ends_in_the_trailer_it_names() {
    // Una revisión vacía cuyo Prev señala el tráiler anterior y no su tabla.
    let mut data = b"%PDF-1.4\n".to_vec();
    let table = data.len();
    writeln!(
        data,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF"
    )
    .unwrap();
    // Otro tráiler, que cierra la misma tabla sin ser el suyo.
    let prev = data.len();
    writeln!(
        data,
        "trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF"
    )
    .unwrap();
    let end = data.len();
    writeln!(
        data,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {prev} >>\nstartxref\n{end}\n%%EOF"
    )
    .unwrap();
    assert_eq!(
        opened(&data, 8),
        Err(Error::Invalid("posición del trailer anterior"))
    );
}

#[test]
fn only_the_last_revision_may_name_a_trailer_instead_of_a_table() {
    let mut data = b"%PDF-1.4\n".to_vec();
    let root = data.len();
    writeln!(data, "1 0 obj\n<< /Type /Catalog >>\nendobj").unwrap();
    let first = data.len();
    writeln!(data, "xref\n0 2\n0000000000 65535 f \n{root:010} 00000 n ").unwrap();
    let trailer = data.len();
    writeln!(
        data,
        "trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{first}\n%%EOF"
    )
    .unwrap();
    // La revisión vacía, que nombra el tráiler anterior, es la última…
    let empty = data.len();
    writeln!(
        data,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {trailer} >>\nstartxref\n{empty}\n%%EOF"
    )
    .unwrap();
    assert_eq!(opened(&data, 8), Ok(Id(1, 0)));
    // Una revisión vacía que nombra la tabla anterior es una revisión más.
    let mut plain = data[..empty].to_vec();
    writeln!(
        plain,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {first} >>\nstartxref\n{empty}\n%%EOF"
    )
    .unwrap();
    assert_eq!(opened(&plain, 8), Ok(Id(1, 0)));
    // Con un suplemento no es una revisión vacía, y el tráiler que nombra no
    // es una tabla.
    let mut hybrid = data[..empty].to_vec();
    writeln!(
        hybrid,
        "9 0 obj\n<< /Type /XRef /W [1 4 1] /Index [1 1] /Length 6 /Size 2 /Root 1 0 R >>\nstream"
    )
    .unwrap();
    hybrid.push(1);
    hybrid.extend((root as u32).to_be_bytes());
    hybrid.push(0);
    writeln!(hybrid, "\nendstream\nendobj").unwrap();
    let table = hybrid.len();
    writeln!(
        hybrid,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {trailer} /XRefStm {empty} >>\nstartxref\n{table}\n%%EOF"
    )
    .unwrap();
    assert_eq!(opened(&hybrid, 8), Err(Error::Invalid("entero")));
    // … y deja de valer cuando otra revisión la sigue.
    let last = data.len();
    writeln!(
        data,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {empty} >>\nstartxref\n{last}\n%%EOF"
    )
    .unwrap();
    assert_eq!(opened(&data, 8), Err(Error::Invalid("entero")));
}

/// Una apertura de lectura, que repara lo que puede.
fn viewed(data: &[u8]) -> Index {
    let table = |d: &Dict, s: &[u8], limit: usize, _: usize| decode(d, s, limit);
    Index::open_for_rendering(data, decode, 64, table, &|_, _, _, _| false, "").unwrap()
}

#[test]
fn a_view_renumbers_a_table_that_counts_from_one() {
    // La tabla empieza en el 1 y cuenta también la fila libre del objeto 0:
    // cada fila señala el objeto del número anterior.
    let mut data = b"%PDF-1.7\n".to_vec();
    let root = data.len();
    writeln!(data, "1 0 obj\n<< /Type /Catalog >>\nendobj").unwrap();
    let other = data.len();
    writeln!(data, "2 0 obj\n7\nendobj").unwrap();
    let table = data.len();
    writeln!(
        data,
        "xref\n1 3\n0000000000 65535 f \n{root:010} 00000 n \n{other:010} 00000 n \ntrailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF"
    )
    .unwrap();
    let view = viewed(&data);
    assert!(view.get(&data, Id(1, 0)).unwrap().value.dict().is_ok());
    assert_eq!(view.get(&data, Id(2, 0)).unwrap().value, Value::Num(7.));
    assert!(view.get(&data, Id(3, 0)).is_err());
    // Una apertura estricta la deja como está: el 1 es la fila libre.
    let strict = Index::open(&data, decode, 64).unwrap();
    assert!(strict.get(&data, Id(1, 0)).is_err());
    // Con una sola fila en uso no se toca: hacen falta tres para fiarse.
    let mut short = data[..table].to_vec();
    writeln!(
        short,
        "xref\n1 2\n0000000000 65535 f \n{root:010} 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF"
    )
    .unwrap();
    assert!(viewed(&short).get(&short, Id(1, 0)).is_err());
}

#[test]
fn only_a_lone_classic_table_has_an_object_repaired_where_it_is() {
    // Un número de más de 128 cifras no se lee sin recuperación. Con una sola
    // tabla clásica el objeto se repara en su sitio. Con cualquier otra forma
    // hay que reconstruir el archivo entero, que respeta el tope de objetos.
    let body = || {
        let mut data = b"%PDF-1.7\n".to_vec();
        let root = data.len();
        writeln!(data, "1 0 obj\n<< /Type /Catalog >>\nendobj").unwrap();
        let other = data.len();
        writeln!(data, "2 0 obj\n<< /K 0.{} >>\nendobj", "1".repeat(200)).unwrap();
        (data, root, other)
    };
    let rows = |root: usize, other: usize| {
        format!("0 3\n0000000000 65535 f \n{root:010} 00000 n \n{other:010} 00000 n \n")
    };
    let references = |data: &mut Vec<u8>, root: usize, other: usize| {
        let at = data.len();
        writeln!(
            data,
            "9 0 obj\n<< /Type /XRef /W [1 4 1] /Index [1 2] /Length 12 /Size 3 /Root 1 0 R >>\nstream"
        )
        .unwrap();
        for offset in [root, other] {
            data.push(1);
            data.extend((offset as u32).to_be_bytes());
            data.push(0);
        }
        writeln!(data, "\nendstream\nendobj").unwrap();
        at
    };
    let (mut classic, root, other) = body();
    let table = classic.len();
    writeln!(
        classic,
        "xref\n{}trailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF",
        rows(root, other)
    )
    .unwrap();
    let mut revised = classic.clone();
    let second = revised.len();
    writeln!(
        revised,
        "xref\n0 1\n0000000000 65535 f \ntrailer\n<< /Size 3 /Root 1 0 R /Prev {table} >>\nstartxref\n{second}\n%%EOF"
    )
    .unwrap();
    let (mut hybrid, root, other) = body();
    let extra = references(&mut hybrid, root, other);
    let table = hybrid.len();
    writeln!(
        hybrid,
        "xref\n{}trailer\n<< /Size 3 /Root 1 0 R /XRefStm {extra} >>\nstartxref\n{table}\n%%EOF",
        rows(root, other)
    )
    .unwrap();
    let (mut stream, root, other) = body();
    let at = references(&mut stream, root, other);
    writeln!(stream, "startxref\n{at}\n%%EOF").unwrap();

    // Las claves del objeto 2 con sitio para `limit` objetos al reconstruir.
    let repaired = |data: &[u8], limit: usize| {
        let mut index = Index::open(data, decode, 16).unwrap();
        let unread = index.get(data, Id(2, 0)).map(|_| ());
        assert_eq!(unread, Err(Error::Invalid("número")));
        index.allow_stream_recovery(data.len(), limit);
        let object = index.get(data, Id(2, 0))?;
        Ok::<_, Error>(object.value.dict()?.len())
    };
    assert_eq!(repaired(&classic, 2), Ok(1));
    for other in [&revised, &hybrid, &stream] {
        assert_eq!(repaired(other, 2), Err(Error::Invalid("número")));
        assert_eq!(repaired(other, 16), Ok(1));
    }
}

#[cfg(not(feature = "passwords"))]
#[test]
fn an_encrypted_document_needs_the_passwords_feature() {
    let data = history(1, |_| "/Root 1 0 R /Encrypt 3 0 R".to_string());
    assert_eq!(opened(&data, 8), Err(Error::Unsupported("cifrado")));
}
