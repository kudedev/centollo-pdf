# Arquitectura

Mapa del código del motor: qué hace cada módulo, quién lo llama y qué opción de compilación lo activa. Sirve para orientarse antes de leer el código. La API pública está en [API.md](API.md) y las opciones, en `Cargo.toml`.

Un módulo sin opción indicada se compila siempre.

## Paquetes

| Paquete | Carpeta | Qué hace | Quién lo usa |
|---|---|---|---|
| `centollo-pdf` | `src/` | El motor: abre el PDF, interpreta el contenido, dibuja, extrae texto y escribe | Las aplicaciones y el adaptador `centollo-arena` |
| `centollo-syntax` | `crates/syntax` | Objetos PDF, índice de referencias, recuperación de archivos dañados y protección | Casi todos los módulos del motor |
| `centollo-raster` | `crates/raster` | Rasterizador sin tipos PDF: trazados, recortes, mezcla y texturas sobre un lienzo | `draw`, `images`, `shade` y el renderizador |
| `centollo-gpu` | `crates/gpu` | Ejecutores que calculan sombreados en una GPU o en otro proceso | `offload`, `shade` y `calc`, con la opción `offload` |
| `centollo-ccitt`, `centollo-jbig2`, `centollo-jpeg2000` | `crates/` | Códecs de imagen derivados de Hayro | `codecs`, con las opciones `ccitt`, `jbig2` y `jpeg2000` |
| `scan-inflate` | `vendor/scan-inflate` | Descompresor zlib que se puede reanudar, para imágenes Flate grandes | `filters`, `images` y `shade`, con la opción `flate` |

## Recorrido de una página

1. `Document::open` y sus variantes, en `native/mod.rs`, toman los bytes de `source` y crean el índice con `centollo_syntax::Index`. Si el archivo está dañado, `repair` intenta recuperarlo, solo para la vista de lectura.
2. `pages` recorre el árbol de páginas y da el tamaño, los recursos y el contenido de cada una.
3. `Renderer`, en `native/mod.rs`, guarda las imágenes ya dibujadas y lo que retiene de un dibujo para el siguiente (`draw::Retained`: imágenes decodificadas, contenido grabado, formularios y analizadores). `Renderer::draw_until` sigue siempre el mismo orden: caché propia, sitio en la cuota de píxeles, reserva de la caché con `budget`, caché compartida entre sesiones (`shared`), preparación de la página, reserva de la superficie y de los hilos de `workers`, dibujo con `draw::page`, exportación y guardado. Cada etapa es un método con ese nombre: `recall`, `make_room`, `acquire`, `prepare`, `paint`, `export` y `remember`.
4. `draw` interpreta el contenido operador a operador. Usa `text` para las fuentes, `images` para las imágenes, `shade` para los degradados y `filters` para descomprimir los flujos.
5. Todo se pinta en un `Canvas` de `centollo-raster`, que devuelve los píxeles RGB.

La extracción de texto recorre el mismo intérprete sin lienzo: `text` llama a `draw::extract_cached`. La escritura parte de un documento abierto y crea un archivo nuevo desde `write`.

## Módulos de `src/`

| Módulo | Qué hace | Quién lo llama | Opción |
|---|---|---|---|
| `lib.rs` | Reexporta `Document`, `Error`, `Renderer` y `RgbImage`, y fija los límites de lado, páginas y tamaño de archivo | Las aplicaciones | |
| `native` | El motor. Se describe abajo | `lib.rs` | |
| `source` | Bytes del PDF durante toda la sesión: en memoria o como mapa del archivo | `native/mod.rs` | El mapa, con `mapped` |
| `linux`, `macos` | Copia y mapa del archivo propios de cada sistema | `source` | `mapped` |
| `workers` | Cupo de hilos activos que comparten las sesiones del proceso | El renderizador | |
| `trace` | Cronómetro por etapas. Sin la opción, sus llamadas no hacen nada | Todo el motor | `trace` |
| `bin/centollo-arena.rs` | Adaptador de línea de órdenes para PDF Arena y para los controles de `checks/` | | `arena` |

