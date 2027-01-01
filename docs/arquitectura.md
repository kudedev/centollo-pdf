# Arquitectura

Mapa del código del motor: qué hace cada módulo, quién lo llama y qué opción de compilación lo activa. Sirve para orientarse antes de leer el código. La API pública está en [API.md](API.md) y las opciones, en `Cargo.toml`.

Un módulo sin opción indicada se compila siempre.

## Paquetes

| Paquete | Carpeta | Qué hace | Quién lo usa |
|---|---|---|---|
| `centollo-pdf` | `src/` | El motor: abre el PDF, interpreta el contenido, dibuja, extrae texto y escribe | Las aplicaciones y el adaptador `centollo-arena` |
| `centollo-syntax` | `crates/syntax` | Objetos PDF, índice de referencias, recuperación de archivos dañados y protección | Casi todos los módulos del motor |
| `centollo-raster` | `crates/raster` | Rasterizador sin tipos PDF: trazados, recortes, mezcla y texturas sobre un lienzo | `color`, `draw`, `images`, `shade` y el renderizador |
| `centollo-gpu` | `crates/gpu` | Ejecutores que calculan sombreados en una GPU o en otro proceso | `offload`, `shade` y `calc`, con la opción `offload` |
| `centollo-ccitt`, `centollo-jbig2`, `centollo-jpeg2000` | `crates/` | Códecs de imagen derivados de Hayro | `codecs`, con las opciones `ccitt`, `jbig2` y `jpeg2000` |
| `scan-inflate` | `vendor/scan-inflate` | Descompresor zlib que se puede reanudar, para imágenes Flate grandes | `color`, `filters`, `images` y `shade`, con la opción `flate` |

## Recorrido de una página

1. `Document::open` y sus variantes, en `native/mod.rs`, toman los bytes de `source` y crean el índice con `centollo_syntax::Index`. Si el archivo está dañado, `repair` intenta recuperarlo, solo para la vista de lectura.
2. `pages` recorre el árbol de páginas y da el tamaño, los recursos y el contenido de cada una.
3. `Renderer`, en `native/mod.rs`, guarda las imágenes ya dibujadas y lo que retiene de un dibujo para el siguiente (`draw::Retained`: imágenes decodificadas, contenido grabado, formularios y analizadores). `Renderer::draw_until` sigue siempre el mismo orden: caché propia, sitio en la cuota de píxeles, reserva de la caché con `budget`, caché compartida entre sesiones (`shared`), preparación de la página, reserva de la superficie y de los hilos de `workers`, dibujo con `draw::page`, exportación y guardado. Cada etapa es un método con ese nombre: `recall`, `make_room`, `acquire`, `prepare`, `paint`, `export` y `remember`.
4. `draw` interpreta el contenido operador a operador. Usa `text` para las fuentes, `images` para las imágenes, `shade` para los degradados y `filters` para descomprimir los flujos.
5. Todo se pinta en un `Canvas` de `centollo-raster`, que devuelve los píxeles RGB.

La extracción de texto recorre el mismo intérprete sin lienzo: `mod.rs` llama a `draw::fonts::extract`. La escritura parte de un documento abierto y crea un archivo nuevo desde `write`.

## Módulos de `src/`

| Módulo | Qué hace | Quién lo llama | Opción |
|---|---|---|---|
| `lib.rs` | Reexporta `Document`, `Error`, `Renderer` y `RgbImage`, y fija los límites de lado, páginas y tamaño de archivo | Las aplicaciones | |
| `native` | El motor. Se describe abajo | `lib.rs` | |
| `source` | Bytes del PDF durante toda la sesión: en memoria o como mapa del archivo | `native/mod.rs` | El mapa, con `mapped` |
| `linux`, `macos` | Copia y mapa del archivo propios de cada sistema | `source` | `mapped` |
| `workers` | Cupo de hilos activos que comparten las sesiones del proceso | El renderizador | |
| `limits` | Umbrales de memoria y de tamaño que no salen de `Options`, con lo que limita cada uno | Todo el motor | |
| `trace` | Cronómetro por etapas. Sin la opción, sus llamadas no hacen nada | Todo el motor | `trace` |
| `bin/centollo-arena.rs` | Adaptador de línea de órdenes para PDF Arena y para los controles de `checks/` | | `arena` |

## Módulos de `src/native`

### `mod.rs`

