# Editar objetos de un PDF

[Inicio](../README.md) · [Guardar y reabrir](escritura.md) · [Ejemplo ejecutable](../examples/edit_objects.rs) · [Pruebas](../tests/editing.rs)

La opción `write` de Centollo 1.1.0 permite seleccionar apariciones en el contenido de una página y modificar imágenes y anotaciones. Añade `fonts` para editar texto. La compilación predeterminada incluye ambas opciones.

## Seleccionar una imagen y moverla

```rust
use centollo_pdf::{Document, write::{ObjectKind, SaveMode}};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let documento = Document::open("original.pdf")?;
    let objetos = documento.page_objects(1)?;
    let imagen = objetos.iter().rev()
        .find(|obj| matches!(obj.kind(), ObjectKind::Image { .. })
            && obj.contains([100., 110.]))
        .ok_or("En ese punto no hay una imagen editable")?;

    let mut editor = documento.edit()?;
    editor.transform_image(imagen, [12., 0.], [0.8, 1.], 90.)?;
    editor.save_copy("movida.pdf", SaveMode::Incremental)?;
    Ok(())
}
```

Las páginas empiezan en 1. Las coordenadas usan puntos desde la esquina superior izquierda de la página visible, con su giro de origen. Convierte el puntero desde píxeles antes de buscar una coincidencia. El ejemplo recorre los objetos en orden inverso para elegir la última imagen pintada que contiene el punto.

- `kind()` identifica la imagen con sus dimensiones en píxeles o el texto con su valor, fuente y tamaño original.
- `bounds()` devuelve los bordes izquierdo, superior, derecho e inferior. `corners()` devuelve el cuadrilátero orientado. La prueba `contains` es geométrica e incluye píxeles transparentes. La caja de texto usa el avance y el tamaño de la fuente.
- `page_objects_with_cancel(n, || cancelar)` permite interrumpir la descompresión y el análisis. La selección omite cajas completamente fuera de la hoja.
- Las selecciones y los índices de anotación pertenecen a la instantánea original. Se mantienen al encadenar operaciones y al deshacer o rehacer. Para seleccionar de nuevo por la posición resultante, abre otra sesión sobre la previsualización o la copia guardada. El editor rechaza selecciones de otra instantánea.

## Una aparición o todas

| Operación | Efecto |
| --- | --- |
| `transform_image(obj, [dx, dy], [sx, sy], grados)` | Desplaza en puntos, escala por los ejes de la vista y gira en sentido horario alrededor del centro. Las operaciones se acumulan |
| `replace_image(obj, imagen)` | Conserva la posición y cambia el dibujo seleccionado en su orden original |
| `replace_image_everywhere(obj, imagen)` | Sustituye el recurso compartido en todas sus apariciones, incluso las de otras páginas y formularios |
| `shares_image_with(otro)` | Permite comprobar si dos selecciones remiten al mismo recurso |
| `remove_object(obj)` | Omite el dibujo o fragmento seleccionado al reconstruir el contenido de la página |

Las modificaciones locales crean un flujo de contenido para la página intervenida. Se conservan las instrucciones ajenas a la operación. Si el mismo recurso tiene una sustitución compartida y otra local, prevalece la local en esa aparición. Las imágenes de sustitución admiten RGB o RGBA de ocho bits por canal, sin recorte adicional.

Se admiten imágenes XObject directas y ciertas imágenes en línea con longitud comprobable. Se conserva el recorte rectangular aislado de una imagen. Se excluyen los elementos internos de formularios XObject, las máscaras de estarcido, contenido marcado y recortes complejos o compartidos. Si el final de una imagen en línea resulta ambiguo, la selección puede devolver un error. El reemplazo compartido se limita a recursos DeviceRGB o DeviceCMYK sin atributos especiales. Las imágenes en línea solo admiten cambios locales.

## Trazados y formularios gráficos

`documento.page_graphics(1)?` devuelve las apariciones editables en orden de pintura. Se puede cancelar la exploración con `page_graphics_with_cancel`. Cada selección informa del tipo `GraphicKind::Path` o `GraphicKind::Form`. La caja de un trazado incluye los puntos de control de las curvas. La de un formulario XObject usa su `BBox` y su matriz.

