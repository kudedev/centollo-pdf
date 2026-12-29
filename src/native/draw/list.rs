//! Lista de instrucciones de la página en coordenadas PDF. Las referencias
//! a recursos se resuelven al reproducirla, de modo que dos hojas con el
//! mismo contenido y distintos diccionarios no comparten pinturas.
use super::*;

/// Los operadores PDF normales caben en tres bytes. Los nombres de
/// extensiones conservan su longitud y contenido al repetir la página.
#[cfg_attr(test, derive(PartialEq, Debug))]
enum Word {
    Short([u8; 3], u8),
    Long(Box<[u8]>),
}
impl From<&[u8]> for Word {
    fn from(word: &[u8]) -> Self {
        if word.len() > 3 {
            return Self::Long(word.into());
        }
        let mut bytes = [0; 3];
        bytes[..word.len()].copy_from_slice(word);
        Self::Short(bytes, word.len() as u8)
    }
}
impl std::ops::Deref for Word {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Short(word, n) => &word[..*n as usize],
            Self::Long(word) => word,
        }
    }
}

#[cfg_attr(test, derive(PartialEq, Debug))]
enum Command {
    Move([f64; 2]),
    Line([f64; 2]),
    Rect([f64; 4]),
    Cubic([f64; 6]),
    Op(Word, Box<[Value]>),
}

struct Mark {
    stroke: bool,
    start: usize,
    end: usize,
    bounds: [f64; 4],
}
impl Mark {
    fn outside(&self, draw: &Draw) -> bool {
        let s = &draw.state;
        if !self.stroke {
            return draw.canvas.outside(s.matrix, self.bounds);
        }
        if !s.dash.is_empty()
            || s.overprint != Default::default()
            || s.width < 0.
            || s.join > 2
            || s.cap > 2
        {
            return false;
        }
        // Un remate cuadrado llega hasta sqrt(2) radios y la unión en
        // inglete hasta el límite activo. Para líneas finas el radio es
        // medio píxel en la superficie, independiente de la escala.
        let factor = if s.join == 0 {
            s.miter.abs().max(2.)
        } else {
            2.
        };
        let [a, b, c, d, ..] = s.matrix.0;
        let extent = |x: f64, y: f64| {
            if s.width == 0. {
                factor * 0.5
            } else {
                factor * s.width * 0.5 * x.hypot(y)
            }
        };
        draw.canvas
            .outside_margin(s.matrix, self.bounds, [extent(a, c), extent(b, d)])
    }
}
pub(crate) struct List {
    marks: Vec<Mark>,
    ids: Box<[Id]>,
    items: Vec<Command>,
    limit: usize,
    used: usize,
}