Define `Document`, `Options`, `Error`, `Renderer`, `Session`, `RgbImage` y `Stats`. Abre el documento, da acceso a páginas, texto y anotaciones, y dibuja. Lo llaman las aplicaciones. Los demás módulos añaden métodos a `Document` y a `Renderer` desde sus propios bloques `impl`.

Aquí está también la entrada de la extracción de texto: `Document::text`, `text_page`, `reading_page`, `is_scan` y el lector secuencial `TextReader`, que recorre las páginas en orden y entrega a cada una las fuentes simples que dejó cargadas la anterior. Todos llaman al intérprete de `draw`, que usa a `text`. Así `text` no necesita nombrar a `draw`.

`Document` tiene cuatro campos: `inner`, el archivo abierto, que comparten todas sus vistas; `visible`, las capas cuya visibilidad ha cambiado la vista; `shared`, las imágenes que comparten sus renderizadores; y `edits`, los valores de formulario que ha cambiado. Los demás módulos leen las opciones, el índice, los bytes y el modo de lectura tolerante con los métodos internos `options()`, `index()`, `bytes()` y `preview()`, sin conocer la forma de `inner`.

### `budget`

Presupuesto de memoria por reservas. Varias ventanas pueden compartir uno sin bloquearse. Lo usan el renderizador, `color`, `draw`, `filters` y `shade` antes de reservar superficies y tablas.

### `calc`

Funciones de calculadora PDF, las de tipo 4. Es un programa cerrado que evalúa muchas muestras a la vez. Lo usan `color`, en sus funciones, y `shade`.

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

### `color`

Lo que convierte componentes en colores. Lo usan `draw`, `images` y `shade`, y no usa a ninguno de los tres. Usa `budget`, `calc`, `filters` y `operands`. `color.rs` define la intención de color (`Intent`) y el máximo de tintas de un color (`INKS`), y ofrece los nombres de `space` sin el del archivo: `color::Space`, `color::load`.

Dentro, cada pieza usa solo las de un orden menor:

| Orden | Submódulo | Qué hace | Opción |
|:---:|---|---|---|
| 1 | `icc` | Transformaciones de perfiles ICC, conversión de CMYK y caché de los perfiles de un documento. Sin la opción, un módulo de `color.rs` ofrece los mismos nombres: ningún perfil se lee y CMYK se convierte restando | `icc` |
| 1 | `inks` | Conversión de CMYK a sRGB para perfiles de tabla en Lab | `icc` |
| 2 | `function` | Funciones PDF de los tipos 0, 2, 3 y 4: su carga, su coste y su evaluación. También la lectura de su flujo, que usan las mallas de `shade` | |
| 2 | `function/functions` | Funciones muestreadas, con interpolación multilineal, y funciones por tramos | |
| 3 | `space` | Espacios de color: su carga, su número de componentes y su conversión a RGB. También el color de dispositivo de unos operandos | |
| 3 | `palette` | Tabla de color de un espacio `Indexed` | |

`space` y `palette` se llaman entre sí, y no se puede evitar: un espacio puede ser una paleta, y la base de una paleta es otro espacio (ISO 32000-2, 8.6.6.3).

La forma de un espacio (`Space`) y la de una función (`Function`) son privadas de `color`. Quien necesita algo de su interior lo pide con un método:

- **`draw/colors.rs`** conserva el `impl State`: el cambio de intención y el color del relleno y del trazo. Pide el perfil ICC de un espacio con `Space::profile`.
- **`shade`** conserva los sombreados y sus rutas rápidas. Pregunta a una función por sus intervalos, con `domain` y `range`, y por su programa de calculadora, con `program`, para repartirlo por lotes o enviarlo a la GPU. Al guardar una función en su caché le pide, con `reduce`, que descarte lo que ya no hace falta para evaluarla.

Nada de `color` forma parte de la API pública.

### `draw`

El intérprete de contenido. `draw.rs` contiene el estado gráfico (`State`), el intérprete (`Draw`) y el bucle de lectura (`Draw::feed`). El bucle avanza de un token a otro. La lectura de operandos e imágenes en línea y el reparto de series entre hilos están en métodos aparte, junto a él. Lo que ese reparto lleva de un operador a otro está en un solo campo de `Draw`, de tipo `Handoff`. El reparto por operador (`Draw::operator`) está en `operators`. Lo llaman el renderizador, con `draw::page`, y la entrada de la extracción de texto, con `draw::fonts::extract`. Usa `color`, `text`, `images`, `shade`, `filters`, `pages`, `interactive`, `operands` y `budget`.

Los submódulos son de tres clases. Unos interpretan una parte del contenido:

