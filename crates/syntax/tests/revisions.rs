use centollo_syntax::{Dict, Id, Index, Keys, Result, Value};
use std::io::Write;

fn decode(_: &Dict, bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    assert!(bytes.len() <= limit);
    Ok(bytes.into())
}
fn object(data: &mut Vec<u8>, n: usize, gen_id: usize, body: &str) -> usize {
    let pos = data.len();
    writeln!(data, "{n} {gen_id} obj\n{body}\nendobj").unwrap();
    pos
}

#[test]
fn previous_revisions_preserve_only_current_generation() {
    let mut data = b"%PDF-1.7\n".to_vec();
    let root = object(&mut data, 1, 0, "<< /Type /Catalog >>");
    let old = object(&mut data, 2, 0, "(original)");
    let first = data.len();
    writeln!(data,"xref\n0 3\n0000000000 65535 f \n{root:010} 00000 n \n{old:010} 00000 n \ntrailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n{first}\n%%EOF").unwrap();
    let index = Index::open(&data, decode, 10).unwrap();
    let o = index.get(&data, Id(2, 0)).unwrap();
    assert_eq!(o.value, Value::Bytes(b"original".to_vec()));
    assert_eq!(&data[o.source.unwrap()], b"2 0 obj\n(original)\nendobj");
    let second = data.len();
    writeln!(data,"xref\n2 1\n0000000000 00001 f \ntrailer\n<< /Size 3 /Root 1 0 R /Prev {first} >>\nstartxref\n{second}\n%%EOF").unwrap();
    let index = Index::open(&data, decode, 10).unwrap();
    assert!(index.get(&data, Id(2, 0)).is_err());
    let new = object(&mut data, 2, 1, "(reused)");
    let third = data.len();
    writeln!(data,"xref\n2 1\n{new:010} 00001 n \ntrailer\n<< /Size 3 /Root 1 0 R /Prev {second} >>\nstartxref\n{third}\n%%EOF").unwrap();
    let index = Index::open(&data, decode, 10).unwrap();
    assert_eq!(
        index
            .get(&data, index.root)
            .unwrap()
            .value
            .dict()
            .unwrap()
            .req("Type")
            .unwrap()
            .name()
            .unwrap(),
        b"Catalog"
    );
    assert!(index.get(&data, Id(2, 0)).is_err());
    assert_eq!(
        index.get(&data, Id(2, 1)).unwrap().value,
        Value::Bytes(b"reused".to_vec())
    );
}

#[test]
fn compressed_object_in_hybrid_or_stream_table() {
    for hybrid in [false, true] {
        let mut data = b"%PDF-1.7\n".to_vec();
        let body = "1 0 << /Type /Catalog >>";
        let block = object(
            &mut data,
            2,
            0,
            &format!(
                "<< /Type /ObjStm /Length {} /N 1 /First 4 >>\nstream\n{body}\nendstream",
                body.len()
            ),
        );
        let xref = data.len();
        let count = if hybrid { 1 } else { 3 };
        writeln!(data,"3 0 obj\n<< /Type/XRef /Size 4 /Root 1 0 R /Length {} /Index [1 {count}] /W[1 4 1] >>\nstream",6*count).unwrap();
        data.extend([2, 0, 0, 0, 2, 0]);
        if !hybrid {
            for pos in [block, xref] {
                data.push(1);
                data.extend((pos as u32).to_be_bytes());
                data.push(0)
            }
        }
        writeln!(data, "\nendstream\nendobj").unwrap();
        let mut start = xref;
        if hybrid {
            start = data.len();
            writeln!(data,"xref\n0 4\n0000000000 65535 f \n0000000000 00000 f \n{block:010} 00000 n \n{xref:010} 00000 n \ntrailer\n<</Size 4 /Root 1 0 R /XRefStm {xref}>>").unwrap();
        }
        writeln!(data, "startxref\n{start}\n%%EOF").unwrap();
        let index = Index::open(&data, decode, 32).unwrap();
        assert_eq!(index.packed_blocks(4), vec![2]);
        for _ in 0..2 {
            let root = index.get(&data, index.root).unwrap();
            assert_eq!(
                root.value
                    .dict()
                    .unwrap()
                    .req("Type")
                    .unwrap()
                    .name()
                    .unwrap(),
                b"Catalog"
            );
        }
        // Un suplemento de una fila puede declarar 1 como Size en vez
        // del tamaño del documento. Solo el tráiler clásico lo delimita.
        let pos = data.windows(7).position(|w| w == b"/Size 4").unwrap() + 6;
        data[pos] = b'0' + count as u8;
        assert!(Index::open(&data, decode, 32).is_err());
        let preview = |bytes: &[u8]| {
            Index::open_for_rendering(
                bytes,
                decode,
                32,
                |d, s, limit, _| decode(d, s, limit),
                &|_, _, _, _| false,
                "",
            )
        };
        if hybrid {
            let index = preview(&data).unwrap();
            assert_eq!(index.packed_blocks(4), vec![2]);
            assert!(index.get(&data, index.root).is_ok());
            let first = data.windows(9).position(|w| w == b"/Index [1").unwrap() + 8;
            data[first] = b'4';
            assert!(preview(&data).is_err());
        } else {
            assert!(preview(&data).is_err());
        }
    }
}