## Módulos de `src/native`

### `mod.rs`

Define `Document`, `Options`, `Error`, `Renderer`, `Session`, `RgbImage` y `Stats`. Abre el documento, da acceso a páginas, texto y anotaciones, y dibuja. Lo llaman las aplicaciones. Los demás módulos añaden métodos a `Document` y a `Renderer` desde sus propios bloques `impl`.

`Document` tiene cuatro campos: `inner`, el archivo abierto, que comparten todas sus vistas; `visible`, las capas cuya visibilidad ha cambiado la vista; `shared`, las imágenes que comparten sus renderizadores; y `edits`, los valores de formulario que ha cambiado. Los demás módulos leen las opciones, el índice, los bytes y el modo de lectura tolerante con los métodos internos `options()`, `index()`, `bytes()` y `preview()`, sin conocer la forma de `inner`.

### `budget`

Presupuesto de memoria por reservas. Varias ventanas pueden compartir uno sin bloquearse. Lo usan el renderizador, `draw`, `filters`, `images` y `shade` antes de reservar superficies y tablas.

### `calc`

Funciones de calculadora PDF, las de tipo 4. Es un programa cerrado que evalúa muchas muestras a la vez. Lo usa `shade`.

| Submódulo | Qué hace |
|---|---|
| `lanes` | Evalúa con registros enteros el principio de una función, cuando el dominio garantiza que cabe |
| `lanes/masked`, `lanes/modular` | Variantes para series que terminan en máscaras y para rondas modulares |
| `pieces` | Lee un programa largo entre varios hilos |
| `repeat` | Pliega sucesiones idénticas de bloques condicionales |
| `repeat/orbits`, `repeat/traps`, `repeat/watch` | Iteración de mapas cuadráticos por bloques, y detección de las órbitas que escapan o que ya no pueden escapar |
| `tail` | Evalúa por columnas el final de una función sin saltos |

### `codecs`

Une los códecs de imagen con el motor: JPEG, JPEG 2000, CCITT y JBIG2. Lo usa `images`. Se compila con cualquiera de las opciones `jpeg`, `jpeg2000`, `ccitt` o `jbig2`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `stripes` | Reparte un JPEG secuencial entre hilos por sus marcas de reinicio | `jpeg` |
| `entropy` | Separa las filas de un JPEG sin marcas de reinicio | `jpeg` |

### `draw`

El intérprete de contenido. `draw.rs` contiene el estado gráfico (`State`), el intérprete (`Draw`) y el bucle de lectura (`Draw::feed`). El bucle avanza de un token a otro. La lectura de operandos e imágenes en línea y el reparto de series entre hilos están en métodos aparte, junto a él. El reparto por operador (`Draw::operator`) está en `operators`. Lo llaman el renderizador, con `draw::page`, y `text`, con `draw::extract_cached`. Usa `text`, `images`, `shade`, `filters`, `pages`, `interactive` y `budget`.

Los submódulos son de tres clases. Unos interpretan una parte del contenido:

| Submódulo | Qué hace | Opción |
|---|---|---|
| `operators` | `Draw::operator`: descarta los operadores sin efecto y reparte los demás. Los de trazado y los de una sola expresión se resuelven ahí | |
| `operators/state`, `color`, `paint`, `text`, `external`, `marked` | Una familia de operadores cada uno: estado gráfico, color, pintura, texto, objetos externos y contenido marcado | `fonts` en `text` |
| `colors` | Espacios de color y conversión a RGB. También lo usan `images` y `shade` | |
| `layers` | Grupos de transparencia, máscaras suaves, modos de mezcla y sobreimpresión | |
| `mixing` | Averigua si un grupo usa algún modo de mezcla | |
| `patterns`, `tiling` | Patrones vectoriales, rectos y girados | |
| `annotations` | Dibuja las anotaciones y los controles de formulario de la página | |
| `markup` | Crea el aspecto de las anotaciones que no traen el suyo | |
| `type3` | Dibuja los caracteres de las fuentes Type 3 | `fonts` |
| `plate` | Separación de una tinta plana, para `Document::spot_plate` | |
| `recovery` | Tolerancia a errores de sintaxis, solo en la vista de lectura | |