| Submódulo | Qué hace | Opción |
|---|---|---|
| `operators` | `Draw::operator`: descarta los operadores sin efecto y reparte los demás. Los de trazado y los de una sola expresión se resuelven ahí | |
| `operators/state`, `color`, `paint`, `text`, `external`, `marked` | Una familia de operadores cada uno: estado gráfico, color, pintura, texto, objetos externos y contenido marcado | `fonts` en `text` |
| `colors` | El color del relleno y del trazo en el estado gráfico: el cambio de intención y el color de unos operandos en el espacio vigente | |
| `layers` | Grupos de transparencia, máscaras suaves, modos de mezcla y sobreimpresión | |
| `mixing` | Averigua si un grupo usa algún modo de mezcla | |
| `patterns`, `tiling` | Patrones vectoriales, rectos y girados | |
| `annotations` | Dibuja las anotaciones y los controles de formulario de la página | |
| `markup` | Crea el aspecto de las anotaciones que no traen el suyo | |
| `fonts` | Lo que el intérprete pide a las fuentes, y la extracción del texto. Sin la opción, un módulo de `draw.rs` ofrece los mismos nombres y no hace nada | `fonts` |
| `type3` | Dibuja los caracteres de las fuentes Type 3 | `fonts` |
| `plate` | Separación de una tinta plana: qué nombres valen y el dibujo de la plancha. La entrada, `Document::spot_plate`, está en `mod.rs` | |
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

Lee las imágenes, las reduce al tamaño de la página y las pinta. Lo usan `draw`, `shade`, `structure` y `write`. Usa `codecs`, `color` y `filters`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `cells` | Reduce una imagen por áreas y convierte su color, por bandas y en varios hilos | |
| `reduce` | Acumulación de columnas RGB para la reducción | `flate` |
| `fold` | Reduce una imagen RGB gigante mientras se descomprime | `flate` |
| `window` | Reutiliza puntos de reanudación de un flujo Flate ya verificado | `flate` |
| `viewport` | Lee por filas los escaneos que no caben enteros en memoria | |
| `frame` | Coloca la imagen reducida sobre los píxeles del lienzo | |
| `smooth` | Pinta una imagen interpolada o con una máscara de otra resolución | |

### `interactive`

Datos de navegación: anotaciones, marcadores y destinos. Leerlos no abre archivos ni ejecuta acciones. Lo usan `draw`, `optional`, `structure` y `write`.

| Submódulo | Qué hace |
|---|---|
| `fields` | Campos AcroForm por página, con sus valores y apariencias |
| `attachments` | Archivos incrustados |
| `trees` | Etiquetas de página y destinos con nombre, en los árboles de nombres y de números |

### `offload`

Uso opcional de una GPU para los sombreados que calculan enteros. Entrega lotes a un ejecutor de `centollo-gpu` y sigue trabajando en la CPU. Lo usa `shade`. Se activa con `offload`. Sin la opción, un módulo vacío en `mod.rs` ofrece las mismas funciones.

### `operands`

Operandos de un operador de contenido, para quien los interpreta. Tiene una función, `nums`, que lee un número fijo de operandos numéricos. Lo usan `draw` y `color`. No usa ningún otro módulo.

### `optional`

Grupos de contenido opcional, las capas. Cada vista conserva su configuración. Lo usa `mod.rs`, que pasa al intérprete qué capas se ven.

### `pages`

Árbol de páginas. Da para cada página su tamaño, su matriz, sus recursos, su contenido y sus anotaciones. Lo usan `mod.rs`, `draw`, `interactive`, `structure` y `write`. Usa `filters`. El submódulo `leaves` recorre entre varios hilos los árboles muy largos.

Con `write` se activan dos piezas más. `PageInfo`, la geometría y la referencia de una hoja, se define aquí y es pública como `structure::PageInfo`. El submódulo `content` sirve a los dos lectores estrictos del contenido, la edición y la búsqueda de archivos asociados: `decoded` une los flujos de una página y `operands` junta los operandos de cada instrucción.

### `repair`

Recuperación de lectura de archivos dañados. Añade métodos a `Document`. La edición conserva la apertura estricta.

### `shade`

