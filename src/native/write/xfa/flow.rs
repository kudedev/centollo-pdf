//! Instantánea de una plantilla XFA de flujo vertical. Los datos se vinculan
//! por nombre, ruta relativa o ruta absoluta. No hay intérprete de scripts.
use super::*;
const UNSUPPORTED: Error = Error::Unsupported("plantilla XFA fuera del flujo vertical admitido");

struct Line {
    page: usize,
    y: f64,
    label: String,
    value: String,
}
struct Flow<'a> {
    root: Node<'a, 'a>,
    seen: BTreeSet<usize>,
    left: usize,
    y: f64,
    page: usize,
    lines: Vec<Line>,
}

fn points(v: &str) -> Result<f64> {
    for (unit, factor) in [
        ("pt", 1.),
        ("in", 72.),
        ("mm", 72. / 25.4),
        ("cm", 72. / 2.54),
        ("", 1.),
    ] {
        if let Some(raw) = v.trim().strip_suffix(unit) {
            let n = raw.parse::<f64>().map_err(|_| UNSUPPORTED)? * factor;
            if (0.0..=5000.).contains(&n) {
                return Ok(n);
            }
            return Err(UNSUPPORTED);
        }
    }
    Err(UNSUPPORTED)
}
fn binding<'a>(item: Node<'a, 'a>) -> Result<&'a str> {
    if let Some(bind) = item.children().find(|c| c.has_tag_name("bind")) {
        if let Some(path) = bind.attribute("ref") {
            return Ok(path);
        }
        if bind.attribute("match").is_some_and(|s| s != "once") {
            return Err(UNSUPPORTED);
        }
    }
    Ok(item.attribute("name").unwrap_or(""))
}
impl<'a> Flow<'a> {
    fn nodes(&mut self, context: Node<'a, 'a>, path: &str) -> Result<Vec<Node<'a, 'a>>> {
        if path.is_empty() {
            return Ok(vec![context]);
        }
        let (start, path) = if let Some(rest) = path.strip_prefix("$record.") {
            (self.root, rest)
        } else {
            (context, path.strip_prefix("$.").unwrap_or(path))
        };
        let mut current = vec![start];
        for part in path.split('.') {
            let key = part.strip_suffix("[*]").unwrap_or(part);
            if key.is_empty() || key.contains(['[', ']', '$', '*']) {
                return Err(UNSUPPORTED);
            }
            let mut next = Vec::new();
            for parent in current {
                for n in parent.children().filter(Node::is_element) {
                    self.left = self.left.checked_sub(1).ok_or(LIMIT)?;
                    if n.tag_name().name() == key {
                        next.push(n)
                    }
                }
            }
            current = next;
        }
        Ok(current)
    }
    fn next_page(&mut self) -> Result<()> {
        if self.page >= 128 {
            return Err(LIMIT);
        }
        self.page += 1;
        self.y = 36.;
        Ok(())
    }
    fn layout(&mut self, section: Node<'_, '_>, context: Node<'a, 'a>, depth: usize) -> Result<()> {
        if depth > 32 {
            return Err(LIMIT);
        }
        if section
            .attribute("presence")
            .is_some_and(|s| s != "visible")
            || !matches!(section.attribute("layout"), None | Some("tb"))
        {
            return Err(UNSUPPORTED);
        }
        for part in section.children().filter(Node::is_element) {
            self.left = self.left.checked_sub(1).ok_or(LIMIT)?;
            match part.tag_name().name() {
                "bind" | "occur" | "margin" => continue,
                "breakBefore" if part.attribute("targetType") == Some("pageArea") => {
                    if self.y > 36. {
                        self.next_page()?
                    }
                }
                "subform" => {
                    let nodes = self.nodes(context, binding(part)?)?;
                    let occur = part.children().find(|c| c.has_tag_name("occur"));
                    let max = occur
                        .and_then(|o| o.attribute("max"))
                        .unwrap_or("1")
                        .parse::<i32>()
                        .map_err(|_| UNSUPPORTED)?;
                    let min = occur
                        .and_then(|o| o.attribute("min"))
                        .unwrap_or("1")
                        .parse::<usize>()
                        .map_err(|_| UNSUPPORTED)?;
                    if nodes.len() < min || (max != -1 && (max < 0 || nodes.len() > max as usize)) {
                        return Err(UNSUPPORTED);
                    }
                    for record in nodes {
                        self.layout(part, record, depth + 1)?;
                    }
                }
                "field" => {
                    if part.attribute("presence").is_some_and(|v| v != "visible") {
                        return Err(UNSUPPORTED);
                    }
                    let path = binding(part)?;
                    let nodes = self.nodes(context, path)?;
                    let [node] = nodes.as_slice() else {
                        return Err(UNSUPPORTED);
                    };
                    if node.children().any(|c| c.is_element()) {
                        return Err(UNSUPPORTED);
                    }
                    self.seen.insert(node.range().start);
                    let label = part
                        .children()
                        .find(|n| n.has_tag_name("caption"))
                        .and_then(|n| n.descendants().find(|c| c.has_tag_name("text")))
                        .and_then(|n| n.text())
                        .or(part.attribute("name"))
                        .ok_or(UNSUPPORTED)?;
                    let value: String = node
                        .children()
                        .filter(Node::is_text)
                        .filter_map(|n| n.text())
                        .collect();
                    if label.len() > 256 || value.len() > 4096 || self.lines.len() >= 2048 {
                        return Err(LIMIT);
                    }
                    for (s, width) in [(label, 162.), (value.as_str(), 345.)] {
                        if !s.chars().all(crate::native::interactive::fields::printable)
                            || s.chars().count() as f64 * 6. > width
                        {
                            return Err(UNSUPPORTED);
                        }
                    }
                    let h = part
                        .attribute("h")
                        .map(points)
                        .transpose()?
                        .unwrap_or(26.)
                        .max(17.);
                    if h > 770. {
                        return Err(UNSUPPORTED);
                    }
                    if self.y + h > 806. {
                        self.next_page()?
                    }
                    self.lines.push(Line {
                        page: self.page,
                        y: self.y + h * 0.68,
                        label: label.to_owned(),
                        value,
                    });
                    self.y += h;
                }
                _ => return Err(UNSUPPORTED),
            }
        }
        Ok(())
    }
}

