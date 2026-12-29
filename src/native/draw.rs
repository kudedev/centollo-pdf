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
mod operators;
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
/// El bloque de contenido que lee una llamada a `feed`, con lo que hace falta
/// para repartir sus series.
struct Block<'a> {
    data: &'a std::sync::Arc<Vec<u8>>,
    /// Detrás de este bloque no llega nada más.
    end: bool,
    /// El último operador fue un relleno.
    after_fill: bool,
    /// El último operador fue un trazo.
    after_stroke: bool,
    /// Posición desde la que se vuelve a intentar el reparto de rellenos.
    geometry: usize,
    /// Lo mismo para las series de marcas, de puntos y de segmentos.
    specks: usize,
    dots: usize,
    lines: usize,
}
impl<'a> Block<'a> {
    fn new(data: &'a std::sync::Arc<Vec<u8>>, end: bool) -> Self {
        Self {
            data,
            end,
            after_fill: false,
            after_stroke: false,
            geometry: 0,
            specks: 0,
            dots: 0,
            lines: 0,
        }
    }
}
/// Lo que hace el bucle de lectura después de una de sus partes.
enum Next {
    /// Sigue con lo que venga detrás.
    Go,
    /// Empieza otra vuelta desde donde quedó el cursor.
    Again,
    /// Faltan datos: la lectura se retoma en esta posición cuando lleguen.
    Wait(usize),
}
/// Lo que un renderizador retiene de un dibujo para el siguiente.
#[derive(Default)]
pub(super) struct Retained {
    /// Imágenes ya decodificadas.
    pub(super) images: images::Cache,
    /// Contenido grabado de la última página.
    pub(super) list: Option<list::List>,
    /// Formularios y fuentes ya preparados.
    pub(super) forms: forms::Forms,
    /// Analizadores de contenido que esperan más trabajo.
    pub(super) parsers: parallel::Pool,
}
/// Dónde se dibuja una página y lo que acompaña al dibujo.
pub(super) struct Target<'a> {
    pub(super) canvas: &'a mut Canvas,
    /// Si la superficie es el papel. Si no, está aislada.
    pub(super) paper: bool,
    pub(super) cancelled: &'a super::Cancel,
    pub(super) stats: &'a mut Stats,
    pub(super) memory: &'a Memory,
}
/// Dibuja una página. Devuelve `false` si sobre el papel no puede quedar bien y
/// hay que repetirla en una superficie aislada.
pub(super) fn page(
    doc: &Document,
    page: &Page,
    matrix: Matrix,
    target: Target<'_>,
    retained: &mut Retained,
) -> Result<bool> {
    let Target {
        canvas,
        paper,
        cancelled,
        stats,
        memory,
    } = target;
    let Retained {
        images,
        list,
        forms,
        parsers,
    } = retained;
    let prior = canvas.save_clip();
    let mut draw = setup(doc, matrix, canvas, cancelled, stats, memory);
    draw.paper = paper;
    if doc.preview() {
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
        draw.recording = list::List::new(&page.contents, (doc.options().cache_bytes / 8).min(LIST));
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
            let spare = doc.options().form_capacity().saturating_sub(forms.bytes);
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
                .options()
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
                let doc = self.doc;
                let max = usize::try_from(max).map_or(doc.options().surface_bytes, |max| {
                    max.min(doc.options().surface_bytes)
                });
                let source = doc
                    .index()
                    .stream_data(doc.bytes(), *id, dict, range, max)?;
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
        } else if self.doc.preview() && !self.extracting() {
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
        if self.stats.operations > self.doc.options().operations {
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
        let mut cur = Cursor::new(bytes);
        cur.pos = offset;
        let mut block = Block::new(data, end);
        loop {
            match self.series_ahead(&mut block, &mut cur, args, res, pool)? {
                Next::Go => {}
                Next::Again => continue,
                Next::Wait(at) => return Ok(at),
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
                if let Next::Wait(at) = self.operand(&block, &mut cur, pos, args, tolerant)? {
                    return Ok(at);
                }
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
                let word = if word == b"ETBT" && self.doc.preview() {
                    cur.pos -= 2;
                    &word[..2]
                } else {
                    word
                };
                #[cfg(feature = "fonts")]
                let word = if word == b"inf" && self.charproc == Some(false) && self.doc.preview() {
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
                    match self.inline_image(&block, &mut cur, pos, args, res, pool)? {
                        Next::Go => {}
                        Next::Again => continue,
                        Next::Wait(at) => return Ok(at),
                    }
                } else {
                    self.apply(pool, word, args, res)?;
                }
                block.after_fill = matches!(word, b"f" | b"F" | b"f*");
                block.after_stroke = word == b"S";
                args.clear();
                if word == b"c" && !self.extracting() && self.plate.is_none() {
                    self.curves(&mut cur)?;
                }
                self.series_behind(&mut block, &mut cur, word, pool)?;
                #[cfg(feature = "fonts")]
                if word == b"ET" && cur.rest().len() >= 4096 {
                    cur.pos += self.labels(pool, data, cur.pos, res)?;
                }
            }
        }
    }
    /// Antes de leer un token: si empieza una serie larga de marcas o de
    /// rellenos, la reparte entre los hilos.
    #[inline]
    fn series_ahead(
        &mut self,
        block: &mut Block<'_>,
        cur: &mut Cursor<'_>,
        args: &[Value],
        res: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<Next> {
        let (data, end) = (block.data, block.end);
        if self.series.is_some()
            || (block.after_fill || block.after_stroke)
                && cur.rest().len() >= specks::LONG
                && cur.pos >= block.specks
                && args.is_empty()
                && self.path.is_empty()
        {
            let used = self.specks(pool, data, cur.pos, (block.after_stroke, end))?;
            cur.pos += used;
            if self.series.is_some() {
                return Ok(Next::Wait(cur.pos));
            }
            if used > 0 {
                return Ok(Next::Again);
            }
            block.specks = cur.pos + (specks::LONG >> 2);
        }
        if block.after_fill
            && self.plate.is_none()
            && cur.rest().len() >= geometry::SHORT
            && res.opt("ColorSpace").is_none_or(
                |v| matches!(v,Value::Dict(spaces) if spaces.opt("DefaultRGB").is_none()),
            )
            && cur.pos >= block.geometry
            && args.is_empty()
            && self.path.is_empty()
            && self.recording.is_none()
        {
            self.settle()?;
            let batch = self.geometry(pool, data, cur.pos)?;
            cur.pos += batch.used;
            block.geometry = cur.pos + batch.wait;
            if batch.used > 0 {
                // El final de un bloque es corto para repartirlo. Si la
                // serie sigue, esperar al siguiente.
                if !end && batch.wait == 0 && cur.rest().len() < geometry::TAIL {
                    self.flow.reached_the_end();
                    return Ok(Next::Wait(cur.pos));
                }
                return Ok(Next::Again);
            }
        }
        Ok(Next::Go)
    }
    /// Lee un operando que no es un número corto y lo añade a los pendientes.
    /// En la vista de lectura repara lo que algunos productores escriben mal.
    fn operand(
        &mut self,
        block: &Block<'_>,
        cur: &mut Cursor<'_>,
        pos: usize,
        args: &mut Vec<Value>,
        tolerant: bool,
    ) -> Result<Next> {
        let (bytes, end) = (block.data.as_slice(), block.end);
        let c = bytes[pos];
        // Con datos de sobra detrás, un error de sintaxis no depende de lo que
        // falte por llegar.
        let settled = |cur: &Cursor| tolerant && cur.rest().len() > 64;
        let val = match cur.operand() {
            Ok(v) => v,
            #[cfg(feature = "fonts")]
            Err(centollo_syntax::Error::Invalid("número"))
                if self.doc.preview() && c == b'[' && !self.extracting() =>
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
                        return Ok(Next::Wait(pos));
                    }
                    Err(e) => {
                        self.repair_operand(cur, pos, args, e)?;
                        return Ok(Next::Again);
                    }
                }
            }
            Err(centollo_syntax::Error::Invalid("número"))
                if self.doc.preview()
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
                        let mut look = *cur;
                        let op = look.word();
                        if !end && look.rest().is_empty() {
                            return Ok(Next::Wait(pos));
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
                    None if !end && !settled(cur) => return Ok(Next::Wait(pos)),
                    None => {
                        self.repair_operand(cur, pos, args, Error::Pdf("número"))?;
                        return Ok(Next::Again);
                    }
                }
            }
            Err(centollo_syntax::Error::Invalid(e)) if settled(cur) => {
                self.repair_operand(cur, pos, args, Error::Pdf(e))?;
                return Ok(Next::Again);
            }
            Err(_) if !end => return Ok(Next::Wait(pos)),
            Err(e) => {
                self.repair_operand(cur, pos, args, e.into())?;
                return Ok(Next::Again);
            }
        };
        if !end && cur.rest().is_empty() {
            return Ok(Next::Wait(pos));
        }
        args.push(val);
        Ok(Next::Go)
    }
    /// `BI`: lee una imagen en línea y la pinta. Una ilegible se salta entera.
    fn inline_image(
        &mut self,
        block: &Block<'_>,
        cur: &mut Cursor<'_>,
        pos: usize,
        args: &mut Vec<Value>,
        res: &Dict,
        pool: &mut parallel::Pool,
    ) -> Result<Next> {
        let (bytes, end) = (block.data.as_slice(), block.end);
        self.end_row(pool)?;
        self.release(pool);
        if self.recorded.is_some() {
            return Err(Error::Unsupported("mosaico vectorial"));
        }
        let (dict, data) = match images::inline(cur, self.doc, res, end) {
            Ok(x) => x,
            Err(_) if !end => return Ok(Next::Wait(pos)),
            Err(e) => {
                self.forgive(Err(e))?;
                cur.pos = recovery::after_image(bytes, pos);
                self.reread += cur.pos - pos;
                args.clear();
                return Ok(Next::Again);
            }
        };
        if !end && cur.rest().is_empty() {
            return Ok(Next::Wait(pos));
        }
        if !self.extracting() && self.visible() {
            self.canvas.set_composite(self.state.composite.clone())?;
            let image = self.image(&dict, images::Input::Inline(data), res);
            self.forgive(image)?;
        }
        Ok(Next::Go)
    }
    /// Las curvas que siguen a una `c` se leen seguidas, sin pasar por la
    /// lista de operandos.
    fn curves(&mut self, cur: &mut Cursor<'_>) -> Result<()> {
        let matrix = self.state.matrix;
        while let Some([a, b, c, d, e, f]) = segments::cubic(cur) {
            self.step()?;
            if self.active.is_empty()
                && let Some(l) = &mut self.recording
                && !l.cubic([a, b, c, d, e, f])?
            {
                self.recording = None;
            }
            let curve = self.cubic(matrix.map([a, b]), matrix.map([c, d]), matrix.map([e, f]));
            self.forgive(curve)?;
        }
        Ok(())
    }
    /// Después de un operador: si lo que sigue es una serie larga de puntos o
    /// de segmentos, la reparte entre los hilos.
    #[inline]
    fn series_behind(
        &mut self,
        block: &mut Block<'_>,
        cur: &mut Cursor<'_>,
        word: &[u8],
        pool: &mut parallel::Pool,
    ) -> Result<()> {
        let data = block.data;
        let specks = cur.rest().len() >= specks::LONG && cur.pos >= block.specks;
        if word == b"S" && !specks && cur.pos >= block.dots && cur.rest().len() >= 2048 {
            let consumed = self.dots(pool, data, cur.pos)?;
            cur.pos += consumed;
            if consumed == 0 {
                block.dots = cur.pos + 4096;
            }
        }
        if self.plate.is_none()
            && matches!(word, b"h" | b"re")
            && cur.rest().len() >= 192 << 10
            && cur.pos >= block.lines
        {
            let read = match self.pieces(pool, data, cur.pos)? {
                0 => self.segments(pool, data, cur.pos)?,
                read => read,
            };
            cur.pos += read;
            if read == 0 {
                block.lines = cur.pos + (128 << 10)
            }
        }
        Ok(())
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
    /// Contenido de un formulario, dentro del estado que guarda quien lo pinta.
    fn form_content(&mut self, id: Id, d: &Dict, res: &Dict) -> Result<()> {
        if let Some(v) = d.opt("Matrix") {
            self.state.matrix = self.state.matrix.concat(Matrix(v.numbers()?))
        }
        // En una vista sin BBox se conserva el recorte padre.
        if d.opt("BBox").is_some() || !self.doc.preview() {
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
        self.state.width = if self.doc.preview() {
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
        if self.doc.preview()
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
                if self.doc.preview() && !pattern && matches!(kind, 1..=3) =>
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
        let mut mold = Canvas::isolated(w, h, 1, self.doc.options().surface_bytes)?;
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
