//! Propiedades de documento. El árbol XML solo proporciona rangos de bytes.
//! Se mantienen el paquete XMP, sus extensiones y los idiomas sin modificar.
use super::*;
use roxmltree::{Document as Xml, ParsingOptions};
use std::ops::Range;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const MAX: usize = 4 << 20;
const HEADER: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"></rdf:RDF></x:xmpmeta>"#;

fn property(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "Title" => (DC, "title"),
        "Author" => (DC, "creator"),
        "Subject" => (DC, "description"),
        "Keywords" => (PDF, "Keywords"),
        "Creator" => (XMP, "CreatorTool"),
        "Producer" => (PDF, "Producer"),
        "CreationDate" => (XMP, "CreateDate"),
        "ModDate" => (XMP, "ModifyDate"),
        _ => return None,
    })
}

fn iso_date(s: &str) -> Result<String> {
    let error = Error::Pdf("fecha PDF");
    let Some(s) = s.strip_prefix("D:") else {
        return Err(error);
    };
    if !s.is_ascii() || s.len() < 14 || !s[..14].bytes().all(|c| c.is_ascii_digit()) {
        return Err(error);
    }
    let n = |start: usize| {
        u32::from(s.as_bytes()[start] - b'0') * 10 + u32::from(s.as_bytes()[start + 1] - b'0')
    };
    let year = n(0) * 100 + n(2);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match n(4) {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return Err(error),
    };
    if !(1..=days).contains(&n(6)) || n(8) > 23 || n(10) > 59 || n(12) > 59 {
        return Err(error);
    }
    let zone = match &s[14..] {
        "" | "Z" => s[14..].to_string(),
        z if z.len() == 7
            && matches!(z.as_bytes()[0], b'+' | b'-')
            && z.as_bytes()[3] == 39
            && z.as_bytes()[6] == 39
            && [15, 16, 18, 19]
                .iter()
                .all(|&i| s.as_bytes()[i].is_ascii_digit())
            && n(15) <= 23
            && n(18) <= 59 =>
        {
            format!("{}:{}", &z[..3], &z[4..6])
        }
        _ => return Err(error),
    };
    Ok(format!(
        "{}-{}-{}T{}:{}:{}{zone}",
        &s[..4],
        &s[4..6],
        &s[6..8],
        &s[8..10],
        &s[10..12],
        &s[12..14]
    ))
}

