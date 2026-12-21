# Escritura avanzada

[Inicio](../README.md) · [Guardar copias](escritura.md) · [Ejemplo](../examples/advanced.rs) · [Pruebas Rust](../tests/advanced.rs) · [Verificación externa](../checks/advanced.py)

Para crear o editar un documento usa `write`. Para optimizar el tamaño añade `flate` y para dibujar texto visible añade `fonts`. Las tres opciones están incluidas en la compilación predeterminada. Se aplican las [restricciones de escritura](escritura.md#publicación-y-límites), entre ellas el destino nuevo y la exclusión de documentos cifrados, reparados o con campos de firma.

## Crear una página

```rust
use centollo_pdf::{Document, Error, write::SaveMode};

fn main() -> Result<(), Error> {
    let mut editor = Document::blank(440., 288.)?.edit()?;
    editor.set_metadata("Title", "Informe de lectura")?;
    editor.set_metadata("Author", "María Pérez")?;
    let tinta = [17, 39, 62];
    editor.draw_rect(1, [0., 0., 440., 68.], None, Some(tinta))?;
    editor.draw_text(1, [24., 44.], "Informe de lectura", 22., [255; 3])?;
    editor.draw_line(1, [0., 69.], [440., 69.], 2., [237, 92, 32])?;
    editor.draw_text(1, [24., 112.], "Inicio de la página", 13., tinta)?;
    editor.link_to_page(1, [24., 96., 126., 20.], 1)?;
    editor.save_copy("informe.pdf", SaveMode::Optimized)?;
    Ok(())
}
```

Las páginas empiezan en 1. Usa puntos desde la esquina superior izquierda de la vista original, antes de los giros nuevos. Los rectángulos se expresan como `[x, y, ancho, alto]` y los colores como tres bytes RGB.

- `draw_text` recibe el inicio de la línea base. Escribe texto seleccionable de una línea con Helvetica y el repertorio latino admitido. Para texto libre como anotación usa `text`.
- `draw_line` y `draw_rect` añaden contenido vectorial. El rectángulo admite contorno con grosor y color, relleno o ambos.
- `link_to_page` enlaza con la página de destino por referencia. `link_to_url` guarda una dirección HTTP o HTTPS en ASCII. Centollo no visita la dirección.

## Editar las propiedades

`Document::metadata()` lee el diccionario Info. `Document::xmp_metadata()` devuelve el paquete XML del catálogo si existe. Para modificar la copia usa `editor.set_metadata(clave, valor)` o `editor.remove_metadata(clave)`. Las operaciones admiten deshacer y rehacer.

| Propiedad de Info | Propiedad de XMP |
| --- | --- |
| `Title`, `Author`, `Subject` | `dc:title`, `dc:creator`, `dc:description` |
| `Keywords`, `Producer` | `pdf:Keywords`, `pdf:Producer` |
| `Creator`, `CreationDate`, `ModDate` | `xmp:CreatorTool`, `xmp:CreateDate`, `xmp:ModifyDate` |
| Claves personalizadas admitidas | Solo se escriben en Info |

Introduce las fechas completas en formato PDF, por ejemplo `D:20261221153000Z`. Se acepta hora local sin zona o con desplazamiento como `+01'00'`. El escritor convierte las fechas a ISO en XMP. Las claves distinguen mayúsculas y admiten hasta 127 caracteres ASCII visibles. Los valores admiten 65 536 bytes UTF-8.

Al actualizar un título o una descripción se conservan las traducciones ajenas al valor predeterminado. El escritor respeta las extensiones del paquete. Si necesita modificar un XMP que no entiende, devuelve un error. Se admite XML UTF-8 sin DTD hasta 4 MiB, sujeto al presupuesto de memoria. Retirar una propiedad no garantiza que hayan desaparecido todas sus copias del PDF. El guardado incremental conserva las revisiones anteriores.

## Reducir el tamaño

| Necesidad | Operación |
| --- | --- |
| Guardar los cambios aunque crezca el fichero | `editor.save_copy(ruta, SaveMode::Optimized)` |
| Publicar solo si el resultado ocupa menos que el original | `editor.save_if_smaller(ruta)` |
| Obtener la copia en memoria | `editor.to_bytes(SaveMode::Optimized)` |
| Optimizar después de [organizar páginas](paginas.md) | `PageEditor::save_optimized(ruta)` |

**Comprueba el booleano de `save_if_smaller`.** Si devuelve `false`, se descarta la copia, incluidas las modificaciones solicitadas. Usa la primera opción cuando sea imprescindible conservar una edición. El guardado ordinario sigue siendo incremental de forma predeterminada.

La reescritura optimizada recorre los objetos alcanzables, comparte recursos compatibles y comprime flujos, grupos de objetos y referencias. Para reunir imágenes, máscaras, formularios XObject o diccionarios de fuentes coincidentes, compara sus atributos normalizados y los datos. La huella solo sirve para localizar candidatos. Se omiten recursos con indicadores de identidad, estructura o contenido opcional.

La compresión Flate comprueba los datos al descomprimirlos. Puede probar predicción horizontal para imágenes de 8 bits en DeviceGray, DeviceRGB o DeviceCMYK. Conserva la resolución y evita volver a codificar JPEG y JPEG 2000. Los límites de memoria y los filtros del flujo pueden impedir una nueva compresión. Los documentos pequeños o ya optimizados pueden crecer.

## Añadir texto a un escaneo

El motor recibe el reconocimiento de la aplicación. Hay dos entradas por página.

- `editor.add_ocr_layer(n, palabras)` recibe un `Vec<centollo_pdf::write::OcrWord>`. Cada palabra contiene `text`, `rect` en puntos y `line`. Pasa las palabras en orden de lectura, con el mismo identificador en cada línea.
- `editor.add_ocr_tsv(n, tsv)` recibe la salida TSV de Tesseract de una página completa, orientada como la vista. Usa las dimensiones de nivel 1 para convertir las cajas de nivel 5 de píxeles a puntos. Un recorte necesita una transformación previa.

La capa combina fuentes Type 3 con glifos vacíos, texto invisible y mapas Unicode. Permite buscar y seleccionar sin volver a dibujar el escaneo. La precisión del texto y sus posiciones depende del reconocimiento. Los límites por página son 16 MiB de TSV, 65 536 palabras y 500 000 caracteres contando separaciones. `Document::has_ocr_layer(n)` reconoce las capas guardadas por Centollo. Para documentos de otro origen comprueba también si ya tienen texto antes de aplicar OCR. Una segunda capa de Centollo en la misma página se rechaza.

## Probar desde la terminal

Desde la raíz del repositorio, elige destinos que todavía no existan.

```sh
cargo build --release --locked --example advanced --example form_package
bin=target/release/examples/advanced
"$bin" --demo vectorial.pdf
"$bin" original.pdf reducido.pdf --only-smaller --verify
"$bin" original.pdf propiedades.pdf --set Title "Informe" --remove Author
"$bin" escaneado.pdf buscable.pdf --recognize 1 spa --verify
"$bin" escaneado.pdf importado.pdf --ocr 1 pagina.tsv --verify
```

El ejemplo usa el modo optimizado por defecto y acepta `--full` o `--incremental`. Se pueden repetir las opciones de reconocimiento para páginas diferentes. Solo `--recognize` ejecuta Tesseract y requiere los modelos de idioma. Se puede definir la ruta del ejecutable en `TESSERACT` y la carpeta de modelos en `TESSDATA_PREFIX`. El ejemplo envía la imagen por la entrada estándar. `--verify` compara el dibujo con el original a 1024 píxeles de lado mayor **después** de publicar la copia.

## Verificación en Linux x86-64

```sh
cargo test --release --locked --test advanced
python3 -B checks/advanced.py target/release/examples/advanced --recognize --corpus rutas.txt
```

El control externo utiliza Python con pikepdf y Pillow, Poppler y Ghostscript. Requiere ambos ejemplos compilados. Se puede omitir `--recognize` si falta Tesseract en español y `--corpus rutas.txt` para ejecutar solo los casos generados. El fichero de rutas contiene un PDF por línea. El informe identifica los documentos por posición.

En una muestra local mixta de 33 PDF se excluyó uno cifrado. Los 32 restantes sumaron 312 páginas. QPDF pudo abrir las copias optimizadas sin reparación. Poppler produjo el mismo texto con `pdftotext -layout` y los mismos píxeles con `pdftoppm -scale-to 448` para cada página.

| Muestra | Bytes originales | Copia completa | Copia optimizada |
| --- | ---: | ---: | ---: |
| 32 documentos | 36 049 583 | 41 011 943 | 27 640 759 |

El ahorro conjunto fue del 23,33 % frente a los originales. Disminuyeron 27 archivos y crecieron cinco. La medición corresponde a esa muestra y resolución.

En el caso sintético de tres escaneos iguales, dos sin comprimir, el tamaño pasó de 17 173 034 a 92 624 bytes. Es un caso especialmente favorable para compartir imágenes. Con OCR en las tres páginas la copia ocupó 99 107 bytes. Poppler y Ghostscript reprodujeron los mismos píxeles a 96 ppp. Tesseract en español reconoció 36 palabras por página y omitió la cabecera pequeña en color.
