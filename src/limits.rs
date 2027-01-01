//! Umbrales de memoria y de tamaño del motor. Aquí están los que no salen de
//! `Options`: lo que se admite de un archivo, lo que se aparta para cada tarea
//! y desde qué tamaño compensa otro camino. Los que forman parte de un
//! algoritmo siguen junto a él, con nombre.
//!
//! Van en bytes si no se dice otra cosa. Cambiar uno del primer grupo cambia
//! qué documentos se abren. Los demás solo deberían cambiar el tiempo y la
//! memoria.

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;

// Lo que se admite de un archivo, ya sin comprimir. Si algo lo supera, se
// rechaza o se da un error.

/// Un CMap, propio de una fuente o el que dice qué texto representa.
pub(crate) const CMAP: usize = 8 * MIB;
/// El programa de una fuente, al leerlo y al incrustarlo.
pub(crate) const FONT: usize = 32 * MIB;
/// Una de las fuentes de estilo que trae el motor.
pub(crate) const FACE: usize = 512 * KIB;
/// El texto extraído de una página, su orden de lectura y lo que se busca en él.
pub(crate) const TEXT: usize = 32 * MIB;
/// Un perfil de color.
pub(crate) const PROFILE: u64 = 8 * MIB as u64;
/// Contenido de página que no se puede interpretar aún porque empieza por un
/// operando sin cerrar.
pub(crate) const OPERAND: usize = MIB;
/// El archivo que se intenta recuperar si su índice está dañado.
pub(crate) const REPAIR: usize = 16 * MIB;
/// El texto de los campos de una página, y el del valor de un campo.
pub(crate) const FIELDS: usize = 16 * MIB;
/// Los nombres y las descripciones de los archivos adjuntos.
pub(crate) const ATTACHMENTS: usize = 16 * MIB;
/// Los datos del árbol de estructura.
pub(crate) const STRUCTURE: usize = 64 * MIB;
/// Las palabras de una página que se importan de un OCR.
pub(crate) const OCR: usize = 16 * MIB;
/// Los valores y los nombres de las opciones de un control nuevo.
pub(crate) const CHOICES: usize = MIB;
/// Un certificado.
pub(crate) const CERTIFICATE: usize = 64 * KIB;
/// Un flujo del almacén de validación de firmas, y todos juntos.
pub(crate) const RECORD: usize = 32 * MIB;
pub(crate) const RECORDS: usize = 64 * MIB;

// Lo que se escribe.

/// El PDF hecho de imágenes de las páginas.
pub(crate) const RASTER: usize = 256 * MIB;
/// Los objetos que se juntan en un flujo de objetos.
pub(crate) const PACKED: usize = 128 * KIB;
/// Un flujo que se descomprime para comprimirlo mejor o compararlo con otros.
pub(crate) const RECODED: usize = 32 * MIB;
/// Lo que se procesa entre dos comprobaciones de cancelación.
pub(crate) const STEP: usize = 256 * KIB;
/// Lo que se junta antes de escribir en el archivo.
pub(crate) const OUTPUT: usize = 128 * KIB;
/// Lo que sale de una vez del compresor.
pub(crate) const DEFLATED: usize = 64 * KIB;

// Memoria que se aparta o se reparte. Salvo las tres primeras, que son partes
// de `Options::cache_bytes`, sale de `Options::surface_bytes`.

