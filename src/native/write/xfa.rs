//! Datos XFA de un flujo XDP o de un paquete datasets. No se ejecutan
//! scripts, cálculos, resoluciones externas ni instrucciones de presentación.
use super::*;
use roxmltree::{Document as Xml, Node, ParsingOptions};

#[cfg(feature = "fonts")]
mod flow;

const DATA: &str = "http://www.xfa.org/schema/xfa-data/1.0/";
const MAX: usize = 4 << 20;
const LIMIT: Error = Error::Limit("datos XFA");

/// Hoja de datos XML. Cada índice es local a los hermanos del mismo nombre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XfaField {
    /// Ruta relativa a xfa:data, por ejemplo `factura[0].linea[1].precio[0]`.
    pub path: String,
    pub value: String,
}

struct Packet {
    text: String,
    #[cfg(feature = "fonts")]
    encoding: Encoding,
    #[cfg(feature = "fonts")]
    id: Id,
    #[cfg(feature = "fonts")]
    index: Option<usize>,
}
#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    LittleEndian,
    BigEndian,
}

fn decode(bytes: Vec<u8>) -> Result<(String, Encoding)> {
    let bad = Error::Pdf("codificación XFA");
    if bytes.starts_with(&[0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe]) {
        let le = bytes[0] == 0xff;
        let (pairs, tail) = bytes[2..].as_chunks::<2>();
        if !tail.is_empty() {
            return Err(bad);
        }
        let text = char::decode_utf16(pairs.iter().map(|&v| {
            if le {
                u16::from_le_bytes(v)
            } else {
                u16::from_be_bytes(v)
            }
        }))
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| bad)?;
        Ok((
            text,
            if le {
                Encoding::LittleEndian
            } else {
                Encoding::BigEndian
            },
        ))
    } else {
        Ok((String::from_utf8(bytes).map_err(|_| bad)?, Encoding::Utf8))
    }
}
#[cfg(feature = "fonts")]
impl Encoding {
    fn encode(self, text: &str) -> Result<Vec<u8>> {
        let bytes = match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::LittleEndian | Self::BigEndian => std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(|v| {
                    if matches!(self, Self::LittleEndian) {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    }
                })
                .collect(),
        };
        if bytes.len() > MAX {
            return Err(LIMIT);
        }
        Ok(bytes)
    }
}

fn xml(text: &str) -> Result<Xml<'_>> {
    if text.len() > MAX {
        return Err(LIMIT);
    }
    Xml::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 65536,
            ..Default::default()
        },
    )
    .map_err(|_| Error::Pdf("XML de datos XFA"))
}
fn leaves<'a>(tree: &'a Xml<'a>) -> Result<BTreeMap<String, Node<'a, 'a>>> {
    let mut groups = tree
        .descendants()
        .filter(|n| n.has_tag_name((DATA, "datasets")));
    let datasets = groups
        .next()
        .ok_or(Error::Unsupported("XFA sin datasets"))?;
    if groups.next().is_some() {
        return Err(Error::Pdf("datasets XFA repetidos"));
    }
    let mut roots = datasets
        .children()
        .filter(|n| n.has_tag_name((DATA, "data")));
    let root = roots.next().ok_or(Error::Unsupported("XFA sin datos"))?;
    if roots.next().is_some() {
        return Err(Error::Pdf("datos XFA repetidos"));
    }
    fn visit<'a>(
        parent: Node<'a, 'a>,
        prefix: &str,
        depth: usize,
        fields: &mut BTreeMap<String, Node<'a, 'a>>,
        budget: &mut usize,
    ) -> Result<()> {
        if depth > 64 {
            return Err(LIMIT);
        }
        let mut counts = BTreeMap::new();
        for n in parent.children().filter(Node::is_element) {
            let name = n.tag_name().name();
            let index = counts.entry(name).or_insert(0usize);
            // El punto de un nombre XML no es un separador de ruta.
            let path = format!("{}{}[{}]", prefix, name.replace('.', r"\."), index);
            if path.len() > 2048 {
                return Err(LIMIT);
            }
            *index += 1;
            *budget = budget.checked_sub(path.len()).ok_or(LIMIT)?;
            if n.children().any(|c| c.is_element()) {
                visit(n, &(path + "."), depth + 1, fields, budget)?;
            } else if n.attribute((DATA, "dataNode")) != Some("dataGroup") {
                if fields.len() >= 8192 {
                    return Err(LIMIT);
                }
                fields.insert(path, n);
            }
        }
        Ok(())
    }
    let mut fields = BTreeMap::new();
    let mut budget = MAX;
    visit(root, "", 0, &mut fields, &mut budget)?;
    Ok(fields)
}