Degradados y mallas, los sombreados de tipo 1 a 7. Las funciones PDF que los colorean están en `color::function`. Lo usa `draw`. Usa `budget`, `calc`, `color`, `filters` y `offload`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `ramp` | Colores de un degradado por tramos de su parámetro | |
| `sweep` | Parámetro de un degradado axial o radial, varios píxeles a la vez | |
| `mesh`, `mesh/dense`, `mesh/patches` | Mallas de triángulos, rejillas densas y parches de Coons y tensoriales | |
| `programs` | Funciones ya analizadas, para no repetir el análisis al ampliar | |
| `orbits` | Dibujo de las funciones que iteran un mapa | `simd` |
| `split` | Reparto de una función entre la CPU y un ejecutor | `offload` |

### `shared`

Comparte las páginas ya dibujadas entre los renderizadores de una misma revisión y evita que dos dibujen la misma a la vez. Solo guarda referencias débiles. Lo usa el renderizador.

### `structure`

Acceso de bajo nivel para editores: objetos, diccionarios y flujos con sus referencias originales. Es público. Lo usan las aplicaciones y `write`. Se activa con `write`.

| Submódulo | Qué hace |
|---|---|
| `output` | Serialización: el codificador de valores (`encode`), la salida que cuenta posiciones y escribe las tablas de referencias, y `ObjectWriter` |
| `inspect` | Propiedades del documento, de las páginas y de las fuentes |
| `files` | Archivos asociados y relacionados |
| `tagged` | Estructura lógica y particiones de PDF 2.0 |

### `text`

Fuentes y texto: carga las fuentes simples y CID, elige los glifos y extrae el texto. Lo usan `mod.rs`, `draw` y `write`. Usa `filters`. Se activa con `fonts`. La extracción entra por `mod.rs`: `text` guarda lo que el intérprete le entrega, y no lo llama.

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

Edición y guardado. Parte de un documento abierto y crea un archivo nuevo, sin modificar el de entrada. Es público. Lo usan las aplicaciones. Usa `structure` para serializar y `pages` para leer el contenido. Se activa con `write`.

| Submódulo | Qué hace | Opción |
|---|---|---|
| `encode`, `encode/packed`, `encode/raster` | Guardado de una revisión, flujos de objetos y documentos de solo imagen. Cada objeto lo serializa `structure::output` | |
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
| `color` | `budget`, `calc`, `filters`, `operands` |
| `draw` | `budget`, `color`, `filters`, `images`, `interactive`, `operands`, `pages`, `shade`, `text` |
| `filters` | `budget` |
| `images` | `codecs`, `color`, `filters` |
| `interactive` | `filters`, `pages` |
| `optional` | `interactive` |
| `pages` | `filters` |
| `repair` | `filters` |
| `shade` | `budget`, `calc`, `color`, `filters`, `offload` |
| `structure` | `filters`, `images`, `interactive`, `pages` |
| `text` | `filters` |
| `write` | `filters`, `images`, `interactive`, `pages`, `structure`, `text` |

`budget`, `calc`, `codecs`, `offload`, `operands`, `shared` y `tiles` no nombran a ningún otro.

No hay dependencias en los dos sentidos ni ciclos: ningún módulo nombra a otro que lo nombre a él, ni directamente ni a través de terceros.

## Capas de `src/native`

Cada módulo nombra solo módulos de una capa anterior:

| Capa | Módulo | Usa |
|:---:|---|---|
| 0 | `budget`, `calc`, `codecs`, `offload`, `operands`, `shared`, `tiles` | Ninguno |
| 1 | `filters` | `budget` |
| 2 | `color` | `budget`, `calc`, `filters`, `operands` |
| 2 | `pages` | `filters` |
| 2 | `repair` | `filters` |
| 2 | `text` | `filters` |
| 3 | `images` | `codecs`, `color`, `filters` |
| 3 | `shade` | `budget`, `calc`, `color`, `filters`, `offload` |
| 3 | `interactive` | `filters`, `pages` |
| 4 | `optional` | `interactive` |
| 4 | `structure` | `filters`, `images`, `interactive`, `pages` |
| 4 | `draw` | `budget`, `color`, `filters`, `images`, `interactive`, `operands`, `pages`, `shade`, `text` |
| 5 | `write` | `filters`, `images`, `interactive`, `pages`, `structure`, `text` |