/// Formularios y fuentes que se guardan para la página siguiente.
pub(crate) const FORMS: usize = 8 * MIB;
/// Funciones analizadas que se guardan.
pub(crate) const PROGRAMS: usize = 2 * MIB;
/// La lista de operaciones de una página. Un contenido más largo no se graba.
pub(crate) const LIST: usize = MIB;
/// Los flujos de objetos ya descomprimidos de un documento.
pub(crate) const OBJECTS: u64 = 64 * MIB as u64;
/// Las tablas de un perfil CMYK, y las de otro perfil.
pub(crate) const CMYK_TABLES: usize = 4 * MIB;
pub(crate) const PROFILE_TABLES: usize = 512 * KIB;
/// Cada hilo que descomprime por zonas: unos 2 MiB de salida, 1 MiB de entrada
/// y su historial.
pub(crate) const INFLATER: usize = 6 * MIB;
/// Lo que se dibuja aparte, entre todos los hilos, y lo mismo si son recortes,
/// que conservan sus puntos hasta que se aplican.
pub(crate) const APART: usize = 48 * MIB;
pub(crate) const CLIPS: usize = 128 * MIB;
/// Un lote de geometría dentro de un formulario, con la página aún abierta.
pub(crate) const FORM_BATCH: usize = 6 * MIB;
/// Las imágenes que se leen mientras sigue el dibujo.
pub(crate) const PICTURES: usize = 192 * MIB;
/// El índice de los parches visibles de una malla.
pub(crate) const PATCHES: usize = 8 * MIB;
/// La ventana de descompresión de cada hilo que amplía una zona de una imagen.
pub(crate) const WINDOW: usize = 512 * KIB;
/// Reducción directa de una imagen: lo común, lo de cada hilo, lo que añade a
/// cada uno reducir sus propias filas, y las filas a medio sumar.
pub(crate) const REDUCTION: usize = 12 * MIB;
pub(crate) const REDUCER: usize = 10 * MIB;
pub(crate) const FOLDER: usize = 2 * MIB;
pub(crate) const SUMS: usize = 4 * MIB;
/// La cola de la reducción directa con todos los hilos que admite.
pub(crate) const QUEUE: usize = 232 * MIB;
/// Las filas que se suman de una vez, para que sigan en la caché del procesador.
pub(crate) const GROUP: usize = 256 * KIB;
/// Las filas de un JPEG que se decodifican de una vez.
pub(crate) const STRIPE: usize = 2 * MIB;
/// La primera reserva para un flujo cuyo tamaño no se conoce.
pub(crate) const GUESS: usize = MIB;
/// El búfer con el que cada hilo lee los flujos de objetos del árbol de páginas.
/// Uno que no quepa se lee como los demás.
pub(crate) const NODES: usize = 64 * KIB;

// Desde qué tamaño, o hasta cuál, compensa otro camino.

/// Un índice de objetos que se descomprime entre varios hilos.
pub(crate) const INDEX: usize = 16 * MIB;
/// Una imagen, sin comprimir, que se reduce mientras se descomprime y guarda
/// puntos de acceso.
pub(crate) const HUGE: usize = 64 * MIB;
/// Una imagen en la que cada hilo reduce lo que descomprime, y otra que admite
/// más hilos.
pub(crate) const GIANT: usize = 256 * MIB;
pub(crate) const COLOSSAL: usize = 512 * MIB;
/// Las muestras de un JPEG que se decodifica por filas.
pub(crate) const ROWS: usize = 4 * MIB;
/// Una imagen comprimida que se lee por ventanas del archivo proyectado.
pub(crate) const MAPPED: usize = 8 * MIB;
/// Los píxeles de una imagen que puede leer otro hilo.
pub(crate) const PICTURE: usize = 2 * MIB;
/// Los datos comprimidos de un sombreado que se leen por ventanas.
pub(crate) const SHADING: usize = 4 * MIB;
/// Los datos de una malla para cada hilo.
pub(crate) const MESH: usize = 2 * MIB;
/// El contenido comprimido que se descomprime aparte del dibujo, y el mayor que
/// se descomprime entre varios hilos.
pub(crate) const CONTENT: usize = 512 * KIB;
pub(crate) const LONGEST: usize = 1024 * MIB;
/// El contenido comprimido al que se le admite un final sin cerrar, si el
/// archivo está dañado.
pub(crate) const UNFINISHED: usize = 4 * MIB;
/// El trozo de contenido ya descomprimido que recibe el intérprete.
pub(crate) const PIECE: usize = 64 * KIB;
/// La superficie con la que se analiza el contenido entre varios hilos, y la
/// que basta para las series de puntos.
pub(crate) const PARSERS: usize = 8 * MIB;
pub(crate) const DOTS: usize = 4 * MIB;
/// El contenido para cada hilo que lo analiza, y el de las series de puntos y
/// de rellenos, que cuestan más.
pub(crate) const SHARE: usize = 64 * KIB;
pub(crate) const DENSE_SHARE: usize = 48 * KIB;
/// El contenido que se analiza de una vez entre varios hilos: en general, el de
/// una serie de rellenos y el mayor de una serie con recortes.
pub(crate) const SPREAD: usize = 4 * MIB;
pub(crate) const FILLS: usize = 2 * MIB;
pub(crate) const SERIES: usize = 5 * MIB;
/// El contenido pendiente con el que se buscan trazados largos, y cuánto se
/// avanza hasta volver a buscarlos.
pub(crate) const LINES: usize = 192 * KIB;
pub(crate) const PAUSE: usize = 128 * KIB;
/// Los puntos de un trazado que se pinta entre varios hilos.
pub(crate) const PATH: usize = MIB;
/// El principio de un programa en el que se busca trabajo para una GPU.
pub(crate) const PROMISE: usize = 64 * KIB;
