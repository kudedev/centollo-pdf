#![cfg(feature = "write")]
#[allow(dead_code)]
mod support;
use centollo_pdf::Document;
use support::{pdf, stream};
fn packet(fields: &str) -> String {
    format!(
        r#"<x:datasets xmlns:x="http://www.xfa.org/schema/xfa-data/1.0/"><x:data><form>{fields}</form></x:data></x:datasets>"#
    )
}
fn form(xml: &[u8], separate: bool, catalog: &str, flags: &str, old: &str) -> Document {
    let form = if separate {
        "6 0 R"
    } else {
        "<< /Fields [4 0 R] /XFA 5 0 R >>"
    };
    Document::from_bytes(pdf(&[
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm {form} {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 160 60] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
        format!("<< /Type /Annot /Subtype /Widget /F 4 /Rect [2 3 155 45] /FT /Tx /T (nombre) /V ({old}) {flags} >>").into_bytes(),
        stream("",xml),
        b"<< /Fields [4 0 R] /XFA [(template) 7 0 R (datasets) 5 0 R] >>".to_vec(),
        stream("",if catalog.contains("/Lang") { b"<template><script/></template>" }else{b"<template/>"}),
    ])).unwrap()
}
#[test]
fn xfa_leaf_paths_are_unique_and_ordered() {
    assert!(
        Document::blank(10., 10.)
            .unwrap()
            .xfa_fields()
            .unwrap()
            .is_none()
    );
    let xml =
        packet("<nombre>A &amp; B</nombre><nombre>東京</nombre><a.b/><grupo><x>8</x></grupo>");
    let doc = form(xml.as_bytes(), true, "", "", "");
    assert!(doc.edit().is_err());
    let f = doc.xfa_fields().unwrap().unwrap();
    assert_eq!(
        f.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        [
            "form[0].nombre[0]",
            "form[0].nombre[1]",
            r"form[0].a\.b[0]",
            "form[0].grupo[0].x[0]"
        ]
    );
    assert_eq!(f[0].value, "A & B");
    assert_eq!(f[1].value, "東京");
}
#[test]
fn malformed_or_external_data_is_not_resolved() {
    let xml = packet("<nombre>&outside;</nombre>");
    for data in [
        format!("<!DOCTYPE x:datasets [<!ENTITY outside SYSTEM 'file:///missing'>]>{xml}"),
        "<x/>".into(),
        packet("<a>"),
        packet(&format!("{}x{}", "<a>".repeat(65), "</a>".repeat(65))),
    ] {
        assert!(
            form(data.as_bytes(), true, "", "", "")
                .xfa_fields()
                .is_err()
        );
    }
}
#[cfg(feature = "fonts")]
#[test]
fn hybrid_copy_roundtrips_appearance_data_escaping_and_encoding() {
    for separate in [false, true] {
        let text = if separate {
            packet("<nombre label='a>b'/><otro>Z</otro>")
        } else {
            format!(
                r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">{}</xdp:xdp>"#,
                packet("<nombre>ABC</nombre><otro>Z</otro>")
            )
        };
        let bytes = if separate {
            std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        } else {
            text.into_bytes()
        };
        let old = if separate { "" } else { "ABC" };
        let doc = form(&bytes, separate, "", "", old);
        let path = "form[0].nombre[0]";
        let value = "A < B & C";
        let result = doc.xfa_text_copy(path, value).unwrap();
        let copy = Document::from_bytes(result).unwrap();
        assert_eq!(copy.form_fields(1).unwrap()[0].values, [value]);
        let fields = copy.xfa_fields().unwrap().unwrap();
        assert_eq!(fields[0].value, value);
        assert_eq!(fields[1].value, "Z");
        assert_eq!(doc.xfa_fields().unwrap().unwrap()[0].value, old);
        assert!(copy.renderer().render(1, 160).unwrap() != doc.renderer().render(1, 160).unwrap());
        let again = Document::from_bytes(copy.xfa_text_copy(path, "").unwrap()).unwrap();
        assert_eq!(again.xfa_fields().unwrap().unwrap()[0].value, "");
    }
}
#[cfg(feature = "fonts")]
#[test]
fn refuse_dynamic_signed_read_only_divergent_or_ambiguous_xfa() {
    let path = "form[0].nombre[0]";
    for (fields, cat, flags, old) in [
        ("<nombre/>", "/NeedsRendering true", "", ""),
        ("<nombre/>", "/Lang (es)", "", ""),
        ("<nombre/>", "/Perms << >>", "", ""),
        ("<nombre/>", "/AA << >>", "", ""),
        ("<nombre/>", "", "/Ff 1", ""),
        ("<nombre/>", "", "", "Y"),
        ("<nombre/><nombre/>", "", "", ""),
        ("<nombre/><script/>", "", "", ""),
        ("<nombre/>", "", "/FT /Sig", ""),
    ] {
        let xml = packet(fields);
        let doc = form(xml.as_bytes(), true, cat, flags, old);
        assert!(
            doc.xfa_text_copy(path, "abc").is_err(),
            "{fields}{cat}{flags}"
        );
    }
}

