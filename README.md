# CENTOLLO PDF

**2.2.0 final** · [Novedades](#novedades-de-220) · [Pruebas ISO 32000-2](checks/iso/README.md) · [Medir la lectura y el zoom](docs/rendimiento.md#medir-la-lectura-y-el-zoom)

Motor de lectura, escritura y renderizado de PDF en Rust. Convierte una página completa o una región en una imagen RGB de 8 bits por canal, sobre fondo blanco. Trabaja en CPU y se puede usar como biblioteca o desde la línea de comandos. De forma opcional, reparte con la GPU los sombreados con miles de operaciones por píxel, con el mismo resultado byte a byte.

[API](docs/API.md) · [Guardar una copia](docs/escritura.md) · [Escritura avanzada](docs/escritura-avanzada.md) · [Editar objetos](docs/edicion.md) · [Organizar páginas](docs/paginas.md) · [Formularios y adjuntos](docs/formularios.md) · [Formatos y límites](docs/formatos.md) · [Rendimiento](docs/rendimiento.md) · [Uso de la GPU](docs/gpu.md) · [PDF Arena](arena/README.md) · [Licencia Apache 2.0](LICENSE)

[Lectura, recuperación y copias rasterizadas en 1.1](docs/compatibilidad.md)

## Motor nativo

El lector de objetos, el escritor, el intérprete gráfico y el rasterizador se implementan en Rust en este repositorio. La biblioteca y el adaptador de Arena usan el mismo motor. El perfil predeterminado activa `codecs,arena`. El perfil mínimo usa solo la biblioteca estándar y los dos paquetes locales de sintaxis y rasterización. Elige el perfil según los [formatos admitidos](docs/formatos.md#alcance-actual).

## Novedades de 2.2.0

- **Dibujo de texto.** El motor respeta la fuente que selecciona `ExtGState` aunque coincidan nombres de recursos. Corrige la posición de los acentos en glifos compuestos Type 1 y el color en la unión de dos rellenos contiguos en letras Type 3.
- **Extracción de texto.** En los [mapas de caracteres](docs/formatos.md#mapas-de-caracteres) de longitud variable, `ToUnicode` distingue códigos como `<01>` y `<0001>`. Al extraer texto, el intérprete evita preparar operaciones de dibujo.
- **Caché de fuentes.** El motor lee los nombres de los glifos TrueType solo cuando los necesita y libera espacio sobrante de las fuentes descomprimidas. Así puede [reutilizar más fuentes entre páginas](docs/rendimiento.md#reutilización-entre-páginas) sin ampliar la caché.
- **Imágenes y planos.** La descompresión Flate y la reducción de imágenes grandes pueden avanzar en paralelo incluso cuando faltan puntos de corte fiables. También se acelera la lectura de flujos LZW y se reparte entre hilos el dibujo de formularios vectoriales grandes.
- **Contenido repetido.** El motor detecta antes cuándo un formulario, un mosaico o una anotación de tinta va a superar el [límite de operaciones](docs/rendimiento.md#flujos-de-dibujo-e-índices-grandes). Así evita procesar miles de repeticiones antes de devolver el error.

En [cinco rondas locales de PDF Arena Texto](arena/README.md#texto-en-centollo-pdf-220), la versión final superó las 177 páginas de cada ronda, incluidas las 31 de Unicode.

Las [mediciones durante el desarrollo](arena/optimizacion-2.2.md) comparan la revisión `6ea9e3f` con 2.1.0. En la ronda 261626800, el tiempo de apertura y dibujo de Gigapixel a 992 px con ocho núcleos pasó de 9,66 a 8,28 s. En 1.100 PDF con extracción completa de texto, el tiempo de CPU bajó un 6,68 %.

## Novedades de 2.1.0 experimental

- Los patrones en color que dejan ver el fondo ya no tienen un cerco oscuro en los bordes. Cada muestra de la celda cuenta según su opacidad, también en las celdas menores que un píxel, giradas o solapadas.
- El código se reparte en módulos más pequeños, con las dependencias en una sola dirección. El [mapa del motor](docs/arquitectura.md) explica qué hace cada uno. La API pública no cambia.
- Dos controles nuevos [comparan dos compilaciones](docs/rendimiento.md#medir-la-lectura-y-el-zoom) en píxeles, texto, archivos guardados y velocidad. En un corpus de 1.709 PDF, lo único que cambia respecto a 2.0.0 son los bordes de esos patrones, en 91 de 11.968 páginas.

## Novedades de 2.0.0

- Al ampliar la página, el rasterizador ajusta la altura de las franjas para recorrer menos veces los mismos contornos. El texto que solo lleva relleno puede entregar el trazado a la cola de dibujo sin copiarlo.
- Las páginas que usan una sola tinta CMYK, como el negro de imprenta, aprovechan una tabla de 3 KiB que se genera al compilar con el perfil ICC de impresión.
- Las fotografías opacas y los rellenos de grupos con calado evitan operaciones repetidas en el interior de las figuras. Los bordes conservan el cálculo de cobertura.

## Novedades de 1.9.0

- El rasterizador termina los últimos rellenos en las franjas de salida y puede reutilizar la memoria de una página expulsada de la caché.
- El lector decodifica en paralelo fotografías JPEG independientes de una misma página. Mantiene el orden de pintura y el recorte de cada imagen.
- Los grupos RGB sencillos se componen directamente sobre el destino. Los glifos repetidos a la misma escala reutilizan sus contornos durante el dibujo.
- Mejora la cobertura de bordes compartidos, tramas de líneas finas y grupos girados.

## Novedades de 1.8.0

- CCITT, JBIG2 y JPEG 2000 se mantienen en el repositorio a partir del [código de Hayro y sus licencias originales](vendor/README.md). Cargo resuelve los tres códecs por ruta local. Se conservan las opciones `ccitt`, `jbig2`, `jpeg2000` y `simd`.
- Las imágenes CCITT y JBIG2 mantienen un bit por píxel hasta procesar cada fila. JPEG 2000 reconstruye las imágenes por filas, evita copias de canales completos y convierte la opacidad solo cuando el PDF la usa.
- [Comparación con 1.7.0 y pruebas de compatibilidad](docs/codecs.md).

## Novedades de 1.7.0

- El zoom reutiliza las muestras de imágenes y máscaras entre subfilas y compone por franjas para reducir las copias de superficies grandes.
- La apertura de fuentes incrustadas conserva los intervalos largos de Unicode sin crear una cadena por cada código.
- La sobreimpresión de negro en PDF/X consulta el perfil de impresión al pintar. También se corrige el reparto de hilos en la descompresión compartida.

## Cambios de la rama experimental 1.6.1

- **Documentos corrientes.** Los textos, trazos, imágenes y recortes se dibujan con [más reparto entre hilos y menos copias](docs/rendimiento.md#cobertura-y-composición). Con ocho CPU y PDF públicos, dibujar 576 páginas a 1.000 px pasa de 8,0 a 4,5 s en total, abrir 60 documentos de 1,3 a 0,8 s y ampliar 60 páginas a 4.000 px de 4,3 a 2,0 s.
- **Páginas con modos de fusión.** Usan las mismas rutas rápidas que las demás. En 1.6.0, una página muy cargada que declaraba un modo como `Difference` podía superar los 25 segundos o agotar el presupuesto.
- **Grupos de transparencia ampliados.** Conservan su resolución y ya no se cortan cuando miden más de 2.048 px. Un grupo solo copia lo que tiene debajo si su contenido lo necesita.
- **Archivos dañados u hostiles.** La recuperación acota el trabajo con flujos sin cerrar y diccionarios de cifrado muy grandes. Un cálculo de color indefinido o un formulario ilegible ya no impide mostrar el resto de la página.
- **Fuentes y JPEG.** Se dibujan completas las fuentes chinas que colocan sus trazos con instrucciones TrueType, y se leen los JPEG de dos tintas.

## Cambios de la rama experimental 1.6.0

- Los rellenos densos admiten trazados que combinan piezas finas, curvas y huecos. Si los cruces exceden el presupuesto de ordenación, el motor puede [contar las vueltas por franjas](docs/rendimiento.md#cobertura-y-composición) con memoria acotada.
- La [vista de lectura](docs/API.md#visualizar-un-pdf-dañado) muestra lo que se puede leer de un PDF dañado. Reconstruye el archivo cuando su índice no sirve, conserva la parte sana de cada flujo y omite solo lo ilegible. `Stats::recovered` indica cuántas partes se han omitido o sustituido. La apertura normal, que permite editar, sigue siendo estricta.
- Abre sin contraseña los documentos cuyo cifrado solo protege los adjuntos.
- La página se compone como un grupo aislado, según ISO 32000-2 (11.4.7). La primera marca conserva su color con cualquier modo de fusión.
- Las fuentes sin incrustar aplican `StandardEncoding` cuando no indican otra codificación, y Arial, Times New Roman y Courier New con `Identity-H` se leen por número de glifo. Symbol y ZapfDingbats usan sustitutos propios.
- Lee flujos comprimidos con Brotli mediante la opción `brotli`, incluida en `codecs`.

## Novedades de 1.5.0

- Añade la [firma digital PAdES B-B](docs/firmas.md) con certificados RSA y de curva elíptica. El motor prepara la copia y los bytes que hay que firmar, y otro programa o el almacén del sistema firma con la clave, que nunca llega al motor.
- Admite firmas visibles con texto e imagen y varias personas en el mismo documento, dentro de lo que permiten las firmas anteriores. `Document::check_signable` devuelve el motivo si no se puede firmar.
- La opción nueva `verification` [comprueba firmas](docs/firmas.md#comprobar-firmas), cadenas de certificados y revocación con las raíces que elige la aplicación. También añade sellos de tiempo y datos de validación hasta PAdES B-LTA. El motor prepara las consultas y la aplicación se conecta a la red.
- `signatures` está incluida en `codecs`. `verification` se activa aparte porque añade bibliotecas criptográficas.
- En los PDF híbridos, la tabla de referencias clásica prevalece sobre su suplemento `XRefStm`, como indica la norma. Antes se leía al revés y un objeto actualizado podía mostrar su versión anterior.
- Un [informe de conformidad](docs/conformidad-firmas.md) recoge qué se ha probado, con qué programas y qué queda fuera.

## Correcciones de 1.4.1

- Las pruebas de GPU distinguen entre equipos sin adaptador compatible y equipos con una GPU pendiente de validación.
- En Android, el ejecutable de pruebas incluye las fuentes de referencia.
- La prueba de rellenos en paralelo comprueba los hilos disponibles en cada dibujo y compara los píxeles con el resultado en serie.
- Se corrigen los avisos de Clippy en Rust 1.95.0.

## Novedades de 1.4.0

- Mejora la lectura de referencias indirectas, anotaciones, capas, formularios y destinos de estructura.
- Amplía el soporte de fuentes CID, mapas de caracteres, espacios de color y transparencia.
- Añade [consultas de estructura lógica y archivos asociados](docs/API.md#estructura-lógica-y-metadatos) y permite girar páginas de documentos protegidos con permiso de modificación.

El [evaluador local de ISO 32000-2](checks/iso/README.md) comprueba 373 de los 379 apartados del motor con su banco original y los 379 con doce pruebas complementarias. Ambas ejecuciones terminaron sin fallos.

## Novedades de 1.3.0

- **Escaneos, mallas y transparencias.** Las filas repetidas al componer se calculan una sola vez, y las mallas y las máscaras se reparten por franjas. En el equipo de pruebas, a 992 px, una página escaneada a 300 ppp pasa de 18 a 16 ms, una página con capas de 169 a 134 ms y una con mallas de 270 a 228 ms.
- **Trazos con muchos solapes.** Un plano con millones de puntos tardaba 9,3 s en algunos tamaños y ahora se dibuja en 0,5 s.
- **Recortes encajados y trazos finos.** Las páginas con cientos de miles de contornos o segmentos se reparten entre los hilos en cuanto hay dos libres. Antes hacían falta cuatro, así que un equipo con pocas CPU no lo aprovechaba. Dos páginas de prueba pasan de 670 a 336 ms y de 426 a 171 ms.
- **Funciones de calculadora.** El análisis de cada función se conserva entre dibujos, así que las teselas siguientes empiezan antes.
- **GPU opcional.** La opción `gpu` acelera un tipo concreto de sombreado, poco habitual en documentos corrientes. Está desactivada en el perfil predeterminado. La [guía](docs/gpu.md) explica qué cubre, qué equipos se han medido y cómo volver a la CPU.

Los píxeles de las páginas que ya se dibujaban no cambian. Además, un sombreado ya no detiene la página cuando su función solo falla en puntos que quedan fuera de él, porque esos puntos no se calculan.

## Novedades de 1.2.0

Al pasar de página, el motor reutiliza los trazados de formularios repetidos y conserva hasta tres hilos de análisis entre renderizados. Al ampliar, procesa los vértices y los canales de color por bloques. En planos grandes, reparte el dibujo de rectángulos por franjas y reduce las copias de memoria durante la descompresión.

## Novedades de 1.1.0

El motor reutiliza el espacio de descompresión al mostrar por primera vez una imagen RGB grande con Flate. Al ampliar una región, el motor aprovecha los puntos de reanudación que conserva en caché.

Centollo permite crear y editar PDF con el propio motor. La opción `write` incluye el [guardado incremental, completo y optimizado](docs/escritura.md#elegir-el-tipo-de-copia), la [organización de páginas](docs/paginas.md), la [edición de texto, imágenes y anotaciones](docs/edicion.md) y el [diseño de formularios AcroForm con adjuntos](docs/formularios.md). Consulta los [límites de la escritura](#alcance-y-límites) antes de guardar una copia.

La versión **1.1.0** incorpora perfiles ICC en trazos y rellenos, un perfil común para CMYK y sustitutos tipográficos para fuentes latinas sin incrustar. Admite diccionarios de fuentes directos e indirectos. El perfil completo permite abrir PDF con contraseña y usar mapas asiáticos horizontales y verticales. La búsqueda Unicode y la selección por posición se pueden usar con `fonts`. El perfil completo añade composición contextual de árabe en fuentes de sustitución. El editor admite recomposición con subconjuntos de fuentes, columnas verticales, selección múltiple y texto enriquecido de una línea. La lectura permite separar una tinta directa en páginas de trazados compatibles. El motor devuelve imágenes de tipo `centollo_pdf::RgbImage`. Los resultados de Arena corresponden a las revisiones indicadas en cada informe.

[Formularios, composición y planos](docs/validacion-formularios.md) · [Pruebas de lectura y documentos protegidos](docs/validacion-lectura.md) · [Validación inicial durante el desarrollo de 1.1.0](docs/validacion.md) · [Comparativa de 1.0.0 con 0.2.0](arena/lectura-1.0.md) · [Planos, bloques y zoom](arena/planos.md) · [Fidelidad de texto y dibujo](arena/fidelidad.md) · [Controles locales](checks/local.py)

[Pruebas multiplataforma, comparación RGB y mediciones SIMD](docs/plataformas.md)

## Compilar y probar

Se necesita Rust 1.95 o posterior con Cargo y un enlazador para la plataforma. La primera compilación descarga las dependencias de crates.io. Ejecuta los comandos en la raíz de esta revisión.

```sh
cargo build --release --locked
cargo test --release --locked --workspace
```

El binario se genera en `target/release/centollo-arena` y lleva la extensión `.exe` en Windows. Para probarlo con un PDF de una página incluido en el repositorio, ejecuta desde la raíz del proyecto lo siguiente.

```sh
cargo run --release --locked --bin centollo-arena -- vendor/tests/pdfs/custom/text_with_rise.pdf 1000 prueba 1
```

El comando crea `prueba_p1.ppm` de 773 × 1000 píxeles. La salida estándar contiene una línea JSON con la versión del motor, otra con la apertura y una por cada página.

## Características

- **Navegación.** Índice progresivo, enlaces, marcadores y lectura de páginas con herencia de recursos y rotación.
- **Zoom.** Regiones y teselas con vista previa, precarga según la dirección y la velocidad, cancelación y reutilización de píxeles entre vistas de la misma revisión.
- **Vectores.** Curvas, rellenos y recortes por franjas. Los trabajadores preparan lotes independientes y el motor conserva el orden de pintura.
- **Imágenes.** Reducción progresiva de imágenes RGB grandes y puntos de reanudación en flujos Flate admitidos. Los códecs se eligen al compilar.
- **Formularios.** [Crear y editar campos AcroForm](docs/formularios.md), rellenar, previsualizar y guardar texto de una línea, listas, desplegables, casillas y botones de opción.
- **Adjuntos.** [Consultar, extraer, añadir, sustituir y retirar archivos](docs/formularios.md#archivos-adjuntos) del índice del documento.
- **Edición de contenido existente.** [Seleccionar imágenes y texto](docs/edicion.md), transformar o sustituir una imagen, cambiar texto compatible y mover o quitar anotaciones. Las sustituciones de imagen pueden ser locales o compartidas.
- **Organización.** [Reordenar, extraer y combinar páginas](docs/paginas.md), insertar hojas en blanco, duplicar, girar y recortar con deshacer y rehacer. La copia conserva el contenido PDF y reajusta enlaces, marcadores, etiquetas y formularios compatibles.
- **Escritura.** [Copias incrementales o completas](docs/escritura.md) con notas, resaltado, tinta, texto, imágenes con transparencia y giro de página. El original permanece intacto.
- **Escritura avanzada.** [Añadir texto seleccionable, formas y enlaces](docs/escritura-avanzada.md), actualizar Info y XMP e incorporar una capa OCR a un escaneo.
- **Optimización.** [Reducir el tamaño sin pérdida](docs/escritura-avanzada.md#reducir-el-tamaño) mediante compresión y reutilización de recursos idénticos. Opción de guardar solo si la copia ocupa menos.
- **Texto.** Extracción por posición u orden de lectura, búsqueda y selección. Para esta parte se requiere la opción `fonts`.

## Usar como biblioteca

Con un proyecto Rust y `centollo-pdf` en carpetas hermanas, añade esta dependencia al `Cargo.toml` del proyecto.

```toml
[dependencies]
centollo-pdf = { path = "../centollo-pdf" }
```

```rust
use centollo_pdf::Document;

fn main() -> Result<(), centollo_pdf::Error> {
    let documento = Document::open("ejemplo.pdf")?;
    println!("{} páginas", documento.page_count());

    let mut render = documento.renderer();
    let pagina = render.render(1, 1000)?;
    let detalle = render.render_region(1, 2.0, [0, 0, 512, 512])?;

    println!("Página de {:?} px", pagina.dimensions());
    println!("Detalle de {:?} px", detalle.dimensions());
    Ok(())
}
```

La primera página es la **1**. `render` ajusta el lado mayor y conserva las proporciones. `render_region` recibe una escala en píxeles por punto PDF y un rectángulo `[x, y, ancho, alto]` en píxeles desde la esquina superior izquierda de la página escalada. `as_raw()` da acceso a los bytes RGB de cada imagen. Para abrir datos ya disponibles en memoria puedes usar `Document::from_bytes(Vec<u8>)`.

### Biblioteca sin paquetes externos

Si controlas los formatos de entrada, puedes usar el perfil mínimo con `default-features = false`. También puedes activar los tres [códecs locales](vendor/README.md) sin descargar paquetes de crates.io.

```toml
[dependencies]
centollo-pdf = { path = "../centollo-pdf", default-features = false, features = ["ccitt", "jbig2", "jpeg2000"] }
```

Ambas configuraciones incluyen LZW, ASCII85, ASCIIHex y RunLength. Quedan fuera Flate, JPEG convencional, las fuentes de `fonts` y la edición. Muchos PDF usan Flate incluso para describir la página. Para documentos de procedencia diversa conviene mantener el perfil predeterminado o elegir las [opciones para un visor](docs/API.md#opciones-para-un-visor).

`python3 -B checks/consumer.py minimal` y `python3 -B checks/consumer.py ccitt,jbig2,jpeg2000` prueban la biblioteca desde una aplicación externa con la caché de Cargo vacía y Cargo en modo sin conexión. El espacio de trabajo completo incluye dependencias adicionales para desarrollo y pruebas.

## Pruebas y distribución

Las [pruebas de PDF Arena](arena/README.md) documentan la revisión, las entradas, los tiempos y la memoria. Los informes antiguos corresponden a su propia revisión. Para verificar también los consumidores externos y preparar un archivo reproducible de fuentes se requiere Python 3.11 o posterior.

```sh
python3 -B checks/local.py
python3 -B checks/source.py --worktree centollo-pdf.tar.gz
```

En un clon limpio se puede omitir `--worktree`. Usa un nombre nuevo para el archivo de salida. El [inventario de licencias](vendor/licencias-independiente.csv) se regenera con `python3 -B checks/licenses.py`.

## Archivos grandes y memoria

La apertura toma una instantánea del archivo. Desde 32 MiB se intenta usar un mapa privado en Linux y macOS. El tamaño de la instantánea forma parte del coste del sistema y puede superar la memoria residente del proceso. En Linux se usa una copia sellada en memoria y en macOS se intenta un clon privado sobre APFS. En las demás plataformas se reserva un vector con el documento completo.

### Pruebas de capacidad

El flujo de GitHub Actions `macos.yml` compila y ejecuta las pruebas en Apple Silicon e Intel con cada cambio en `main` y en las solicitudes de incorporación. La ejecución manual permite activar las 15 sesiones de PDF Arena y descargar los resultados de cada arquitectura.

La prueba de capacidad crea un archivo disperso de 2816 MiB, abre contenido situado más allá de los 2 GiB y comprueba la página y el zoom después de truncar el original. Fuera de APFS puede consumir varios GiB. Para repetirla por separado ejecuta el siguiente comando.

```sh
cargo test --release --locked --test large_document -- --ignored --nocapture
```

## Alcance y límites

La escritura es experimental. Permite [crear una copia protegida](docs/compatibilidad.md#recuperación-y-permisos) desde un original sin cifrar. Para conservar el cifrado en un PDF que ya tiene contraseña, utiliza [`edit_protected`](docs/API.md#documentos-protegidos). Esta vía comprueba los permisos de cada operación. La edición ordinaria exige un destino nuevo y excluye documentos cifrados, campos de firma, XFA y reparaciones detectadas. Con `signatures` se puede [firmar una copia con un certificado](docs/firmas.md) cuya clave guarda otro programa, y con `verification` [comprobar sus firmas](docs/firmas.md#comprobar-firmas). Los [datos XFA](docs/formularios.md#datos-xfa) cuentan con una vía específica de consulta y copia para formularios híbridos estáticos y una exportación paginada de plantillas compatibles con flujo vertical o campos posicionados. El índice diferido ahorra trabajo al recorrer las páginas, aunque el primer salto a una página lejana puede recorrer hojas anteriores.

- Hasta 2816 MiB de entrada y 1 000 000 de páginas, según la memoria disponible.
- De 1 a 4096 píxeles por lado de salida. La región debe empezar dentro de la página.
- La opción `passwords` admite la [apertura con contraseña](docs/API.md#documentos-protegidos). Se han probado documentos con el manejador estándar y AES de 128 y 256 bits.
- La reproducción de algunas transparencias, patrones y trazos muy finos puede variar respecto a otros motores.

## Licencia

El código de `centollo-pdf` se distribuye bajo [Apache 2.0](LICENSE) con su [aviso de autoría](NOTICE). Las bibliotecas y los recursos incluidos conservan sus [licencias y avisos](vendor/README.md).
