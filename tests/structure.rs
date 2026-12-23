#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::{
    Document, Error,
    native::structure::{ContentItem, FileOwner, Id, Keys},
};
use support::{pdf, stream};

fn tagged(k: &str) -> Document {
    Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R/Lang(en)/StructTreeRoot 4 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 100 80]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 99 0 R/Annots[7 0 R]>>".to_vec(),
        b"<</Type/StructTreeRoot/K[5 0 R]/RoleMap<</Nota/Annot>>/ClassMap<</base<</O/Layout/SpaceBefore 4>>>>>>".to_vec(),
        b"<</Type/StructElem/P 4 0 R/S/Document/Lang(es)/K 6 0 R>>".to_vec(),
        format!("<</Type/StructElem/P 5 0 R/Pg 3 0 R/S/Nota/C/base/R 4/A[<</O/Layout/SpaceBefore 12>> 3]/K {k}>>").into_bytes(),
        b"<</Type/Annot/Subtype/Text/Rect[10 10 20 20]/Contents(Nota)>>".to_vec(),
    ])).unwrap()
}

#[test]
fn tagged_children_preserve_order_role_inheritance_and_revisions() {
    let doc = tagged("[0 <</Type/OBJR/Obj 7 0 R>> <</Type/MCR/MCID 2>>]");
    assert_eq!(doc.language().unwrap().as_deref(), Some("en"));
    let tree = doc.structure_elements().unwrap();
    assert_eq!(tree.len(), 2);
    assert!(matches!(
        tree[0].content.as_slice(),
        [ContentItem::Child(1)]
    ));
    let e = &tree[1];
    assert_eq!(e.effective_language.as_deref(), Some("es"));
    assert_eq!(e.language, None);
    assert_eq!(e.role, "Annot");
    assert_eq!(e.revision, 4);
    assert_eq!(e.attributes[0].revision, 0);
    assert_eq!(e.attributes[1].revision, 3);
    assert_eq!(
        e.attributes[1]
            .values
            .req("SpaceBefore")
            .unwrap()
            .uint()
            .unwrap(),
        12
    );
    assert!(matches!(
        e.content.as_slice(),
        [
            ContentItem::Marked { mcid: 0, .. },
            ContentItem::Object {
                page: Some(Id(3, 0)),
                object: Id(7, 0)
            },
            ContentItem::Marked { mcid: 2, .. }
        ]
    ));
    // Una referencia a un objeto inexistente tiene el valor null (7.3.10).
    assert!(doc.renderer().render(1, 100).is_ok());
}

#[test]
fn cyclic_structure_is_bounded_and_does_not_prevent_page_access() {
    let doc = tagged("5 0 R");
    assert!(matches!(
        doc.structure_elements(),
        Err(Error::Pdf(_)) | Err(Error::Limit(_))
    ));
    assert_eq!(doc.page_size(1).unwrap(), [100., 80.]);
}

#[test]
fn associated_content_is_parsed_not_searched_as_bytes() {
    let doc=Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R/AF[5 0 R]>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 100 80]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</Properties<</A[5 0 R]/B[6 0 R]>>>>/Contents 4 0 R>>".to_vec(),
        stream("",b"% /AF /B BDC\nBT (/AF /B BDC) Tj ET /AF /A BDC 1 0 0 rg 10 10 5 5 re f EMC"),
        b"<</Type/Filespec/F(file.txt)/UF(nombre.txt)/AFRelationship/Data>>".to_vec(),
        b"<</Type/Filespec/F(otro.txt)/AFRelationship/Data>>".to_vec(),
    ])).unwrap();
    let files = doc.associated_files().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].owner, FileOwner::Catalog);
    let files = doc.page_associated_files(1).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].owner, FileOwner::MarkedContent(1));
    assert_eq!(files[0].name.as_deref(), Some("nombre.txt"));
}

#[test]
fn repeated_class_attributes_respect_the_metadata_budget() {
    use centollo_pdf::native::Options;
    let input = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R/StructTreeRoot 4 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 100 80]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R>>".to_vec(),
        b"<</Type/StructTreeRoot/K 5 0 R/ClassMap<</a 6 0 R>>>>".to_vec(),
        b"<</Type/StructElem/P 4 0 R/S/P/C[/a /a /a /a /a /a /a /a]>>".to_vec(),
        format!("<</O/Layout/Note({})>>", "x".repeat(1024)).into_bytes(),
    ]);
    let doc = Document::from_bytes_with(
        input.clone(),
        Options {
            surface_bytes: 4096,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(doc.structure_elements(), Err(Error::Limit(_))));
    assert_eq!(
        Document::from_bytes(input)
            .unwrap()
            .structure_elements()
            .unwrap()[0]
            .attributes
            .len(),
        8
    );
}
