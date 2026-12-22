# Formularios interactivos y archivos adjuntos

[Inicio](../README.md) · [API](API.md#formularios-acroform) · [Guardar copias](escritura.md) · [Ejemplo en Rust](../examples/form_package.rs) · [Pruebas](../tests/authoring.rs)

Desde `1.1.0` se pueden diseñar formularios AcroForm y adjuntar archivos con el propio motor. La compilación predeterminada incluye todas las funciones de esta guía. La escritura sigue siendo experimental.

## Probar un formulario

Ejecuta estos comandos desde el repositorio en Linux. Cada salida requiere una ruta nueva.

```sh
cargo build --release --locked --example form_package
target/release/examples/form_package demo formulario.pdf
target/release/examples/form_package fill formulario.pdf relleno.pdf
target/release/examples/form_package list relleno.pdf
target/release/examples/form_package extract relleno.pdf guía.txt programa.txt
```

La primera copia contiene una ficha de inscripción con cinco campos, seis controles y un archivo de texto. Puedes cambiar los valores en un lector que admita formularios. El comando `fill` usa los nombres de esta plantilla y genera una revisión incremental con datos ficticios.

## Crear una ficha desde Rust

```rust
use centollo_pdf::{Document, Error, write::{Control, FieldOptions, SaveMode}};

fn main() -> Result<(), Error> {
    let documento = Document::blank(320., 120.)?;
    let mut editor = documento.edit()?;
    let mut nombre = FieldOptions::new("Nombre");
    nombre.required = true;
    nombre.tooltip = Some("Nombre y apellidos".into());
    editor.add_field(1, nombre, Control::Text {
        rect: [20., 20., 280., 28.],
        value: String::new(),
        max_length: Some(48),
    })?;
    editor.add_field(1, FieldOptions::new("Confirmado"), Control::Checkbox {
        rect: [20., 70., 20., 20.],
        checked: false,
    })?;
    editor.add_attachment("guía.txt", "Ficha de ejemplo".as_bytes().to_vec(),
                          Some("text/plain"), Some("Instrucciones"))?;

    let vista = editor.preview()?;
    let controles = vista.form_fields(1)?;
    let mut respuesta = vista.edit()?;
    respuesta.set_text(1, controles[0].annotation, "María Pérez")?;
    respuesta.set_button(1, controles[1].annotation, true)?;
    respuesta.save_copy("ficha.pdf", SaveMode::Full)
}
```

Las páginas empiezan en 1. Los índices de anotación empiezan en 0 y corresponden al documento que abrió la edición. Usa `FormField::annotation` para identificar cada control, ya que las notas y otras anotaciones comparten la misma lista. Para editar campos recién creados, abre otra sesión sobre `editor.preview()?`. Tanto el diseño como el rellenado y los adjuntos participan en `undo()` y `redo()`.

### Diseñar campos

Cada `FieldOptions` define un nombre único de campo raíz, una ayuda opcional, el indicador de campo obligatorio y el de solo lectura. El nombre parcial excluye puntos y caracteres de control. El indicador obligatorio corresponde al envío del formulario. Se puede guardar una plantilla vacía.

Las cajas se expresan como `[izquierda, arriba, ancho, alto]` en puntos desde la esquina superior izquierda de la vista original. Deben caber en el área visible. El guardado aplica la rotación inicial, el recorte y la escala de la página.

| Variante de `Control` | Datos y comportamiento |
| --- | --- |
| `Checkbox` | Una caja y el valor inicial `checked` |
| `Radio` | Entre 2 y 256 pares de caja y valor de exportación ASCII único. `selected` contiene un índice desde cero o `None`. Se reserva el estado `Off` |
| `Text` | Texto latino de una sola línea, con `max_length` opcional de 1 a 4096 caracteres. Se admiten hasta 4096 bytes UTF-8 por valor |
| `Choice` | Opciones `native::Choice { value, label }` con valor único. `selected` es un índice desde cero. Usa `dropdown: true` para desplegable o `false` para lista. La apariencia de la lista incluye hasta ocho filas alrededor de la selección |

Con `write` se pueden crear botones y casillas. Añade `fonts` para texto, listas y desplegables. Centollo escribe las apariencias normales de cada control y usa Helvetica para las etiquetas. Genera un nombre de recurso libre para conservar las fuentes del formulario original.

### Modificar campos existentes

Para un campo de texto que ya tenga el indicador multilínea, `set_text` admite hasta 64 líneas explícitas. Se normalizan CR y CRLF a LF antes de comprobar `MaxLen`. La vista previa y la apariencia guardada se reparten la altura entre las líneas, incluidas las vacías. No se aplica ajuste automático de palabras.

| Método de `Editor` | Efecto |
| --- | --- |
| `update_field(página, anotación, opciones)` | Sustituye el nombre, la ayuda y los indicadores de un campo raíz. En un grupo se aplica al campo compartido |
| `set_field_rect(página, anotación, caja)` | Recoloca o redimensiona una aparición. La apariencia existente se escala al rectángulo |
| `remove_field(página, anotación)` | Retira el campo raíz y sus controles de esa página, incluido el grupo completo de botones |
| `set_text`, `set_choice`, `set_button` | Cambian valores de los controles compatibles. `set_choice` recibe el valor de exportación |

Los controles deben ser indirectos. La edición estructural se limita a campos raíz compatibles y respeta los bloqueos de anotación. Para quitar un campo con valores pendientes, materializa antes una vista. Se rechaza la eliminación si los controles abarcan varias páginas o si hay un árbol de accesibilidad u orden de cálculo. La estructura admite hasta 65.536 entradas, incluidos los botones de los grupos. Siguen vigentes los [límites de escritura](escritura.md#publicación-y-límites) para documentos cifrados, firmas, XFA y reparaciones.

## Archivos adjuntos

`Document::attachments()` enumera las entradas de `Names/EmbeddedFiles` sin descomprimir los archivos. Cada registro contiene `key`, `name`, `description`, `media_type` y `size`. El tamaño declarado es opcional y puede ser inexacto. La clave del índice puede diferir del nombre visible.

- `attachment_bytes(&registro.key)` devuelve los bytes en memoria. Respeta las restricciones de copia y el límite de descompresión. Las entradas comprimidas requieren sus filtros de lectura.
- `add_attachment(nombre, bytes, tipo_mime, descripción)` recibe un nombre simple sin ruta. Rechaza claves duplicadas y acepta archivos vacíos.
- `replace_attachment(clave, bytes)` conserva el nombre, el tipo y la descripción.
- `remove_attachment(clave)` quita la entrada del catálogo. El guardado mantiene los demás índices, incluidos los destinos de navegación.

```sh
target/release/examples/form_package attach formulario.pdf ampliado.pdf programa.txt
target/release/examples/form_package replace ampliado.pdf actualizado.pdf programa.txt nuevo.txt
target/release/examples/form_package remove actualizado.pdf final.pdf programa.txt
```

El segundo comando presupone un archivo local `nuevo.txt`. El ejemplo requiere elegir expresamente el destino de extracción. El nombre recibido del PDF es un dato externo y puede contener una ruta. La biblioteca entrega los bytes sin abrirlos ni ejecutarlos.

La edición cubre adjuntos del catálogo. Quedan fuera las anotaciones `FileAttachment`, las relaciones de archivos asociados y los archivos externos. El historial de bytes añadidos está limitado por `surface_bytes` y `file_bytes`. La revisión incremental conserva versiones anteriores. Aunque la copia completa descarta objetos inalcanzables, puede haber otras referencias al contenido. Retirar un adjunto carece de garantías de borrado seguro.

## Validación reproducible

```sh
cargo test --release --locked --test authoring --test forms --test writing --test organization
cargo test --locked --no-default-features --features write --test authoring
cargo build --release --locked --example form_package
python3 -B checks/authoring.py target/release/examples/form_package
```

[El contraste independiente](../checks/authoring.py) utiliza pikepdf, Pillow, Poppler y Ghostscript como herramientas de prueba. Verifica los valores y apariencias de la plantilla, el rellenado después de comprimir sus objetos, la extracción binaria con `pdfdetach` y los cambios de píxeles a 144 ppp. En ambos lectores, los cambios al rellenar quedaron dentro de las seis cajas y el cambio de adjuntos conservó la imagen de la página.

## Listas múltiples y texto enriquecido

Con `write` y `fonts`, consulta los indicadores `multi_select` y `rich_text` de cada campo devuelto por `form_fields(página)`. El índice de control es `campo.annotation`.

- `editor.set_choices(página, índice, &["es", "en"])?` recibe valores de exportación. Ordena la selección según las opciones del PDF y actualiza la apariencia y los índices de selección. Admite hasta 256 valores y rechaza duplicados o nombres ambiguos.
- `editor.set_rich_text(página, índice, &tramos)?` recibe una secuencia de `write::RichRun` con texto, negrita, cursiva y color RGB. Actualiza el texto simple, el XHTML escapado y la apariencia del control. Admite texto latino, hasta 128 tramos y 4096 bytes en total. En campos `MultiLine` se conservan hasta 64 líneas explícitas y se ajusta el texto al ancho del control manteniendo los estilos. Los saltos CR, LF y CRLF se normalizan a LF y se representan con `<br/>` en XHTML. Sustituye el valor completo del campo.

## Datos XFA

Con `write`, `documento.xfa_fields()?` devuelve `None` en ausencia de XFA. Cuando hay datos devuelve las hojas del paquete `datasets` en orden XML. Cada `XfaField` contiene una ruta relativa a `xfa:data` y el valor. Los índices empiezan en cero entre hermanos del mismo nombre. Un punto dentro de un nombre XML se escapa como `\.`.

Con `fonts` también se puede crear una copia completa de un formulario híbrido estático. Elige la ruta devuelta por la consulta.

```rust
use centollo_pdf::{Document, Error};

fn actualizar(doc: &Document) -> Result<Vec<u8>, Error> {
    doc.xfa_text_copy("form[0].nombre[0]", "Ana & Marta")
}
```

La ruta debe corresponder a un único control de texto visible y editable, con el mismo valor previo en AcroForm y XFA. También se admite el nombre simple cuando es único. Se actualizan el XML, el valor de AcroForm y su apariencia sin alterar el original. Se conservan las restricciones de caracteres, longitud y líneas de los campos de texto. La operación rechaza los documentos cifrados, reparados o firmados, las vistas con cambios de campos pendientes y los vínculos ambiguos. La edición genérica mediante `edit()` sigue bloqueada en presencia de XFA.

La lectura reconoce un flujo XDP o un array de paquetes, UTF-8 y UTF-16 con marca de orden de bytes. Se limita el tamaño a 4 MiB, el árbol a 65.536 nodos y la salida a 8.192 hojas. Se respeta la restricción de copia y se rechazan DTD y flujos externos. Los valores del XML son datos del documento y pueden ser sensibles.

El motor solo actualiza los paquetes de datos compatibles. La copia estática admite un subconjunto de paquetes de plantilla y configuración. Las [pruebas XFA](../tests/xfa.rs) cubren XML escapado, paquetes separados, nombres repetidos, UTF-16, campos vacíos y el rechazo de variantes incompatibles.

### Exportación de una plantilla de flujo vertical

Con `write` y `fonts`, consulta `documento.needs_rendering()?` para distinguir el indicador del catálogo y `documento.xfa_flow_supported()` para verificar la disposición de la plantilla y sus vínculos. La operación `documento.xfa_flow_copy()?` genera un PDF A4 de lectura sin campos interactivos, adjuntos ni páginas heredadas. Conserva el original para seguir trabajando con su formulario.

Se admiten subformularios de flujo vertical (`tb`), repeticiones con `occur`, vínculos por nombre, rutas relativas y rutas desde `$record`, etiquetas y saltos de página compatibles. Las etiquetas y los valores son de una línea en alfabeto latino. Los límites son 128 páginas y 2048 líneas. Los vínculos permiten índices desde cero en cada nivel, como `$.row[1].item`. Un subformulario `position` puede situar campos directos con `x`, `y`, `w` y altura opcional `h`. Puede contener otros subformularios `position` con `x`, `y`, `w` y `h` explícitos. Las posiciones son relativas al padre. Se rechazan las repeticiones dentro de una caja fija, los recortes y las superposiciones entre hermanos. La exportación distribuye etiqueta y valor dentro de cada rectángulo y conserva un margen de 36 puntos. No reproduce el estilo original.

El motor rechaza los datos sin representar, los rectángulos superpuestos o fuera del área disponible, los subformularios ocultos, los controles de contraseña y las plantillas con scripts o cálculos.