Otros son rutas rápidas. Reconocen una serie larga de operadores del mismo tipo y la tratan de una vez, a veces entre varios hilos. Si la serie no cumple sus condiciones, sigue el intérprete general:

| Submódulo | Serie que reconoce | Opción |
|---|---|---|
| `segments` | Segmentos y curvas | |
| `geometry` | Trazados independientes, que se dividen entre hilos | |
| `dots` | Puntos de planos vectoriales | |
| `specks`, `specks/reader` | Marcas diminutas y opacas del mismo color | |
| `flow` | Rellenos o marcas de un flujo largo, leídos por adelantado | |
| `deferred` | Rellenos pesados de una página corta, calculados mientras se sigue leyendo | |
| `labels` | Etiquetas de una sola cadena de texto | `fonts` |
| `pictures` | Fotografías independientes, decodificadas por adelantado | `jpeg` |
| `assembly` | Grupos de transparencia que solo colocan otros grupos, girados | |

Y otros guardan trabajo entre dibujos:

| Submódulo | Qué guarda |
|---|---|
| `list` | La lista de instrucciones de una página, para repetirla al ampliar o desplazar |
| `forms` | Los formularios vectoriales opacos ya dibujados |
| `parallel` | Los hilos del renderizador entre flujos |

### `filters`

Descomprime los flujos: Flate, LZW, ASCII85, ASCIIHex, RunLength, Brotli y los predictores. Lo usan casi todos los módulos. Flate necesita la opción `flate` y Brotli, `brotli`. El submódulo `paeth` deshace el filtro de Paeth de PNG.

### `images`

Lee las imágenes, las reduce al tamaño de la página y las pinta. Lo usan `draw`, `shade`, `structure` y `write`. Usa `codecs`, `filters` y `draw::colors`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `cells` | Reduce una imagen por áreas y convierte su color, por bandas y en varios hilos | |
| `reduce` | Acumulación de columnas RGB para la reducción | `flate` |
| `fold` | Reduce una imagen RGB gigante mientras se descomprime | `flate` |
| `window` | Reutiliza puntos de reanudación de un flujo Flate ya verificado | `flate` |
| `viewport` | Lee por filas los escaneos que no caben enteros en memoria | |
| `frame` | Coloca la imagen reducida sobre los píxeles del lienzo | |
| `smooth` | Pinta una imagen interpolada o con una máscara de otra resolución | |
| `palette` | Tabla de color de las imágenes indexadas | |
| `icc` | Transformaciones de perfiles ICC. También lo usan `draw::colors` y `shade` | `icc` |
| `inks` | Conversión de CMYK a sRGB para perfiles de tabla en Lab | `icc` |

### `interactive`

Datos de navegación: anotaciones, marcadores y destinos. Leerlos no abre archivos ni ejecuta acciones. Lo usan `draw`, `optional`, `structure` y `write`.

| Submódulo | Qué hace |
|---|---|
| `fields` | Campos AcroForm por página, con sus valores y apariencias |
| `attachments` | Archivos incrustados |
| `trees` | Etiquetas de página y destinos con nombre, en los árboles de nombres y de números |

### `offload`

Uso opcional de una GPU para los sombreados que calculan enteros. Entrega lotes a un ejecutor de `centollo-gpu` y sigue trabajando en la CPU. Lo usa `shade`. Se activa con `offload`. Sin la opción, un módulo vacío en `mod.rs` ofrece las mismas funciones.

### `optional`

Grupos de contenido opcional, las capas. Cada vista conserva su configuración. Lo usa `mod.rs`, que pasa al intérprete qué capas se ven.

### `pages`

Árbol de páginas. Da para cada página su tamaño, su matriz, sus recursos, su contenido y sus anotaciones. Lo usan `mod.rs`, `draw`, `interactive` y `write`. El submódulo `leaves` recorre entre varios hilos los árboles muy largos.

### `repair`

Recuperación de lectura de archivos dañados. Añade métodos a `Document`. La edición conserva la apertura estricta.