#[test]
fn the_classic_table_prevails_over_its_supplement() {
    let mut data = b"%PDF-1.5\n".to_vec();
    let hidden = object(&mut data, 1, 0, "(suplemento)");
    let shown = object(&mut data, 1, 0, "<< /Type /Catalog >>");
    let extra = object(&mut data, 2, 0, "(solo en el suplemento)");
    let xref = data.len();
    writeln!(
        data,
        "3 0 obj\n<< /Type /XRef /Size 4 /Root 1 0 R /Length 12 /Index [1 2] /W [1 4 1] >>\nstream"
    )
    .unwrap();
    for pos in [hidden, extra] {
        data.push(1);
        data.extend((pos as u32).to_be_bytes());
        data.push(0);
    }
    writeln!(data, "\nendstream\nendobj").unwrap();
    let start = data.len();
    writeln!(data, "xref\n0 3\n0000000000 65535 f \n{shown:010} 00000 n \n0000000000 00000 f \ntrailer\n<< /Size 4 /Root 1 0 R /XRefStm {xref} >>\nstartxref\n{start}\n%%EOF").unwrap();
    let index = Index::open(&data, decode, 32).unwrap();
    assert!(index.get(&data, Id(1, 0)).unwrap().value.dict().is_ok());
    let extra = index.get(&data, Id(2, 0)).unwrap().value;
    assert_eq!(extra, Value::Bytes(b"solo en el suplemento".to_vec()));
}

#[test]
fn empty_update_can_reference_the_immediately_preceding_trailer() {
    fn sample(table: &str, prior: &str, intervening: &str, root: usize) -> Vec<u8> {
        let mut data = b"%PDF-1.4\n".to_vec();
        let first = object(&mut data, 1, 0, "<< /Type /Catalog >>");
        let offset = data.len();
        writeln!(data, "xref\n0 2\n0000000000 65535 f \n{first:010} 00000 n ").unwrap();
        let trailer = data.len();
        writeln!(
            data,
            "trailer\n<< /Size 2 /Root 1 0 R {prior} >>\nstartxref\n{offset}\n%%EOF{intervening}"
        )
        .unwrap();
        let current = data.len();
        writeln!(data, "xref\n{table}\ntrailer\n<< /Size 2 /Root {root} 0 R /Prev {trailer} >>\nstartxref\n{current}\n%%EOF").unwrap();
        data
    }
    let bytes = sample("0 0", "", "", 1);
    let index = Index::open(&bytes, decode, 8).unwrap();
    assert_eq!(index.root, Id(1, 0));
    assert!(index.get(&bytes, index.root).is_ok());
    assert!(Index::open(&bytes, decode, 1).is_err());
    for bytes in [
        sample("0 0", "", "", 2),
        sample("0 0", "", "\nstartxref\n0\n%%EOF", 1),
        sample("0 1\n0000000000 65535 f ", "", "", 1),
        sample("0 0", "/Encrypt 3 0 R", "", 1),
        sample("0 0", "/Prev 0", "", 1),
    ] {
        assert!(Index::open(&bytes, decode, 8).is_err());
    }
    // El startxref antiguo apunta a otra tabla que no acaba en el
    // trailer indicado. Aunque ambos cierres son válidos, no se elige uno.
    let mut ambiguous = b"%PDF-1.4\n".to_vec();
    let x = ambiguous.len();
    writeln!(
        ambiguous,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF"
    )
    .unwrap();
    let prev = ambiguous.len();
    writeln!(
        ambiguous,
        "trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF"
    )
    .unwrap();
    let end = ambiguous.len();
    writeln!(
        ambiguous,
        "xref\n0 0\ntrailer\n<< /Size 2 /Root 1 0 R /Prev {prev} >>\nstartxref\n{end}\n%%EOF"
    )
    .unwrap();
    assert!(Index::open(&ambiguous, decode, 8).is_err());
}
