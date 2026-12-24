# Crear y guardar PDF con Centollo

[Inicio](../README.md) · [API](API.md) · [Escritura avanzada](escritura-avanzada.md) · [Editar contenido existente](edicion.md) · [Organizar páginas](paginas.md) · [Formularios y adjuntos](formularios.md) · [Ejemplo en Rust](../examples/save_copy.rs) · [Pruebas](../tests/writing.rs)

La escritura sigue siendo experimental en `1.3.0`. La opción `write` está incluida en `codecs` y en la compilación predeterminada. Se puede combinar con `habitual` o compilar por separado. Los documentos comprimidos requieren los módulos de lectura correspondientes. Para escribir texto visible, listas y desplegables se necesita `fonts`.

## Probarlo

Ejecuta estos comandos desde el repositorio del motor. Elige nombres de salida que todavía no existan.

```sh
cargo run --release --locked --example save_copy -- - muestra.pdf full --demo
cargo run --release --locked --example save_copy -- - segunda.pdf incremental --demo
cargo run --release --locked --example save_copy -- segunda.pdf completa.pdf full
```

Usar `-` como origen crea una página en blanco de 220 × 160 puntos. La opción `--demo` añade una imagen con transparencia, resaltado, una nota, un trazo y texto en posiciones fijas. Si la usas otra vez sobre la misma página, las marcas se superponen. También se aceptan `--check N`, `--text N "valor"` y `--choice N "valor"` para controles de la primera página. Usa el índice de anotación que devuelve `FormField.annotation`.

## Guardar desde Rust

```rust
use centollo_pdf::{Document, Error, write::{Image, SaveMode, Style}};

fn main() -> Result<(), Error> {
    let documento = Document::open("entrada.pdf")?;
    let mut edicion = documento.edit()?;
    edicion.note(1, [12., 20., 16., 16.], "Revisar el total", Style::default())?;

    let sello = Image::rgba(2, 1, vec![215, 72, 12, 255, 0, 0, 0, 0])?;
    edicion.image(1, [52., 20., 60., 30.], sello, 8.)?;

    let vista = edicion.preview()?;
    let _pagina = vista.renderer().render(1, 900)?;
    edicion.save_copy("revisado.pdf", SaveMode::Incremental)?;
    Ok(())
}
```

`Document::blank(ancho, alto)` crea una página de hasta 14 400 puntos por lado. Al abrir un archivo, el documento conserva una instantánea. Si el origen cambia en disco, la sesión sigue trabajando sobre la versión abierta. El guardado crea un destino nuevo, incluso si se llama varias veces. Para encadenar revisiones, vuelve a abrir el resultado anterior.

`undo()` y `redo()` devuelven un booleano. Tras deshacer, un cambio nuevo descarta la rama de rehacer. Descartar el editor conserva la vista inicial. `preview()` serializa y abre un documento completo en memoria. Para un visor interactivo conviene dibujar la operación en curso sobre el lienzo y solicitar la previsualización al confirmarla.

### Coordenadas y operaciones

Las páginas se numeran desde 1. Los índices de anotación empiezan en 0. Cada caja se expresa en puntos como `[izquierda, arriba, ancho, alto]` desde la esquina superior izquierda visible al abrir la página, con su recorte y giro de origen. El giro añadido en la sesión afecta a la hoja y a todas las marcas. El zoom de pantalla queda fuera del cálculo.

| Operación de `Editor` | Alcance |
| --- | --- |
| `note`, `highlight`, `ink`, `text` | Nota con contenido Unicode, resaltado rectangular, polilínea y anotación de texto libre. `Style` define color RGB, opacidad entre 0 y 1 y autor. El texto visible usa Helvetica con WinAnsi y caracteres latinos de un byte |
| `image` | RGB o RGBA de 8 bits por canal, por filas desde arriba y con alfa sin premultiplicar. El ángulo se expresa en grados horarios alrededor del centro. Para reutilizar los mismos datos, pasa copias de `Image::clone` |
| `Image::cropped` | Recorte visual en píxeles de la fuente, antes de escalar y girar. Se conservan todos los píxeles originales |
| `rotate_page` | Giro adicional en múltiplos de 90 grados |
| `set_button`, `set_text`, `set_choice` | Casillas, opciones, una línea de texto y selección única. La lista recibe el valor de exportación. Se guardan los valores, los estados y las apariencias de los controles admitidos |

