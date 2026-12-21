//! Analiza operandos PDF con el mismo lector léxico que el intérprete. Los
//! comentarios y los operadores escritos dentro de cadenas quedan intactos.
#[cfg(feature = "fonts")]
use super::super::super::text::Fonts;
use super::*;
use centollo_syntax::Cursor;

pub(super) fn numbers<const N: usize>(args: &[Value]) -> Result<[f64; N]> {
    if args.len() != N {
        return Err(Error::Pdf("operandos de edición"));
    }
    let mut nums = [0.; N];
    for (n, v) in nums.iter_mut().zip(args) {
        *n = v.number()?;
    }
    Ok(nums)
}

#[derive(Clone, Default)]
struct State {
    matrix: Matrix,
    clipped: bool,
    #[cfg(feature = "fonts")]
    text: text::State,
}

// Solo se desplaza el recorte si pertenece a una secuencia aislada
// q [cm] re W n [cm] /Imagen Do Q. Nunca arrastrar recortes de otros objetos.
struct Crop {
    start: usize,
    basis: Matrix,
    map: Matrix,
    stage: u8,
    nested: bool,
}
impl Crop {
    // El recorte puede ser más grande que la imagen. Intersectar ambos
    // rectángulos en el espacio de la imagen antes de calcular el centro.
    fn visible_area(&self, image: Matrix) -> Option<Matrix> {
        let local = image.inverse()?.concat(self.map);
        let [a, b, c, d, ..] = local.0;
        if !((b.abs() < 1e-8 && c.abs() < 1e-8) || (a.abs() < 1e-8 && d.abs() < 1e-8)) {
            return None;
        }
        let [x, y, u, v] = super::super::super::interactive::bounds(local, [0., 0., 1., 1.]);
        let (x, y, u, v) = (x.max(0.), y.max(0.), u.min(1.), v.min(1.));
        if x >= u || y >= v {
            return None;
        }
        Some(image.concat(Matrix([u - x, 0., 0., v - y, x, y])))
    }
    fn step(&mut self, op: &[u8], args: &[Value], matrix: Matrix) -> Result<()> {
        self.stage = match (self.stage, op) {
            (0 | 3, b"cm") => self.stage,
            (0, b"re") => {
                let [x, y, w, h] = numbers(args)?;
                self.map = matrix.concat(Matrix([w, 0., 0., h, x, y]));
                1
            }
            (1, b"W" | b"W*") => 2,
            (2, b"n") => 3,
            (3, b"q") if !self.nested => {
                self.nested = true;
                3
            }
            (3, b"Do" | b"BI") => 4,
            _ => 5,
        };
        Ok(())
    }
}

struct ImageInfo {
    id: Option<Id>,
    width: usize,
    height: usize,
}
fn image(doc: &Document, xobjects: &Dict, key: &[u8]) -> Result<Option<ImageInfo>> {
    let id = xobjects
        .get(key)
        .ok_or(Error::Pdf("XObject ausente"))?
        .id()?;
    let object = doc.object(id)?;
    let d = object.value.dict()?;
    if d.req("Subtype")?.name()? != b"Image"
        || object.stream.is_none()
        || d.opt("ImageMask").is_some_and(|v| v != &Value::Bool(false))
        || d.opt("OC").is_some()
        || !doc.object_visible(d)?
    {
        return Ok(None);
    }
    let width = doc.resolve(d.req("Width")?)?.uint()?;
    let height = doc.resolve(d.req("Height")?)?.uint()?;
    if width == 0 || height == 0 {
        return Err(Error::Size);
    }
    Ok(Some(ImageInfo {
        id: Some(id),
        width,
        height,
    }))
}

