# Guía de la API de Centollo PDF

[Inicio](../README.md) · [Escritura](escritura.md) · [Escritura avanzada](escritura-avanzada.md) · [Edición](edicion.md) · [Páginas](paginas.md) · [Formatos y límites](formatos.md) · [Rendimiento y memoria](rendimiento.md)

Para dibujar una página abre un `Document`, crea un `Renderer` y reutilízalo al navegar. Para una vista interactiva, crea una `Session` por ventana y solicita las teselas de la región visible. Los ejemplos usan las opciones predeterminadas de la biblioteca.

## Elegir una compilación

El perfil predeterminado incluye los códecs y el adaptador de PDF Arena. Para usar la biblioteca desde otro proyecto, selecciona las capacidades que necesites en su `Cargo.toml`. Este ejemplo activa el perfil habitual y supone que ambos repositorios están en carpetas hermanas.

```toml
[dependencies]
centollo-pdf = { path = "../centollo-pdf", default-features = false, features = ["habitual"] }
```

| Opciones con los valores predeterminados desactivados | Funciones adicionales |
| --- | --- |
| Ninguna | Sintaxis y dibujo con `std`. Vectores, regiones e imágenes básicas sin Flate |
| `flate` | Lectura de flujos comprimidos con `scan-inflate`. En combinación con `write` permite [optimizar la copia](escritura-avanzada.md#reducir-el-tamaño) |
| `fonts`, `jpeg`, `mapped` | Texto, JPEG y mapas de archivos privados. Se pueden elegir por separado |
| `cjk` | Activa `fonts` y `flate`. Incluye los CMap predefinidos de Adobe y una fuente de sustitución para caracteres asiáticos |
| `arabic` | Activa `fonts` y añade Noto Sans Arabic y composición contextual con HarfRust |
| `passwords` | Apertura con contraseña y consulta de permisos. Los flujos comprimidos necesitan su códec habitual |
| `font-styles` | Activa `fonts` y añade negrita, cursiva y negrita cursiva a las tres familias de sustitución |
| `icc` | Convierte perfiles ICC de gris, RGB y CMYK a sRGB en imágenes y pintura vectorial. Emplea CGATS001 para DeviceCMYK |
| `brotli` | Lee flujos con el filtro `BrotliDecode`, una extensión de PDF 2.0 |
| `write` | [Crear y guardar PDF](escritura.md), anotar, insertar imágenes, [organizar páginas](paginas.md), editar [formularios y adjuntos](formularios.md) y escribir [propiedades, gráficos, enlaces y capas OCR](escritura-avanzada.md). Añade `fonts` para escribir texto visible y modificar listas |
| `signatures` | Activa `write` y añade la [firma digital con certificado](firmas.md) |
| `verification` | Activa `signatures` y añade la [comprobación de firmas](firmas.md#comprobar-firmas), los sellos de tiempo y la conservación a largo plazo. Ningún perfil la incluye |
| `habitual` | Reúne `flate`, `fonts`, `jpeg`, `icc` y `mapped` |
| `codecs` | Añade `write`, `signatures`, `arabic`, `cjk`, `passwords`, `font-styles`, `ccitt`, `jbig2`, `jpeg2000`, `brotli` y `simd` a `habitual` |
| `arena` | Adaptador de línea de órdenes con salida JSON y PPM |
| `gpu` | Reparte con la GPU los sombreados con miles de restos enteros por píxel. Ningún perfil la incluye. Consulta la [guía](gpu.md) |
| `offload` | El mismo reparto con un ejecutor que aporta el programa, sin enlazar bibliotecas gráficas |

Para probar en una carpeta local el adaptador y un consumidor nuevo con el perfil completo, desde el repositorio del motor se puede ejecutar lo siguiente.

```sh
cargo install --locked --path . --root target/client --no-default-features --features codecs,arena
target/client/bin/centollo-arena vendor/tests/pdfs/custom/text_with_rise.pdf 256 muestra 1
python3 -B checks/consumer.py codecs,arena
```

La biblioteca y la herramienta de Arena utilizan el mismo motor. El perfil por defecto es `codecs,arena`.

### Opciones para un visor

Para leer texto y renderizar con todos los códecs de imagen puedes prescindir de la escritura, las firmas y el adaptador de Arena. Esta combinación usa las opciones existentes. `cjk` activa también `fonts` y `flate`.

```toml
[dependencies.centollo-pdf]
path = "../centollo-pdf"
default-features = false
features = [
    "ccitt", "jbig2", "jpeg2000", "jpeg", "icc", "cjk", "arabic",
    "font-styles", "simd", "brotli", "passwords",
]
```

Si controlas la entrada y sabes que los documentos carecen de cifrado, puedes quitar `passwords`. Algunos PDF cifrados se abren con contraseña vacía y también necesitan esa opción. Al abrir desde una ruta, esta configuración lee el archivo en memoria. Para documentos grandes en Linux o macOS considera añadir `mapped`, que permite usar una instantánea privada mapeada.

## Abrir, dibujar y leer texto

```rust
use centollo_pdf::native::{Document, Error, Format, Options, Region};

fn main() -> Result<(), Error> {
    let doc = Document::open_with("ejemplo.pdf", Options {
        threads: 4, cache_bytes: 32 << 20, ..Options::default()
    })?;
    let geometry = doc.geometry(1)?;
    println!("{} páginas. Primera página de {:?} pt", doc.page_count(), geometry.size);
    let mut r = doc.renderer();
    let full = r.render(1, 1000)?;
    let area = Region { x: 0, y: 0, width: 257, height: 128 };
    let tile = r.region(1, 2.0, area)?;
    let stride = 4 * tile.width() as usize + 8;
    let mut bytes = vec![0; stride * tile.height() as usize];
    tile.write_to(&mut bytes, stride, Format::Rgba)?;
    println!("Vista de {:?} px", full.dimensions());
    let text = doc.reading_page(1)?;
    for found in text.find("España") {
        for span in text.selection(found) {
            println!("{:?}", span.quad);
        }
    }
    Ok(())
}
```

- Las páginas empiezan en 1. `page_count` consulta el recuento declarado. El índice comprueba las hojas a medida que se visitan. `geometry` conserva doble precisión e incluye recorte, giro y `UserUnit`. `to_view` y `to_pdf` convierten entre las coordenadas del contenido y los puntos visibles con origen superior izquierdo.
- `render` redondea las dimensiones al píxel más próximo y garantiza al menos uno por lado. `region` recibe píxeles por punto y un rectángulo semiabierto con origen absoluto de 64 bits. `render_region` acepta una escala de tipo `f32` y un rectángulo `[x, y, ancho, alto]` en píxeles.
- Cada `RgbImage` posee su almacenamiento compartido. Clonarla conserva los píxeles después de cerrar la sesión. `as_raw()` devuelve una copia contigua. `write_to` copia filas en orden RGB o RGBA de 8 bits, con alfa de salida 255 sobre blanco. El paso se expresa en bytes. Las zonas de relleno del búfer siguen intactas.
- Con `fonts`, `text_page(n)` entrega texto en el orden de los operadores del PDF. `text(n)` devuelve esa misma cadena. `reading_page(n)` reconstruye el orden de lectura por posición y devuelve también un `TextPage`. En ambos casos `find` busca coincidencias literales y `selection` recibe un intervalo de bytes UTF-8 de esa misma página.
- `metadata`, `bookmarks`, `page_number` y `annotations` permiten navegar sin dibujar. Con `page_label(n)` se obtiene la numeración impresa. `named_destination(nombre)` consulta el árbol de nombres o el diccionario antiguo y devuelve una referencia de página local. Los destinos externos se devuelven como datos.

### Documentos protegidos

Con `passwords`, `Document::open` y `Document::from_bytes` prueban la contraseña vacía que usan algunos PDF con permisos restringidos. Si se obtiene `Error::Password`, la aplicación puede pedir la contraseña al lector y llamar a `Document::open_with_password(ruta, clave)` o `Document::from_bytes_with_password(bytes, clave)`. La clave es un `&str`. Las variantes `open_with_password_and_options` y `from_snapshot_with_password` reciben además `Options` como último argumento. `MemoryBudget` ofrece `open_with_password` y `from_bytes_with_password` con opciones.

`access()` devuelve `None` para documentos sin cifrado. En los protegidos indica si el acceso es de propietario y los permisos efectivos de copia, impresión, impresión en alta resolución, cambios, anotación, formularios y reorganización. Si el lector carece de permiso de copia, `text`, `text_page` y `reading_page` devuelven `Error::CopyRestricted`. El cliente debe consultar los demás permisos antes de ofrecer las acciones correspondientes.

El motor conserva los bytes de entrada y descifra las cadenas y los flujos que necesita durante la lectura. `read_at` devuelve los bytes originales. Se han probado los casos estándar R4 y R6 de [las pruebas de apertura](../tests/protected.rs). El adaptador de Arena sigue usando la apertura ordinaria.

Con `write` y `passwords` se pueden [crear copias protegidas](compatibilidad.md#recuperación-y-permisos) desde una revisión íntegra sin cifrar.

Para editar un PDF ya protegido, abre una sesión autenticada y conserva la misma contraseña al verificar el resultado.

```rust
use centollo_pdf::{Document, write::Style};

fn anotar(original: &std::path::Path, clave: &str) -> Result<Vec<u8>, centollo_pdf::Error> {
    let documento = Document::open_with_password(original, clave)?;
    let mut edicion = documento.edit_protected()?;
    edicion.note(1, [12., 12., 28., 28.], "Revisar", Style::default())?;
    edicion.to_bytes(clave)
}
```

La copia conserva los bytes de origen y añade una revisión incremental. Se comprueban el acceso y los objetos modificados tras reabrirla. Guarda el resultado en otro archivo. El historial sigue presente, por lo que eliminar datos sensibles exige otro procedimiento.

| Permiso efectivo | Operaciones de `ProtectedEditor` |
| --- | --- |
| Anotar | `note`, `highlight`, `ink` |
| Modificar contenido | `image`, `draw_text` |
| Modificar contenido y copiar | `replace_text`, `replace_image`, `transform_image`, `transform_graphic`, `remove_object` |
| Rellenar | `set_button`, `set_text`, `set_choice`, `set_rich_text` |

Los campos conservan sus propias restricciones de lectura y escritura. El texto y las listas necesitan `fonts`. Esta vía admite AES de 128 o 256 bits con diccionario indirecto, metadatos cifrados y el mismo método para cadenas y flujos. Los adjuntos deben usar el filtro de los flujos principales. Se excluyen firmas, XFA y archivos reparados.

Para comprobar dos revisiones sucesivas con pikepdf, Pillow, Poppler y Ghostscript, ejecuta desde la raíz del proyecto los comandos siguientes. Las claves del ejemplo de prueba solo se usan con los archivos sintéticos que genera el guion.

```sh
cargo build --release --locked --example revision_probe
python3 -B checks/revisions.py target/release/examples/revision_probe
```

### Copiar y buscar en el orden de lectura

`reading_page` se orienta por la dirección dominante. Agrupa líneas, infiere espacios por los avances, recupera superíndices, reconoce dos columnas con separación persistente, incluidas algunas con líneas desalineadas, y reúne algunas palabras partidas por guion. Elimina rótulos superpuestos cuando coincide su texto y cada esquina de cada glifo se desvía como máximo un 1 % de su altura, con un tope de 0,125 puntos. Una letra aislada exige una coincidencia exacta. En planos con muchas etiquetas cortas, separa bloques por franjas vacías entre cajas de texto, respeta la orientación de cada rótulo y conserva los espacios de búsqueda entre palabras próximas. Una leyenda o un número de pin pueden quedar separados del elemento que describen. Es una reconstrucción aproximada. Para preservar guiones literales, tablas complejas o el orden de dibujo de rótulos dispersos, consultar también `text_page`. Con texto vertical CID se conserva el orden del flujo. En líneas horizontales con árabe o hebreo se estima el orden lógico a partir de las posiciones y las clases bidireccionales de Unicode. Las cifras, marcas combinantes y sustituciones se tratan como parte de la misma línea. Puede haber ambigüedad en la dirección del párrafo y en la puntuación.

Una sustitución `ActualText` puede abarcar varios glifos. Todos comparten el intervalo de la sustitución. La selección de un fragmento de ese texto puede devolver varios cuadriláteros. Los separadores inferidos carecen de posiciones propias. Si hay anchos explícitos, extraer el texto no exige dibujar el contorno. Las etiquetas invisibles de fuente simple sin mapa explícito y con marca UTF-16BE se interpretan como una sola cadena.

`find_with_options` permite una consulta puntual. Para consultas repetidas, `search_index` normaliza una vez el texto de la página. Por defecto trata espacios y saltos de línea como un solo espacio, expande ligaduras por compatibilidad Unicode, distingue acentos e ignora diferencias habituales entre mayúsculas y minúsculas. Se pueden activar `case_sensitive`, `ignore_accents` y `whole_words`. Los límites de palabra siguen la segmentación Unicode. Los intervalos se refieren a los bytes UTF-8 del contenido original de esa página, incluso cuando una coincidencia ocupa solo parte de una ligadura.

```rust
use centollo_pdf::{Document, Error, native::SearchOptions};

fn localizar(doc: &Document) -> Result<(), Error> {
    let pagina = doc.reading_page(1)?;
    let indice = pagina.search_index(SearchOptions {
        ignore_accents: true,
        whole_words: true,
        ..Default::default()
    })?;
    for rango in indice.find("capitulo")? {
        let texto = &pagina.content[rango.clone()];
        let marcas = pagina.selection(rango).count();
        println!("{texto} ({marcas} marcas)");
    }
    Ok(())
}
```

`hit_test([x, y], tolerancia)` devuelve el glifo más próximo dentro de la tolerancia. `selection_between(inicio, fin, tolerancia)` devuelve el intervalo que incluye ambos extremos, también al arrastrar hacia atrás. Usa coordenadas y tolerancia en puntos de la página presentada, descontando el desplazamiento y la escala de la vista. Si algún extremo queda fuera de alcance devuelve `None`. Con `selection(rango)` se recuperan los cuadriláteros para resaltar el texto.

El ejemplo escribe un archivo UTF-8 por página en una carpeta nueva. El segundo comando permite contrastar los órdenes.

```sh
cargo run --release --locked --no-default-features --features habitual --example text_pages -- ejemplo.pdf lectura
cargo run --release --locked --no-default-features --features habitual --example text_pages -- ejemplo.pdf flujo --raw
```

## Estructura lógica y metadatos

Con la característica `write`, las consultas siguientes devuelven datos de la instantánea actual. Los tipos públicos se encuentran en `centollo_pdf::native::structure`.

| Método de `Document` | Resultado |
| --- | --- |
| `page_boxes(n)`, `thumbnail_size(n)` | Cajas de página en coordenadas PDF y dimensiones de la miniatura incrustada |
| `language()`, `file_identifiers()`, `viewer_preferences()` | Idioma del catálogo, identificadores del archivo y preferencias declaradas |
| `signature_info()` | Subfiltro, rangos y motivo declarados. Para saber si la firma es válida usa [`verify_signatures`](firmas.md#comprobar-firmas) |
| `structure_elements()` | Elementos en orden de lectura, roles, idioma efectivo, atributos y referencias de contenido |
| `articles()`, `document_parts()` | Artículos con sus regiones de lectura y particiones con páginas y metadatos |
| `associated_files()`, `page_associated_files(n)` | Asociaciones de documento y de página con su procedencia |
| `related_files(clave)` | Nombres y referencias de los flujos relacionados con un adjunto |
| `cid_descriptors(n)` | Clasificación Panose y métricas de los descriptores CID en los recursos de la página |

Las páginas se numeran desde 1. Los índices de hijos y de propietarios de archivos remiten a la posición en el vector correspondiente, desde 0. En cada elemento, los atributos de clase preceden a los atributos propios. Los recorridos comprueban permisos de extracción y aplican límites de profundidad, número de objetos y memoria.

Con `write` y `passwords`, `Document::rotate_protected_page(n, grados, modo, clave)` devuelve una copia en memoria. Requiere permiso de modificación y un giro múltiplo de 90 grados. Admite `SaveMode::Incremental` y `SaveMode::Full`. Conserva los bytes cifrados y los identificadores de objeto, y vuelve a abrir la copia para verificar el acceso y el giro. Rechaza documentos reparados, firmados, XFA y operaciones que exijan extraer objetos de un flujo cifrado para reescribirlos por separado.

## Organización de páginas

Con `write`, `Document::organize()` abre una sesión `write::PageEditor` con deshacer y rehacer. Las posiciones se cuentan desde 1 en el orden actual. `Document::extract_pages(&[3, 1])` crea un documento con la tercera página seguida de la primera. Consulta [operaciones, ejemplos y límites](paginas.md) antes de combinar archivos. La sesión guarda una copia completa en un destino nuevo.

## Objetos de una página

Con `write`, `let (objetos, graficos) = documento.page_selections(n)?;` obtiene en un solo recorrido las dos listas que ofrecen `page_objects` y `page_graphics`. Cada lista mantiene su orden de pintura. Para interrumpir una selección larga se puede usar `page_selections_with_cancel(n, cancelar)`. En una sesión protegida, todas las consultas de selección necesitan permisos de modificación y de copia. Los cambios se aplican mediante `edit_protected()` sobre la misma revisión.

Con `write`, `Document::page_objects(n)` enumera las apariciones editables de la página en orden de pintura. `PageObject::contains([x, y])` prueba la caja orientada. Los métodos de `Editor` reciben la selección de la instantánea original. Para editar texto se necesita también `fonts`. Consulta la [guía de edición](edicion.md) para el alcance local y compartido, las restricciones de fuente y la edición de anotaciones.

## Archivos adjuntos

`Document::attachments()` devuelve los registros `native::Attachment` del índice del catálogo. `Document::attachment_bytes(&registro.key)` extrae el contenido en memoria. Con `write` se puede editar el índice mediante `add_attachment`, `replace_attachment` y `remove_attachment`. Consulta [ejemplos y límites](formularios.md#archivos-adjuntos).

## Recomposición y datos XFA

Las operaciones `Editor::reflow_text` y `Editor::reflow_vertical_text` se describen en [Texto y anotaciones](edicion.md#texto-y-anotaciones). Para consultar valores XML y crear una copia sincronizada con campos estáticos, consulta [Datos XFA](formularios.md#datos-xfa).

## Formularios AcroForm

Con `write`, `Editor::add_field` recibe un número de página, `write::FieldOptions` y `write::Control`. Los controles con texto requieren además `fonts`. Consulta [diseño, edición y ejemplo ejecutable](formularios.md).

`Document::form_fields(n)` devuelve los controles de la página en orden de anotación. El número de página empieza en uno. El atributo `annotation` es el índice desde cero en `annotations(n)`. Puede haber enlaces intercalados, así que hay que usar el índice devuelto por el campo. Los límites están en puntos desde la esquina superior izquierda de la página visible.

`FormField` incluye nombre jerárquico, tipo, visibilidad, estado de selección, valores y opciones de exportación. Se distinguen campos obligatorios, de solo lectura, multilínea y de contraseña. El motor omite las contraseñas y el contenido de las firmas. En documentos con restricción de copia también omite los valores y opciones. Los controles ocultos siguen siendo consultables.

```rust
use centollo_pdf::{Document, Error, native::FieldKind};

fn marcar_primera(original: &Document) -> Result<Document, Error> {
    for campo in original.form_fields(1)? {
        if campo.kind == FieldKind::Checkbox && campo.visible && !campo.read_only {
            return original.with_button(1, campo.annotation, true);
        }
    }
    Ok(original.clone())
}
```

Cada operación devuelve un `Document` con caché de dibujo independiente. Para encadenar cambios, aplica la siguiente operación al documento devuelto. El renderizador, las teselas y `form_fields` de esa vista reflejan los cambios. Para descartarlos, vuelve al original. `read_at` sigue leyendo los bytes originales. Con `write`, llama a `vista.save_copy("relleno.pdf")?` para [guardar los valores y sus apariencias](escritura.md).

| Operación | Uso y alcance |
| --- | --- |
| `with_button(página, índice, marcado)` | Casillas y botones de opción. Cada grupo conserva su selección y respeta la prohibición de desmarcar |
| `with_choice(página, índice, valor)` | Lista o desplegable de selección única. Recibe el valor de exportación de `Choice` y presenta su etiqueta |
| `with_text_field(página, índice, texto)` | Texto latino con comprobación de `MaxLen` y hasta 64 líneas explícitas si el campo es multilínea |

Los dos métodos de texto requieren `fonts`. Usan una apariencia sencilla de Helvetica y admiten caracteres imprimibles del intervalo latino de un byte, con un máximo de 4096 bytes UTF-8. Las contraseñas, texto enriquecido, campos de archivo y casillas por carácter quedan fuera. Los controles deben ser referencias indirectas. El motor rechaza cambios en campos de solo lectura. Las acciones y los guiones del documento quedan sin ejecutar.

Si falta una apariencia, el dibujo básico representa casillas, botones de opción o las líneas de un valor compatible. La lista muestra hasta ocho opciones y resalta la selección. Si hay una apariencia normal y el botón carece de `AS`, se consulta el valor heredado del campo. Los cambios de texto generan una vista simplificada que prescinde del estilo de `DA`. Las funciones de búsqueda de página operan sobre el contenido del PDF. Para buscar valores de formulario, consulta `form_fields`.

## Capas y navegación

Cada vista tiene una configuración inmutable de capas. Cambiar una crea una vista que comparte la misma revisión y el índice. Los renderizadores y las sesiones se crean desde la nueva vista para que cada caché conserve su propia visibilidad.

```rust
use centollo_pdf::native::{Document, Error};

fn main() -> Result<(), Error> {
    let source = Document::open("ejemplo.pdf")?;
    println!("{}", source.page_label(1)?);
    if let Some(layer) = source.layers()?.first() {
        let alternate = source.with_layer(layer.id, !layer.visible)?;
        let image = alternate.renderer().render(1, 1000)?;
        println!("{} {:?}", layer.name, image.dimensions());
    }
    Ok(())
}
```

Los identificadores corresponden a la revisión que los emitió. La vista interpreta `OCG`, `BaseState`, `ON`, `OFF` y los cuatro criterios de pertenencia de `OCMD`. Una capa oculta conserva los avances del texto pero se excluye de la búsqueda y el dibujo. La consulta de anotaciones devuelve la visibilidad efectiva. La API no admite expresiones `VE`, selección automática por intención de uso ni grupos de exclusión mutua.

## Visualizar un PDF dañado

Usa `Document::open_for_rendering(ruta, opciones)` o `Document::from_bytes_for_rendering(bytes, opciones)` si quieres mostrar la página aunque el PDF contenga errores. La vista es de solo lectura incluso cuando el archivo es válido. Para editarlo, abre el original con `Document::open_with`, que rechaza los archivos dañados.

```rust
use centollo_pdf::native::{Document, Error, Options};

fn main() -> Result<(), Error> {
    let doc = Document::open_for_rendering("dañado.pdf", Options::default())?;
    let mut vista = doc.renderer();
    let imagen = vista.render(1, 1000)?;
    if vista.stats().recovered > 0 {
        println!("Vista parcial de {:?} px", imagen.dimensions());
    }
    Ok(())
}
```

`Stats::recovered` cuenta las partes omitidas o sustituidas en los dibujos de ese renderizador. Un valor mayor que cero indica que la imagen puede estar incompleta. Las reparaciones del índice no se cuentan.

**Índice.** Primero se corrigen los errores que conservan la estructura, como una numeración desplazada o la longitud de un flujo. Si no basta, se recorre el archivo entero, de hasta 256 MiB, y vale la última definición de cada objeto. También se buscan los objetos comprimidos. Un objeto que una tabla posterior da por libre sigue borrado. Si el catálogo no lleva a ninguna página, el documento no se puede abrir.

**Flujos.** De un flujo dañado se usa lo que se descomprime antes del error. Una imagen con menos datos de los que declara deja en blanco la parte que falta, y los datos sobrantes se ignoran.

**Contenido.** Se omite el operador, la imagen, la fuente, el patrón o la anotación que no se entiende y se sigue con el siguiente. Un trazado que falla no se une al que viene detrás. Lo que un formulario deja abierto se cierra al salir de él.

**Página.** Sin un `MediaBox` válido se usa `CropBox` o, en su defecto, papel Carta de 612 × 792 puntos. Un recorte vacío o fuera del papel y un `UserUnit` que no sea positivo se ignoran.

**Cifrado.** Si los filtros de cadenas y flujos son `Identity`, las páginas se muestran sin contraseña aunque los adjuntos la necesiten. En los demás casos se devuelve `Error::Password`.

Los límites de `Options`, la cancelación y las funciones sin implementar siguen siendo errores. La extracción de texto y las planchas de tintas directas tampoco omiten nada. El trabajo de recuperación está acotado. Una página con más de 100 000 partes ilegibles, o que obligue a releer más de 64 MiB de contenido, devuelve `Error::Limit`.

Al mostrar campos sin apariencia propia, la vista de lectura solo pinta el borde si el control declara un color de borde en `MK/BC`. El valor o la marca de la casilla siguen visibles. La vista editable conserva el marco que genera el escritor para mantener la misma apariencia al modificar, deshacer y guardar.

## Abrir una instantánea y corregir un desplazamiento

Si el programa ya tiene los bytes, `Document::from_snapshot(origen, opciones)` conserva el propietario sin copiar todo el archivo. Acepta, por ejemplo, un `Arc<[u8]>`. La fuente debe devolver los mismos bytes durante toda la vida del documento. Clonar el documento comparte su índice. Abrir la misma ruta dos veces crea dos revisiones distintas.

Para una tabla clásica que apunta unos bytes antes o después del inicio real, `Document::from_misaligned_xref(bytes, opciones)` permite corregir explícitamente el número de `startxref` en la copia recibida. Admite una desviación de hasta 64 bytes, una única revisión y un único candidato en el intervalo. Las comprobaciones habituales del lector siguen activas. La instantánea expuesta por `read_at` contiene la corrección. El archivo original permanece intacto.

Algunos productores añaden una última tabla clásica vacía y apuntan `Prev` al tráiler inmediatamente anterior. El lector sigue el `startxref` de ese cierre solo si los catálogos coinciden, el cierre ocupa como máximo 64 KiB, termina en `%%EOF` seguido exclusivamente de espacios o saltos de línea y la tabla clásica indicada acaba en ese mismo tráiler. Se conservan las comprobaciones de cifrado, ciclos y límites. No se modifican los bytes originales.

## Presupuesto compartido

Para limitar las reservas de varias vistas, usa el mismo `MemoryBudget` al abrir sus documentos. Clonarlo comparte la contabilidad. `Document::open` y `Document::from_bytes` siguen disponibles para aplicaciones que gestionan este límite por su cuenta.

```rust
use centollo_pdf::native::{Error, MemoryBudget, Options};

fn vista() -> Result<(), Error> {
    let pool = MemoryBudget::new(1024 * 1024 * 1024);
    let doc = pool.open("plano.pdf", Options::default())?;
    let mut vista = doc.renderer();
    let imagen = vista.render(1, 1200)?;
    vista.clear();
    println!("{} bytes reservados, máximo {}", pool.reserved_bytes(), pool.peak_bytes());
    drop(imagen);
    Ok(())
}
```

Para datos en memoria, `pool.from_bytes(datos, opciones)` toma posesión del vector. Cuando falta cuota para una reserva necesaria, la operación devuelve `Error::Limit("memoria compartida")` sin esperar a otras vistas. Se puede liberar una caché con `clear()` o `trim_cache(0)` y reintentar. El máximo registrado cuenta reservas. La [guía de memoria](rendimiento.md#apertura-y-límites-de-memoria) explica qué queda fuera.

## Zoom y cancelación

```rust
use centollo_pdf::native::{Document, Error, Region, Viewport};

fn main() -> Result<(), Error> {
    let doc = Document::open("ejemplo.pdf")?;
    let session = doc.session();
    let mut worker = session.renderer();
    let view = Viewport {
        page: 1, scale: 2.0, focus: [400, 150], tile_side: 512,
        visible: Region { x: 0, y: 0, width: 800, height: 600 }
    };
    let old = session.request(view)?;
    let current = session.request(Viewport { scale: 3.0, ..view })?;
    assert!(matches!(worker.viewport(&old, |_| {}), Err(Error::Cancelled)));
    worker.viewport(&current, |tile| {
        if current.is_current() {
            println!("{:?} ×{} previa={}", tile.region, tile.scale, tile.preview);
        }
    })?;
    session.cancel();
    Ok(())
}
```

`Document` y `Session` son compartibles entre hilos. Cada trabajador crea y conserva su propio `Renderer`. Una petición con otra página, región, escala, foco o tamaño de tesela invalida las anteriores de la misma sesión. Las vistas idénticas conservan la generación y pueden reutilizar la caché del mismo renderizador. Dos renderizadores distintos aún pueden calcular los mismos píxeles. `cancel` es cooperativo. Si el receptor usa una cola asíncrona debe volver a comprobar `is_current()` al presentar los resultados. Para dos vistas independientes se crean dos sesiones.

La vista previa se entrega si una imagen anterior de la misma página cubre toda la ventana a menor resolución. Las teselas definitivas de 256, 512 o 1.024 px se ordenan desde el punto de interés. El cliente recorta las teselas al componer la ventana y ajusta la escala de la previa. `stats()` contabiliza aciertos de caché, operaciones, bytes y cupos de trabajo. `clear()` descarta píxeles, imágenes e instrucciones del renderizador.

Los decodificadores de JPEG 2000, JBIG2 y CCITT comprueban la cancelación durante su trabajo. JPEG permite comprobarla alrededor de la llamada de decodificación. El tiempo de respuesta depende de la operación en curso.

Consulta [precarga y caché](rendimiento.md#precarga-y-caché) para anticipar una tesela y ajustar la memoria durante la navegación.

## Uso de la GPU

Con `gpu` u `offload`, cada `Renderer` elige quién calcula los sombreados compatibles. `set_acceleration` recibe `Acceleration::Auto`, `Cpu` o `PreferGpu` y se puede cambiar entre dos dibujos. Los píxeles son iguales en los tres modos. `acceleration_stats()` devuelve el dispositivo, los lotes, las muestras que calculó cada procesador y el motivo de la última vuelta a la CPU. Un fallo de la GPU nunca llega como `Error`.

`set_executor` sustituye el dispositivo común por otro del programa o por un enlace con otro proceso. La [guía de la GPU](gpu.md) incluye los equipos medidos, un ejemplo y el cierre ordenado del proceso.

## Imágenes y errores

El tipo de imagen ofrece `dimensions`, acceso por píxel y copias explícitas. Para adaptar un cliente que ya usa `image` se pueden pasar `width()`, `height()` y `as_raw()` a su constructor `from_raw`. Los errores del módulo `native` se gestionan por variante.

| Error | Significado |
| --- | --- |
| `Io`, `Pdf` | Error del sistema o de la estructura del documento |
| `Page`, `Size` | Página, región o escala inválida |
| `TooLarge`, `Limit` | Límite del archivo o de otro recurso |
| `Password` | Hace falta una contraseña o la suministrada es incorrecta |
| `CopyRestricted` | El documento restringe la extracción de texto |
| `Unsupported` | Función ausente, variante pendiente o perfil sin la opción requerida |
| `Cancelled` | Solicitud sustituida o cancelada. La sesión se puede reutilizar |
| `Render` | Fallo interno del dibujo |