impl Document {
    fn flow_lines(&self) -> Result<(usize, Vec<Line>)> {
        revision::check_form(self, true)?;
        if !self.3.is_empty() {
            return Err(UNSUPPORTED);
        }
        let packet = self.data_packet()?.ok_or(UNSUPPORTED)?;
        let data = xml(&packet.text)?;
        let fields = leaves(&data)?;
        let root = data
            .descendants()
            .find(|n| n.has_tag_name((DATA, "data")))
            .ok_or(UNSUPPORTED)?;
        let storage;
        let template = if packet.index.is_some() {
            let catalog = self.object(self.0.index.root)?;
            let form = self.resolve(catalog.value.dict()?.req("AcroForm")?)?;
            let packets = self.resolve(form.dict()?.req("XFA")?)?;
            let mut target = None;
            for pair in packets.array()?.as_chunks::<2>().0 {
                if let Value::Bytes(name) = self.resolve(&pair[0])?
                    && name == b"template"
                    && target.replace(pair[1].id()?).is_some()
                {
                    return Err(UNSUPPORTED);
                }
            }
            storage = self
                .decode_xfa(
                    target.ok_or(UNSUPPORTED)?,
                    MAX.checked_sub(packet.text.len()).ok_or(LIMIT)?,
                )?
                .0;
            xml(&storage)?
        } else {
            xml(&packet.text)?
        };
        let mut templates = template
            .descendants()
            .filter(|n| n.has_tag_name("template"));
        let top = templates.next().ok_or(UNSUPPORTED)?;
        if templates.next().is_some()
            || top.descendants().any(|n| {
                n.is_element()
                    && matches!(
                        n.tag_name().name(),
                        "script"
                            | "event"
                            | "calculate"
                            | "passwordEdit"
                            | "signature"
                            | "bindItems"
                            | "exData"
                            | "image"
                            | "imageEdit"
                            | "setProperty"
                            | "checkButton"
                            | "choiceList"
                    )
            })
        {
            return Err(UNSUPPORTED);
        }
        let mut flow = Flow {
            root,
            seen: Default::default(),
            left: 1_000_000,
            y: 36.,
            page: 1,
            lines: Vec::new(),
        };
        flow.layout(top, root, 0)?;
        if flow.lines.is_empty()
            || fields
                .values()
                .any(|n| !flow.seen.contains(&n.range().start))
        {
            return Err(UNSUPPORTED);
        }
        Ok((flow.page, flow.lines))
    }
    /// Comprueba la disposición y los enlaces antes de ofrecer la exportación.
    /// Los límites de escritura se comprueban al generar el PDF.
    pub fn xfa_flow_supported(&self) -> bool {
        self.flow_lines().is_ok()
    }
    /// Genera un PDF A4 de solo contenido a partir de datos y una plantilla
    /// de flujo vertical. No conserva el formulario ni los recursos de origen.
    pub fn xfa_flow_copy(&self) -> Result<Vec<u8>> {
        let (count, lines) = self.flow_lines()?;
        let mut pages = Document::blank(595., 842.)?.organize()?;
        for page in 2..=count {
            pages.insert_blank(page, 595., 842.)?;
        }
        let mut out = pages.preview()?.edit()?;
        for line in lines {
            for (text, x, limit, color) in [
                (&line.label, 36., 162., [65, 85, 110]),
                (&line.value, 213., 345., [15, 23, 42]),
            ] {
                if text.is_empty() {
                    continue;
                }
                let size = (limit / text.chars().count() as f64).min(11.);
                if size < 6. {
                    return Err(UNSUPPORTED);
                }
                out.draw_text(line.page, [x, line.y], text, size, color)?;
            }
        }
        out.to_bytes(SaveMode::Full)
    }
}
