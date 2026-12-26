mod annotations;
mod assembly;
pub(super) mod colors;
mod deferred;
mod dots;
mod flow;
pub(super) mod forms;
mod geometry;
#[cfg(feature = "fonts")]
mod labels;
pub(super) mod layers;
pub(super) mod list;
mod markup;
mod mixing;
pub(super) mod parallel;
mod patterns;
#[cfg(feature = "jpeg")]
mod pictures;
mod plate;
mod recovery;
mod segments;
mod specks;
mod tiling;
#[cfg(feature = "fonts")]
mod type3;
use super::{Document, Error, Result, Stats, filters, images, pages::Page, shade::Memory};
use crate::trace::{Stage, stage};
use centollo_raster::{Canvas, Clip, Ink as Color, Matrix, Path};
use centollo_syntax::{Cursor, Dict, Id, Keys, Value};
use std::collections::BTreeSet;

/// Memoria máxima de la lista de operaciones de una página.
const LIST: usize = 1 << 20;

#[derive(Clone, PartialEq)]
struct State {
    intent: colors::Intent,
    #[cfg(feature = "icc")]
    icc_samples: [[u8; 4]; 2],
    matrix: Matrix,
    fill: Color,
    fill_space: Option<colors::Space>,
    stroke_space: Option<colors::Space>,
    overprint: layers::Overprint,
    composite: centollo_raster::Composite,
    stroke_opacity: f32,
    /// El contenido solo aporta la forma: un glifo Type 3 con d1 o una celda
    /// de mosaico sin color.
    colorless: bool,
    pattern: Option<patterns::Pattern>,
    stroke_pattern: Option<patterns::Pattern>,
    stroke: Color,
    width: f64,
    cap: u8,
    join: u8,
    miter: f64,
    dash: Vec<f64>,
    phase: f64,
    #[cfg(feature = "fonts")]
    text: super::text::Text,
}
struct Draw<'a> {
    doc: &'a Document,
    canvas: &'a mut Canvas,
    cancelled: &'a super::Cancel,
    stats: &'a mut Stats,
    memory: &'a Memory,
    state: State,
    layers: layers::Layers,
    last_profile: colors::LastProfile,
    #[cfg(feature = "jpeg")]
    pictures: Vec<pictures::Picture>,
    images: images::Cache,
    recording: Option<list::List>,
    forms: forms::Forms,
    pure_fills: bool,
    plate: Option<Box<plate::Plate>>,
    pattern_depth: usize,
    page_objects: Option<&'a Value>,
    bx_depth: usize,
    visibility: Vec<bool>,
    recorded: Option<Vec<patterns::Command>>,
    /// El papel blanco hace de fondo, como si estuviera pintado.
    paper: bool,
    base: Matrix,
    stack: Vec<(State, Clip)>,
    path: Path,
    /// Bytes del contenido que se han vuelto a leer por operandos ilegibles.
    reread: usize,
    /// Contornos anteriores a `path` del mismo trazado, leídos por fragmentos.
    pieces: Vec<Path>,
    clip: Option<bool>,
    active: BTreeSet<Id>,
    deferred: deferred::Deferred,
    /// Repartos seguidos de trazados en los que no ayudó ningún otro hilo.
    lost: u32,
    /// Reparto de puestos con la descompresión del flujo que se lee.
    share: Option<std::sync::Arc<filters::Share>>,
    /// Bloques de rellenos que se analizan por adelantado.
    flow: flow::Flow,
    /// Memoria de los últimos recortes en lote por cada byte de su texto.
    spread: f64,
    series: Option<specks::Series>,
    /// Máscara vacía de la última serie de marcas.
    mask: Option<(std::sync::Arc<centollo_raster::Specks>, specks::Disk)>,
    #[cfg(feature = "fonts")]
    fonts: super::text::Fonts,
    #[cfg(feature = "fonts")]
    charproc: Option<bool>,
}
/// Dibuja una página. Devuelve `false` si sobre `paper` no puede quedar bien y
/// hay que repetirla en una superficie aislada.
pub(super) fn page(
    doc: &Document,
    page: &Page,
    matrix: Matrix,
    (canvas, paper): (&mut Canvas, bool),
    cancelled: &super::Cancel,
    (stats, memory): (&mut Stats, &Memory),
    (images, list, forms, parsers): (
        &mut images::Cache,
        &mut Option<list::List>,
        &mut forms::Forms,
        &mut parallel::Pool,
    ),
) -> Result<bool> {
    let prior = canvas.save_clip();
    let mut draw = setup(doc, matrix, canvas, cancelled, stats, memory);
    draw.paper = paper;
    if doc.0.preview {
        draw.page_objects = page.resources.opt("XObject");
    }
    std::mem::swap(&mut draw.images, images);
    std::mem::swap(&mut draw.forms, forms);
    #[cfg(feature = "fonts")]
    {
        draw.fonts.previous = std::mem::take(&mut draw.forms.fonts);
        draw.forms.bytes -= draw.fonts.previous.bytes;
    }
    parsers.trim(draw.canvas.workers().saturating_sub(1));
    let result = if let Some(cached) = list.as_ref().filter(|l| l.matches(&page.contents)) {
        cached.replay(&mut draw, &page.resources, parsers)
    } else {
        *list = None;
        draw.recording = list::List::new(&page.contents, (doc.0.options.cache_bytes / 8).min(LIST));
        let res = draw.execute_in(&page.contents, &page.resources, parsers);
        if res.is_ok() {
            *list = draw.recording.take();
            if let Some(l) = list {
                l.index()
            }
        }
        res
    };
    std::mem::swap(&mut draw.images, images);
    std::mem::swap(&mut draw.forms, forms);
    #[cfg(feature = "fonts")]
    {
        draw.stats.recovered += draw.fonts.replaced;
        draw.stats.font_hits += draw.fonts.hits;
        // Los formularios tienen prioridad en su cuota. No guardar datos
        // de una página cancelada o con sustituciones por daños.
        if result.is_ok() && draw.fonts.replaced == 0 {
            let spare = doc.0.options.form_capacity().saturating_sub(forms.bytes);
            forms.fonts = draw.fonts.keep_fonts(spare);
            forms.bytes += forms.fonts.bytes;
        }
    }
    // Una cancelación puede interrumpir el flujo antes de reducir el grupo.
    // Las anotaciones pueden necesitar todos los puestos de la superficie.
    if result.is_err() || !page.annotations.is_empty() {
        parsers.clear();
    } else {
        parsers.trim(3);
    }
    let isolated = |result: Result<()>| match result {
        Err(_) if memory.take_isolation() => Ok(false),
        result => result.map(|()| true),
    };
    if !isolated(result)? {
        return Ok(false);
    }
    if !page.annotations.is_empty() {
        canvas.restore_clip(prior)?;
        canvas.set_composite(Default::default())?;
        let mut draw = setup(doc, matrix, canvas, cancelled, stats, memory);
        draw.paper = paper;
        return isolated(draw.annotations(page));
    }
    Ok(true)
}
fn setup<'a>(
    doc: &'a Document,
    matrix: Matrix,
    canvas: &'a mut Canvas,
    cancelled: &'a super::Cancel,
    stats: &'a mut Stats,
    memory: &'a Memory,
) -> Draw<'a> {
    Draw {
        doc,
        canvas,
        cancelled,
        stats,
        memory,
        layers: Default::default(),
        last_profile: None,
        #[cfg(feature = "jpeg")]
        pictures: Vec::new(),
        images: Default::default(),
        recording: None,
        forms: Default::default(),
        pure_fills: false,
        plate: None,
        pattern_depth: 0,
        page_objects: None,
        bx_depth: 0,
        lost: 0,
        share: None,
        flow: Default::default(),
        spread: 24.,
        series: None,
        mask: None,
        visibility: vec![],
        recorded: None,
        paper: false,
        base: matrix,
        state: State {
            intent: Default::default(),
            #[cfg(feature = "icc")]
            icc_samples: [[0; 4]; 2],
            composite: Default::default(),
            stroke_opacity: 1.,
            colorless: false,
            pattern: None,
            stroke_pattern: None,
            matrix,
            fill: [0.; 3],
            fill_space: None,
            stroke_space: None,
            overprint: Default::default(),
            stroke: [0.; 3],
            width: 1.,
            cap: 0,
            join: 0,
            miter: 10.,
            dash: vec![],
            phase: 0.,
            #[cfg(feature = "fonts")]
            text: Default::default(),
        },
        path: Path::default(),
        reread: 0,
        pieces: Vec::new(),
        clip: None,
        stack: vec![],
        active: BTreeSet::new(),
        deferred: Default::default(),
        #[cfg(feature = "fonts")]
        fonts: Default::default(),
        #[cfg(feature = "fonts")]
        charproc: None,
    }
}
#[cfg(feature = "fonts")]
pub(super) fn extract(doc: &Document, page: &Page, reading: bool) -> Result<super::TextPage> {
    Ok(extract_with_images(doc, page, reading)?.0)
}
#[cfg(feature = "fonts")]
pub(super) fn extract_with_images(
    doc: &Document,
    page: &Page,
    reading: bool,
) -> Result<(super::TextPage, f64)> {
    extract_cached(doc, page, reading, None)
}
#[cfg(feature = "fonts")]
pub(super) fn extract_cached(
    doc: &Document,
    page: &Page,
    reading: bool,
    mut cache: Option<&mut super::text::Reuse>,
) -> Result<(super::TextPage, f64)> {
    if doc.access().is_some_and(|p| !p.copy) {
        return Err(Error::CopyRestricted);
    }
    let mut canvas = Canvas::new(1, 1, 1, 1024)?;
    let mut stats = Stats::default();
    let never: super::Cancel = std::sync::Arc::new(|| false);
    let memory = Memory::default();
    let mut draw = setup(doc, page.matrix, &mut canvas, &never, &mut stats, &memory);
    if let Some(cache) = cache.as_deref_mut() {
        draw.fonts.reuse = std::mem::take(cache);
    }
    draw.fonts.extracted = Some(Default::default());
    draw.execute(&page.contents, &page.resources)?;
    let text = draw.fonts.extracted.take().ok_or(Error::Render)?;
    let ordered = if reading {
        text.ordered(&draw.fonts.vertical_positions)
    } else {
        Ok(text)
    }?;
    if let Some(cache) = cache {
        draw.fonts.retain_simple(cache);
    }
    Ok((ordered, draw.fonts.image_area))
}
fn channel(v: f64) -> f32 {
    (v.clamp(0., 1.) * 255.) as f32
}
fn nums<const N: usize>(args: &[Value]) -> Result<[f64; N]> {
    if args.len() != N {
        return Err(Error::Pdf("operandos"));
    }
    let mut a = [0.; N];
    for (v, n) in args.iter().zip(&mut a) {
        *n = v.number()?
    }
    Ok(a)
}
fn only(args: &[Value]) -> Result<&Value> {
    if let [v] = args {
        Ok(v)
    } else {
        Err(Error::Pdf("operando único"))
    }
}
fn color(args: &[Value]) -> Result<Color> {
    Ok(match args.len() {
        1 => [channel(args[0].number()?); 3],
        3 => nums(args)?.map(channel),
        #[cfg(feature = "icc")]
        4 => colors::device_cmyk(nums(args)?)?,
        #[cfg(not(feature = "icc"))]
        4 => {
            let [c, m, y, k] = nums(args)?;
            [c, m, y].map(|v| channel(1. - (v + k).min(1.)))
        }
        _ => return Err(Error::Pdf("color")),
    })
}
impl Draw<'_> {
    fn execute(&mut self, streams: &[Id], resources: &Dict) -> Result<()> {
        self.execute_in(streams, resources, &mut parallel::Pool::default())
    }
    fn execute_in(
        &mut self,
        streams: &[Id],
        resources: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<()> {
        self.resource_scope(|draw| draw.read(streams, resources, pool))
    }
    // Los formularios pueden volver a usar un nombre de la página. Restaurar
    // la tabla del padre incluso si se cancela el flujo o falla un recurso.
    fn resource_scope(&mut self, run: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        #[cfg(feature = "fonts")]
        let parent = self.fonts.local.replace(Default::default());
        let result = run(self);
        #[cfg(feature = "fonts")]
        {
            self.fonts.local = parent;
        }
        self.settled(result)
    }
    fn read(&mut self, streams: &[Id], resources: &Dict, pool: &mut parallel::Pool) -> Result<()> {
        let level = self.visibility.len();
        let tolerant = self.tolerant();
        // Un EMC de más no puede quitar las marcas de quien llamó.
        let outer = tolerant.then(|| self.visibility.clone());
        let prior = std::mem::take(&mut self.bx_depth);
        let mut tail = std::sync::Arc::new(Vec::new());
        let mut args = Vec::new();
        for id in streams {
            let found = self.doc.object(*id).and_then(|obj| {
                let range = obj.stream.clone().ok_or(Error::Pdf("contenido"))?;
                Ok((obj, range))
            });
            let (obj, range) = match found {
                Ok(found) => found,
                Err(e) => {
                    self.forgive(Err(e))?;
                    continue;
                }
            };
            let mut received = 0;
            let max = self
                .doc
                .0
                .options
                .decoded_bytes
                .saturating_sub(self.stats.bytes_decoded);
            let mut failed = None;
            let dict = obj.value.dict()?;
            let workers = self.canvas.workers();
            let length = range.len();
            // Un contenido así no cabe en la lista que se conserva, y grabar su
            // principio retrasa el reparto.
            if length > LIST {
                self.recording = None;
            }
            let (producers, _space) = filters::producers(dict, self.doc, range.len(), workers);
            self.deferred.long = producers > 0;
            let share = std::sync::Arc::new(filters::Share::new(producers, workers));
            self.share = Some(share.clone());
            let _release = filters::Release(share.clone());
            let lanes = match share.shared() {
                true => workers,
                false => workers - producers,
            };
            pool.trim(lanes.saturating_sub(1));
            pool.share = share.shared().then(|| share.clone());
            let maximum = self.stats.max_workers;
            let result = self.with_spare_workers(share.most, |draw| {
                filters::content(
                    dict,
                    draw.doc,
                    (*id, range.clone()),
                    usize::try_from(max).unwrap_or(usize::MAX),
                    &share,
                    |part, busy| {
                        if (draw.cancelled)() {
                            failed = Some(Error::Cancelled);
                            return Err(centollo_syntax::Error::Incomplete);
                        }
                        if producers > 0 {
                            draw.canvas.set_threads(workers - busy);
                            draw.stats.max_workers = maximum.saturating_sub(busy).max(1);
                            if !share.shared() {
                                pool.park((workers - busy).saturating_sub(1));
                            }
                        }
                        draw.receive(part, &mut tail, &mut args, resources, pool)
                            .map(|added| received += added)
                            .map_err(|e| {
                                failed = Some(e);
                                centollo_syntax::Error::Incomplete
                            })
                    },
                )
                .map_err(Error::from)
            });
            if let Some(e) = failed {
                share.release();
                self.flow.abandon();
                return Err(e);
            }
            self.catch_up(&mut tail, &mut 0, &mut args, resources, pool)?;
            if result.is_err() {
                self.forgive(result)?;
                // Un flujo dañado se lee otra vez para añadir lo que quede por
                // delante del error, que el descompresor no llega a entregar.
                let doc = &self.doc.0;
                let max = usize::try_from(max).map_or(doc.options.surface_bytes, |max| {
                    max.min(doc.options.surface_bytes)
                });
                let source = doc.index.stream_data(&doc.bytes, *id, dict, range, max)?;
                let whole = self.doc.decode(dict, &source, max)?;
                for part in whole.get(received..).unwrap_or(&[]).chunks(64 << 10) {
                    let part = filters::Piece::Slice(part);
                    self.receive(part, &mut tail, &mut args, resources, pool)?;
                }
                self.catch_up(&mut tail, &mut 0, &mut args, resources, pool)?;
            }
            self.deferred.long = false;
            self.share = None;
            pool.share = None;
            pool.trim(3);
            pool.forget();
            // Los flujos de Contents se unen con un blanco en medio: «10» al
            // final de uno y «60» al principio del siguiente son dos números
            // (ISO 32000-2, 7.7.3.3). Sin resto pendiente no hace falta.
            if !tail.is_empty() {
                std::sync::Arc::make_mut(&mut tail).push(b'\n');
            }
        }
        self.feed(&tail, 0, &mut args, resources, true, pool)?;
        self.end_row(pool)?;
        // Lo que quede a medias termina con su flujo. Nunca quitar los niveles
        // heredados ni continuar una extracción con texto incompleto.
        if let Some(outer) = outer {
            self.visibility = outer;
            self.clip = None;
            self.bx_depth = 0;
            args.clear();
        } else if self.doc.0.preview && !self.extracting() {
            self.visibility.truncate(level);
        }
        if !args.is_empty()
            || self.clip.is_some()
            || self.bx_depth != 0
            || self.visibility.len() != level
        {
            return Err(Error::Pdf("contenido incompleto"));
        }
        self.bx_depth = prior;
        Ok(())
    }
    // Un bloque del decodificador puede partir un token. Lo que falte por leer
    // espera en `tail` y se une sin separación al bloque siguiente.
    fn receive(
        &mut self,
        part: filters::Piece<'_>,
        tail: &mut std::sync::Arc<Vec<u8>>,
        args: &mut Vec<Value>,
        resources: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<usize> {
        let (mut start, added) = part.append(std::sync::Arc::make_mut(tail));
        self.stats.bytes_decoded += added as u64;
        if self.follow(tail, &mut start, args, resources, pool)? {
            return Ok(added);
        }
        let consumed = self.feed(tail, start, args, resources, false, pool)?;
        std::sync::Arc::make_mut(tail).drain(..consumed);
        while tail.len() > 1 << 20 {
            if !self.tolerant() {
                return Err(Error::Limit("operando"));
            }
            // Lo que sigue pendiente empieza por algo sin cerrar. Todo el resto
            // se vuelve a leer, y eso cuenta en el límite de relectura.
            let mut cur = Cursor::new(tail);
            cur.pos = tail.len();
            self.repair_operand(&mut cur, 0, args, Error::Pdf("operando"))?;
            let mut read = cur.pos;
            read = self.feed(tail, read, args, resources, false, pool)?;
            std::sync::Arc::make_mut(tail).drain(..read);
        }
        Ok(added)
    }
    #[inline]
    fn step(&mut self) -> Result<()> {
        self.stats.operations += 1;
        if self.stats.operations > self.doc.0.options.operations {
            return Err(Error::Limit("operaciones"));
        }
        if self.stats.operations.is_multiple_of(64) && (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
    // Guardar el último token incompleto incluso si su prefijo ya es un número válido.
    fn feed(
        &mut self,
        data: &std::sync::Arc<Vec<u8>>,
        offset: usize,
        args: &mut Vec<Value>,
        res: &Dict,
        end: bool,
        pool: &mut parallel::Pool,
    ) -> Result<usize> {
        let _stage = stage(Stage::Interpret);
        let bytes = data.as_slice();
        let tolerant = self.tolerant();
        // Con datos de sobra detrás, un error de sintaxis no depende de lo que
        // falte por llegar.
        let settled = |cur: &Cursor| tolerant && cur.rest().len() > 64;
        let mut cur = Cursor::new(bytes);
        cur.pos = offset;
        let mut after_fill = false;
        let mut attempt_dots = 0;
        let mut attempt_lines = 0;
        let mut attempt = 0;
        let mut attempt_specks = 0;
        let mut after_stroke = false;
        loop {
            if self.series.is_some()
                || (after_fill || after_stroke)
                    && cur.rest().len() >= specks::LONG
                    && cur.pos >= attempt_specks
                    && args.is_empty()
                    && self.path.is_empty()
            {
                let used = self.specks(pool, data, cur.pos, (after_stroke, end))?;
                cur.pos += used;
                if self.series.is_some() {
                    return Ok(cur.pos);
                }
                if used > 0 {
                    continue;
                }
                attempt_specks = cur.pos + (specks::LONG >> 2);
            }
            if after_fill
                && self.plate.is_none()
                && cur.rest().len() >= geometry::SHORT
                && res.opt("ColorSpace").is_none_or(
                    |v| matches!(v,Value::Dict(spaces) if spaces.opt("DefaultRGB").is_none()),
                )
                && cur.pos >= attempt
                && args.is_empty()
                && self.path.is_empty()
                && self.recording.is_none()
            {
                self.settle()?;
                let batch = self.geometry(pool, data, cur.pos)?;
                cur.pos += batch.used;
                attempt = cur.pos + batch.wait;
                if batch.used > 0 {
                    // El final de un bloque es corto para repartirlo. Si la
                    // serie sigue, esperar al siguiente.
                    if !end && batch.wait == 0 && cur.rest().len() < geometry::TAIL {
                        self.flow.reached_the_end();
                        return Ok(cur.pos);
                    }
                    continue;
                }
            }
            let start = cur.pos;
            cur.skip();
            let Some(&c) = cur.rest().first() else {
                if !end && bytes[start..].contains(&b'%') {
                    return Ok(start);
                }
                return Ok(bytes.len());
            };
            let pos = cur.pos;
            if matches!(
                c,
                b'0'..=b'9' | b'+' | b'-' | b'.' | b'/' | b'(' | b'[' | b'<'
            ) {
                if args.len() >= 1024 {
                    return Err(Error::Limit("operandos"));
                }
                if let Some(n) = cur.short_number() {
                    args.push(Value::Num(n));
                    continue;
                }
                let val = match cur.operand() {
                    Ok(v) => v,
                    #[cfg(feature = "fonts")]
                    Err(centollo_syntax::Error::Invalid("número"))
                        if self.doc.0.preview && c == b'[' && !self.extracting() =>
                    {
                        let input = &bytes[pos..];
                        match recovery::text_array(input, self.state.text.spacing, end) {
                            Ok((array, used, repeated)) => {
                                // Contabilizar los Tc solo con el array completo.
                                for _ in 0..repeated {
                                    self.step()?;
                                }
                                cur.pos = pos + used;
                                array
                            }
                            Err(Error::Pdf(_)) if !end && input.len() < recovery::MAX_TJ => {
                                return Ok(pos);
                            }
                            Err(e) => {
                                self.repair_operand(&mut cur, pos, args, e)?;
                                continue;
                            }
                        }
                    }
                    Err(centollo_syntax::Error::Invalid("número"))
                        if self.doc.0.preview
                            && matches!(c, b'0'..=b'9' | b'+' | b'-' | b'.')
                            && cur.pos - pos <= 128 =>
                    {
                        // Algunos exportadores imprimen exponentes en el
                        // contenido. No aceptarlos en referencias ni índices.
                        let raw = &bytes[pos..cur.pos];
                        let number = std::str::from_utf8(raw)
                            .ok()
                            .filter(|s| s.contains(['e', 'E']))
                            .and_then(|s| s.parse::<f64>().ok())
                            .filter(|n| n.is_finite());
                        match number {
                            // En un tamaño de fuente, un exponente positivo
                            // ajeno a la sintaxis PDF puede magnificar una
                            // línea hasta tapar la página. Conservar su parte
                            // decimal, sin cambiar las coordenadas del dibujo.
                            Some(n) if matches!(args.as_slice(), [Value::Name(_)]) => {
                                let mut look = cur;
                                let op = look.word();
                                if !end && look.rest().is_empty() {
                                    return Ok(pos);
                                }
                                let prefix = raw
                                    .split(|b| matches!(b, b'e' | b'E'))
                                    .next()
                                    .unwrap_or(raw);
                                Value::Num(
                                    if op.ok() == Some(b"Tf")
                                        && let Ok(mantissa) = centollo_syntax::number(prefix)
                                        && n.abs() > mantissa.abs()
                                    {
                                        mantissa
                                    } else {
                                        n
                                    },
                                )
                            }
                            Some(n) => Value::Num(n),
                            None if raw == b"." => Value::Num(0.),
                            None if !end && !settled(&cur) => return Ok(pos),
                            None => {
                                self.repair_operand(&mut cur, pos, args, Error::Pdf("número"))?;
                                continue;
                            }
                        }
                    }
                    Err(centollo_syntax::Error::Invalid(e)) if settled(&cur) => {
                        self.repair_operand(&mut cur, pos, args, Error::Pdf(e))?;
                        continue;
                    }
                    Err(_) if !end => return Ok(pos),
                    Err(e) => {
                        self.repair_operand(&mut cur, pos, args, e.into())?;
                        continue;
                    }
                };
                if !end && cur.rest().is_empty() {
                    return Ok(pos);
                }
                args.push(val);
            } else {
                let word = match cur.word() {
                    Ok(word) => word,
                    // Un delimitador suelto no abre ningún operando.
                    Err(e) => {
                        self.forgive(Err(e.into()))?;
                        self.step()?;
                        cur.pos = pos + 1;
                        continue;
                    }
                };
                if !end && cur.rest().is_empty() {
                    return Ok(pos);
                }
                // Dos bloques de texto contiguos sin separador. Procesar
                // ambos operadores normalmente, con su coste y estado.
                let word = if word == b"ETBT" && self.doc.0.preview {
                    cur.pos -= 2;
                    &word[..2]
                } else {
                    word
                };
                #[cfg(feature = "fonts")]
                let word = if word == b"inf" && self.charproc == Some(false) && self.doc.0.preview {
                    if !end && bytes.len() - pos < 256 {
                        return Ok(pos);
                    }
                    match recovery::empty_glyph(&mut cur, args, end) {
                        Ok(()) => b"d1".as_slice(),
                        Err(e) => {
                            self.forgive(Err(e))?;
                            word
                        }
                    }
                } else {
                    word
                };
                self.step()?;
                if self.active.is_empty()
                    && let Some(l) = &mut self.recording
                    && !match l.record(word, args) {
                        Err(Error::Pdf(_)) if tolerant => false,
                        kept => kept?,
                    }
                {
                    self.recording = None;
                }
                if self.pure_fills && !forms::independent(word, args) {
                    self.pure_fills = false;
                }
                if word == b"BI" {
                    self.end_row(pool)?;
                    self.release(pool);
                    if self.recorded.is_some() {
                        return Err(Error::Unsupported("mosaico vectorial"));
                    }
                    let (dict, data) = match images::inline(&mut cur, self.doc, res, end) {
                        Ok(x) => x,
                        Err(_) if !end => return Ok(pos),
                        Err(e) => {
                            self.forgive(Err(e))?;
                            cur.pos = recovery::after_image(bytes, pos);
                            self.reread += cur.pos - pos;
                            args.clear();
                            continue;
                        }
                    };
                    if !end && cur.rest().is_empty() {
                        return Ok(pos);
                    }
                    if !self.extracting() && self.visible() {
                        self.canvas.set_composite(self.state.composite.clone())?;
                        let image = self.image(&dict, images::Input::Inline(data), res);
                        self.forgive(image)?;
                    }
                } else {
                    self.apply(pool, word, args, res)?;
                }
                after_fill = matches!(word, b"f" | b"F" | b"f*");
                after_stroke = word == b"S";
                args.clear();
                if word == b"c" && !self.extracting() && self.plate.is_none() {
                    let matrix = self.state.matrix;
                    while let Some([a, b, c, d, e, f]) = segments::cubic(&mut cur) {
                        self.step()?;
                        if self.active.is_empty()
                            && let Some(l) = &mut self.recording
                            && !l.cubic([a, b, c, d, e, f])?
                        {
                            self.recording = None;
                        }
                        let curve =
                            self.cubic(matrix.map([a, b]), matrix.map([c, d]), matrix.map([e, f]));
                        self.forgive(curve)?;
                    }
                }
                let specks = cur.rest().len() >= specks::LONG && cur.pos >= attempt_specks;
                if word == b"S" && !specks && cur.pos >= attempt_dots && cur.rest().len() >= 2048 {
                    let consumed = self.dots(pool, data, cur.pos)?;
                    cur.pos += consumed;
                    if consumed == 0 {
                        attempt_dots = cur.pos + 4096;
                    }
                }
                if self.plate.is_none()
                    && matches!(word, b"h" | b"re")
                    && cur.rest().len() >= 192 << 10
                    && cur.pos >= attempt_lines
                {
                    let read = match self.pieces(pool, data, cur.pos)? {
                        0 => self.segments(pool, data, cur.pos)?,
                        read => read,
                    };
                    cur.pos += read;
                    if read == 0 {
                        attempt_lines = cur.pos + (128 << 10)
                    }
                }
                #[cfg(feature = "fonts")]
                if word == b"ET" && cur.rest().len() >= 4096 {
                    cur.pos += self.labels(pool, data, cur.pos, res)?;
                }
            }
        }
    }
    /// Hilos entre los que se reparte un análisis. En un contenido que los
    /// comparte pueden ser todos, porque cada uno espera su sitio.
    fn lanes(&self) -> usize {
        match &self.share {
            Some(share) if share.shared() => share.all,
            _ => self.canvas.workers(),
        }
    }
    // Incluso un operador de texto puede acabar pintando una forma de
    // una fuente Type 3. Descontar los hilos en espera también en llamadas
    // anidadas y restaurar el cupo al volver, incluso tras un error.
    fn with_spare_workers<T>(
        &mut self,
        busy: usize,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if busy == 0 {
            return f(self);
        }
        let workers = self.canvas.workers();
        let maximum = self.stats.max_workers;
        debug_assert!(busy < workers);
        self.canvas.set_threads(workers - busy);
        self.stats.max_workers = maximum.saturating_sub(busy).max(1);
        let result = f(self);
        self.stats.max_workers = maximum;
        self.canvas.set_threads(workers);
        result
    }
    fn visible(&self) -> bool {
        self.visibility.last().copied().unwrap_or(true)
    }
    fn operator(&mut self, op: &[u8], a: &[Value], res: &Dict) -> Result<()> {
        // Sin efecto en un contenido que solo aporta la forma (ISO 32000-2,
        // 8.6.8).
        if self.state.colorless
            && matches!(
                op,
                b"CS"
                    | b"cs"
                    | b"SC"
                    | b"SCN"
                    | b"sc"
                    | b"scn"
                    | b"G"
                    | b"g"
                    | b"RG"
                    | b"rg"
                    | b"K"
                    | b"k"
                    | b"ri"
                    | b"sh"
            )
        {
            return Ok(());
        }
        if let Some(plate) = self.plate.as_mut()
            && plate.process(self.doc, &mut self.state, op, a, res)?
        {
            return Ok(());
        }
        #[cfg(feature = "fonts")]
        if self.fonts.extracted.is_some()
            && matches!(
                op,
                b"m" | b"l"
                    | b"re"
                    | b"h"
                    | b"c"
                    | b"v"
                    | b"y"
                    | b"f"
                    | b"F"
                    | b"f*"
                    | b"B"
                    | b"B*"
                    | b"b"
                    | b"b*"
                    | b"n"
                    | b"S"
                    | b"s"
                    | b"W"
                    | b"W*"
                    | b"sh"
            )
        {
            return Ok(());
        }
        let visible = self.visible();
        if !visible && matches!(op, b"sh" | b"Do") {
            return Ok(());
        }
        if self.recorded.is_some()
            && !matches!(
                op,
                b"q" | b"Q"
                    | b"cm"
                    | b"rg"
                    | b"g"
                    | b"k"
                    | b"sc"
                    | b"scn"
                    | b"cs"
                    | b"RG"
                    | b"G"
                    | b"K"
                    | b"SC"
                    | b"SCN"
                    | b"CS"
                    | b"re"
                    | b"m"
                    | b"l"
                    | b"h"
                    | b"w"
                    | b"f"
                    | b"F"
                    | b"s"
                    | b"S"
            )
        {
            return Err(Error::Unsupported("mosaico vectorial"));
        }
        let m = self.state.matrix;
        if matches!(
            op,
            b"Do"
                | b"sh"
                | b"f"
                | b"F"
                | b"f*"
                | b"B"
                | b"B*"
                | b"b"
                | b"b*"
                | b"Tj"
                | b"TJ"
                | b"'"
                | b"\""
        ) {
            let composite = self.state.composite.clone();
            // La sobreimpresión depende del color actual. No afecta a imágenes,
            // formularios ni sombreados, que traen los suyos.
            #[cfg(feature = "icc")]
            if !matches!(op, b"Do" | b"sh") {
                self.print_ink(false);
                if matches!(op, b"B" | b"B*" | b"b" | b"b*") {
                    self.print_ink(true);
                }
            }
            self.canvas.set_composite(if matches!(op, b"Do" | b"sh") {
                composite
            } else {
                self.state.overprint.composite(composite, false)
            })?
        }
        #[cfg(feature = "fonts")]
        if self.charproc == Some(false) {
            match op {
                b"d0" => {
                    nums::<2>(a)?;
                }
                b"d1" => {
                    nums::<6>(a)?;
                    self.state.colorless = true;
                }
                // Sin sus métricas el glifo se dibuja con sus propios colores.
                _ if self.tolerant() => {
                    self.charproc = Some(true);
                    return self.operator(op, a, res);
                }
                _ => return Err(Error::Pdf("operador inicial Type 3")),
            }
            self.charproc = Some(true);
            return Ok(());
        }
        match op {
            b"q" => {
                if self.stack.len() >= 512 {
                    return Err(Error::Limit("estado gráfico"));
                }
                self.stack
                    .push((self.state.clone(), self.canvas.snapshot_clip()))
            }
            b"Q" => {
                // Un Q de más no puede restaurar el estado de quien llamó
                // al formulario. Cada flujo anidado tiene su propia pila.
                if let Some((s, c)) = self.stack.pop() {
                    self.state = s;
                    self.canvas.restore_clip(c)?
                } else if !self.doc.0.preview {
                    return Err(Error::Pdf("Q sin q"));
                }
            }
            b"cm" => self.state.matrix = m.concat(Matrix(nums(a)?)),
            b"scn" | b"SCN" if matches!(a.last(), Some(Value::Name(_))) => {
                let stroke = op == b"SCN";
                let (name, args) = a.split_last().ok_or(Error::Pdf("patrón"))?;
                let patterns = self.memory.resolve(self.doc, res.req("Pattern")?)?;
                let pattern = patterns
                    .dict()?
                    .get(name.name()?)
                    .ok_or(Error::Pdf("patrón"))?;
                let mut pattern = patterns::Pattern::new(pattern, self.base);
                let space = if stroke {
                    self.state.stroke_space.clone()
                } else {
                    self.state.fill_space.clone()
                };
                let channels = space.as_ref().and_then(colors::Space::pattern_channels);
                // Un patrón con color propio no usa el espacio que lo acompaña.
                let colored = channels.is_some()
                    && (args.is_empty() || self.tolerant())
                    && pattern.colored(self.doc)?;
                if !colored && args.len() != channels.unwrap_or(0) {
                    return Err(Error::Pdf("componentes del patrón"));
                }
                if channels.is_some() && !colored {
                    pattern.stencil = true;
                    if self.recorded.is_some() {
                        return Err(patterns::FALLBACK);
                    }
                    let value = pattern.value(self.doc)?;
                    let dict = value.dict()?;
                    if dict.req("PatternType")?.uint()? != 1 || dict.req("PaintType")?.uint()? != 2
                    {
                        return Err(Error::Pdf("tipo de pintura del patrón"));
                    }
                    let color = colors::paint(
                        space.as_ref().map_or(&None, colors::Space::underlying),
                        args,
                        self.stats,
                        self.doc.0.options.calculations,
                    )?;
                    if stroke {
                        self.state.stroke = color;
                    } else {
                        self.state.fill = color;
                    }
                }
                if stroke {
                    self.state.stroke_pattern = Some(pattern);
                } else {
                    self.state.pattern = Some(pattern);
                }
            }
            // Una selección vacía conserva el color del espacio actual.
            b"SC" | b"SCN" | b"sc" | b"scn" if self.doc.0.preview && a.is_empty() => {}
            b"rg" | b"g" | b"k" | b"sc" | b"scn" => {
                if !matches!(op, b"sc" | b"scn") {
                    self.state.fill_space = if res.opt("ColorSpace").is_some() {
                        let key: &[u8] = match op {
                            b"g" | b"G" => b"DeviceGray",
                            b"rg" | b"RG" => b"DeviceRGB",
                            _ => b"DeviceCMYK",
                        };
                        colors::select(self.doc, res, key, self.stats, &mut self.last_profile)?.0
                    } else {
                        None
                    };
                }
                self.state.overprint.fill_ink =
                    layers::ProcessInk::select(a, &self.state.fill_space)?;
                self.state.overprint.fill_black =
                    self.state.fill_space.is_none() && a.len() == 4 && a[3].number()? >= 1.;
                self.state.fill =
                    self.state
                        .ink_color(false, a, self.stats, self.doc.0.options.calculations)?;
                self.state.pattern = None
            }
            b"RG" | b"G" | b"K" | b"SC" | b"SCN" => {
                if !matches!(op, b"SC" | b"SCN") {
                    self.state.stroke_space = if res.opt("ColorSpace").is_some() {
                        let key: &[u8] = match op {
                            b"g" | b"G" => b"DeviceGray",
                            b"rg" | b"RG" => b"DeviceRGB",
                            _ => b"DeviceCMYK",
                        };
                        colors::select(self.doc, res, key, self.stats, &mut self.last_profile)?.0
                    } else {
                        None
                    };
                }
                self.state.overprint.stroke_ink =
                    layers::ProcessInk::select(a, &self.state.stroke_space)?;
                self.state.overprint.stroke_black =
                    self.state.stroke_space.is_none() && a.len() == 4 && a[3].number()? >= 1.;
                self.state.stroke =
                    self.state
                        .ink_color(true, a, self.stats, self.doc.0.options.calculations)?;
                self.state.stroke_pattern = None;
            }
            b"cs" | b"CS" => {
                let key = only(a)?.name()?;
                let (space, c, black_ink) = if key == b"Pattern" {
                    (None, [0.; 3], false)
                } else {
                    colors::select(self.doc, res, key, self.stats, &mut self.last_profile)?
                };
                #[cfg(feature = "icc")]
                {
                    self.state.icc_samples[usize::from(op == b"CS")] = [0; 4];
                }
                #[cfg(feature = "icc")]
                let c = match &space {
                    Some(s) => s.initial(self.state.intent, c)?,
                    None => c,
                };
                if op == b"cs" {
                    self.state.pattern = None;
                    self.state.fill_space = space;
                    self.state.overprint.fill_ink = self
                        .state
                        .fill_space
                        .as_ref()
                        .and_then(|s| s.process(None))
                        .map(layers::ProcessInk::Color);
                    self.state.overprint.fill_black = black_ink;
                    self.state.fill = c;
                } else {
                    self.state.stroke_pattern = None;
                    self.state.stroke_space = space;
                    self.state.overprint.stroke_ink = self
                        .state
                        .stroke_space
                        .as_ref()
                        .and_then(|s| s.process(None))
                        .map(layers::ProcessInk::Color);
                    self.state.overprint.stroke_black = black_ink;
                    self.state.stroke = c;
                }
            }
            b"m" => self.path.begin(m.map(nums(a)?))?,
            b"l" => self.path.line(m.map(nums(a)?))?,
            b"c" => {
                let [i, j, k, l, x, y] = nums(a)?;
                self.cubic(m.map([i, j]), m.map([k, l]), m.map([x, y]))?
            }
            b"v" => {
                let [i, j, x, y] = nums(a)?;
                self.cubic(self.path.current()?, m.map([i, j]), m.map([x, y]))?
            }
            b"y" => {
                let [i, j, x, y] = nums(a)?;
                let p = m.map([x, y]);
                self.cubic(m.map([i, j]), p, p)?
            }
            b"h" => self.path.close()?,
            b"re" => self.path.rect(m, nums(a)?)?,
            b"W" | b"W*" => self.clip = Some(op == b"W*"),
            b"w" => self.line_width(only(a)?.number()?),
            b"J" => {
                self.state.cap = only(a)?
                    .uint()?
                    .try_into()
                    .map_err(|_| Error::Pdf("extremos"))?
            }
            b"j" => {
                self.state.join = only(a)?
                    .uint()?
                    .try_into()
                    .map_err(|_| Error::Pdf("uniones"))?
            }
            b"M" => self.state.miter = only(a)?.number()?,
            b"d" => {
                let [dash, phase] = a else {
                    return Err(Error::Pdf("guiones"));
                };
                let dash = dash.array()?;
                if dash.len() > 4096 {
                    return Err(Error::Limit("guiones"));
                }
                self.state.dash = dash
                    .iter()
                    .map(Value::number)
                    .collect::<std::result::Result<_, _>>()?;
                self.state.phase = phase.number()?;
            }
            b"n" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" => {
                if matches!(op, b"s" | b"b" | b"b*") {
                    self.path.close()?
                }
                if self.recorded.is_some() {
                    if self
                        .state
                        .fill_space
                        .as_ref()
                        .is_some_and(colors::Space::non_marking)
                        || self
                            .state
                            .stroke_space
                            .as_ref()
                            .is_some_and(colors::Space::non_marking)
                    {
                        return Err(patterns::FALLBACK);
                    }
                    return self.record(op);
                }
                let state = &self.state;
                let fill = visible
                    && !matches!(op, b"n" | b"S" | b"s")
                    && !state
                        .fill_space
                        .as_ref()
                        .is_some_and(colors::Space::non_marking);
                let stroke = visible && !matches!(op, b"n" | b"f" | b"F" | b"f*");
                let combined = fill
                    && stroke
                    && state.stroke_opacity < 1.
                    && !state.composite.alpha_is_shape
                    && state.pattern.is_none()
                    && state.stroke_pattern.is_none()
                    && self.plate.is_none()
                    && !state
                        .stroke_space
                        .as_ref()
                        .is_some_and(colors::Space::non_marking)
                    && state
                        .overprint
                        .composite(state.composite.clone(), true)
                        .blend
                        == state
                            .overprint
                            .composite(state.composite.clone(), false)
                            .blend;
                if combined {
                    let _stage = stage(Stage::Stroke);
                    self.canvas.fill_stroke(
                        &self.path,
                        state
                            .overprint
                            .ink(state.fill, state.composite.blend, false),
                        op.ends_with(b"*"),
                        state
                            .overprint
                            .ink(state.stroke, state.composite.blend, true),
                        state.stroke_opacity,
                        &state.stroke_style(),
                    )?;
                }
                if fill && !combined {
                    if self.state.pattern.is_none()
                        && self.plate.as_ref().is_some_and(|p| p.omit(false))
                    {
                        // Una tinta ajena con sobreimpresión conserva el fondo.
                    } else if let Some(pattern) = self.state.pattern.clone() {
                        self.pattern(&pattern, op.ends_with(b"*"))?
                    } else {
                        let _stage = stage(Stage::Fill);
                        // Al llegar al relleno de una trama larga pueden haber
                        // terminado los productores. Tomar solo los puestos libres
                        // y devolverlos incluso si se cancela el dibujo.
                        let workers = self.canvas.workers();
                        let seat = self
                            .share
                            .as_ref()
                            .filter(|share| share.shared() && self.path.bytes() >= 1 << 20)
                            .map(|share| share.claim());
                        if let Some(seat) = &seat {
                            self.canvas.set_threads(1 + seat.1);
                        }
                        let painted = self.canvas.fill_ink_with_cancel(
                            &self.path,
                            self.state.overprint.ink(
                                self.state.fill,
                                self.state.composite.blend,
                                false,
                            ),
                            op.ends_with(b"*"),
                            self.cancelled.as_ref(),
                        );
                        if seat.is_some() {
                            self.canvas.set_threads(workers);
                        }
                        painted?
                    }
                }
                if stroke && !combined {
                    self.stroke()?
                }
                if let Some(odd) = self.clip.take() {
                    let _stage = stage(Stage::Clip);
                    self.canvas.clip(&self.path, odd)?
                }
                self.path.clear()
            }
            b"Do" => {
                // En algunas celdas y formularios el productor dejó la
                // categoría XObject solo en los recursos de la página.
                let table = res
                    .opt("XObject")
                    .or(self.page_objects)
                    .ok_or(Error::Pdf("XObject"))?;
                let objects = self.memory.resolve(self.doc, table)?;
                let id = objects
                    .dict()?
                    .get(only(a)?.name()?)
                    .ok_or(Error::Pdf("XObject"))?
                    .id()?;
                let object = self.memory.object(self.doc, id)?;
                let d = object.value.dict()?;
                if !self.doc.object_visible(d)? {
                    return Ok(());
                }
                match d.req("Subtype")?.name()? {
                    #[cfg(feature = "fonts")]
                    b"Image" if self.fonts.extracted.is_some() => {
                        let long = ["Width", "Height"]
                            .into_iter()
                            .filter_map(|k| d.opt(k)?.uint().ok())
                            .max()
                            .unwrap_or(0);
                        if visible && long >= 128 {
                            let [a, b, c, d, _, _] = m.0;
                            self.fonts.image_area += (a * d - b * c).abs();
                        }
                    }
                    b"Image" => {
                        // Sin dimensiones no hay una cuadrícula que decodificar.
                        // Una referencia indirecta sí puede ser una dimensión.
                        if self.doc.0.preview
                            && ["Width", "Height"]
                                .iter()
                                .all(|k| !matches!(d.opt(k), Some(Value::Num(_) | Value::Ref(_))))
                        {
                            return Ok(());
                        }
                        self.once(Some(id), |draw| {
                            let stream = object.stream.clone().ok_or(Error::Pdf("imagen"))?;
                            draw.image(d, images::Input::Object(id, stream), res)
                        })?
                    }
                    b"Form"
                        if self.doc.0.preview
                            && object.stream.is_none()
                            && d.opt("Length").is_none() =>
                    {
                        return Ok(());
                    }
                    b"Form" => {
                        if self.doc.0.preview && !self.extracting() {
                            // Un formulario que vuelve a llamar a un antecesor
                            // conserva lo demás que dibuja.
                            if self.active.contains(&id) && self.tolerant() {
                                self.stats.recovered += 1;
                                return Ok(());
                            }
                            if let Some(bounds) = d.opt("BBox") {
                                let mut empty = false;
                                self.once(Some(id), |_| {
                                    let [x, y, a, b] = bounds.rectangle()?;
                                    empty = x == a || y == b;
                                    Ok(())
                                })?;
                                if empty {
                                    return Ok(());
                                }
                            }
                        }
                        if self.memory.is_broken(id) && self.tolerant() {
                            self.stats.recovered += 1;
                            return Ok(());
                        }
                        if d.opt("Group").is_some() && !self.extracting() {
                            let mut done = false;
                            self.once(Some(id), |draw| {
                                done = draw.draw_group(id, d, res)?;
                                Ok(())
                            })?;
                            if done {
                                return Ok(());
                            }
                        }
                        if self.active.len() >= 32 || !self.active.insert(id) {
                            return Err(Error::Limit("formularios"));
                        }
                        let nested = if let Some(v) = d.opt("Resources") {
                            Some(self.memory.resolve(self.doc, v)?)
                        } else {
                            None
                        };
                        let res = if let Some(v) = &nested {
                            v.dict()?
                        } else {
                            res
                        };
                        let saved = self.state.clone();
                        let stack = std::mem::take(&mut self.stack);
                        let path = std::mem::take(&mut self.path);
                        let clip = self.clip.take();
                        let prev = self.canvas.save_clip();
                        let parent = self.base;
                        let drawn = self.form_content(id, d, res);
                        self.base = parent;
                        self.canvas.restore_clip(prev)?;
                        self.path = path;
                        self.clip = clip;
                        self.stack = stack;
                        self.state = saved;
                        self.active.remove(&id);
                        drawn?
                    }
                    _ => return Err(Error::Unsupported("XObject")),
                }
            }
            b"ri" => self.state.set_intent(only(a)?.name()?)?,
            b"i" | b"MP" | b"DP" => {}
            b"BDC" | b"BMC" => {
                let tag = a.first().ok_or(Error::Pdf("marca de contenido"))?;
                let name = match tag {
                    Value::Num(_) if self.doc.0.preview && !self.extracting() => b"".as_slice(),
                    _ => tag.name()?,
                };
                if self.visibility.len() >= 256 {
                    return Err(Error::Limit("marcas de contenido"));
                }
                let enabled = if name == b"OC" && visible {
                    // Sin una propiedad válida es una marca como las demás.
                    match a.get(1) {
                        Some(Value::Name(key)) => match res.opt("Properties") {
                            Some(v) => self
                                .doc
                                .resolve(v)?
                                .dict()?
                                .get(key)
                                .map_or(Ok(true), |v| self.doc.property_visible(v))?,
                            None => true,
                        },
                        Some(property) => self.doc.property_visible(property)?,
                        None => true,
                    }
                } else {
                    visible
                };
                self.visibility.push(enabled);
                #[cfg(feature = "fonts")]
                if self.extracting() {
                    if self.fonts.marked.len() >= 256 {
                        return Err(Error::Limit("marcas de contenido"));
                    }
                    let named;
                    let props = match a.get(1) {
                        Some(Value::Dict(d)) => Some(d),
                        Some(Value::Name(key)) if enabled && name != b"OC" => {
                            let dict = self.doc.resolve(res.req("Properties")?)?;
                            named = self.doc.resolve(
                                dict.dict()?
                                    .get(key)
                                    .ok_or(Error::Pdf("propiedades de texto"))?,
                            )?;
                            Some(named.dict()?)
                        }
                        _ => None,
                    };
                    let replacement = props
                        .and_then(|d| d.opt("ActualText"))
                        .map(|v| super::interactive::string(&self.doc.resolve(v)?))
                        .transpose()?
                        .map(super::text::Replacement::new);
                    if name == b"ReversedChars" {
                        self.fonts
                            .reverse_depth
                            .get_or_insert(self.fonts.marked.len());
                    }
                    self.fonts.marked.push(replacement)
                }
            }
            b"EMC" => {
                if self.doc.0.preview && self.visibility.is_empty() {
                    return Ok(());
                }
                #[cfg(feature = "fonts")]
                if self.extracting() {
                    self.fonts.marked.pop().ok_or(Error::Pdf("EMC"))?;
                    if self.fonts.reverse_depth == Some(self.fonts.marked.len()) {
                        self.fonts.reverse_depth = None;
                    }
                }
                self.visibility.pop().ok_or(Error::Pdf("EMC"))?;
            }
            #[cfg(not(feature = "fonts"))]
            b"BT" | b"ET" => return Err(Error::Unsupported("texto")),
            #[cfg(feature = "fonts")]
            b"BT" | b"ET" | b"Tf" | b"Td" | b"TD" | b"Tm" | b"Tj" | b"TJ" | b"T*" | b"Tw"
            | b"Tc" | b"Ts" | b"Tz" | b"Tr" | b"TL" | b"'" | b"\"" => {
                let recover = self.doc.0.preview && !self.extracting();
                let t = &mut self.state.text;
                match op {
                    b"BT" => {
                        t.line = Matrix::default();
                        t.cursor = t.line;
                        t.open = true
                    }
                    b"ET" => {
                        t.open = false;
                        self.fonts.end(self.canvas)?;
                        if visible && let Some(s) = &mut self.fonts.extracted {
                            s.content.push('\n')
                        }
                    }
                    // Un tamaño suelto no selecciona ni sustituye una fuente.
                    b"Tf" if recover && matches!(a, [Value::Num(_)]) => {}
                    b"Tf" => {
                        let [font, size] = a else {
                            return Err(Error::Pdf("Tf"));
                        };
                        t.size = size.number()?;
                        t.font = Some(self.fonts.select(self.doc, res, font.name()?)?);
                    }
                    b"Td" | b"TD" => {
                        let [x, y] = nums(a)?;
                        if op == b"TD" {
                            t.lead = -y
                        }
                        t.next(x, y)
                    }
                    b"Tm" => {
                        t.line = Matrix(nums(a)?);
                        t.cursor = t.line
                    }
                    b"T*" => t.next(0., -t.lead),
                    b"Tw" => t.word = only(a)?.number()?,
                    b"Tc" => t.spacing = only(a)?.number()?,
                    b"Ts" => t.rise = only(a)?.number()?,
                    b"Tz" => t.horizontal = only(a)?.number()? / 100.,
                    b"Tr" => t.mode = only(a)?.uint()?,
                    b"TL" => t.lead = only(a)?.number()?,
                    _ => {
                        if op == b"'" || op == b"\"" {
                            t.next(0., -t.lead)
                        }
                        let value = if op == b"\"" {
                            let [word, spacing, value] = a else {
                                return Err(Error::Pdf("espaciado"));
                            };
                            t.word = word.number()?;
                            t.spacing = spacing.number()?;
                            value
                        } else {
                            only(a)?
                        };
                        // Un TJ de ajustes sin glifos puede preceder a la
                        // primera fuente. Sin tamaño no aporta avance ni tinta.
                        if recover
                            && t.font.is_none()
                            && t.size == 0.
                            && matches!(value, Value::Array(items) if items.iter().all(|v|matches!(v,Value::Num(_))))
                        {
                            return Ok(());
                        }
                        let saved_mode = t.mode;
                        // Conservar el avance y el recorte aunque no se deposite tinta.
                        if self.plate.as_ref().is_some_and(|p| p.omit(false))
                            || self
                                .state
                                .fill_space
                                .as_ref()
                                .is_some_and(colors::Space::non_marking)
                        {
                            t.mode = match saved_mode {
                                0 | 4 => saved_mode + 3,
                                2 | 6 => saved_mode - 1,
                                _ => saved_mode,
                            };
                        }
                        if let Some(font) =
                            t.font.and_then(|id| self.fonts.programs.get(&id)).cloned()
                        {
                            t.mode = saved_mode;
                            if self.plate.is_some() {
                                return Err(Error::Unsupported("Type3 en plancha"));
                            }
                            return self.show_programs(&font, value, res);
                        }
                        // Pedir los contornos sin depositar el relleno plano.
                        // El modo de trazo también conserva el recorte de texto.
                        let fill_pattern = self
                            .state
                            .pattern
                            .clone()
                            .filter(|_| visible && t.mode.is_multiple_of(2) && t.mode <= 6);
                        let stroke = visible && matches!(t.mode, 1 | 2 | 5 | 6);
                        if fill_pattern.is_some() {
                            t.mode = (t.mode & 4) | 1;
                        }
                        let show = stage(Stage::Text);
                        let shown = self.fonts.show(
                            t,
                            value,
                            m,
                            self.state.overprint.ink(
                                self.state.fill,
                                self.state.composite.blend,
                                false,
                            ),
                            self.canvas,
                            visible,
                        );
                        show.end();
                        t.mode = saved_mode;
                        shown?;
                        if fill_pattern.is_some() || stroke {
                            let glyphs = self.fonts.take_path();
                            if glyphs.current().is_ok() {
                                let saved = std::mem::replace(&mut self.path, glyphs);
                                if let Some(pattern) = fill_pattern {
                                    self.pattern(&pattern, false)?;
                                }
                                if stroke {
                                    self.stroke()?;
                                }
                                self.path = saved;
                            }
                        }
                    }
                }
            }
            b"sh" => {
                let objects = self.memory.resolve(self.doc, res.req("Shading")?)?;
                let v = objects
                    .dict()?
                    .get(only(a)?.name()?)
                    .ok_or(Error::Pdf("sombreado"))?;
                self.paint_shading(v, m, false)?
            }
            #[cfg(feature = "fonts")]
            b"gs" if self.extracting() => self.extracted_state(res, only(a)?.name()?)?,
            b"gs" => {
                let name = only(a)?.name()?;
                if res.opt("ExtGState").is_some() || !self.doc.0.preview {
                    self.external(res, name)?;
                } else {
                    self.stats.recovered += 1;
                }
            }
            b"BX" => self.bx_depth += 1,
            b"EX" => {
                self.bx_depth = self
                    .bx_depth
                    .checked_sub(1)
                    .ok_or(Error::Pdf("EX sin BX"))?
            }
            _ if self.bx_depth != 0 => {}
            // En vista previa tolerar una palabra suelta sin operandos.
            // No aplicar esta recuperación a delimitadores ni a datos binarios.
            _ if self.doc.0.preview
                && !self.extracting()
                && a.is_empty()
                && op.len() <= 32
                && op.iter().all(u8::is_ascii_alphabetic) =>
            {
                self.stats.recovered += 1;
            }
            // Otra basura entre operadores se salta, pero se cuenta.
            _ if self.tolerant() => self.stats.recovered += 1,
            _ => return Err(Error::Unsupported("operador de contenido")),
        }
        Ok(())
    }
    /// Contenido de un formulario, dentro del estado que guarda quien lo pinta.
    fn form_content(&mut self, id: Id, d: &Dict, res: &Dict) -> Result<()> {
        if let Some(v) = d.opt("Matrix") {
            self.state.matrix = self.state.matrix.concat(Matrix(v.numbers()?))
        }
        // En una vista sin BBox se conserva el recorte padre.
        if d.opt("BBox").is_some() || !self.doc.0.preview {
            let [x, y, a, b] = d.req("BBox")?.rectangle()?;
            self.path.rect(self.state.matrix, [x, y, a - x, b - y])?;
            self.canvas.clip(&self.path, false)?;
            self.path.clear();
        }
        self.base = self.state.matrix;
        if let Some(mut parent_plate) = self.plate.take() {
            self.plate = Some(parent_plate.child());
            self.execute(&[id], res)?;
            parent_plate.include(self.plate.as_ref().unwrap());
            self.plate = Some(parent_plate);
            return Ok(());
        }
        self.form(id, res)
    }
    fn line_width(&mut self, width: f64) {
        self.state.width = if self.doc.0.preview {
            width.abs()
        } else {
            width
        };
    }
    fn extracting(&self) -> bool {
        #[cfg(feature = "fonts")]
        {
            self.fonts.extracted.is_some()
        }
        #[cfg(not(feature = "fonts"))]
        {
            false
        }
    }
    fn paint_shading(&mut self, v: &Value, m: Matrix, pattern: bool) -> Result<()> {
        let value = self.doc.resolve(v)?;
        let dict = value.dict()?;
        let space = self.shading_space(dict)?;
        if space.as_ref().is_some_and(colors::Space::non_marking) {
            return Ok(());
        }
        // Las mallas se reutilizan con distintos recortes. Las funciones y
        // los degradados solo necesitan las muestras del recorte actual.
        let kind = dict.req("ShadingType")?.uint()?;
        // Una malla sin bits para coordenadas ni componentes no puede
        // describir ningún vértice. No intentar leer el flujo sin avanzar.
        if self.doc.0.preview
            && !pattern
            && matches!(kind, 4..=7)
            && dict.opt("BitsPerCoordinate") == Some(&Value::Num(0.))
            && dict.opt("BitsPerComponent") == Some(&Value::Num(0.))
        {
            return Ok(());
        }
        let bounds = if matches!(kind, 1..=3) {
            let Some(bounds) = self.canvas.clip_bounds() else {
                return Ok(());
            };
            bounds
        } else {
            let (w, h) = self.canvas.dimensions();
            [0, 0, w, h]
        };
        let px = match self.shading(v, space.as_ref(), m, bounds) {
            Err(Error::Pdf("dimensiones de función"))
                if self.doc.0.preview && !pattern && matches!(kind, 1..=3) =>
            {
                return Ok(());
            }
            result => result?,
        };
        let area = dict.opt("BBox").map(Value::numbers).transpose()?;
        // El operador sh ignora Background. La misma malla puede estar en
        // caché y usarse con ambos métodos de pintado.
        let background = if pattern {
            super::shade::background(self.doc, v, space.as_ref())?
        } else {
            None
        };
        let _stage = stage(Stage::Compose);
        let prior = self.canvas.save_clip();
        let mut inside = None;
        if let Some([x, y, a, b]) = area {
            // La caja limita el sombreado, pero no el fondo del patrón.
            let (l, r, t, k) = (x.min(a), x.max(a), y.min(b), y.max(b));
            if background.is_some() {
                let inverse = m.inverse().ok_or(Error::Pdf("matriz de sombreado"))?;
                inside = Some((inverse, l..=r, t..=k));
            } else {
                let mut path = Path::default();
                path.rect(m, [l, t, r - l, k - t])?;
                self.canvas.clip(&path, false)?;
            }
        }
        if background.is_none() && inside.is_none() {
            self.canvas.place(bounds, &px);
            self.canvas.restore_clip(prior)?;
            return Ok(());
        }
        let [left, top, right, _] = bounds;
        self.canvas.shade_lines(
            bounds,
            |y| {
                (
                    (y as usize - top) * (right - left),
                    inside.as_ref().map(|_| y),
                )
            },
            |&(row, y), x| {
                let color = px[row + (x as usize - left)];
                let shown = inside.as_ref().is_none_or(|(inverse, columns, rows)| {
                    let [x, y] = inverse.map([x, y.unwrap()]);
                    columns.contains(&x) && rows.contains(&y)
                });
                if color[3] == 0 || !shown {
                    background
                } else {
                    Some(color)
                }
            },
        );
        self.canvas.restore_clip(prior)?;
        Ok(())
    }
    fn cubic(&mut self, a: [f64; 2], b: [f64; 2], end: [f64; 2]) -> Result<()> {
        if self.recorded.is_some() {
            self.path.cubic(a, b, end)?;
        } else {
            self.path.cubic_in(self.canvas, a, b, end)?;
        }
        Ok(())
    }
    fn stencil_matrix(&self, d: &Dict) -> Result<Matrix> {
        let m = self.state.matrix;
        // En Type 3 los bordes de la máscara pertenecen al glifo. Expandir
        // cada letra a píxeles enteros engrosaría el texto independientemente
        // de su avance y de la posición fraccionaria de la línea base.
        #[cfg(feature = "fonts")]
        if self.charproc.is_some() {
            return Ok(m);
        }
        if d.opt("Interpolate") == Some(&Value::Bool(true))
            || self.canvas.outside(m, [0., 0., 1., 1.])
        {
            return Ok(m);
        }
        Ok(images::stencil_grid(
            m,
            self.doc.resolve(d.req("Width")?)?.uint()?,
            self.doc.resolve(d.req("Height")?)?.uint()?,
        ))
    }

    fn image(&mut self, d: &Dict, input: images::Input, res: &Dict) -> Result<()> {
        if self.plate.is_some() {
            return self.plate_image(d, input, res);
        }
        let stencil = d.opt("ImageMask") == Some(&Value::Bool(true));
        if !stencil && self.state.colorless {
            return Ok(());
        }
        let blank = |s: &colors::Space| s.non_marking();
        if stencil && self.state.fill_space.as_ref().is_some_and(blank) {
            return Ok(());
        }
        let matrix = if stencil {
            self.stencil_matrix(d)?
        } else {
            self.state.matrix
        };
        let pattern = self.state.pattern.clone().filter(|_| stencil);
        let Some(pattern) = pattern else {
            // La máscara suave propia de la imagen sustituye a la del
            // estado gráfico solo mientras se pinta esta imagen (8.9.5).
            let replace_mask = self.state.composite.mask.is_some()
                && matches!(d.opt("SMask"), Some(Value::Ref(_)));
            if replace_mask {
                self.canvas.set_composite(centollo_raster::Composite {
                    mask: None,
                    ..self.state.composite.clone()
                })?;
            }
            let result = images::draw(
                self.doc,
                self.canvas,
                d,
                input,
                (matrix, self.state.fill, self.state.intent),
                self.cancelled,
                (self.stats, &mut self.images, &mut self.last_profile),
            );
            if replace_mask {
                self.canvas.set_composite(self.state.composite.clone())?;
            }
            return result;
        };
        // La máscara es un molde por el que pasa el patrón (8.9.6.2).
        let (w, h) = self.canvas.dimensions();
        let charge = self.doc.reserve(w.saturating_mul(h).saturating_mul(6))?;
        let mut mold = Canvas::isolated(w, h, 1, self.doc.0.options.surface_bytes)?;
        mold.set_threads(self.stats.max_workers);
        images::draw(
            self.doc,
            &mut mold,
            d,
            input,
            (matrix, [0.; 3], self.state.intent),
            self.cancelled,
            (self.stats, &mut self.images, &mut self.last_profile),
        )?;
        let mold = mold.rgba().iter().map(|p| p[3]).collect();
        let saved = self.state.composite.mask.clone();
        self.state.composite.mask = layers::product(&saved, &Some(std::sync::Arc::new(mold)));
        self.canvas.set_composite(self.state.composite.clone())?;
        let mut page = Path::default();
        page.rect(Matrix::default(), [0., 0., w as f64, h as f64])?;
        let path = std::mem::replace(&mut self.path, page);
        let result = self.pattern(&pattern, false);
        self.path = path;
        self.state.composite.mask = saved;
        self.canvas.set_composite(self.state.composite.clone())?;
        drop(charge);
        result
    }
    fn stroke_composite(&mut self) -> Result<()> {
        #[cfg(feature = "icc")]
        self.print_ink(true);
        self.canvas.set_composite(centollo_raster::Composite {
            opacity: self.state.stroke_opacity,
            ..self
                .state
                .overprint
                .composite(self.state.composite.clone(), true)
        })?;
        Ok(())
    }
    fn stroke(&mut self) -> Result<()> {
        let _stage = stage(Stage::Stroke);
        if self.plate.as_ref().is_some_and(|p| p.omit(true)) {
            return Ok(());
        }
        if self
            .state
            .stroke_space
            .as_ref()
            .is_some_and(colors::Space::non_marking)
        {
            return Ok(());
        }
        self.stroke_composite()?;
        let s = &self.state;
        let stroke = s.stroke_style();
        if let Some(pattern) = &s.stroke_pattern {
            let Some((outline, ink)) = self.canvas.outline(&self.path, &stroke)? else {
                return Ok(());
            };
            // El contorno del trazo se rellena con su color y su opacidad.
            let pattern = pattern.clone();
            let saved = self.state.clone();
            self.state.fill = saved.stroke;
            self.state.fill_space = saved.stroke_space.clone();
            self.state.composite.opacity = saved.stroke_opacity * ink.unwrap_or(1.) as f32;
            self.state.pattern = Some(pattern.clone());
            self.canvas.set_composite(self.state.composite.clone())?;
            let path = std::mem::replace(&mut self.path, outline);
            let result = self.pattern(&pattern, false);
            self.path = path;
            self.state = saved;
            return result;
        }
        self.canvas.stroke(
            &self.path,
            s.overprint.ink(s.stroke, s.composite.blend, true),
            &stroke,
        )?;
        Ok(())
    }
}

impl State {
    fn stroke_style(&self) -> centollo_raster::Stroke<'_> {
        centollo_raster::Stroke {
            matrix: self.matrix,
            width: self.width,
            cap: self.cap,
            join: self.join,
            miter: self.miter,
            dash: &self.dash,
            phase: self.phase,
        }
    }
}