#[cfg(feature = "fonts")]
#[test]
fn flowed_template_paginates_repeated_bindings_without_executing_logic() {
    let template = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform layout="tb" name="form"><subform name="row" layout="tb"><occur min="1" max="-1"/><field name="name" h="12mm"><bind match="dataRef" ref="$.nombre"/><caption><value><text>Nombre</text></value></caption></field></subform></subform></template>"#;
    let rows = (0..35)
        .map(|i| format!("<row><nombre>Ana{i}</nombre></row>"))
        .collect::<String>();
    let xdp = |t: &str| {
        format!(
            r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">{t}{}</xdp:xdp>"#,
            packet(&rows)
        )
    };
    let source = form(
        xdp(template).as_bytes(),
        false,
        "/NeedsRendering true",
        "",
        "",
    );
    assert!(source.edit().is_err());
    assert!(source.needs_rendering().unwrap());
    assert!(source.xfa_flow_supported());
    let copy = Document::from_bytes(source.xfa_flow_copy().unwrap()).unwrap();
    assert_eq!(copy.page_count(), 2);
    assert!(copy.text(1).unwrap().contains("Ana0"));
    assert!(copy.text(2).unwrap().contains("Ana34"));
    assert!(copy.xfa_fields().unwrap().is_none());
    for bad in [
        template.replace("tb", "position"),
        template.replace("<subform ", r#"<subform presence="hidden" "#),
        template.replace("</field>", "<script/></field>"),
        template.replace("$.nombre", "$.missing"),
    ] {
        assert!(
            form(xdp(&bad).as_bytes(), false, "", "", "")
                .xfa_flow_copy()
                .is_err()
        );
    }
}

#[cfg(feature = "fonts")]
#[test]
fn absolute_rectangles_bind_indexed_records_and_reject_loss() {
    let source = r#"<template><subform layout="position" name="form">
      <field name="Right" x="260pt" y="12mm" w="250pt" h="22pt"><bind ref="$.row[1].item"/></field>
      <field name="Left" x="0" y="12mm" w="250pt" h="22pt"><bind ref="$record.form[0].row[0].item"/></field>
    </subform></template>"#;
    let make = |t: &str| {
        let data = packet("<row><item>Ana</item></row><row><item>Luis</item></row>");
        form(
            format!(r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">{t}{data}</xdp:xdp>"#)
                .as_bytes(),
            false,
            "",
            "",
            "",
        )
    };
    let copy = Document::from_bytes(make(source).xfa_flow_copy().unwrap()).unwrap();
    let t = copy.text_page(1).unwrap();
    let origin = |s: &str| t.selection(t.find(s)[0].clone()).next().unwrap().quad[0];
    assert!((origin("Luis")[0] - origin("Ana")[0] - 260.).abs() < 0.1);
    assert!((origin("Luis")[1] - origin("Ana")[1]).abs() < 0.1);
    for bad in [
        source.replace("row[1]", "row[2]"),
        source.replace("row[1]", "row[*]"),
        source.replace("260pt", "10pt"),
        source.replace("12mm", "801pt"),
        source.replace("260pt", "500pt"),
        source.replace("row[1]", "row[-1]"),
    ] {
        assert!(!make(&bad).xfa_flow_supported());
    }
}

#[cfg(feature = "fonts")]
#[test]
fn nested_positioned_sections_use_local_origins_and_bounds() {
    let source = r#"<template><subform layout="position" name="form">
      <subform layout="position" x="30" y="12" w="230" h="70" name="row">
        <field name="item" x="10" y="4" w="210" h="20"/>
      </subform>
      <field name="other" x="290" y="16" w="210" h="20"/>
    </subform></template>"#;
    let make = |t: &str| {
        let data = packet("<row><item>Ana</item></row><other>Luis</other>");
        form(
            format!(r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">{t}{data}</xdp:xdp>"#)
                .as_bytes(),
            false,
            "",
            "",
            "",
        )
    };
    let copy = Document::from_bytes(make(source).xfa_flow_copy().unwrap()).unwrap();
    let t = copy.text_page(1).unwrap();
    let origin = |s: &str| t.selection(t.find(s)[0].clone()).next().unwrap().quad[0];
    assert!((origin("Luis")[0] - origin("Ana")[0] - 250.).abs() < 0.1);
    assert!((origin("Luis")[1] - origin("Ana")[1]).abs() < 0.1);
    for bad in [
        source.replace("290", "250"),
        source.replace("230", "215"),
        source.replace("h=\"70\"", "h=\"21\""),
        source.replace("x=\"10\"", "rotate=\"30\" x=\"10\""),
    ] {
        assert!(!make(&bad).xfa_flow_supported());
    }
}