Lo comprueba `checks/layers.py`, que pasa con `checks/local.py` y, con él, en la integración continua. Falla si un módulo depende de otro de su misma capa o de una posterior, si hay un ciclo, directo o a través de terceros, y si un módulo no tiene capa. Lee enteras las declaraciones `use`, con sus grupos y sus alias, y resuelve cada ruta y cada nombre del código, también lo que la raíz de `native` y la del crate reexportan de un módulo o renombran con `type`. Resuelve los nombres como el lenguaje: cada uno vale en su bloque, lo que se define dentro de un `impl` no es un nombre suelto, y los tipos, los valores y las macros no se tapan entre sí. Donde no puede saberlo cuenta una dependencia de más y nunca una de menos: una variable que se llama como una función de otro módulo cuenta como esa función, y dentro de la llamada a una macro cuentan todos los nombres, también los que una cadena de formato toma del código, como `{NOMBRE}`. No ve lo que no pasa por una ruta: las llamadas a métodos y a funciones asociadas, que el compilador resuelve por el tipo. Un módulo puede llamar a un método que otro añade a `Document` sin nombrarlo. Lo que nombra el cuerpo de una macro cuenta para el módulo que la define, y quien la llama depende de él. Si encuentra algo que no sabe seguir, no juzga y sale con 2: `#[path]`, `#[macro_use]`, `#[macro_export]`, `extern crate self` y una macro definida fuera de estos módulos que nombre a uno de ellos. Quien añada un módulo o una dependencia tiene que actualizar las capas del programa y las dos tablas de este documento, que `checks/test_layers.py` compara con el código.

`mod.rs` está por encima de todos: contiene el documento, el renderizador, la entrada de la extracción de texto y la de las planchas de tinta, `Document::spot_plate`. La plancha y el renderizador comparten el encuadre de la página, `Document::fitted`: la comprobación del lado, la escala y el tamaño en píxeles. Lo que es de las tintas se queda en `draw::plate`.

### Cómo se llegó a estas capas

Ocho módulos formaban un ciclo. Se deshizo en dos partes.

El color estaba repartido entre `draw`, `images` y `shade`, que se nombraban entre sí. Ahora tiene un módulo propio, `color`, por debajo de los tres.

Quedaban seis módulos en un ciclo, `draw`, `text`, `interactive`, `pages`, `structure` y `write`, cerrado por tres dependencias:

| Dependencia que sobraba | Por qué existía | Cómo se quitó |
|---|---|---|
| `text` → `draw` | La extracción de texto entraba por `text` y recorría el intérprete | La entrada, con `TextReader`, subió a `mod.rs` |
| `pages` → `structure` | `PageInfo` estaba en `structure` | `PageInfo` bajó a `pages`, y `structure` lo reexporta |
| `structure` → `write` | El codificador de objetos y el contenido unido de una página estaban en `write` | Bajaron a `structure::output` y a `pages::content`. Las rutas públicas `native::structure::ObjectWriter`, `native::structure::encode` y `native::structure::PageInfo` no cambiaron |

Quedaba una cuarta, que no se veía porque estaba escrita por la raíz del crate. `interactive::fields` guarda los cambios pendientes de un formulario, y el de texto enriquecido llevaba sus tramos como `crate::write::RichRun`: `interactive` dependía de `write`, que depende de él. `RichRun` se define ahora en `interactive::fields`, junto a los demás tipos de los campos, y `write` lo reexporta. La ruta pública `write::RichRun` no cambió.

### Alternativas descartadas para `color`

- **Dejar las funciones en `shade`** y que `color` use `shade::Function`. Es el cambio más pequeño, pero `color` y `shade` seguirían nombrándose entre sí.
- **Un módulo por pieza**: `icc`, `function` y `color`. Da el mismo orden con tres módulos nuevos en lugar de uno.
- **Llevar con las funciones lo que mira dentro de ellas**, `programs` y `orbits`. Arrastra el reparto por lotes y la GPU a un módulo que trata de color.
- **Un rasgo para la transformación de tinta**, que `shade` implemente. Rompe el ciclo sin mover nada, pero añade una llamada indirecta en la conversión de cada color.

## Lectores de contenido

Cuatro sitios recorren un flujo de contenido operador a operador. Cada uno responde a una pregunta distinta:

| Lector | Dónde | Para qué |
|---|---|---|
| Dibujo | `Draw::feed`, en `draw.rs` | Pinta la página o extrae su texto |
| Edición | `objects`, en `write/objects/scan.rs` | Localiza el texto, las imágenes, los trazados y los formularios que se pueden editar, con los bytes que ocupa cada uno |
| Archivos asociados | `structure/files.rs` | Busca las marcas `AF` del contenido |
| Colocación de grupos | `read_placements`, en `draw/assembly.rs` | Reconoce un formulario que solo coloca otros grupos |

Lo que comparten:

