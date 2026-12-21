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
        assert_eq!(index.packed_blocks(), vec![2]);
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
    }
}