`editor.transform_graphic(&seleccion, [12., 0.], [1., 1.], 15.)?` desplaza doce puntos hacia la derecha y gira quince grados en sentido horario alrededor del centro. `editor.remove_object(&seleccion)?` retira solo esa aparición. Las dos operaciones permiten deshacer y rehacer. El recurso compartido se conserva. Retirar una aparición no sirve para censurar información.

Se excluyen recortes, secuencias marcadas, trazados interrumpidos por cambios de estado y formularios con estructura etiquetada o referencias externas. Los comandos internos de un formulario se mantienen unidos.

## Texto y anotaciones

`replace_text(obj, "Revisado")` sustituye un fragmento horizontal independiente de tipo `Tj` o `TJ`. Mantiene la fuente, la matriz, el tamaño y el estado de pintura. Las fuentes latinas de base admiten un repertorio según su codificación. Con un mapa `ToUnicode` compatible, Centollo reutiliza únicamente caracteres cuya correspondencia con los códigos originales se ha comprobado en el fragmento. Esto incluye fuentes simples y CID con `Identity-H`. En Symbol y ZapfDingbats se pueden reutilizar los símbolos reconocidos del fragmento.

`replace_text_block(objeto, texto, recurso, tamaño, interlineado)` usa una fuente de base latina que ya está en los recursos de la página. El identificador es el nombre local sin la barra. Acepta hasta 256 líneas separadas por LF y 4096 bytes en total. Si se añaden líneas, el siguiente operador de posición debe restaurar la matriz o terminar el bloque de texto. La operación conserva la pintura, restaura la fuente original y se deshace en un paso.

Con `write`, `arabic` y `cjk` hay tres operaciones de recomposición.

- `editor.reflow_text(&objeto, texto, tamaño, ancho, interlineado)?` compone de nuevo cada línea. Usa HarfRust, el orden bidireccional del párrafo y los grupos de glifos para los cortes. Alinea a la derecha los párrafos de derecha a izquierda. Admite árabe con diacríticos, texto latino y los caracteres CJK disponibles en las fuentes incluidas.
- `editor.reflow_vertical_text(&objeto, texto, tamaño, alto, separación)?` coloca caracteres CJK de arriba abajo. La primera columna empieza centrada en el origen del objeto. Las demás avanzan hacia la izquierda. Los glifos se guardan como texto seleccionable con `Identity-V` y un avance por celda igual al tamaño indicado. Admite letras y cifras ASCII en posición recta dentro de la columna. Cada cambio de fuente inicia otro fragmento seleccionable. Los cortes evitan separar espacios inseparables y dejar signos de cierre japoneses al principio de la columna. Si ninguna división válida cabe, la edición devuelve un error.

- `editor.reflow_text_rotated(&objeto, texto, tamaño, ancho, interlineado, grados)?` añade un giro antihorario alrededor del origen local del texto. El giro no afecta al siguiente fragmento.

Las tres devuelven el número de líneas o columnas. El origen, el color y la transformación se toman del fragmento seleccionado. Las medidas pertenecen al espacio de texto local. Se restauran la matriz de línea, la escala horizontal y la fuente de origen antes del siguiente fragmento. Los cambios se deshacen en un paso.

El límite es de 16.384 bytes UTF-8, 16.384 glifos y 256 líneas o columnas. La recomposición busca cobertura en las familias incluidas y usa DejaVu Sans para símbolos compatibles. Incrusta subconjuntos TrueType con `subsetter` y conserva los mapas Unicode.

`objeto.vertical_text()` distingue un original vertical editable con `Identity-V`, mapas CJK compatibles o un CMap incrustado de longitud fija con `WMode 1`. Se necesitan correspondencia Unicode y métricas compatibles. La sustitución reutiliza exclusivamente códigos demostrados en la selección. También puedes volver a abrir y modificar las columnas que generó el editor. Quedan fuera la rotación tipográfica del alfabeto latino, las marcas verticales sin avance, la partición con diccionario, las fuentes arbitrarias y el desplazamiento del contenido cercano. Revisa la vista previa para evitar solapamientos.