impl Document {
    fn decode_xfa(&self, id: Id, remaining: usize) -> Result<(String, Encoding)> {
        let obj = self.object(id)?;
        let dict = obj.value.dict()?;
        let limit = remaining
            .min(self.options().surface_bytes)
            .min(self.options().decoded_bytes as usize);
        if obj.stream.as_ref().is_some_and(|r| r.len() > limit) {
            return Err(LIMIT);
        }
        if dict.opt("F").is_some() {
            return Err(Error::Unsupported("datos XFA externos"));
        }
        let raw = self.stream(id, &obj, "datos XFA sin flujo")?;
        decode(super::super::filters::decode(dict, &raw, limit)?)
    }
    fn data_packet(&self) -> Result<Option<Packet>> {
        let root = self.object(self.index().root)?;
        let Some(form) = root.value.dict()?.opt("AcroForm") else {
            return Ok(None);
        };
        let form = self.resolve(form)?;
        let Some(xfa) = form.dict()?.opt("XFA") else {
            return Ok(None);
        };
        if self.access().is_some_and(|a| !a.copy) {
            return Err(Error::Unsupported("copia de datos XFA restringida"));
        }
        let (id, _index) = match self.resolve(xfa)? {
            Value::Null => return Ok(None),
            Value::Array(items) => {
                if items.len() > 512 {
                    return Err(LIMIT);
                }
                let (packets, extra) = items.as_chunks::<2>();
                if !extra.is_empty() {
                    return Err(Error::Pdf("paquetes XFA"));
                }
                let mut hit = None;
                for (i, [name, v]) in packets.iter().enumerate() {
                    let Value::Bytes(label) = self.resolve(name)? else {
                        return Err(Error::Pdf("nombre de paquete XFA"));
                    };
                    let id = v.id()?;
                    if label == b"datasets" && hit.replace((id, Some(2 * i + 1))).is_some() {
                        return Err(Error::Pdf("datasets duplicados"));
                    }
                }
                hit.ok_or(Error::Unsupported("XFA sin datasets"))?
            }
            _ => (xfa.id()?, None),
        };
        let (text, _encoding) = self.decode_xfa(id, MAX)?;
        Ok(Some(Packet {
            text,
            #[cfg(feature = "fonts")]
            encoding: _encoding,
            #[cfg(feature = "fonts")]
            id,
            #[cfg(feature = "fonts")]
            index: _index,
        }))
    }

    /// Lee hojas de datasets sin interpretar el diseño. Devuelve None si no hay XFA.
    pub fn xfa_fields(&self) -> Result<Option<Vec<XfaField>>> {
        let Some(packet) = self.data_packet()? else {
            return Ok(None);
        };
        let tree = xml(&packet.text)?;
        let mut fields: Vec<_> = leaves(&tree)?
            .into_iter()
            .map(|(path, node)| {
                (
                    node.range().start,
                    XfaField {
                        path,
                        value: node
                            .children()
                            .filter(Node::is_text)
                            .filter_map(|n| n.text())
                            .collect(),
                    },
                )
            })
            .collect();
        fields.sort_unstable_by_key(|(pos, _)| *pos);
        Ok(Some(fields.into_iter().map(|(_, f)| f).collect()))
    }
}