fn weight(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::Array(values) => values.iter().map(weight).sum(),
            Value::Name(bytes) | Value::Bytes(bytes) => bytes.len(),
            Value::Dict(d) => d.iter().map(|(k, v)| k.len() + weight(v) + 128).sum(),
            _ => 0,
        }
}
impl List {
    pub(super) fn new(ids: &[Id], limit: usize) -> Option<Self> {
        let used = size_of_val(ids) + size_of::<Self>();
        if ids.is_empty() || used > limit {
            return None;
        }
        Some(Self {
            ids: ids.into(),
            items: vec![],
            marks: vec![],
            limit,
            used,
        })
    }
    pub(super) fn matches(&self, ids: &[Id]) -> bool {
        self.ids.as_ref() == ids
    }
    pub(crate) fn bytes(&self) -> usize {
        self.used
    }
    pub(super) fn record(&mut self, word: &[u8], args: &[Value]) -> Result<bool> {
        // Se carga hasta el doble por el crecimiento del vector principal.
        let mut cost = 2 * size_of::<Command>();
        let cmd = match word {
            b"m" => Command::Move(nums(args)?),
            b"l" => Command::Line(nums(args)?),
            b"c" => Command::Cubic(nums(args)?),
            b"re" => Command::Rect(nums(args)?),
            b"BI" => return Ok(false),
            _ => {
                cost += word.len() + args.iter().map(weight).sum::<usize>();
                if cost > self.limit - self.used {
                    return Ok(false);
                }
                Command::Op(word.into(), args.into())
            }
        };
        self.append(cmd, cost)
    }
    pub(super) fn cubic(&mut self, data: [f64; 6]) -> Result<bool> {
        self.append(Command::Cubic(data), 2 * size_of::<Command>())
    }
    fn append(&mut self, cmd: Command, cost: usize) -> Result<bool> {
        if cost > self.limit - self.used || self.items.try_reserve(1).is_err() {
            return Ok(false);
        }
        self.used += cost;
        self.items.push(cmd);
        Ok(true)
    }
    // Sólo secuencias sin cambios de estado y cerradas por pintura.
    // Una curva de Bézier queda dentro de la caja de sus puntos de control.
    pub(super) fn index(&mut self) {
        let cost = 2 * size_of::<Mark>();
        let mut start = None;
        let mut bounds = [0.; 4];
        for (i, cmd) in self.items.iter().enumerate() {
            let mut add = |[x, y]: [f64; 2]| {
                if start.is_none() {
                    start = Some(i);
                    bounds = [x, y, x, y]
                }
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
            };
            match cmd {
                Command::Rect([x, y, w, h]) => {
                    add([*x, *y]);
                    add([x + w, y + h])
                }
                Command::Move(p) | Command::Line(p) => add(*p),
                Command::Cubic([a, b, c, d, e, f]) => {
                    add([*a, *b]);
                    add([*c, *d]);
                    add([*e, *f])
                }
                Command::Op(k, _) if &**k == b"h" => {}
                Command::Op(k, _) => {
                    if let Some(first) = start.take()
                        && matches!(
                            &**k,
                            b"f" | b"F" | b"f*" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*"
                        )
                        && matches!(self.items[first], Command::Rect(_) | Command::Move(_))
                    {
                        if cost > self.limit - self.used || self.marks.try_reserve(1).is_err() {
                            break;
                        }
                        self.marks.push(Mark {
                            stroke: !matches!(&**k, b"f" | b"F" | b"f*"),
                            start: first,
                            end: i + 1,
                            bounds,
                        });
                        self.used += cost;
                    }
                }
            }
        }
    }
    pub(super) fn replay(
        &self,
        draw: &mut Draw,
        res: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<()> {
        draw.resource_scope(|draw| self.run(draw, res, pool))
    }
    fn run(&self, draw: &mut Draw, res: &Dict, pool: &mut parallel::Pool) -> Result<()> {
        draw.stats.list_hits += 1;
        let mut cursor = 0;
        let mut marks = self.marks.iter().peekable();
        while cursor < self.items.len() {
            if let Some(mark) = marks.next_if(|item| item.start == cursor)
                && draw.path.is_empty()
                && draw.clip.is_none()
                && draw.state.pattern.is_none()
                && mark.outside(draw)
            {
                if (draw.cancelled)() {
                    return Err(Error::Cancelled);
                }
                draw.stats.operations += (mark.end - cursor) as u64;
                if draw.stats.operations > draw.doc.options().operations {
                    return Err(Error::Limit("operaciones"));
                }
                draw.stats.culled += 1;
                cursor = mark.end;
                continue;
            }
            let cmd = &self.items[cursor];
            cursor += 1;
            if (draw.cancelled)() {
                return Err(Error::Cancelled);
            }
            draw.stats.operations += 1;
            if draw.stats.operations > draw.doc.options().operations {
                return Err(Error::Limit("operaciones"));
            }
            let m = draw.state.matrix;
            let added = match cmd {
                Command::Move(p) => draw.path.begin(m.map(*p)).map_err(Error::from),
                Command::Line(p) => draw.path.line(m.map(*p)).map_err(Error::from),
                Command::Cubic([a, b, c, d, e, f]) => {
                    draw.cubic(m.map([*a, *b]), m.map([*c, *d]), m.map([*e, *f]))
                }
                Command::Rect(box_) => draw.path.rect(m, *box_).map_err(Error::from),
                Command::Op(word, args) => draw.apply(pool, word, args, res),
            };
            if added.is_err() {
                draw.forgive(added)?;
            }
        }
        draw.end_row(pool)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod support {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
    }
    use support::*;

    const TOKENS: &[u8] = b"q % primera linea\r\n /Sp#61n <</ActualText (a\\053(b\\)c)\\\r\n\\n) /Data [<1 a F> /#4eame true false null -12.75 +3 .5] >> BDC .5 g 0 0 4 5 re f EMC Q % fin";

    #[test]
    fn workers_release_document_and_keep_only_requested_pixels() {
        let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
        let data = std::sync::Arc::downgrade(doc.bytes());
        let owner = std::sync::Arc::downgrade(&doc.inner);
        let mut serial = doc.renderer();
        let expected = [serial.render(1, 16).unwrap(), serial.render(1, 93).unwrap()];
        drop(serial);
        let jobs = [16, 93].map(|size| {
            let session = doc.session();
            std::thread::spawn(move || {
                let mut renderer = session.renderer();
                renderer.render(1, size).unwrap()
            })
        });
        drop(doc);
        let actual = jobs.map(|job| job.join().unwrap());
        assert!(owner.upgrade().is_none());
        assert!(data.upgrade().is_none());
        assert_eq!(actual, expected);
    }
    #[test]
    fn segmented_files_match_memory_across_filters() {
        let mut reference = Document::from_bytes(scene(&[PAINT], false))
            .unwrap()
            .renderer();
        let page = reference.render(1, 16).unwrap();
        let tile = reference.render_region(1, 1., [3, 1, 6, 6]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page.pdf");
        for (array, offsets) in [
            (false, vec![]),
            (true, vec![]),
            (true, vec![3]),
            (true, vec![2, 4]),
            (true, vec![21, 35, 48]),
            (true, vec![1, 23, PAINT.len() - 1]),
        ] {
            let cuts = boundaries(PAINT);
            let spans: Vec<_> = std::iter::once(0)
                .chain(
                    offsets
                        .iter()
                        .map(|&at| cuts[cuts.partition_point(|&c| c < at)]),
                )
                .chain([PAINT.len()])
                .collect();
            let parts: Vec<_> = spans.windows(2).map(|p| &PAINT[p[0]..p[1]]).collect();
            for compressed in [true, false] {
                let bytes = encoded_scene(&parts, array, compressed);
                std::fs::write(&path, &bytes).unwrap();
                for doc in [
                    Document::open(&path).unwrap(),
                    Document::from_bytes(bytes).unwrap(),
                ] {
                    let mut r = doc.renderer();
                    if compressed && !cfg!(feature = "flate") {
                        assert!(matches!(r.render(1, 16), Err(Error::Unsupported("Flate"))));
                        continue;
                    }
                    assert_eq!(r.render(1, 16).unwrap(), page);
                    assert_eq!(r.render_region(1, 1., [3, 1, 6, 6]).unwrap(), tile);
                    assert_eq!(r.stats().operations, reference.stats().operations);
                    assert_eq!(
                        r.retained.list.as_ref().unwrap().items,
                        reference.retained.list.as_ref().unwrap().items
                    );
                    assert_eq!(r.stats().list_hits, 1);
                }
            }
        }
    }
    #[test]
    fn lexical_boundaries_preserve_the_operands_and_trace() {
        let text = TOKENS;
        let record = |parts: &[&[u8]]| {
            let mut r = Document::from_bytes(scene(parts, true)).unwrap().renderer();
            let image = r.render(1, 16).unwrap();
            (r.retained.list.unwrap().items, image)
        };
        let single = record(&[text]);
        assert_eq!(record(&[b"q", &text[1..]]), single);
        let Command::Op(op, values) = &single.0[1] else {
            panic!()
        };
        assert_eq!(&**op, b"BDC");
        assert_eq!(values[0].name().unwrap(), b"Span");
        let props = values[1].dict().unwrap();
        assert_eq!(
            props.req("ActualText").unwrap(),
            &Value::Bytes(b"a+(b)c)\n".to_vec())
        );
        assert_eq!(
            props.req("Data").unwrap().array().unwrap(),
            &[
                Value::Bytes(vec![0x1a, 0xf0]),
                Value::Name(b"Name".to_vec()),
                Value::Bool(true),
                Value::Bool(false),
                Value::Null,
                Value::Num(-12.75),
                Value::Num(3.),
                Value::Num(0.5)
            ]
        );
    }
    // Dentro de un flujo, el decodificador sí puede partir cualquier token.
    #[test]
    fn decoded_blocks_may_split_any_token() {
        let blocks = |text: &[u8], parts: &[&[u8]]| {
            let doc = Document::from_bytes(scene(&[text], false)).unwrap();
            let page = doc.page(1).unwrap();
            let mut canvas = Canvas::new(16, 8, 4, 1 << 20).unwrap();
            let mut stats = Stats::default();
            let never: crate::native::Cancel = std::sync::Arc::new(|| false);
            let memory = crate::native::shade::Memory::default();
            let mut draw = setup(&doc, page.matrix, &mut canvas, &never, &mut stats, &memory);
            draw.recording = List::new(&page.contents, 1 << 20);
            let (mut tail, mut args) = Default::default();
            let (res, pool) = (&page.resources, &mut parallel::Pool::default());
            for part in parts {
                draw.receive(filters::Piece::Slice(part), &mut tail, &mut args, res, pool)
                    .unwrap();
            }
            draw.feed(&tail, 0, &mut args, res, true, pool).unwrap();
            assert!(args.is_empty());
            // Una imagen en línea no se guarda en la lista, y BI se vuelve a
            // contar cada vez que hay que esperar al resto de sus datos.
            let items = draw.recording.take().map(|l| l.items);
            drop(draw);
            (items.map(|i| (i, stats.operations)), canvas.finish())
        };
        for text in [
            PAINT,
            TOKENS,
            b"0 0 1 rg 1 1 m 1 4 2 6 4 7 c % curve\n5 7 6 6 8 4 c 8 2 9 1 10 1 c 9 2 l h f",
            b"q 0 0 1 rg 16 0 0 8 0 0 cm BI /W 2 /H 1 /IM true ID \x40 EI Q",
        ] {
            let whole = blocks(text, &[text]);
            for cut in 0..=text.len() {
                assert_eq!(
                    blocks(text, &[&text[..cut], &text[cut..]]),
                    whole,
                    "corte {cut}"
                );
            }
            assert_eq!(blocks(text, &text.chunks(1).collect::<Vec<_>>()), whole);
        }
    }
}
