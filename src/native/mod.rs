//! Ruta independiente. Un documento conserva una revisión y admite sesiones
//! simultáneas. Las capacidades pendientes devuelven un error explícito.
mod budget;
pub use budget::MemoryBudget;
pub use centollo_syntax::Access;
mod calc;
#[cfg(any(
    feature = "jpeg",
    feature = "jpeg2000",
    feature = "ccitt",
    feature = "jbig2"
))]
mod codecs;
mod color;
mod draw;
mod filters;
mod images;
mod interactive;
pub use interactive::attachments::Attachment;
pub use interactive::fields::{Choice, FieldKind, FormField};
pub use interactive::{Annotation, Bookmark, Destination, PageRef};
#[cfg(feature = "offload")]
mod offload;
#[cfg(not(feature = "offload"))]
mod offload {
    /// Sin ejecutor no hay nada que recordar.
    #[derive(Default)]
    pub(super) struct Link {}
    impl Link {
        pub(super) fn foresee(&self, _program: &[u8], _samples: usize, _workers: usize) {}
    }
}
/// Ejecutores y formato de los lotes, para quien aporta el suyo.
#[cfg(feature = "offload")]
pub use centollo_gpu as gpu;
#[cfg(feature = "offload")]
pub use offload::{Acceleration, AccelerationStats, Fallback};
mod operands;
mod optional;
pub use optional::{Layer, LayerId};
mod pages;
mod repair;
mod shade;
mod shared;
#[cfg(feature = "write")]
pub mod structure;
mod tiles;
#[cfg(feature = "write")]
pub mod write;
#[cfg(all(feature = "write", feature = "fonts"))]
pub use text::PageFont;
pub use tiles::{Direction, Request, Tile, Viewport};
#[cfg(feature = "fonts")]
mod text;
use crate::{
    MAX_FILE, MAX_PAGES, MAX_SIDE, limits,
    source::{self, Bytes},
    trace::{Stage, stage},
};
use centollo_raster::{Canvas, Failure, Matrix};
use centollo_syntax::{Error as Syntax, Id, Index, Keys, Object, Value};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::{fmt, io, path::Path};
#[cfg(feature = "fonts")]
pub use text::{SearchIndex, SearchOptions, TextPage, TextSpan};
// Los códecs pueden conservar la comprobación durante la decodificación.
// Solo se retienen la generación y su contador, nunca el documento.
type Cancel = Arc<dyn Fn() -> bool + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Password,
    CopyRestricted,
    Io(io::Error),
    Pdf(&'static str),
    Unsupported(&'static str),
    Limit(&'static str),
    Page(usize),
    TooLarge,
    Size,
    Cancelled,
    Render,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password => f.write_str("Contraseña necesaria o incorrecta"),
            Self::CopyRestricted => f.write_str("El documento restringe la extracción de texto"),
            Self::Io(e) => e.fmt(f),
            Self::Pdf(s) => write!(f, "PDF incorrecto ({s})"),
            Self::Unsupported(s) => write!(f, "Capacidad pendiente ({s})"),
            Self::Limit(s) => write!(f, "Presupuesto agotado ({s})"),
            Self::Page(n) => write!(f, "Página inexistente ({n})"),
            Self::TooLarge => f.write_str("Archivo demasiado grande"),
            Self::Size => f.write_str("Dimensiones o región no válidas"),
            Self::Cancelled => f.write_str("Operación cancelada"),
            Self::Render => f.write_str("No se pudo dibujar la página"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<Syntax> for Error {
    fn from(v: Syntax) -> Self {
        match v {
            Syntax::Password => Self::Password,
            Syntax::Invalid(s) => Self::Pdf(s),
            Syntax::Unsupported(s) => Self::Unsupported(s),
            Syntax::Limit(s) => Self::Limit(s),
            Syntax::Incomplete => Self::Pdf("datos incompletos"),
        }
    }
}
impl From<Failure> for Error {
    fn from(v: Failure) -> Self {
        match v {
            Failure::Limit => Self::Limit("rasterizado"),
            Failure::Geometry => Self::Pdf("geometría"),
            Failure::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub file_bytes: u64,
    pub pages: usize,
    pub objects: usize,
    pub decoded_bytes: u64,
    pub surface_bytes: usize,
    pub operations: u64,
    pub calculations: u64,
    pub cache_bytes: usize,
    pub samples: usize,
    pub threads: usize,
}
impl Options {
    fn form_capacity(&self) -> usize {
        (self.cache_bytes / 8).min(limits::FORMS)
    }
    /// Funciones analizadas. Se descuenta de los píxeles solo lo que se usa.
    fn program_capacity(&self) -> usize {
        (self.cache_bytes / 16).min(limits::PROGRAMS)
    }
    fn pixel_capacity(&self) -> usize {
        self.cache_bytes
            - self.cache_bytes / 3
            - (self.cache_bytes / 8).min(limits::LIST)
            - self.form_capacity()
    }
}
impl Default for Options {
    fn default() -> Self {
        Self {
            file_bytes: MAX_FILE,
            pages: MAX_PAGES,
            objects: 6_000_000,
            decoded_bytes: 10 << 30,
            surface_bytes: 256 << 20,
            operations: 120_000_000,
            calculations: 1_500_000_000_000,
            cache_bytes: 32 << 20,
            samples: 4,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get().min(32)),
        }
    }
}
enum Opening {
    Original,
    RelativeOffsets,
    Reconstructed,
}

struct Inner {
    preview: bool,
    #[cfg(feature = "write")]
    repaired: bool,
    bytes: Arc<Bytes>,
    index: Index,
    options: Options,
    count: usize,
    tree: Mutex<pages::Tree>,
    groups: std::sync::OnceLock<optional::Groups>,
    #[cfg(feature = "icc")]
    profiles: color::icc::Profiles,
    allocation: Option<budget::Reservation>,
}
#[derive(Clone)]
pub struct Document {
    /// El archivo abierto. Lo comparten todas las vistas del documento.
    inner: Arc<Inner>,
    /// Capas cuya visibilidad ha cambiado esta vista.
    visible: Arc<std::collections::BTreeMap<Id, bool>>,
    /// Superficies ya dibujadas que comparten los renderizadores de esta vista.
    shared: Arc<shared::Shared>,
    /// Valores de formulario que ha cambiado esta vista.
    edits: Arc<std::collections::BTreeMap<Id, interactive::fields::Edit>>,
}
impl Document {
    /// Abre una instantánea compartida sin copiarla. El propietario debe
    /// devolver siempre los mismos bytes durante la vida del documento.
    pub fn from_snapshot(
        source: impl AsRef<[u8]> + Send + Sync + 'static,
        options: Options,
    ) -> Result<Self> {
        if source.as_ref().len() as u64 > options.file_bytes.min(MAX_FILE) {
            return Err(Error::TooLarge);
        }
        Self::load(Arc::new(Bytes::Shared(Box::new(source))), options)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::from_bytes_with(bytes, Options::default())
    }
    pub fn from_bytes_with(bytes: Vec<u8>, options: Options) -> Result<Self> {
        if bytes.len() as u64 > options.file_bytes.min(MAX_FILE) {
            return Err(Error::TooLarge);
        }
        Self::load(Arc::new(Bytes::Owned(bytes)), options)
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path, Options::default())
    }
    pub fn open_with(path: impl AsRef<Path>, options: Options) -> Result<Self> {
        Self::load(
            source::read_with(path.as_ref(), options.file_bytes, options.threads)?,
            options,
        )
    }
    fn load(bytes: Arc<Bytes>, options: Options) -> Result<Self> {
        Self::funded(bytes, options, None, "")
    }

    /// Abre una revisión con la contraseña suministrada por el lector.
    #[cfg(feature = "passwords")]
    pub fn open_with_password(path: impl AsRef<Path>, password: &str) -> Result<Self> {
        Self::open_with_password_and_options(path, password, Options::default())
    }

    #[cfg(feature = "passwords")]
    pub fn open_with_password_and_options(
        path: impl AsRef<Path>,
        password: &str,
        options: Options,
    ) -> Result<Self> {
        let bytes = source::read_with(path.as_ref(), options.file_bytes, options.threads)?;
        Self::funded(bytes, options, None, password)
    }

    #[cfg(feature = "passwords")]
    pub fn from_bytes_with_password(bytes: Vec<u8>, password: &str) -> Result<Self> {
        Self::from_snapshot_with_password(bytes, password, Options::default())
    }

    #[cfg(feature = "passwords")]
    pub fn from_snapshot_with_password(
        source: impl AsRef<[u8]> + Send + Sync + 'static,
        password: &str,
        options: Options,
    ) -> Result<Self> {
        if source.as_ref().len() as u64 > options.file_bytes.min(MAX_FILE) {
            return Err(Error::TooLarge);
        }
        Self::funded(
            Arc::new(Bytes::Shared(Box::new(source))),
            options,
            None,
            password,
        )
    }

    /// Permisos efectivos, o None cuando el documento no está cifrado.
    pub fn access(&self) -> Option<Access> {
        self.index().access()
    }

    fn funded(
        bytes: Arc<Bytes>,
        options: Options,
        allocation: Option<budget::Reservation>,
        password: &str,
    ) -> Result<Self> {
        Self::open_source(bytes, options, allocation, password, false)
    }

    fn open_source(
        bytes: Arc<Bytes>,
        options: Options,
        allocation: Option<budget::Reservation>,
        password: &str,
        preview: bool,
    ) -> Result<Self> {
        let _stage = stage(Stage::Index);
        let read_index = |bytes: &Bytes| {
            let recover = preview && bytes.len() <= limits::REPAIR;
            let open = if recover {
                Index::open_for_rendering
            } else {
                Index::open_authenticated
            };
            open(
                bytes,
                filters::decode,
                options.objects,
                |d: &centollo_syntax::Dict, src: &[u8], limit, _expected| {
                    #[cfg(feature = "flate")]
                    if _expected >= limits::INDEX
                        && _expected <= options.surface_bytes / 2
                        && options.threads >= 4
                        && filters::flate_only(d)
                        && d.opt("F").is_none()
                    {
                        let quota = crate::workers::Workers::reserve(
                            options
                                .threads
                                .min(options.surface_bytes / limits::INFLATER),
                        );
                        let mut out = Vec::new();
                        if out.try_reserve_exact(_expected).is_ok()
                            && scan_inflate::parallel(
                                src,
                                _expected,
                                quota.0,
                                filters::run,
                                |_, parts| {
                                    for part in parts {
                                        out.extend_from_slice(part.bytes())
                                    }
                                    Some(())
                                },
                            )
                            .is_some()
                        {
                            return Ok(out);
                        }
                    }
                    if recover {
                        filters::preview_xref(d, src, limit, _expected)
                    } else {
                        filters::decode(d, src, limit)
                    }
                },
                &|_dict, _range, _size, _emit| {
                    #[cfg(feature = "flate")]
                    if _size >= limits::INDEX
                        && _size <= options.surface_bytes / 2
                        && options.threads >= 8
                        && filters::flate_only(_dict)
                        && _dict.opt("F").is_none()
                    {
                        let quota = crate::workers::Workers::reserve(
                            options
                                .threads
                                .min(options.surface_bytes / limits::INFLATER),
                        );
                        let start = _range.start;
                        return scan_inflate::fold_at(
                            &bytes[_range],
                            _size,
                            quota.0,
                            &|offset, buf| bytes.read_exact_at(buf, (start + offset) as u64).ok(),
                            &|at, part| _emit(at, part).ok(),
                        )
                        .is_some();
                    }
                    false
                },
                password,
            )
        };
        // Algunos transportes conservan una cabecera MIME delante del PDF.
        // Primero se prueban los offsets absolutos. Solo si la tabla falla se
        // reintenta desde %PDF-, sin copiar el archivo ni habilitar edición.
        let (bytes, index, opening) = match read_index(&bytes) {
            Ok(index) => (bytes, index, Opening::Original),
            Err(error @ centollo_syntax::Error::Invalid(_)) => {
                let Some(offset) = bytes[..bytes.len().min(1024)]
                    .windows(5)
                    .position(|w| w == b"%PDF-")
                    .filter(|&n| n > 0)
                else {
                    return Err(error.into());
                };
                struct Body(Arc<Bytes>, usize);
                impl AsRef<[u8]> for Body {
                    fn as_ref(&self) -> &[u8] {
                        &self.0[self.1..]
                    }
                }
                let body = Arc::new(Bytes::Shared(Box::new(Body(bytes, offset))));
                let idx = read_index(&body)?;
                (body, idx, Opening::RelativeOffsets)
            }
            Err(error) => return Err(error.into()),
        };
        Self::from_index(bytes, index, options, allocation, opening)
    }

    fn from_index(
        bytes: Arc<Bytes>,
        index: Index,
        options: Options,
        allocation: Option<budget::Reservation>,
        opening: Opening,
    ) -> Result<Self> {
        let root = index.get(&bytes, index.root)?;
        let root = root.value.dict()?.req("Pages")?.id()?;
        // En un archivo reconstruido se cuentan después las páginas que hay.
        let count = if matches!(opening, Opening::Reconstructed) {
            1
        } else {
            let tree = index.get(&bytes, root)?;
            let count = tree.value.dict()?.req("Count")?.clone();
            index.resolve(&bytes, count)?.uint()?
        };
        if count == 0 || count > options.pages.min(MAX_PAGES) {
            return Err(Error::Limit("páginas"));
        }
        Ok(Self {
            inner: Arc::new(Inner {
                preview: matches!(opening, Opening::Reconstructed),
                #[cfg(feature = "write")]
                repaired: !matches!(opening, Opening::Original),
                bytes,
                index,
                options,
                count,
                tree: Mutex::new(pages::Tree::new(root, count)),
                groups: Default::default(),
                #[cfg(feature = "icc")]
                profiles: Default::default(),
                allocation,
            }),
            visible: Default::default(),
            shared: Default::default(),
            edits: Default::default(),
        })
    }
    /// Límites y ajustes con los que se abrió el documento.
    fn options(&self) -> &Options {
        &self.inner.options
    }
    /// Tabla de objetos de la revisión abierta.
    fn index(&self) -> &Index {
        &self.inner.index
    }
    /// Bytes de la revisión abierta.
    fn bytes(&self) -> &Arc<Bytes> {
        &self.inner.bytes
    }
    /// Cierto si el archivo se reconstruyó o se reparó para mostrarlo. Entonces
    /// se lee con tolerancia.
    fn preview(&self) -> bool {
        self.inner.preview
    }
    fn object(&self, id: Id) -> Result<Object> {
        let _stage = stage(Stage::Objects);
        let mut object = self.index().get(self.bytes(), id)?;
        self.index().inline(self.bytes(), &mut object.value);
        Ok(object)
    }
    fn stream(
        &self,
        id: Id,
        obj: &Object,
        what: &'static str,
    ) -> Result<std::borrow::Cow<'_, [u8]>> {
        let range = obj.stream.clone().ok_or(Error::Pdf(what))?;
        Ok(self.index().stream_data(
            self.bytes(),
            id,
            obj.value.dict()?,
            range,
            self.options().surface_bytes,
        )?)
    }
    /// Decodifica un flujo de datos. Al mostrar, uno dañado da lo que se pueda
    /// leer de él.
    fn decode(&self, d: &centollo_syntax::Dict, src: &[u8], limit: usize) -> Result<Vec<u8>> {
        Ok(if self.preview() {
            filters::decode_view(d, src, limit)?
        } else {
            filters::decode(d, src, limit)?
        })
    }
    fn resolve(&self, v: &Value) -> Result<Value> {
        let mut value = self.index().resolve(self.bytes(), v.clone())?;
        if matches!(v, Value::Ref(_)) {
            self.index().inline(self.bytes(), &mut value);
        }
        Ok(value)
    }
    fn page(&self, n: usize) -> Result<pages::Page> {
        self.inner
            .tree
            .lock()
            .map_err(|_| Error::Render)?
            .page(self, n)
    }
    /// Texto de fuentes simples y CID, en orden de contenido y sin reconstruir el diseño.
    #[cfg(feature = "fonts")]
    pub fn text(&self, n: usize) -> Result<String> {
        Ok(self.text_page(n)?.content)
    }
    #[cfg(feature = "fonts")]
    pub fn is_scan(&self, n: usize) -> Result<bool> {
        let page = self.page(n)?;
        let (text, area) = draw::fonts::extract_with_images(self, &page, false)?;
        Ok(text.glyphs.is_empty() && area >= page.size[0] * page.size[1] * 0.45)
    }
    #[cfg(feature = "fonts")]
    pub fn text_page(&self, n: usize) -> Result<TextPage> {
        draw::fonts::extract(self, &self.page(n)?, false)
    }
    /// Reconstruye líneas y espacios a partir de las posiciones en la página.
    /// Conserva los cuadriláteros para búsqueda y selección. Para obtener el
    /// orden original del flujo, utilice `text_page`.
    #[cfg(feature = "fonts")]
    pub fn reading_page(&self, n: usize) -> Result<TextPage> {
        draw::fonts::extract(self, &self.page(n)?, true)
    }
    #[cfg(feature = "fonts")]
    pub fn text_reader(&self) -> TextReader {
        TextReader {
            doc: self.clone(),
            cache: text::Reuse::default(),
        }
    }
    /// Tamaño de la revisión abierta. Se mantiene al modificar o borrar el original.
    pub fn source_len(&self) -> u64 {
        self.bytes().len() as u64
    }
    /// Copia exactamente el intervalo pedido de la revisión inmutable.
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> Result<()> {
        Ok(self.bytes().read_exact_at(out, offset)?)
    }
    pub fn page_count(&self) -> usize {
        self.inner.count
    }
    /// Coordenadas sin redondear en puntos de la página visible.
    pub fn geometry(&self, n: usize) -> Result<Geometry> {
        let page = self.page(n)?;
        Ok(Geometry {
            size: page.size,
            matrix: page.matrix,
        })
    }
    pub fn page_size(&self, n: usize) -> Result<[f32; 2]> {
        Ok(self.page(n)?.size.map(|x| x as f32))
    }
    pub fn renderer(&self) -> Renderer {
        self.session().renderer()
    }
    pub fn session(&self) -> Session {
        Session {
            document: self.clone(),
            epoch: Arc::default(),
            current: Arc::default(),
        }
    }
}
/// Extracción secuencial con un máximo de cuatro fuentes simples reutilizadas.
#[cfg(feature = "fonts")]
pub struct TextReader {
    doc: Document,
    cache: text::Reuse,
}
#[cfg(feature = "fonts")]
impl TextReader {
    /// Número de página desde uno, tamaño en puntos y glifos en orden de contenido.
    pub fn page(&mut self, n: usize) -> Result<([f32; 2], TextPage)> {
        let page = self.doc.page(n)?;
        let text = draw::fonts::extract_cached(&self.doc, &page, false, Some(&mut self.cache))?.0;
        Ok((page.size.map(|x| x as f32), text))
    }
}
/// Conversión entre coordenadas PDF y la página recortada y rotada.
/// El origen de la vista está en la esquina superior izquierda.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub size: [f64; 2],
    matrix: Matrix,
}
impl Geometry {
    pub fn to_view(&self, point: [f64; 2]) -> [f64; 2] {
        self.matrix.map(point)
    }
    pub fn to_pdf(&self, point: [f64; 2]) -> Result<[f64; 2]> {
        Ok(self.matrix.inverse().ok_or(Error::Size)?.map(point))
    }
}
/// El cambio de generación invalida solicitudes ya iniciadas, sin envenenar la sesión.
#[derive(Clone)]
pub struct Session {
    document: Document,
    epoch: Arc<AtomicU64>,
    current: Arc<Mutex<Option<(Viewport, u64)>>>,
}
impl Session {
    pub fn cancel(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
    pub fn renderer(&self) -> Renderer {
        Renderer {
            session: self.clone(),
            annotations: true,
            cache: Default::default(),
            used: 0,
            cache_funds: None,
            retained: Default::default(),
            stats: Default::default(),
            memory: Default::default(),
            isolated: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub [u8; 3]);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbImage {
    width: u32,
    height: u32,
    data: Arc<Box<[Rgb]>>,
}
impl RgbImage {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn as_raw(&self) -> Vec<u8> {
        self.data
            .iter()
            .map(|p| p.0)
            .collect::<Vec<_>>()
            .into_flattened()
    }
    /// Escribe RGB contiguo sin reservar una segunda imagen completa.
    pub fn write_rgb(&self, mut out: impl io::Write) -> io::Result<()> {
        let mut block = [[0; 3]; 8192];
        for pixels in self.data.chunks(block.len()) {
            let dst = &mut block[..pixels.len()];
            for (p, value) in dst.iter_mut().zip(pixels) {
                *p = value.0;
            }
            out.write_all(dst.as_flattened())?;
        }
        Ok(())
    }
    pub fn enumerate_pixels(&self) -> impl Iterator<Item = (u32, u32, &Rgb)> {
        self.data
            .iter()
            .enumerate()
            .map(|(i, p)| (i as u32 % self.width, i as u32 / self.width, p))
    }
    /// Copia sobre filas RGB o RGBA opacas, sin escribir en el margen.
    pub fn write_to(&self, out: &mut [u8], stride: usize, format: Format) -> Result<()> {
        let n = match format {
            Format::Rgb => 3,
            Format::Rgba => 4,
        };
        let row = self.width as usize * n;
        let size = stride
            .checked_mul(self.height as usize - 1)
            .and_then(|v| v.checked_add(row))
            .ok_or(Error::Size)?;
        if stride < row || size > out.len() {
            return Err(Error::Size);
        }
        for (src, dst) in self
            .data
            .chunks_exact(self.width as usize)
            .zip(out.chunks_mut(stride))
        {
            for (p, d) in src.iter().zip(dst.chunks_exact_mut(n)) {
                d[..3].copy_from_slice(&p.0);
                if n == 4 {
                    d[3] = 255
                }
            }
        }
        Ok(())
    }
}
impl std::ops::Index<(u32, u32)> for RgbImage {
    type Output = Rgb;
    fn index(&self, (x, y): (u32, u32)) -> &Rgb {
        assert!(x < self.width && y < self.height);
        &self.data[(y * self.width + x) as usize]
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Format {
    Rgb,
    Rgba,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u64,
    pub y: u64,
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub cache_hits: u64,
    /// Imágenes reutilizadas de otra caché de la misma revisión.
    pub shared_hits: u64,
    pub layer_hits: u64,
    pub culled: u64,
    pub image_hits: u64,
    pub window_hits: u64,
    pub list_hits: u64,
    pub form_hits: u64,
    /// Fuentes ya preparadas que se reutilizaron en un dibujo posterior.
    pub font_hits: u64,
    /// Lotes de geometría validados y aplicados en orden.
    pub geometry_batches: u64,
    pub max_workers: usize,
    pub draws: u64,
    pub operations: u64,
    pub calculations: u64,
    pub bytes_decoded: u64,
    /// Partes ilegibles que se han omitido en una vista de lectura. Si no es
    /// cero, a la página le puede faltar algo.
    pub recovered: u64,
}
impl Stats {
    /// Suma lo que contó el dibujo de una página. Los dibujos, los hilos y los
    /// aciertos de las cachés de superficies los anota el renderizador.
    fn add(&mut self, page: &Stats) {
        self.layer_hits += page.layer_hits;
        self.culled += page.culled;
        self.image_hits += page.image_hits;
        self.window_hits += page.window_hits;
        self.list_hits += page.list_hits;
        self.form_hits += page.form_hits;
        self.font_hits += page.font_hits;
        self.geometry_batches += page.geometry_batches;
        self.operations += page.operations;
        self.calculations += page.calculations;
        self.bytes_decoded += page.bytes_decoded;
        self.recovered += page.recovered;
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    annotations: bool,
    page: usize,
    scale: u64,
    region: Region,
}
impl Document {
    /// La página `n` encuadrada en un cuadrado de `side` píxeles: la escala a
    /// la que su lado mayor mide `side` y su tamaño en píxeles. Lo comparten
    /// `Renderer::render` y `spot_plate`.
    fn fitted(&self, n: usize, side: u32) -> Result<(pages::Page, f64, [u32; 2])> {
        if !(1..=MAX_SIDE).contains(&side) {
            return Err(Error::Size);
        }
        let page = self.page(n)?;
        let [w, h] = page.size;
        let scale = side as f64 / w.max(h);
        let dim = |v: f64| ((v * scale).round() as u32).clamp(1, side);
        Ok((page, scale, [dim(w), dim(h)]))
    }
    /// Separa una tinta directa en vectores, texto, imágenes y formas compatibles.
    /// El nombre se indica en bytes PDF sin la barra. Negro representa
    /// cobertura total. Se rechazan contenidos que requieren otra separación.
    pub fn spot_plate(&self, page: usize, side: u32, ink: &[u8]) -> Result<RgbImage> {
        draw::plate::check(ink)?;
        let (page, scale, [width, height]) = self.fitted(page, side)?;
        let options = self.options();
        let _budget = self.reserve(options.surface_bytes)?;
        let _worker =
            crate::workers::Workers::reserve_until(1, &|| false).ok_or(Error::Cancelled)?;
        let mut canvas = Canvas::new(
            width as usize,
            height as usize,
            options.samples,
            options.surface_bytes,
        )?;
        let matrix = Matrix([scale, 0., 0., scale, 0., 0.]).concat(page.matrix);
        draw::plate::separate(self, &page, matrix, &mut canvas, ink)?;
        let data = canvas
            .finish()
            .into_iter()
            .map(Rgb)
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Ok(RgbImage {
            width,
            height,
            data: Arc::new(data),
        })
    }
}
pub struct Renderer {
    annotations: bool,
    session: Session,
    cache: std::collections::VecDeque<(Key, RgbImage)>,
    used: usize,
    cache_funds: Option<budget::Reservation>,
    retained: draw::Retained,
    stats: Stats,
    memory: shade::Memory,
    /// Si cada página vista se dibuja aislada del papel por sus modos de mezcla.
    isolated: std::collections::BTreeMap<usize, bool>,
}
impl Renderer {
    /// Activa las apariencias de las anotaciones. Las teselas con apariencias
    /// nunca se reutilizan para el fondo sin ellas, ni entre sesiones.
    pub fn set_annotations(&mut self, visible: bool) {
        self.annotations = visible;
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }
    /// Funciones de calculadora que no hubo que volver a analizar.
    pub fn program_hits(&self) -> u64 {
        self.memory.hits()
    }
    pub fn cached_list_bytes(&self) -> usize {
        self.retained.forms.bytes
            + self
                .retained
                .list
                .as_ref()
                .map_or(0, draw::list::List::bytes)
    }
    pub fn clear(&mut self) {
        self.retained.list = None;
        self.retained.forms = Default::default();
        self.retained.parsers.clear();
        self.memory.clear();
        self.cache.clear();
        self.retained.images = Default::default();
        self.used = 0;
        self.cache_funds = None;
    }
    pub fn render(&mut self, page: usize, side: u32) -> Result<RgbImage> {
        self.render_with_size(page, side).map(|(_, image)| image)
    }
    /// Dibuja la página y devuelve también el tamaño visible en puntos,
    /// incluido el giro. Reutiliza los recursos y las anotaciones resueltos
    /// al determinar la escala.
    pub fn render_with_size(&mut self, n: usize, side: u32) -> Result<([f32; 2], RgbImage)> {
        let (page, scale, [width, height]) = self.session.document.fitted(n, side)?;
        let size = page.size.map(|v| v as f32);
        let region = Region {
            x: 0,
            y: 0,
            width,
            height,
        };
        let image = self.draw_prepared(n, page, scale, region)?;
        Ok((size, image))
    }
    fn draw_prepared(
        &mut self,
        n: usize,
        page: pages::Page,
        scale: f64,
        region: Region,
    ) -> Result<RgbImage> {
        let current = self.session.epoch.clone();
        let epoch = current.load(Ordering::Acquire);
        self.draw_until(
            n,
            scale,
            region,
            self.session.document.options().threads,
            Arc::new(move || current.load(Ordering::Acquire) != epoch),
            Some(page),
        )
    }
    pub fn render_region(
        &mut self,
        page: usize,
        scale: f32,
        [x, y, width, height]: [u32; 4],
    ) -> Result<RgbImage> {
        // Si el cliente calculó el zoom de página en f32, recuperar la
        // razón exacta antes de proyectar los límites de las teselas.
        let prepared = self.session.document.page(page)?;
        let [w, h] = prepared.size;
        let longest = w.max(h);
        let side = (longest * f64::from(scale)).round();
        let ratio = side / longest;
        let exact = if side <= MAX_SIDE as f64 && ratio as f32 == scale {
            ratio
        } else {
            f64::from(scale)
        };
        self.draw_prepared(
            page,
            prepared,
            exact,
            Region {
                x: x.into(),
                y: y.into(),
                width,
                height,
            },
        )
    }
    pub fn region(&mut self, n: usize, scale: f64, region: Region) -> Result<RgbImage> {
        let epoch = self.session.epoch.load(Ordering::Acquire);
        self.at_generation(
            n,
            scale,
            region,
            epoch,
            self.session.document.options().threads,
        )
    }
    /// Dibuja una región con cancelación cooperativa adicional a la de la sesión.
    /// La consulta puede ejecutarse desde varios hilos. Debe ser breve y mantener
    /// el valor verdadero hasta el retorno. Una región interrumpida no se publica.
    pub fn region_with_cancel(
        &mut self,
        n: usize,
        scale: f64,
        region: Region,
        stop: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<RgbImage> {
        let current = self.session.epoch.clone();
        let epoch = current.load(Ordering::Acquire);
        self.draw_until(
            n,
            scale,
            region,
            self.session.document.options().threads,
            Arc::new(move || current.load(Ordering::Acquire) != epoch || stop()),
            None,
        )
    }
    fn at_generation(
        &mut self,
        n: usize,
        scale: f64,
        region: Region,
        epoch: u64,
        threads: usize,
    ) -> Result<RgbImage> {
        let current = self.session.epoch.clone();
        self.draw_until(
            n,
            scale,
            region,
            threads,
            Arc::new(move || current.load(Ordering::Acquire) != epoch),
            None,
        )
    }
    /// Dibuja una región de una página, o la toma de una caché. Las etapas van
    /// en este orden: caché propia, sitio en la cuota, reserva de la caché,
    /// caché compartida, página, reserva de superficie e hilos, dibujo,
    /// exportación y guardado. Las reservas y el turno de la caché compartida
    /// duran hasta el final. Una región cancelada no se publica ni se guarda.
    fn draw_until(
        &mut self,
        n: usize,
        scale: f64,
        region: Region,
        threads: usize,
        stop: Cancel,
        prepared: Option<pages::Page>,
    ) -> Result<RgbImage> {
        let _stage = stage(Stage::Page);
        let cancelled = || stop();
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let key = Key {
            annotations: self.annotations,
            page: n,
            scale: scale.to_bits(),
            region,
        };
        if let Some(image) = self.recall(key)? {
            return Ok(image);
        }
        let (capacity, zoom) = self.make_room(key);
        let doc = &self.session.document;
        // La caché queda reservada al conservar las primeras entradas.
        let cache = if self.cache_funds.is_none() {
            doc.reserve(doc.options().cache_bytes)?
        } else {
            None
        };
        let ticket = match self.acquire(key, capacity, &cancelled)? {
            Some(shared::Access::Hit(image)) => {
                self.stats.shared_hits += 1;
                if cache.is_some() {
                    self.cache_funds = cache;
                }
                self.remember(key, &image, capacity, zoom);
                return Ok(image);
            }
            Some(shared::Access::Draw(ticket)) => Some(ticket),
            None => None,
        };
        let page = self.prepare(n, scale, region, prepared)?;
        let doc = &self.session.document;
        let _surface = doc.reserve(doc.options().surface_bytes)?;
        let workers =
            crate::workers::Workers::reserve_until(threads, &cancelled).ok_or(Error::Cancelled)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let [w, h] = page.size;
        let mut border = centollo_raster::Path::default();
        let tile = Matrix([scale, 0., 0., scale, -(region.x as f64), -(region.y as f64)]);
        border.rect(tile, [0., 0., w, h])?;
        if cache.is_some() {
            self.cache_funds = cache;
        }
        self.retained.images.lent = self.used.saturating_sub(capacity);
        let (canvas, stats) = self.paint(key, &page, tile, &border, workers.0, &stop)?;
        let (data, capacity) = self.export(canvas, key.region, workers.0, zoom);
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let image = RgbImage {
            width: region.width,
            height: region.height,
            data: Arc::new(data),
        };
        self.stats.draws += 1;
        self.stats.max_workers = self.stats.max_workers.max(workers.0);
        self.stats.add(&stats);
        if let Some(ticket) = ticket {
            ticket.publish(&image);
        }
        self.remember(key, &image, capacity, zoom);
        Ok(image)
    }
    /// Imagen de la caché propia, que pasa a ser la más reciente.
    fn recall(&mut self, key: Key) -> Result<Option<RgbImage>> {
        let Some(i) = self.cache.iter().position(|(k, _)| *k == key) else {
            return Ok(None);
        };
        let hit = self.cache.remove(i).ok_or(Error::Render)?;
        self.cache.push_front(hit.clone());
        self.stats.cache_hits += 1;
        Ok(Some(hit.1))
    }
    /// Cuota de píxeles que queda fuera de la memoria de los sombreados.
    fn capacity(&self) -> usize {
        let limit = self.session.document.options().pixel_capacity();
        limit.saturating_sub(self.memory.bytes())
    }
    /// Hace sitio en la cuota para una imagen nueva. Devuelve la cuota y si
    /// solo cambia la escala respecto a la imagen más reciente.
    fn make_room(&mut self, key: Key) -> (usize, bool) {
        let capacity = self.capacity();
        // Al cambiar de escala, una página sin imágenes decodificadas
        // puede conservar las vistas anteriores con el espacio libre. Al
        // cambiar de página se devuelve la cuota antes de decodificar.
        let zoom = self.cache.front().is_some_and(|(previous, _)| {
            previous.page == key.page
                && previous.annotations == key.annotations
                && previous.scale != key.scale
        });
        if !zoom && self.used > capacity {
            self.evict_to(capacity);
        }
        (capacity, zoom)
    }
    /// Consulta la caché compartida si la imagen cabe en un tercio de la
    /// cuota. Espera si otra sesión ya la dibuja.
    fn acquire(
        &self,
        key: Key,
        capacity: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<shared::Access>> {
        let Region { width, height, .. } = key.region;
        if width as u64 * height as u64 <= (capacity / 3) as u64 && capacity > 0 {
            let doc = &self.session.document;
            doc.shared.acquire(key, cancelled).map(Some)
        } else {
            Ok(None)
        }
    }
    /// La página que se va a dibujar, sin anotaciones si están desactivadas.
    /// Rechaza una escala o una región fuera de los límites.
    fn prepare(
        &self,
        n: usize,
        scale: f64,
        region: Region,
        prepared: Option<pages::Page>,
    ) -> Result<pages::Page> {
        let mut page = match prepared {
            Some(page) => page,
            None => self.session.document.page(n)?,
        };
        if !self.annotations {
            page.annotations.clear();
        }
        let Region {
            x,
            y,
            width,
            height,
        } = region;
        let [w, h] = page.size;
        if !scale.is_finite()
            || scale <= 0.
            || scale > 65536.
            || x as f64 >= w * scale
            || y as f64 >= h * scale
            || !(1..=MAX_SIDE).contains(&width)
            || !(1..=MAX_SIDE).contains(&height)
        {
            return Err(Error::Size);
        }
        Ok(page)
    }
    /// Dibuja la página en una superficie nueva y devuelve lo que contó. Si
    /// sobre el papel no puede quedar bien, la repite en una superficie
    /// aislada y lo recuerda para la próxima vez.
    fn paint(
        &mut self,
        key: Key,
        page: &pages::Page,
        tile: Matrix,
        border: &centollo_raster::Path,
        workers: usize,
        stop: &Cancel,
    ) -> Result<(Canvas, Stats)> {
        let doc = &self.session.document;
        let options = doc.options();
        let Region { width, height, .. } = key.region;
        let (canvas, stats) = loop {
            let size = (width as usize, height as usize);
            let bytes = options.surface_bytes;
            // Una superficie aislada ocupa más. Si no cabe, se mezcla con el papel.
            let isolated = *self
                .isolated
                .entry(key.page)
                .or_insert_with(|| draw::layers::announces_blending(doc, &page.resources));
            let surface = isolated
                .then(|| Canvas::isolated(size.0, size.1, options.samples, bytes).ok())
                .flatten();
            let mut canvas = match surface {
                Some(canvas) => canvas,
                None => Canvas::new(size.0, size.1, options.samples, bytes)?,
            };
            canvas.set_threads(workers);
            canvas.clip(border, false)?;
            canvas.set_frame();
            canvas.expect_work();
            let mut stats = Stats {
                max_workers: workers,
                ..Stats::default()
            };
            let done = draw::page(
                doc,
                page,
                tile.concat(page.matrix),
                draw::Target {
                    canvas: &mut canvas,
                    paper: !isolated,
                    cancelled: stop,
                    stats: &mut stats,
                    memory: &self.memory,
                },
                &mut self.retained,
            )?;
            if done {
                break (canvas, stats);
            }
            self.isolated.insert(key.page, true);
        };
        self.memory.release();
        Ok((canvas, stats))
    }
    /// Convierte la superficie en los píxeles de la imagen. Devuelve también
    /// la cuota de píxeles, que ha cambiado al soltar la memoria del dibujo.
    fn export(
        &mut self,
        mut canvas: Canvas,
        region: Region,
        workers: usize,
        zoom: bool,
    ) -> (Box<[Rgb]>, usize) {
        // Los analizadores retenidos también cuentan para el límite de hilos.
        // Con pocos puestos dejarían la salida en uno solo, así que se sueltan
        // cuando hay trabajo para más. Crearlos de nuevo cuesta menos.
        if canvas.finish_lanes().min(workers) > workers.saturating_sub(self.retained.parsers.len())
        {
            self.retained.parsers.clear();
        }
        canvas.set_threads(workers.saturating_sub(self.retained.parsers.len()));
        let export = stage(Stage::Export);
        let capacity = self.capacity();
        let pixels = region.width as usize * region.height as usize;
        let mut recycled = Vec::new();
        // En lectura secuencial se expulsaría la imagen más antigua al guardar
        // la nueva. Solo tomarla si cabe el resultado y nadie más la utiliza.
        if !zoom
            && pixels * 3 <= capacity
            && self.used + pixels * 3 > capacity
            && self
                .cache
                .back()
                .is_some_and(|(_, image)| image.data.len() == pixels)
            && let Some((_, image)) = self.cache.pop_back()
        {
            self.used -= pixels * 3;
            if let Ok(data) = Arc::try_unwrap(image.data) {
                recycled = data.into_vec().into_iter().map(|p| p.0).collect();
            }
        }
        let data = canvas
            .finish_into(recycled)
            .into_iter()
            .map(Rgb)
            .collect::<Vec<_>>()
            .into_boxed_slice();
        export.end();
        (data, capacity)
    }
    fn evict_to(&mut self, limit: usize) {
        while self.used > limit {
            let Some((_, last)) = self.cache.pop_back() else {
                break;
            };
            self.used -= last.data.len() * 3;
        }
    }
    fn remember(&mut self, key: Key, image: &RgbImage, capacity: usize, zoom: bool) {
        let capacity = if zoom && self.retained.images.bytes == 0 {
            capacity + self.session.document.options().cache_bytes / 3
        } else {
            capacity
        };
        let cost = image.data.len() * 3;
        if cost <= capacity {
            self.evict_to(capacity - cost);
            if self.cache.len() >= 1024
                && let Some((_, img)) = self.cache.pop_back()
            {
                self.used -= img.data.len() * 3;
            }
            self.cache.push_front((key, image.clone()));
            self.used += cost
        }
    }
}