#[cfg(feature = "fonts")]
impl Document {
    /// Indica si el catálogo exige regenerar el documento desde XFA.
    pub fn needs_rendering(&self) -> Result<bool> {
        let root = self.object(self.index().root)?;
        Ok(match root.value.dict()?.opt("NeedsRendering") {
            Some(flag) => self.resolve(flag)? != Value::Bool(false),
            None => false,
        })
    }
    /// Genera una copia completa de un formulario híbrido estático. Solo admite
    /// campos de texto AcroForm con vínculo directo, valor previo coincidente y
    /// una única aparición. No intenta deducir enlaces de plantillas dinámicas.
    pub fn xfa_text_copy(&self, path: &str, value: &str) -> Result<Vec<u8>> {
        revision::check_form(self, true)?;
        if !self.edits.is_empty() {
            return Err(Error::Unsupported("vista con campos modificados"));
        }
        let root = self.object(self.index().root)?;
        let catalog = root.value.dict()?;
        if self.needs_rendering()? {
            return Err(Error::Unsupported("XFA dinámico"));
        }
        let form = self.resolve(catalog.req("AcroForm")?)?;
        if form.dict()?.opt("CO").is_some() || catalog.opt("AA").is_some() {
            return Err(Error::Unsupported("formulario con acciones o cálculos"));
        }
        let packet = self
            .data_packet()?
            .ok_or(Error::Unsupported("documento sin XFA"))?;
        let tree = xml(&packet.text)?;
        static_packet(&tree)?;
        if packet.index.is_some() {
            let packets = self.resolve(form.dict()?.req("XFA")?)?;
            let mut remaining = MAX.checked_sub(packet.text.len()).ok_or(LIMIT)?;
            for pair in packets.array()?.as_chunks::<2>().0 {
                let Value::Bytes(label) = self.resolve(&pair[0])? else {
                    return Err(Error::Pdf("nombre XFA"));
                };
                match label.as_slice() {
                    b"datasets" | b"preamble" | b"postamble" => continue,
                    b"template" | b"config" | b"localeSet" | b"connectionSet" | b"xmpmeta" => {}
                    _ => return Err(Error::Unsupported("paquete XFA sin comprobar")),
                }
                let (data, _) = self.decode_xfa(pair[1].id()?, remaining)?;
                remaining = remaining.checked_sub(data.len()).ok_or(LIMIT)?;
                static_packet(&xml(&data)?)?;
            }
        }
        let fields = leaves(&tree)?;
        let node = *fields.get(path).ok_or(Error::Pdf("ruta XFA"))?;
        if node
            .attribute(("http://www.w3.org/2001/XMLSchema-instance", "nil"))
            .is_some()
            || node.children().any(|c| !c.is_text())
        {
            return Err(Error::Unsupported("contenido de campo XFA"));
        }
        let old: String = node.children().filter_map(|n| n.text()).collect();
        let short = node.tag_name().name();
        let unique = fields
            .values()
            .filter(|n| n.tag_name().name() == short)
            .count()
            == 1;
        let mut target = None;
        let mut remaining_fields = 65536usize;
        if self.page_count() > 4096 {
            return Err(LIMIT);
        }
        for page in 1..=self.page_count() {
            for field in self.form_fields(page)? {
                remaining_fields = remaining_fields.checked_sub(1).ok_or(LIMIT)?;
                if field.name == path || (unique && field.name == short) {
                    if !field.visible
                        || target.is_some()
                        || field.kind != FieldKind::Text
                        || field.password
                        || field.read_only
                        || field.values.len() > 1
                        || field.values.first().map_or("", String::as_str) != old
                    {
                        return Err(Error::Unsupported("vínculo de campo XFA"));
                    }
                    target = Some((page, field.annotation));
                }
            }
        }
        let (page, index) =
            target.ok_or(Error::Unsupported("campo XFA sin control estático único"))?;
        if value.len() > 4096 {
            return Err(Error::Limit("texto del campo XFA"));
        }
        let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
        let view = self.with_text_field(page, index, &normalized)?;
        let mut text = packet.text.clone();
        let range = node.range();
        let element = &text[range.clone()];
        let escaped = normalized
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        // Conservar nombre cualificado, atributos y todos los demás paquetes.
        if element.ends_with("/>") {
            let name = element[1..]
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .ok_or(Error::Pdf("nombre XFA"))?;
            let end = format!(">{escaped}</{name}>");
            text.replace_range(range.end - 2..range.end, &end);
        } else {
            let end = element.rfind("</").ok_or(Error::Pdf("cierre XFA"))?;
            let begin = if let Some(first) = node.first_child() {
                first.range().start
            } else {
                range.start + end
            };
            text.replace_range(begin..range.start + end, &escaped);
        }
        let verified = xml(&text)?;
        if leaves(&verified)?
            .get(path)
            .and_then(|n| n.text())
            .unwrap_or_default()
            != normalized
        {
            return Err(Error::Pdf("valor XFA"));
        }
        let mut rev = Revision::new(&view)?;
        rev.fields(&|| false)?;
        let mut d = self.object(packet.id)?.value.dict()?.clone();
        for k in ["Filter", "DecodeParms", "DL", "Length"] {
            d.remove(k.as_bytes());
        }
        let updated = Value::Ref(rev.add(d, Some(packet.encoding.encode(&text)?))?);
        let reference = catalog.req("AcroForm")?;
        let mut form = form.dict()?.clone();
        let replacement = if let Some(i) = packet.index {
            let mut list = self.resolve(form.req("XFA")?)?.array()?.to_vec();
            list[i] = updated;
            Value::Array(list)
        } else {
            updated
        };
        if let Value::Ref(id) = reference {
            put(rev.update(*id)?, "XFA", replacement)
        } else {
            put(&mut form, "XFA", replacement);
            put(
                rev.update(self.index().root)?,
                "AcroForm",
                Value::Dict(form),
            )
        }
        let mut bytes = Vec::new();
        rev.write(&mut bytes, SaveMode::Full, &|| false)?;
        Ok(bytes)
    }
}

#[cfg(feature = "fonts")]
fn static_packet(tree: &Xml<'_>) -> Result<()> {
    for node in tree.descendants().filter(Node::is_element) {
        let kind = node.tag_name().name();
        if matches!(
            kind,
            "script" | "calculate" | "signature" | "Signature" | "bindItems" | "setProperty"
        ) || (kind == "dynamicRender" && node.text().is_some_and(|s| s.trim() == "required"))
            || (kind == "bind" && node.attribute("ref").is_some())
            || (kind == "field" && node.attribute("access").is_some_and(|s| s != "open"))
        {
            return Err(Error::Unsupported(
                "XFA con lógica, vínculo indirecto, bloqueo o firma",
            ));
        }
    }
    Ok(())
}
