# Lectura y copias con Centollo PDF 1.1.0

[Formatos y límites](formatos.md) · [Edición](edicion.md) · [Pruebas de copia rasterizada](../tests/raster_copy.rs)

## Lectura

- El orden de lectura separa los glifos horizontales y verticales por modo de escritura. En una hoja mixta reconoce bandas separadas por un espacio horizontal libre, incluidos los títulos intercalados entre grupos de columnas. Si varias orientaciones se solapan, procesa primero la que empieza más arriba. Mantiene unidas las cajas de una sustitución compartida `ActualText`. Las columnas verticales avanzan de derecha a izquierda. La búsqueda árabe puede ignorar el alargamiento tatwil al ignorar marcas. Las páginas con varios sentidos de escritura y los planos siguen necesitando revisión.
- Las fuentes Type 0 admiten mapas de codificación incrustados con intervalos `codespacerange`, `cidchar` y `cidrange`. Para leer códigos de uno y dos bytes en el mismo mapa, el primer byte debe distinguir sus longitudes. La selección conserva los códigos originales y consulta las métricas por CID. Extraer texto requiere una correspondencia Unicode fiable. El reemplazo admite mapas de longitud fija. Se rechazan códigos truncados, prefijos ambiguos, intervalos solapados y herencia de mapas.
- En imágenes JPEG de cuatro canales y 8 bits, el motor conserva los componentes CMYK para aplicar `Decode` antes de convertir el color. El parámetro JPEG explícito `ColorTransform` sigue sin admitirse. En un patrón de sombreado se respeta `Background` fuera del degradado. El operador de sombreado directo `sh` ignora ese fondo.
- Si se activan `font-styles` y `flate`, Cargo comprime las nueve variantes latinas de negrita y cursiva. Cada variante se descomprime al primer uso y se comparte en el proceso. Las caras regulares se incluyen directamente.
- Para Symbol y ZapfDingbats sin incrustar se incluyen correspondencias Unicode y un sustituto DejaVu Sans. El contorno de un sustituto puede diferir del original. Se conservan los anchos explícitos del documento.
- Las notas de tipo `Text` sin apariencia muestran un icono. Su comentario no se imprime sobre la página. Los demás tipos sin soporte siguen devolviendo un error.
- En perfiles ICCBased de gris, RGB y CMYK, se aplica la intersección del intervalo declarado con el dominio unitario. Un intervalo disjunto o invertido se rechaza. Los mosaicos sin color admiten una base DeviceGray, DeviceRGB o DeviceCMYK.
- Los grupos aislados admiten calado con opacidad parcial. Para un grupo no aislado que requiere una superficie intermedia se toma una muestra del fondo del padre. Ese resultado depende del fondo y queda fuera de la caché reutilizable. Se han contrastado mezclas sobre diferentes fondos y máscaras de alfa anidadas. En un grupo `DeviceGray`, cada marca se convierte a gris antes de mezclarla. Un grupo RGB anidado conserva su propio espacio hasta componerse en el padre. El remuestreo de superficies transformadas y los grupos con espacios de mezcla distintos pueden producir diferencias de borde. Las máscaras de luminosidad aceptan `BC` en gris, RGB y CMYK, y `TR` admite una función escalar compatible.
- En vectores, `Separation /None` conserva el recorte sin depositar tinta y `/All` representa el registro. En modo de sobreimpresión 1 se simulan las separaciones Cyan, Magenta, Yellow y Black con alternativa DeviceCMYK. La simulación también acepta combinaciones de estos canales sin repetir en `DeviceN`, en el orden indicado por el documento. Se calcula una previsualización RGB. La simulación no sustituye una prueba de imprenta multicanal. Las demás tintas se muestran con el espacio alternativo declarado, sujeto a las funciones compatibles. Para DeviceN con tres a ocho componentes se admiten funciones de tabla con interpolación multilineal o de cálculo. Con `icc`, la función de tinta puede entregar sus componentes a una alternativa `ICCBased` antes de convertirlos a RGB.
- `documento.spot_plate(1, 1200, b"Ocean")?` devuelve una plancha gris de la tinta directa en los trazos y rellenos de la primera página. El nombre se indica sin la barra. Negro representa cobertura completa y blanco representa ausencia de tinta. Se conserva la cobertura de la tinta en `Separation` y `DeviceN`, incluida la sobreimpresión compatible. Se admiten glifos compatibles, formularios XObject, patrones de repetición con color e imágenes de 1, 2, 4, 8 o 16 bits por componente con filtros compatibles. Las muestras se separan antes de convertir a RGB. Quedan fuera los sombreados, las máscaras de clave de color y los estados de mezcla que la plancha no puede reproducir. Sigue siendo necesaria una prueba de imprenta para trabajos de preimpresión.
- La [recomposición](edicion.md#texto-y-anotaciones) incluye texto horizontal bidireccional, columnas CJK con cifras o letras ASCII y subconjuntos de fuentes. Los [formularios híbridos estáticos](formularios.md#datos-xfa) cuentan con una operación de copia específica.

## Lectura y edición sobre una misma revisión

- `Document::page_info(n)` da la referencia de la página, unidad, transformación, tamaño y rotación. La primera página es la 1. El recorrido secuencial reutiliza el diccionario que acaba de comprobar. La geometría no exige resolver los flujos de contenido, las anotaciones ni los recursos indirectos. Sus errores pueden detectarse al dibujar o editar la página.
- `Renderer::region_with_cancel` consulta una condición externa y respeta también la cancelación de la sesión. La condición debe ser rápida y mantenerse activa hasta el retorno. El trabajo se interrumpe en los puntos de comprobación del intérprete. Una petición interrumpida no publica una región parcial en las cachés.
- `Renderer::set_annotations(false)` permite dibujar el fondo de la página y componer las anotaciones aparte. La caché distingue ambas vistas.
- Con `fonts`, `Document::text_reader()` devuelve un lector secuencial. Cada `page(n)` entrega las dimensiones y la capa de texto en orden de contenido. Reutiliza hasta cuatro fuentes indirectas sencillas sin incrustar, limitadas a esa revisión y a ese lector. Respeta las restricciones de copia.
- Con `fonts`, `Document::page_font` y `PageFont::metrics` permiten consultar el texto y avance de un código de fuente en unidades em. La edición con escritura vertical o mapas de longitud variable queda fuera de esta interfaz. `Document::is_scan` estima si una página sin glifos contiene imágenes que cubren al menos el 45 % de su superficie. Es una heurística para decidir si conviene aplicar OCR.
- Cuando un escaneo gris o RGB de 8 bits sin máscaras supera el presupuesto, el lector puede decodificar por filas y conservar solo la ventana necesaria para el dibujo. Se comprueba el flujo hasta el final, también si se pide la parte superior de la página.
- Con `write`, `Document::objects()` permite recorrer los objetos de una revisión íntegra sin cifrar. El índice es prestado y conserva los números y las generaciones. `native::structure::ObjectWriter` admite una copia completa o una actualización incremental. El cliente decide qué objetos incluir y debe mantener las referencias y la coherencia de los contenidos.

## Recuperación y permisos

`Document::from_missing_eof` admite una tabla clásica inequívoca o un flujo de referencias final único de hasta 16 MiB de documento. El desplazamiento original debe ser correcto y solo puede faltar el cierre. `Document::from_read_only_snapshot` permite consultar árboles con repeticiones finales, conservando el número declarado cuando no se ocultan hojas distintas. Para archivos de hasta 16 MiB, `Document::from_unique_xref` permite recuperar un desplazamiento erróneo si existe una única tabla clásica inequívoca o un único flujo de referencias final. Se excluyen tablas híbridas y revisiones incrementales. Las copias reparadas son de solo lectura. El lector normal sigue rechazando estructuras ambiguas.

Los adjuntos cifrados se leen tras autenticar el documento y comprobar los permisos. Se admite el mismo filtro que en los flujos principales. Una configuración distinta de `EFF` queda fuera del alcance. Con `write` y `passwords`, `Document::protected_copy(propietario, lector, imprimir, copiar)` crea una copia completa PDF 2.0 con protección estándar R6 mediante `pdf-crypt`. El propietario y el lector usan dos claves distintas de 8 a 127 caracteres ASCII imprimibles. La salida requiere una revisión íntegra sin cifrar, sin firmas ni cambios de formulario por materializar. Se mantienen los objetos alcanzables desde el catálogo y la información del documento. Los lectores deciden si respetan los permisos declarados.

Para clientes que ya materializan los objetos está disponible `native::structure::ObjectWriter::protected`. El cliente debe comprobar que el origen admite la operación y entregar objetos simples sin cifrar. No se admiten filtros de cifrado explícitos, certificados ni cambios incrementales de una copia protegida.

## Crear una copia rasterizada

Con las características `write` y `flate`, `Document::redacted_pdf` produce una copia nueva con una imagen opaca por página. Las páginas se numeran desde 1. Las regiones se expresan en puntos de la vista, desde arriba a la izquierda, en el orden x, y, ancho y alto.

```rust
use centollo_pdf::{Document, write::Redaction};
let doc = Document::blank(612., 792.)?;
let area = Redaction { page: 1, rect: [36., 60., 180., 24.] };
let bytes = doc.redacted_pdf(144, &[area], || false)?;
let copy = Document::from_bytes(bytes)?;
assert_eq!(copy.page_count(), 1);
# Ok::<(), centollo_pdf::Error>(())
```

El método pinta los píxeles antes de comprimir. Se pierde el texto seleccionable de todas las páginas y se descartan el historial, los formularios, las propiedades, los adjuntos y los enlaces. Las apariencias visibles pueden quedar en la imagen. Se debe revisar la copia antes de compartirla. El original y cualquier copia previa conservan la información. No se admiten revisiones firmadas, cifradas o reparadas.

Se admiten de 72 a 300 ppp, hasta 500 páginas, 4.096 regiones y 1.050 millones de píxeles. También se aplican los límites por página, superficie y bytes de salida. La función de cancelación se consulta entre teselas y al comprimir.

## Construcción de páginas y texto

`RasterPdf::new(límite)` inicia una copia sin fuentes ni objetos heredados. Cada llamada a `gray`, `rgb`, `rgba` o `jpeg` añade una página con dimensiones físicas en puntos. Se usan canales de 8 bits ordenados por filas. El alfa sin premultiplicar se guarda en una máscara cuando hay transparencia. La ruta JPEG valida las cabeceras y conserva el flujo original, incluidos sus metadatos. Para eliminar metadatos hay que entregar muestras decodificadas. `finish()` devuelve la copia.

`Editor::draw_glyphs` incrusta la fuente TrueType y las posiciones ya compuestas por el consumidor. Los identificadores de glifo deben pertenecer al programa de fuente entregado. Es responsabilidad del consumidor respetar los permisos de incrustación. Para texto invisible sobre un escaneo se puede usar [la importación TSV de OCR](escritura-avanzada.md).