### `shade`

Degradados y mallas, los sombreados de tipo 1 a 7, y las funciones PDF que los colorean. Lo usa `draw`. Usa `calc`, `images`, `draw::colors`, `filters` y `offload`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `functions` | Funciones muestreadas, con interpolación multilineal | |
| `ramp` | Colores de un degradado por tramos de su parámetro | |
| `sweep` | Parámetro de un degradado axial o radial, varios píxeles a la vez | |
| `mesh`, `mesh/dense`, `mesh/patches` | Mallas de triángulos, rejillas densas y parches de Coons y tensoriales | |
| `programs` | Funciones ya analizadas, para no repetir el análisis al ampliar | |
| `orbits` | Dibujo de las funciones que iteran un mapa | `simd` |
| `split` | Reparto de una función entre la CPU y un ejecutor | `offload` |

### `shared`

Comparte las páginas ya dibujadas entre los renderizadores de una misma revisión y evita que dos dibujen la misma a la vez. Solo guarda referencias débiles. Lo usa el renderizador.

### `structure`

Acceso de bajo nivel para editores: objetos, diccionarios y flujos con sus referencias originales. Es público. Lo usan las aplicaciones y `pages`. Usa `write` para serializar. Se activa con `write`.

| Submódulo | Qué hace |
|---|---|
| `inspect` | Propiedades del documento, de las páginas y de las fuentes |
| `files` | Archivos asociados y relacionados |
| `tagged` | Estructura lógica y particiones de PDF 2.0 |

### `text`

Fuentes y texto: carga las fuentes simples y CID, elige los glifos y extrae el texto. Lo usan `draw` y `write`. Se activa con `fonts`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `encoding` | Selección de glifos en fuentes simples | |
| `cmap`, `cmap/embedded` | CMap de ToUnicode y de códigos a CID | |
| `cjk` | CMap predefinidos y fuente de sustitución para chino, japonés y coreano | `cjk` |
| `arabic` | Sustitución en texto árabe sin fuente incrustada | `arabic` |
| `substitute`, `symbols` | Fuentes de sustitución latinas y de símbolos | |
| `locations` | Recuperación de tablas de glifos TrueType dañadas | |
| `type3` | Fuentes Type 3 | |
| `reading`, `reading/blocks`, `reading/bidi` | Orden de lectura a partir de la geometría | |
| `search` | Búsqueda y selección | |

### `tiles`

Entrega progresiva de la página en teselas al desplazar la ventana. Añade métodos a `Session` y a `Renderer`.

### `write`

Edición y guardado. Parte de un documento abierto y crea un archivo nuevo, sin modificar el de entrada. Es público. Lo usan las aplicaciones y `structure`. Se activa con `write`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `encode`, `encode/packed`, `encode/raster` | Serialización, flujos de objetos y documentos de solo imagen | |
| `revision` | Revisión nueva sobre el documento original | |
| `objects`, `objects/scan`, `objects/text`, `objects/reflow` | Selección y edición de objetos del contenido de una página | |
| `graphics`, `marks`, `annotations` | Contenido vectorial, marcas y anotaciones nuevas | |
| `fields`, `design`, `design/build`, `styled` | Valores y estructura de los formularios | `styled`, con `fonts` |
| `glyphs`, `ocr` | Texto Unicode nuevo y capa de texto buscable | `glyphs`, con `fonts` |
| `organize`, `organize/assembly`, `organize/forms`, `organize/labels`, `organize/navigation` | Reordenar, unir y extraer páginas | |
| `metadata`, `attachments` | Propiedades del documento y archivos incrustados | |
| `optimize` | Optimización sin pérdida | `flate` |
| `protected` | Edición de documentos con contraseña | `passwords` |
| `signature` y sus submódulos | Firma digital y, en `signature/verify`, comprobación de firmas | `signatures`. La comprobación, con `verification` |
| `xfa`, `xfa/flow` | Datos y plantillas XFA | |

## Dependencias entre módulos de `src/native`