Los modos incremental y completo ordinario incorporan las imágenes nuevas sin comprimir. El [modo optimizado](escritura-avanzada.md#reducir-el-tamaño) puede comprimirlas sin pérdida. Si hay píxeles parcialmente transparentes o invisibles, el motor genera una máscara de grises. La sesión comparte los datos entre usos de la misma imagen, incluidos los recortes. Una imagen de una firma es una marca gráfica y carece de firma digital. Para firmar con un certificado consulta [Firmar documentos](firmas.md).

Para añadir nuevos controles, actualizar sus propiedades o incluir archivos en el PDF, consulta [diseño de formularios y adjuntos](formularios.md).

Para guardar solo un formulario, una vista creada con `with_button`, `with_text_field` o `with_choice` admite `vista.save_copy("relleno.pdf")?`. Consulta los [límites de AcroForm](API.md#formularios-acroform). Los lectores pueden variar en la presentación de una nota o en las fuentes de sustitución.

## Elegir el tipo de copia

| Modo | Qué conserva |
| --- | --- |
| `SaveMode::Incremental` | Copia el original byte a byte y añade los objetos nuevos o modificados, con enlace a la revisión anterior. Sin cambios produce una copia idéntica. Es la opción de `Document::save_copy` |
| `SaveMode::Full` | Recorre los objetos alcanzables desde el tráiler, conserva los flujos referenciados y escribe una tabla clásica nueva. Puede aumentar el tamaño del archivo al expandir objetos comprimidos |
| `SaveMode::Optimized` | Reescribe los objetos alcanzables, comparte recursos idénticos y comprime los flujos compatibles y las referencias. Requiere `flate`. Con `save_if_smaller` puedes descartar la copia si crece o conserva el mismo tamaño |

Los tres modos conservan el contenido de página como PDF. Si el tráiler contiene un par de identificadores, se conserva el primero y se renueva el segundo al escribir una revisión. Para obtener un vector de bytes se puede usar `edicion.to_bytes(modo)` o `documento.to_pdf_bytes(modo)`.

**Privacidad.** El modo incremental conserva el historial, incluidos los valores anteriores de formularios. La reescritura completa puede conservar metadatos, adjuntos, contenido oculto e imágenes enteras. Ninguna modalidad garantiza la eliminación de información sensible. Superponer un rectángulo tampoco elimina el contenido que hay debajo.

## Publicación y límites

- Se crea un temporal en el directorio de destino, se sincroniza y se reabre. Se comprueban el catálogo, el número de páginas, los objetos modificados y las páginas intervenidas. Solo entonces se publica sin reemplazar archivos existentes.
- `save_copy_with_cancel(ruta, modo, || cancelar)` consulta la función durante la preparación, la copia, la validación y antes de publicar. La cancelación es cooperativa. Al devolver un error se descarta el temporal.
- El máximo de operaciones por sesión es 4096. Las opciones de apertura acotan el tamaño de salida y la tabla de objetos. La suma de los flujos nuevos queda limitada por `surface_bytes` y el límite de archivo. El historial, las imágenes de entrada y los vectores devueltos también consumen memoria.
- Para un PDF protegido compatible usa [`edit_protected()`](API.md#documentos-protegidos) y conserva el cifrado de origen.
- `edit()` rechaza el cifrado aunque se haya abierto con contraseña, las reparaciones detectadas, XFA, `Perms`, los indicadores de firma y los campos de firma, incluidos los vacíos. Este filtro es conservador y no valida las firmas. Para añadir otra firma o rellenar y firmar un documento ya firmado usa [`prepare_signature_with`](firmas.md#firmar).
- La [edición de objetos existentes](edicion.md) permite modificar imágenes, texto sencillo y anotaciones compatibles. La [organización de páginas](paginas.md) permite extraer, ordenar y combinar documentos mediante una copia completa. Quedan pendientes la edición arbitraria de contenido y la escritura de documentos protegidos.

## Comprobaciones reproducibles

```sh
cargo test --release --locked --test writing
cargo test --release --locked --no-default-features --features write --test writing
cargo build --release --locked --example save_copy
python3 -B checks/writing.py target/release/examples/save_copy
python3 -B checks/writing.py target/release/examples/save_copy --corpus rutas.txt
```

[El contraste externo](../checks/writing.py) requiere pikepdf, Pillow, Poppler y Ghostscript. Son herramientas independientes de las dependencias de ejecución de Centollo. La última orden admite un fichero UTF-8 con una ruta local por línea. Los documentos del corpus local no se distribuyen.

### Resultados iniciales de escritura en Linux x86-64

Validación del 21 de diciembre de 2026 con Rust 1.97.0. Para la ejecución local de las pruebas en modo optimizado se desactivó LTO y se usaron 16 unidades de generación de código. Los perfiles del repositorio mantienen sus valores de distribución.

| Control | Resultado |
| --- | --- |
| Espacio de trabajo | 198 pruebas superadas y otras dos ejecutadas por separado, de tamaño máximo y sesión prolongada |
| Escritor | 11 pruebas superadas con la compilación predeterminada y con `write` aislado. Incluyen referencias híbridas, dos revisiones sucesivas, una copia completa, recursos compartidos y las cuatro orientaciones |
| Formulario y marcas | Dos originales sintéticos, uno con tabla clásica y otro con objetos comprimidos. QPDF 12.4.2 a través de pikepdf 10.18.5 comprobó seis salidas sin reparación. Poppler 26.01 y Ghostscript 10.06 comprobaron píxeles y visibilidad de los controles |
| Fallos de escritura | Cancelación, colisión de destino, cambio del original, directorio sin permisos y límite de tamaño impuesto por Linux. Se verificó el contenido del original y la ausencia de temporales al terminar |
| Corpus local | 25 de 27 documentos reescritos en modo completo sin editar su contenido. Se excluyeron un PDF cifrado de 3 páginas y un PDF de 13 páginas que requiere recuperación |
| Comparación de las copias | En las 296 páginas admitidas, Centollo y Poppler produjeron, cada uno, píxeles idénticos antes y después a 448 píxeles de lado mayor. También coincidieron el texto de Poppler, la geometría y las referencias de anotación. QPDF abrió todas las copias sin reparación |
| Portabilidad | Comprobación de compilación con Rust 1.95 y de la biblioteca para Linux y Android ARM64. Las pruebas de ejecución se hicieron en Linux x86-64 |

La identidad de píxeles mide la conservación de páginas sin cambios a esa escala. Los archivos editados se comprobaron por separado con los casos sintéticos.