impl Document {
    /// Paquete XMP del catálogo, sin los filtros del flujo.
    pub fn xmp_metadata(&self) -> Result<Option<Vec<u8>>> {
        if self.access().is_some_and(|a| !a.copy) {
            return Err(Error::CopyRestricted);
        }
        let catalog = self.object(self.0.index.root)?;
        let Some(v) = catalog.value.dict()?.opt("Metadata") else {
            return Ok(None);
        };
        if *v == Value::Null {
            return Ok(None);
        }
        let id = v.id()?;
        let obj = self.object(id)?;
        let data = self.stream(id, &obj, "metadatos XMP sin flujo")?;
        Ok(Some(super::super::filters::decode(
            obj.value.dict()?,
            &data,
            MAX.min(self.0.options.surface_bytes),
        )?))
    }
}
impl Editor {
    fn metadata_change(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        self.room()?;
        if key.is_empty()
            || key.len() > 127
            || !key.bytes().all(|c| c.is_ascii_graphic())
            || matches!(key, "Trapped" | "Length" | "Filter" | "Type")
        {
            return Err(Error::Pdf("clave de metadatos"));
        }
        if let Some(text) = value {
            if text.len() > 65536
                || text.chars().any(|c| {
                    matches!(c, '\u{fffe}' | '\u{ffff}')
                        || (c < ' ' && !matches!(c, '\t' | '\n' | '\r'))
                })
            {
                return Err(Error::Pdf("texto de metadatos"));
            }
            if matches!(key, "CreationDate" | "ModDate") {
                iso_date(text)?;
            }
        }
        self.push(Change::Metadata(key.to_owned(), value.map(str::to_owned)));
        Ok(())
    }
    /// Edita una cadena de Info. Las propiedades estándar se reflejan en XMP.
    pub fn set_metadata(&mut self, key: &str, value: &str) -> Result<()> {
        self.metadata_change(key, Some(value))
    }
    pub fn remove_metadata(&mut self, key: &str) -> Result<()> {
        self.metadata_change(key, None)
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\r', "&#13;")
}
fn parse(s: &str) -> Result<Xml<'_>> {
    Xml::parse_with_options(
        s,
        ParsingOptions {
            nodes_limit: 65536,
            allow_dtd: false,
            ..Default::default()
        },
    )
    .map_err(|_| Error::Unsupported("paquete XMP no editable"))
}
fn sync(packet: &[u8], edits: &BTreeMap<&str, Option<&str>>) -> Result<Vec<u8>> {
    let source = std::str::from_utf8(packet).map_err(|_| Error::Unsupported("codificación XMP"))?;
    let doc = parse(source)?;
    let mut graphs = doc.descendants().filter(|n| n.has_tag_name((RDF, "RDF")));
    let root = graphs.next().ok_or(Error::Pdf("XMP sin RDF"))?;
    if graphs.next().is_some() {
        return Err(Error::Unsupported("varios grafos RDF"));
    }
    let mut patches = Vec::<(Range<usize>, String)>::new();
    let mut extra = String::new();
    for (&key, &value) in edits {
        let Some((ns, local)) = property(key) else {
            continue;
        };
        let mut localized = false;
        for desc in root.children().filter(|n| {
            n.has_tag_name((RDF, "Description"))
                && n.attribute((RDF, "about")).unwrap_or("").is_empty()
        }) {
            if let Some(attr) = desc.attribute_node((ns, local)) {
                patches.push((attr.range(), String::new()));
            }
            for node in desc.children().filter(|n| n.has_tag_name((ns, local))) {
                if matches!(key, "Title" | "Subject")
                    && let Some(alt) = node.children().find(|n| n.has_tag_name((RDF, "Alt")))
                {
                    let mut has_default = false;
                    for item in alt.children().filter(|n| {
                        n.has_tag_name((RDF, "li"))
                            && n.attribute((XML, "lang")) == Some("x-default")
                    }) {
                        let updated = value
                            .map(|s| {
                                format!(
                                    r#"<rdf:li xmlns:rdf="{RDF}" xml:lang="x-default">{}</rdf:li>"#,
                                    xml(s)
                                )
                            })
                            .unwrap_or_default();
                        patches.push((item.range(), updated));
                        has_default = true;
                    }
                    if !has_default && let Some(text) = value {
                        if let Some(first) = alt.children().find(|n| n.is_element()) {
                            let i = first.range().start;
                            patches.push((
                                i..i,
                                format!(
                                    r#"<rdf:li xmlns:rdf="{RDF}" xml:lang="x-default">{}</rdf:li>"#,
                                    xml(text)
                                ),
                            ));
                        } else {
                            patches.push((node.range(), String::new()));
                            continue;
                        }
                    }
                    localized = true;
                } else {
                    patches.push((node.range(), String::new()));
                }
            }
        }
        if localized {
            continue;
        }
        if let Some(text) = value {
            let text = xml(text);
            let body = match key {
                "Title" | "Subject" => {
                    format!(r#"<rdf:Alt><rdf:li xml:lang="x-default">{text}</rdf:li></rdf:Alt>"#)
                }
                "Author" => format!("<rdf:Seq><rdf:li>{text}</rdf:li></rdf:Seq>"),
                "CreationDate" | "ModDate" => iso_date(&text)?,
                _ => text,
            };
            let prefix = match ns {
                DC => "dc",
                PDF => "pdf",
                _ => "xmp",
            };
            extra += &format!("<{prefix}:{local}>{body}</{prefix}:{local}>");
        }
    }
    if !extra.is_empty() {
        let desc = format!(
            r#"<rdf:Description xmlns:rdf="{RDF}" xmlns:dc="{DC}" xmlns:xmp="{XMP}" xmlns:pdf="{PDF}" rdf:about="">{extra}</rdf:Description>"#
        );
        let range = root.range();
        let data = &source[range.clone()];
        if data.ends_with("/>") {
            let name = &source[range.start + 1..]
                .split([' ', '\t', '\n', '\r', '/'])
                .next()
                .unwrap_or_default();
            patches.push((range.end - 2..range.end, format!(">{desc}</{name}>")));
        } else {
            let i = range.start + data.rfind("</").ok_or(Error::Pdf("cierre RDF"))?;
            patches.push((i..i, desc));
        }
    }
    patches.sort_by_key(|(r, _)| r.start);
    let mut output = String::new();
    let mut start = 0;
    for (r, change) in patches {
        if start > r.start || change.len() + output.len() + r.start - start > MAX {
            return Err(Error::Limit("metadatos XMP"));
        }
        output.push_str(&source[start..r.start]);
        output.push_str(&change);
        start = r.end;
    }
    output.push_str(&source[start..]);
    if output.len() > MAX {
        return Err(Error::Limit("metadatos XMP"));
    }
    parse(&output)?;
    Ok(output.into_bytes())
}

impl Revision<'_> {
    pub(super) fn metadata(&mut self, changes: &[Change]) -> Result<()> {
        let mut edits = BTreeMap::new();
        for change in changes {
            if let Change::Metadata(key, value) = change {
                edits.insert(key.as_str(), value.as_deref());
            }
        }
        if edits.is_empty() {
            return Ok(());
        }
        let doc = self.document;
        let mut info = match &self.info {
            Some(v) if *v != Value::Null => doc.resolve(v)?.dict()?.clone(),
            _ => Dict::new(),
        };
        let mut budget = MAX;
        for (&key, &value) in &edits {
            match value {
                Some(text) => {
                    budget = budget
                        .checked_sub(text.len())
                        .ok_or(Error::Limit("metadatos"))?;
                    put(&mut info, key, string(text));
                }
                None => {
                    info.remove(key.as_bytes());
                }
            }
        }
        self.info = Some(Value::Ref(self.add(info, None)?));
        if edits.keys().any(|k| property(k).is_some()) {
            let packet = doc.xmp_metadata()?;
            if packet.is_some()
                || edits
                    .iter()
                    .any(|(k, v)| property(k).is_some() && v.is_some())
            {
                let bytes = sync(packet.as_deref().unwrap_or(HEADER.as_bytes()), &edits)?;
                let attrs = dict([("Type", name("Metadata")), ("Subtype", name("XML"))]);
                let id = self.add(attrs, Some(bytes))?;
                put(self.update(doc.0.index.root)?, "Metadata", Value::Ref(id));
            }
        }
        Ok(())
    }
}