Cada fila dice qué otros módulos nombra un módulo. `mod.rs` los usa todos. Además, cualquier módulo puede llamar a los métodos que otro añade a `Document`: esas llamadas no aparecen aquí.

| Módulo | Usa |
|---|---|
| `draw` | `budget`, `filters`, `images`, `interactive`, `pages`, `shade`, `text` |
| `filters` | `budget` |
| `images` | `budget`, `codecs`, `draw`, `filters` |
| `interactive` | `filters`, `pages` |
| `optional` | `interactive` |
| `pages` | `structure` |
| `repair` | `filters` |
| `shade` | `budget`, `calc`, `draw`, `filters`, `images`, `offload` |
| `structure` | `filters`, `images`, `interactive`, `write` |
| `text` | `draw`, `filters` |
| `write` | `filters`, `images`, `interactive`, `pages`, `text` |

`budget`, `calc`, `codecs`, `offload`, `shared` y `tiles` no nombran a ningún otro.

Hay dependencias en los dos sentidos:

- `draw` e `images`: `images` usa `draw::colors`, y `draw::colors` usa `images::icc`, `images::palette` e `images::INKS`.
- `draw` y `shade`: `shade` usa `draw::colors`, y `draw::colors` usa `shade::Function`.
- `draw` y `text`: `text` llama a `draw::extract_cached` para extraer el texto.
- `pages`, `structure` y `write` forman un ciclo: `pages` usa `structure::PageInfo`, `structure` usa `write::encode` y `write::objects`, y `write` usa `pages`.

## `crates/raster`

Rasterizador en coordenadas de la superficie. No conoce tipos PDF. `lib.rs` contiene la matriz (`Matrix`), el trazado (`Path`), el cálculo de cruces y el lienzo (`Canvas`).

| Módulo | Qué hace |
|---|---|
| `stroke` y sus submódulos | Trazos: uniones, extremos, guiones, líneas finas y puntos |
| `blend` | Modos de mezcla |
| `clip` | Zona visible. Casi todos los recortes son cajas |
| `texture` | Pinta por filas las imágenes, los grupos, los patrones y los degradados |
| `mosaic` | Montaje de texturas giradas |
| `runs`, `queue` | Rellenos opacos que se guardan en orden y se pintan juntos |
| `batch` | Prepara geometría independiente sobre un recorte fijo, para varios hilos |
| `boxes` | Contornos rectangulares de planos con muchos subtrazados |
| `density` | Une piezas finas y contornos con el mismo sentido de giro |
| `monotone` | Cortes de cadenas ascendentes y descendentes |
| `stripes` | Recortes seguidos sobre un fondo que cubre la página |
| `specks` | Marcas diminutas de un mismo color |
| `blit` | Copia directa de una imagen opaca que cubre la tesela |
| `twin` | Superficies aisladas con mucho dibujo |
| `winding` | Rellenos con demasiados cruces para ordenarlos |

## `crates/syntax`

| Módulo | Qué hace |
|---|---|
| `lib.rs` | Objetos PDF, lector léxico (`Cursor`) y referencias |
| `index` | Índice de referencias cruzadas y apertura del archivo |
| `index/strict` | Lectura sin tolerancia de lo añadido tras una revisión |
| `index/recovery`, `index/salvage` | Recuperación de archivos dañados |
| `direct` | Valores indirectos en claves que se leen en su sitio |
| `protection`, `protected_output` | Lectura y escritura del diccionario de protección. Opción `passwords`. La escritura necesita además `write` |

## `crates/gpu`

| Módulo | Qué hace |
|---|---|
| `executor` | Contrato entre el motor y quien calcula los lotes |
| `rounds` | La operación de los lotes |
| `device` | Ejecutor sobre wgpu. Opción `device` |
| `remote`, `wire` | Ejecutor en otro proceso y su formato binario |
| `simulated` | Ejecutores sin GPU, para las pruebas |

## Códecs y `vendor/`

`crates/ccitt`, `crates/jbig2` y `crates/jpeg2000` derivan de Hayro y conservan su estructura, para poder traer sus correcciones. `vendor/scan-inflate` es código propio. `vendor/tests` guarda los PDF de prueba.