Las [pruebas de edición](../tests/editing.rs) verifican el orden del texto, el espacio entre caracteres y la posición del fragmento siguiente tras guardar y reabrir.

Las anotaciones se consultan mediante `documento.annotations(n)` y se identifican por su índice original desde cero. `set_note` modifica el comentario de una nota de tipo `Text`. `move_annotation` traslada el rectángulo y, en su caso, los cuadriláteros y puntos de tinta. `remove_annotation` retira una anotación compatible de la página. Los controles de formulario, las anotaciones bloqueadas y las que tienen respuestas o ventanas asociadas quedan protegidos de estas operaciones.

**Eliminar una aparición no garantiza borrar sus datos.** Los recursos compartidos o las revisiones anteriores pueden conservarlos. Para ocultar píxeles y descartar el historial se puede crear una [copia rasterizada](compatibilidad-1.1.md#crear-una-copia-rasterizada).

## Ejemplo desde terminal

```sh
cargo build --release --locked --example edit_objects
target/release/examples/edit_objects original.pdf 1
target/release/examples/edit_objects original.pdf 1 copia.pdf incremental --transform 1 12 0 0.8 1 90 --text 0 Revisado
```

El primer comando del ejemplo ejecutable enumera las selecciones. La última orden supone un texto con índice 0 y una imagen con índice 1, como en la muestra sintética de las pruebas. Las anotaciones se muestran con el prefijo `A`. Pasa solo la parte numérica a `--note`, `--move-annotation` y `--remove-annotation`. Para sustituir una imagen se usa `--rgba N ANCHO ALTO archivo.rgba` o `--shared-rgba` con los mismos argumentos. El archivo debe contener los canales sin comprimir por filas, con alfa sin premultiplicar.

## Verificación

```sh
cargo test --release --locked --test editing --test writing
cargo test --release --locked --no-default-features --features write --test editing --test writing
python3 -B checks/editing.py target/release/examples/edit_objects
python3 -B checks/editing.py target/release/examples/edit_objects --corpus rutas.txt
```

[El contraste independiente](../checks/editing.py) usa pikepdf, Pillow, Poppler y Ghostscript como herramientas de prueba. El corpus opcional es una lista UTF-8 de rutas locales a documentos de confianza. Las ediciones se hacen sobre copias temporales.

### Resultados del 21 de diciembre de 2026

Pruebas en Linux x86-64, Rust 1.97.0 y compilación optimizada con LTO desactivado y 16 unidades de generación de código.

| Control | Resultado |
| --- | --- |
| Casos de edición | 11 con las opciones predeterminadas y 8 con `write` aislado. También pasaron los 11 casos previos de escritura en ambos perfiles |
| Documento sintético de dos páginas | Ambas comparten la imagen y el flujo de contenido. Se probaron un cambio local y otro global con tabla clásica y objetos comprimidos. QPDF abrió las cuatro salidas sin recuperación. Poppler y Ghostscript verificaron posición, transparencia y píxeles fuera de las zonas modificadas |
| Documentos locales | Se analizaron 296 páginas de 25 documentos. Se excluyeron un PDF cifrado y otro que requiere recuperación. Se localizaron 41 apariciones de imagen y 10 644 fragmentos de texto compatibles |
| Cambios reales | Se retiró una aparición en cada una de las 206 páginas con candidatas, generando una copia independiente por prueba. Hubo 30 eliminaciones de imagen y 176 de texto, 108 guardados incrementales y 98 completos |
| Reapertura | QPDF validó las 206 copias. En cada una desapareció la selección prevista y permanecieron las demás. Poppler detectó cambios visuales en las 206 páginas a 448 píxeles de lado mayor |
| Aislamiento | En los 199 casos con una página vecina se comparó una de ellas antes y después. Los 199 resultados fueron idénticos píxel a píxel |

Las otras 90 páginas del corpus admitido no ofrecieron una selección compatible. La prueba del corpus cubre una eliminación por página con selecciones. La sustitución de texto, la rotación, el desplazamiento y el alcance compartido se verifican por separado con muestras sintéticas.