// Consumir todos los datos antes de continuar con el siguiente operador.
// Nunca interpretar los bytes de píxeles como instrucciones.
fn inline_image(cur: &mut Cursor<'_>) -> Result<Option<ImageInfo>> {
    let (d, raw) = super::super::super::images::inline(cur)?;
    if let Some(filter) = d.opt("Filter") {
        let key = match filter {
            Value::Array(a) => a.first().ok_or(Error::Pdf("filtro en línea"))?.name()?,
            _ => filter.name()?,
        };
        let unambiguous = match key {
            b"AHx" | b"ASCIIHexDecode" => raw.trim_ascii_end().ends_with(b">"),
            b"A85" | b"ASCII85Decode" => raw.trim_ascii_end().ends_with(b"~>"),
            _ => false,
        };
        if !unambiguous {
            return Err(Error::Unsupported("límite binario de imagen en línea"));
        }
    }
    if d.opt("ImageMask") == Some(&Value::Bool(true)) {
        Ok(None)
    } else {
        Ok(Some(ImageInfo {
            id: None,
            width: d.req("Width")?.uint()?,
            height: d.req("Height")?.uint()?,
        }))
    }
}

pub(super) fn objects(
    doc: &Document,
    n: usize,
    page: &Page,
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<PageObject>> {
    let source = Arc::downgrade(&doc.0);
    let mut out = Vec::new();
    let mut cur = Cursor::new(bytes);
    let mut args = Vec::new();
    let mut state = State {
        matrix: page.matrix,
        ..Default::default()
    };
    let mut stack = Vec::new();
    let mut crop: Option<Crop> = None;
    let mut path = false;
    let mut marked = 0usize;
    let mut operations = 0u64;
    let mut start = 0;
    let xobjects = page
        .resources
        .opt("XObject")
        .map(|v| doc.resolve(v))
        .transpose()?;
    let mut cache = BTreeMap::<Vec<u8>, Option<ImageInfo>>::new();
    #[cfg(feature = "fonts")]
    let mut fonts = Fonts::default();
    #[cfg(feature = "fonts")]
    let mut lines = text::Lines::default();
    #[cfg(feature = "fonts")]
    let mut pending: Option<PageObject> = None;
    loop {
        cur.skip();
        let Some(&c) = cur.rest().first() else {
            break;
        };
        if args.is_empty() {
            start = cur.pos;
        }
        if matches!(
            c,
            b'0'..=b'9' | b'+' | b'-' | b'.' | b'/' | b'(' | b'[' | b'<'
        ) {
            if args.len() >= 1024 {
                return Err(Error::Limit("operandos"));
            }
            args.push(cur.operand()?);
            continue;
        }
        let op = cur.word()?;
        if operations.is_multiple_of(512) && cancel() {
            return Err(Error::Cancelled);
        }
        operations += 1;
        if operations > doc.0.options.operations || out.len() >= 65536 {
            return Err(Error::Limit("objetos de página"));
        }
        if let Some(group) = crop.as_mut() {
            group.step(op, &args, state.matrix)?;
        }
        let inline = if op == b"BI" {
            inline_image(&mut cur)?
        } else {
            None
        };
        let range = start..cur.pos;
        #[cfg(feature = "fonts")]
        if matches!(op, b"ET" | b"Td" | b"TD" | b"Tm" | b"T*" | b"'" | b"\"") {
            if let Some(mut item) = pending.take() {
                if matches!(op, b"ET" | b"Tm")
                    && let Some(Site {
                        target: Target::Text { can_wrap, .. },
                        ..
                    }) = Arc::get_mut(&mut item.0)
                {
                    *can_wrap = true;
                }
                out.push(item);
            }
        } else if matches!(op, b"Tj" | b"TJ" | b"BT" | b"Do") {
            pending = None;
        }
        match op {
            b"ID" | b"EI" => {
                return Err(Error::Unsupported("edición de imágenes en línea"));
            }
            b"q" => {
                if stack.len() >= 128 {
                    return Err(Error::Limit("estado gráfico"));
                }
                if !crop.as_ref().is_some_and(|g| g.stage == 3 && g.nested) {
                    crop = (!state.clipped && !path && args.is_empty()).then_some(Crop {
                        start,
                        basis: state.matrix,
                        map: Matrix::default(),
                        stage: 0,
                        nested: false,
                    });
                }
                stack.push(state.clone());
            }
            b"Q" => {
                state = stack.pop().ok_or(Error::Pdf("Q sin q"))?;
                crop = None;
            }
            b"cm" => state.matrix = state.matrix.concat(Matrix(numbers(&args)?)),
            b"m" | b"l" | b"c" | b"v" | b"y" | b"re" => path = true,
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => path = false,
            b"W" | b"W*" => state.clipped = true,
            b"BDC" | b"BMC" => marked += 1,
            b"EMC" => marked = marked.checked_sub(1).ok_or(Error::Pdf("EMC sin grupo"))?,
            b"Do" | b"BI" if marked == 0 && !path => {
                let info = if op == b"BI" {
                    inline.as_ref()
                } else {
                    let [Value::Name(key)] = args.as_slice() else {
                        return Err(Error::Pdf("nombre de imagen"));
                    };
                    let dict = xobjects.as_ref().ok_or(Error::Pdf("XObject"))?.dict()?;
                    if !cache.contains_key(key) {
                        cache.insert(key.clone(), image(doc, dict, key)?);
                    }
                    cache[key].as_ref()
                };
                if let Some(info) = info {
                    let mut site = Site {
                        source: source.clone(),
                        page: n,
                        kind: ObjectKind::Image {
                            width: info.width,
                            height: info.height,
                        },
                        map: state.matrix,
                        range: range.clone(),
                        target: Target::Image {
                            resource: info.id,
                            basis: state.matrix,
                            paint: range.clone(),
                        },
                    };
                    let mut safe = !state.clipped;
                    if let Some(group) = crop.as_ref().filter(|g| g.stage == 4) {
                        let mut look = Cursor::new(cur.rest());
                        look.skip();
                        if look.word().ok() == Some(b"Q")
                            && (!group.nested || look.word().ok() == Some(b"Q"))
                            && let Some(map) = group.visible_area(state.matrix)
                        {
                            site.range = group.start..cur.pos + look.pos;
                            site.map = map;
                            site.target = Target::Image {
                                resource: info.id,
                                basis: group.basis,
                                paint: range,
                            };
                            safe = true;
                        }
                    }
                    if safe && site.map.inverse().is_some() && state.matrix.inverse().is_some() {
                        out.push(PageObject(Arc::new(site)));
                    }
                }
            }
            #[cfg(feature = "fonts")]
            _ => {
                let candidate = lines.step(&mut state.text, op, &args)?;
                if candidate
                    && marked == 0
                    && !state.clipped
                    && let Some((kind, map, encoding)) =
                        lines.describe(doc, page, &mut fonts, &state.text, state.matrix, &args)?
                {
                    pending = Some(PageObject(Arc::new(Site {
                        source: source.clone(),
                        page: n,
                        kind,
                        map,
                        range,
                        target: Target::Text {
                            encoding,
                            key: state
                                .text
                                .font
                                .clone()
                                .ok_or(Error::Pdf("recurso de texto"))?,
                            can_wrap: false,
                            #[cfg(all(feature = "arabic", feature = "cjk"))]
                            line: lines.line,
                            #[cfg(all(feature = "arabic", feature = "cjk"))]
                            horizontal: state.text.horizontal(),
                            #[cfg(all(feature = "arabic", feature = "cjk"))]
                            spacing: state.text.spacing(),
                        },
                    })));
                }
                if op == b"ET" && state.text.clips() {
                    state.clipped = true;
                }
            }
            #[cfg(not(feature = "fonts"))]
            b"Tr" if numbers::<1>(&args)?[0] >= 4. => state.clipped = true,
            #[cfg(not(feature = "fonts"))]
            _ => {}
        }
        args.clear();
    }
    if cancel() {
        return Err(Error::Cancelled);
    }
    if !args.is_empty() || !stack.is_empty() || marked != 0 {
        return Err(Error::Pdf("contenido incompleto"));
    }
    out.retain(|obj| {
        let [left, top, right, bottom] = obj.bounds();
        right > 0. && bottom > 0. && left < page.size[0] && top < page.size[1]
    });
    Ok(out)
}
