//! Capa buscable con geometría independiente por palabra. Las fuentes Type 3
//! vacías y ToUnicode permiten seleccionar Unicode sin incrustar tipografías.
use super::super::pages::Page;
use super::*;
use std::io::Write;

#[derive(Clone, Debug)]
pub struct OcrWord {
    pub text: String,
    /// [izquierda, arriba, ancho, alto] en puntos de la vista original.
    pub rect: [f64; 4],
    /// Las palabras contiguas con el mismo identificador forman una línea.
    pub line: usize,
}

impl Document {
    /// Detecta capas creadas por este escritor, sin interpretar el texto visible.
    pub fn has_ocr_layer(&self, n: usize) -> Result<bool> {
        for id in self.page(n)?.contents {
            if self.object(id)?.value.dict()?.opt("CentolloOCR") == Some(&Value::Bool(true)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Editor {
    /// Importa las filas de palabras de una sola página en TSV de Tesseract.
    pub fn add_ocr_tsv(&mut self, n: usize, tsv: &str) -> Result<()> {
        if tsv.len() > limits::OCR {
            return Err(Error::Limit("TSV de OCR"));
        }
        let page = self.view.page(n)?;
        let mut words = vec![];
        let mut scale = None;
        let mut previous = None;
        let mut line = 0;
        for row in tsv.lines() {
            if row.is_empty() || row.starts_with("level\t") {
                continue;
            }
            let parts: Vec<_> = row.splitn(12, '\t').collect();
            if parts.len() < 11 {
                return Err(Error::Pdf("fila de OCR"));
            }
            let num = |idx: usize| {
                parts[idx]
                    .parse::<u32>()
                    .map_err(|_| Error::Pdf("número de OCR"))
            };
            match num(0)? {
                1 => {
                    if scale.is_some() || num(8)? == 0 || num(9)? == 0 {
                        return Err(Error::Pdf("se requiere una página TSV"));
                    }
                    scale = Some((
                        num(1)?,
                        page.size[0] / f64::from(num(8)?),
                        page.size[1] / f64::from(num(9)?),
                    ));
                }
                5 => {
                    let (p, sx, sy) = scale.ok_or(Error::Pdf("dimensiones TSV ausentes"))?;
                    if num(1)? != p {
                        return Err(Error::Pdf("varias páginas TSV"));
                    }
                    let text = parts.get(11).ok_or(Error::Pdf("texto TSV ausente"))?.trim();
                    if text.is_empty() {
                        continue;
                    }
                    let id = (num(2)?, num(3)?, num(4)?);
                    if previous != Some(id) {
                        previous = Some(id);
                        line += 1;
                    }
                    let rect = [
                        f64::from(num(6)?) * sx,
                        f64::from(num(7)?) * sy,
                        f64::from(num(8)?) * sx,
                        f64::from(num(9)?) * sy,
                    ];
                    words.push(OcrWord {
                        text: text.into(),
                        rect,
                        line,
                    });
                    if words.len() > 65536 {
                        return Err(Error::Limit("palabras de OCR"));
                    }
                }
                2..=4 => {}
                _ => return Err(Error::Pdf("nivel de OCR")),
            }
        }
        self.add_ocr_layer(n, words)
    }
    pub fn add_ocr_layer(&mut self, n: usize, words: Vec<OcrWord>) -> Result<()> {
        let page = self.view.page(n)?;
        if words.is_empty() || words.len() > 65536 {
            return Err(Error::Pdf("cantidad de palabras de OCR"));
        }
        if self.view.has_ocr_layer(n)?
            || self.history[..self.cursor]
                .iter()
                .any(|e| matches!(e,Change::Page(i,Mark::Ocr(_)) if *i==n))
        {
            return Err(Error::Unsupported("capa OCR duplicada"));
        }
        let mut chars = words.len();
        for word in &words {
            let [x, y, w, h] = word.rect;
            if !(x >= 0.
                && y >= 0.
                && w > 0.
                && h > 0.
                && x + w <= page.size[0] + 1e-6
                && y + h <= page.size[1] + 1e-6)
            {
                return Err(Error::Size);
            }
            if word.text.trim().is_empty()
                || word.text.len() > 4096
                || word.text.chars().any(char::is_control)
            {
                return Err(Error::Pdf("palabra de OCR"));
            }
            chars += word.text.chars().count();
            if chars > 500000 {
                return Err(Error::Limit("caracteres de OCR"));
            }
        }
        self.page_change(n, Mark::Ocr(words))
    }
}

const CAPACITY: usize = 223;
fn font(rev: &mut Revision, empty: Id, alphabet: &[char]) -> Result<Id> {
    let mut procs = dict([(".notdef", Value::Ref(empty))]);
    let mut names = vec![number(32)];
    let mut cmap=b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /CentolloUnicode def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n".to_vec();
    let mut code = 32u8;
    for block in alphabet.chunks(100) {
        writeln!(cmap, "{} beginbfchar", block.len())?;
        for c in block {
            let glyph = if code == 32 {
                "space".to_string()
            } else {
                format!("g{code}")
            };
            put(&mut procs, &glyph, Value::Ref(empty));
            names.push(name(&glyph));
            write!(cmap, "<{code:02X}> <")?;
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(cmap, "{unit:04X}")?;
            }
            writeln!(cmap, ">")?;
            code += 1;
        }
        cmap.extend_from_slice(b"endbfchar\n");
    }
    cmap.extend_from_slice(b"endcmap\nCMapName currentdict /CMap defineresource pop\nend end\n");
    let map = rev.add(Dict::new(), Some(cmap))?;
    let enc = dict([
        ("Type", name("Encoding")),
        ("Differences", Value::Array(names)),
    ]);
    // Las métricas explícitas evitan que los lectores estimen la altura
    // de selección a partir de un glifo vacío. Cada avance ocupa medio em.
    let bbox = numbers([0., -200., 500., 800.]);
    let descriptor = rev.add(
        dict([
            ("Type", name("FontDescriptor")),
            ("FontName", name("CentolloOCR")),
            ("Flags", number(4)),
            ("FontBBox", bbox.clone()),
            ("ItalicAngle", number(0)),
            ("Ascent", number(800)),
            ("Descent", Value::Num(-200.)),
            ("CapHeight", number(800)),
            ("StemV", number(80)),
        ]),
        None,
    )?;
    rev.add(
        dict([
            ("Type", name("Font")),
            ("FontDescriptor", Value::Ref(descriptor)),
            ("Subtype", name("Type3")),
            ("FontBBox", bbox),
            ("FontMatrix", numbers([0.001, 0., 0., 0.001, 0., 0.])),
            ("CharProcs", Value::Dict(procs)),
            ("Encoding", Value::Dict(enc)),
            ("FirstChar", number(32)),
            ("LastChar", number(31 + alphabet.len())),
            ("Widths", Value::Array(vec![number(500); alphabet.len()])),
            ("Resources", Value::Dict(Dict::new())),
            ("ToUnicode", Value::Ref(map)),
        ]),
        None,
    )
}

fn position(ops: &mut Vec<u8>, inv: Matrix, [x, y, w, h]: [f64; 4]) -> Result<()> {
    let [a, b, c, d, e, f] = inv.concat(Matrix([2. * w, 0., 0., -h, x, y + 0.8 * h])).0;
    writeln!(ops, "{a} {b} {c} {d} {e} {f} Tm")?;
    Ok(())
}

pub(super) fn write(
    rev: &mut Revision,
    page: &mut Page,
    words: &[OcrWord],
    ops: &mut Vec<u8>,
    stop: &dyn Fn() -> bool,
) -> Result<()> {
    let inv = page.matrix.inverse().ok_or(Error::Size)?;
    let mut resources = match page.resources.opt("Font") {
        Some(v) => rev.document.resolve(v)?.dict()?.clone(),
        None => Dict::new(),
    };
    let mut alphabet = vec![' '];
    let mut ids = BTreeMap::from([(' ', 0)]);
    for word in words {
        for c in word.text.chars() {
            ids.entry(c).or_insert_with(|| {
                if alphabet.len().is_multiple_of(CAPACITY) {
                    alphabet.push(' ');
                }
                let i = alphabet.len();
                alphabet.push(c);
                i
            });
        }
    }
    let empty = rev.add(Dict::new(), Some(b"500 0 d0\n".to_vec()))?;
    let mut labels = Vec::new();
    let mut index = 0;
    for group in alphabet.chunks(CAPACITY) {
        if stop() {
            return Err(Error::Cancelled);
        }
        let label = loop {
            let key = format!("CenOCR{index}");
            index += 1;
            if resources.opt(&key).is_none() {
                break key;
            }
        };
        let id = font(rev, empty, group)?;
        put(&mut resources, &label, Value::Ref(id));
        labels.push(label);
    }
    put(&mut page.resources, "Font", Value::Dict(resources));
    ops.extend_from_slice(b"q\nBT\n3 Tr 0 Tc 0 Tw 0 Ts 100 Tz\n");
    let mut current = None;
    let mut last: Option<&OcrWord> = None;
    for word in words {
        if stop() {
            return Err(Error::Cancelled);
        }
        let [x, y, w, h] = word.rect;
        if let Some(prev) = last {
            if prev.line != word.line {
                ops.extend_from_slice(b"ET\nBT\n");
                current = None;
            } else {
                let end = prev.rect[0] + prev.rect[2];
                position(ops, inv, [end, y, (x - end).max(0.01), h])?;
                writeln!(ops, "/{} 1 Tf <20> Tj", labels[0])?;
                current = Some(0);
            }
        }
        last = Some(word);
        position(ops, inv, [x, y, w / word.text.chars().count() as f64, h])?;
        let mut bytes = Vec::new();
        for c in word.text.chars() {
            let i = ids[&c];
            let slot = i / CAPACITY;
            if current != Some(slot) {
                if !bytes.is_empty() {
                    encode::value(ops, &Value::Bytes(std::mem::take(&mut bytes)))?;
                    ops.extend_from_slice(b" Tj\n");
                }
                writeln!(ops, "/{} 1 Tf", labels[slot])?;
                current = Some(slot);
            }
            bytes.push((32 + i % CAPACITY) as u8);
        }
        encode::value(ops, &Value::Bytes(bytes))?;
        ops.extend_from_slice(b" Tj\n");
    }
    ops.extend_from_slice(b"ET\nQ\n");
    Ok(())
}
