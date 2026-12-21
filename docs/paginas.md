# Organizar páginas

[Inicio](../README.md) · [API](API.md) · [Escritura](escritura.md) · [Ejemplo en Rust](../examples/organize_pages.rs) · [Pruebas](../tests/organization.rs)

La opción `write` incluye la organización de páginas desde `1.1.0`. Usa la compilación predeterminada para los PDF habituales. La opción `write` por sí sola carece de los códecs para leer estructuras comprimidas con Flate.

## Combinar dos PDF y extraer una selección

Las posiciones empiezan en 1 y se actualizan con cada operación. Si el primer archivo tiene las hojas A1 y A2, y el segundo B1 y B2, este ejemplo produce **A2, A1, B1, B2, B2**. La selección final extrae **B1 y A1** en ese orden.

```rust
use centollo_pdf::{Document, Error};

fn main() -> Result<(), Error> {
    let a = Document::open("original.pdf")?;
    let b = Document::open("anexo.pdf")?;
    let mut hojas = a.organize()?;
    hojas.move_page(2, 1)?;
    hojas.append_document(&b)?;
    hojas.duplicate_page(4)?;
    let vista = hojas.preview()?;
    hojas.save_copy("combinado.pdf")?;
    vista.extract_pages(&[3, 2])?.save_copy("extraido.pdf")?;
    Ok(())
}
```

Para combinar una edición de contenido con un cambio de orden, abre la sesión de páginas sobre `edicion.preview()?.organize()?`. El resultado de `hojas.preview()?` también admite `edit()?`.

### Desde la terminal

Cada orden requiere un destino nuevo. La última gira la primera página, conserva una zona de 210 × 380 puntos de la vista girada y añade una hoja en blanco.

```sh
cargo build --release --locked --example organize_pages
target/release/examples/organize_pages original.pdf combinado.pdf --move 2 1 --append anexo.pdf --duplicate 4
target/release/examples/organize_pages combinado.pdf extraido.pdf --select 3,2
target/release/examples/organize_pages original.pdf recorte.pdf --remove 2 --rotate 1 90 --crop 1 10 20 210 380 --blank 2 100 160
```

## Operaciones de `write::PageEditor`

| Operación | Resultado |
| --- | --- |
| `page_count()`, `page_size(n)` | Consultan la cantidad actual de páginas y las dimensiones visibles en puntos |
| `move_page(n, m)`, `duplicate_page(n)`, `remove_page(n)` | Mueven a la posición final, duplican justo después o quitan una hoja. Debe quedar al menos una |
| `insert_blank(i, ancho, alto)` | Inserta una hoja antes de la posición indicada. Se admite la posición siguiente a la última |
| `insert_document(i, &doc)`, `append_document(&doc)` | Insertan un documento en una posición o al final |
| `insert_pages(i, &doc, &[2, 1])` | Usa los números del documento importado, en el orden solicitado |
| `select_pages(&[3, 1, 3])` | Conserva solo las posiciones elegidas, incluidas las repeticiones |
| `reorder_pages(&[3, 1, 2])` | Exige una permutación completa sin repeticiones |
| `rotate_page(n, grados)` | Suma un giro múltiplo de 90 grados. El sentido positivo es horario |
| `crop_page(n, [x, y, ancho, alto])`, `reset_crop(n)` | Recortan desde la esquina superior izquierda de la vista actual o restauran el recorte de origen. Se tienen en cuenta la rotación y la escala de la página |
| `undo()`, `redo()` | Devuelven `true` si se aplicó un cambio. Editar después de deshacer descarta la rama de rehacer |
| `preview()`, `to_bytes()` | Materializan una copia completa en memoria como `Document` o como bytes |
| `save_copy(ruta)`, `save_copy_with_cancel(ruta, cancelar)` | Escriben en un temporal, reabren y verifican el orden antes de publicar. El callback puede solicitar la cancelación devolviendo `true` |

## Qué se conserva

- Se reconstruye el árbol de páginas y se mantienen los recursos heredados. Los datos de los flujos compatibles se copian codificados. Las imágenes, los vectores y el texto conservan su representación PDF.
- Las etiquetas explícitas conservan prefijo, estilo y contador. Las hojas sin etiquetas explícitas adoptan la posición decimal de salida.
- Los enlaces locales, destinos con nombre y marcadores se ajustan al orden nuevo. Se retiran los enlaces locales que perdieron su destino. Si se elimina un marcador con hijos válidos, estos suben un nivel. Los destinos con nombre apuntan a la primera copia del destino.
- Los campos compartidos conservan su relación entre las hojas originales. Las copias reciben campos independientes. Los nombres de campo raíz y de destino que colisionan reciben sufijos como `_2`.
- El documento inicial aporta el catálogo y los metadatos de la copia. La importación de páginas deja fuera del alcance la fusión de adjuntos, metadatos y preferencias globales de los anexos.

**Privacidad.** El guardado crea un PDF completo sin encadenar revisiones anteriores. Un recorte solo cambia el área visible. Pueden permanecer datos en el contenido oculto, recursos compartidos, adjuntos o metadatos. Para eliminar información confidencial hace falta una herramienta de censura específica.

## Límites

La sesión admite hasta 4.096 cambios y 4.096 orígenes, contando el inicial y las hojas en blanco insertadas. Se aplican también los límites de apertura y salida. Algunas incompatibilidades se detectan al preparar la vista o guardar.

Se aplican las [restricciones de escritura](escritura.md#publicación-y-límites), incluidas las de cifrado, reparación, firmas y XFA. La organización rechaza los árboles de accesibilidad y la importación de documentos con capas opcionales. También quedan fuera las acciones encadenadas, los artículos de página, los cálculos de formulario y las colisiones incompatibles de recursos de formulario. Un índice de accesibilidad huérfano sin árbol asociado se retira al reconstruir la página o anotación.

## Comprobaciones

```sh
cargo test --locked --test organization
cargo test --locked --no-default-features --features write --test organization
cargo build --release --locked --example organize_pages
python3 -B checks/organization.py target/release/examples/organize_pages
python3 -B checks/organization.py target/release/examples/organize_pages --corpus rutas.txt
```

[El contraste independiente](../checks/organization.py) requiere pikepdf, Pillow, Poppler y Ghostscript solo para las pruebas. Genera dos PDF con numeración, marcadores, enlaces, imágenes y campos homónimos. Comprueba con QPDF la estructura y con ambos lectores los píxeles de la combinación, la extracción, el giro y el recorte.

El corpus opcional se indica con una ruta local por línea en UTF-8. En Linux x86-64 se probaron 27 documentos. Se excluyeron uno cifrado y otro que requería reparación. En los 25 restantes se compararon 296 páginas en dos recorridos, invirtiendo el orden y trasladando el contenido a un documento nuevo. En ambos coincidieron los píxeles de Poppler a 448 píxeles de lado mayor y el texto de `pdftotext -layout`. La prueba cubre esa escala y esos archivos.