- El lector léxico, `centollo_syntax::Cursor`: blancos y comentarios, operandos y palabras.
- La lectura de una imagen en línea, `images::inline`, en los tres primeros.
- Los parámetros de texto (`text::Text`) y la carga de fuentes (`text::Fonts`), en el dibujo y la edición.
- Dos reglas, en los tres primeros: qué byte empieza un operando y el tope de 1.024 operandos pendientes, con el error `Limit("operandos")`. La edición y la búsqueda de archivos asociados las toman de `pages::content::operands`, que junta los operandos de una instrucción y se detiene delante de la palabra de su operador. El dibujo las repite en `feed`, porque lee por bloques y tiene una ruta rápida para los números.
- El contenido unido de la página, `pages::content::decoded`, en la edición y la búsqueda de archivos asociados.

En todo lo demás difieren, y la diferencia es deliberada:

| | Dibujo | Edición | Archivos asociados | Colocación de grupos |
|---|---|---|---|---|
| Lectura | Por bloques, a medida que se descomprime. El último elemento incompleto espera al bloque siguiente | El contenido entero, ya unido | El mismo contenido que la edición | El flujo entero del formulario, si no pasa de 256 KiB ya descomprimido |
| Errores de sintaxis | Los tolera en la vista de lectura y repara los más comunes | Estricta | Estricta | Cualquier error o cualquier operador imprevisto devuelve «no es de este tipo», y sigue el intérprete general |
| Operandos | Los números cortos tienen una ruta rápida | Todos por la ruta general | Todos por la ruta general | Solo números y nombres, hasta 6 |
| Cancelación | Cada 64 operaciones, después de contar | Cada 512, antes de contar | No se cancela | No se cancela |
| Límite de operaciones | `Limit("operaciones")` | `Limit("objetos de página")`, junto al tope de 65.536 objetos | `Limit("operaciones")`, contado antes de leer el operador | No cuenta |
| Pila de `q` | 512 niveles. Un `Q` de más se perdona en la vista de lectura | 128 niveles. Un `Q` de más es un error | No la lleva | 64 niveles |
| Operandos numéricos mal contados | `Pdf("operandos")` | `Pdf("operandos de edición")` | No los comprueba | Abandona |
| Imágenes en línea | Las decodifica y las pinta | Las salta, y rechaza las que no tienen un final inequívoco | Las salta | Abandona |
| Contenido marcado | Lleva la visibilidad de cada nivel, hasta 256 | Cuenta los niveles y no ofrece nada de dentro | Lee las propiedades de `AF` | Abandona |
| Texto | Carga las fuentes y pinta o extrae cada carácter | Sigue la posición de cada línea y los parámetros, para ofrecer cadenas editables | No lo mira | Abandona |

Por eso no hay un bucle común, y no conviene crearlo: unificar la cancelación, los límites o la tolerancia cambiaría qué error da un documento dañado o cuándo se interrumpe una lectura. Lo común a los dos lectores estrictos termina al juntar los operandos: `operands` no lee la palabra del operador, y así cada uno conserva el orden de sus comprobaciones. Tampoco se unen `operands::nums` y `scan::numbers`, que hacen lo mismo con un texto de error distinto.

## `crates/raster`

Rasterizador en coordenadas de la superficie. No conoce tipos PDF. `lib.rs` contiene los tipos sueltos, el redondeo, los errores y el reparto entre hilos. El lienzo (`Canvas`) está en `canvas`, y cada operación suya, en el módulo que la hace, como otro bloque de métodos.

| Módulo | Qué hace |
|---|---|
| `matrix`, `path` | Las transformaciones (`Matrix`) y los trazados (`Path`), con sus curvas ya partidas en segmentos |
| `crossings` | Los cruces de un trazado con cada subfila y los intervalos que dejan dentro del recorte |
| `canvas` | La superficie (`Canvas`): su tamaño, sus muestras y lo que guarda mientras se pinta |
| `fill` | Rellenos, opacos y mezclados, y el pintado de un intervalo de una fila |
| `dabs` | Marcas menores que un píxel, reducidas a su centro y su área |
| `background` | El fondo pendiente y el acumulador que evita redondearlo cada vez que se recorta |
| `finish` | La imagen final, a partir de las muestras de cada píxel |
| `stroke` y sus submódulos | Trazos: uniones, extremos, guiones, líneas finas y puntos |
| `blend` | Modos de mezcla |
| `clip` | Zona visible: recortar, guardar y restaurar. Casi todos los recortes son cajas |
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
