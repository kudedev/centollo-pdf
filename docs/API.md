# Guía de la API de Centollo PDF

[Inicio](../README.md) · [Formatos y límites](formatos.md) · [Rendimiento y memoria](rendimiento.md)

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
| `flate` | Lectura de flujos comprimidos con `scan-inflate` |
| `fonts`, `jpeg`, `mapped` | Texto, JPEG y mapas de archivos privados. Se pueden elegir por separado |
| `icc` | Convierte los perfiles ICC de gris, RGB y CMYK en imágenes a sRGB |
| `habitual` | Reúne `flate`, `fonts`, `jpeg`, `icc` y `mapped` |
| `codecs` | Añade `ccitt`, `jbig2`, `jpeg2000` y `simd` a `habitual` |
| `arena` | Adaptador de línea de órdenes con salida JSON y PPM |

Para probar en una carpeta local el adaptador y un consumidor nuevo con el perfil completo, desde el repositorio del motor se puede ejecutar lo siguiente.

```sh
cargo install --locked --path . --root target/client --no-default-features --features codecs,arena
target/client/bin/centollo-arena vendor/tests/pdfs/custom/text_with_rise.pdf 256 muestra 1
python3 -B checks/consumer.py codecs,arena
```

La biblioteca y la herramienta de Arena utilizan el mismo motor. El perfil por defecto es `codecs,arena`.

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

### Copiar y buscar en el orden de lectura

`reading_page` se orienta por la dirección dominante. Agrupa líneas, infiere espacios por los avances, recupera superíndices, reconoce dos columnas con separación persistente, incluidas algunas con líneas desalineadas, y reúne algunas palabras partidas por guion. Elimina etiquetas repetidas con el mismo texto y geometría. En planos con muchas etiquetas cortas, separa bloques por franjas vacías entre cajas de texto, respeta la orientación de cada rótulo y conserva los espacios de búsqueda entre palabras próximas. Una leyenda o un número de pin pueden quedar separados del elemento que describen. Es una reconstrucción aproximada. Para preservar guiones literales, tablas complejas o el orden de dibujo de rótulos dispersos, consultar también `text_page`. En páginas con texto vertical CID o caracteres de las familias hebrea y árabe se conserva el orden del flujo.

Una sustitución `ActualText` puede abarcar varios glifos. Todos comparten el intervalo de la sustitución. La selección de un fragmento de ese texto puede devolver varios cuadriláteros. Los separadores inferidos carecen de posiciones propias. Si hay anchos explícitos, extraer el texto no exige dibujar el contorno. Las etiquetas invisibles de fuente simple sin mapa explícito y con marca UTF-16BE se interpretan como una sola cadena.

El ejemplo escribe un archivo UTF-8 por página en una carpeta nueva. El segundo comando permite contrastar los órdenes.

```sh
cargo run --release --locked --no-default-features --features habitual --example text_pages -- ejemplo.pdf lectura
cargo run --release --locked --no-default-features --features habitual --example text_pages -- ejemplo.pdf flujo --raw
```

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

## Abrir una instantánea y corregir un desplazamiento

Si el programa ya tiene los bytes, `Document::from_snapshot(origen, opciones)` conserva el propietario sin copiar todo el archivo. Acepta, por ejemplo, un `Arc<[u8]>`. La fuente debe devolver los mismos bytes durante toda la vida del documento. Clonar el documento comparte su índice. Abrir la misma ruta dos veces crea dos revisiones distintas.

Para una tabla clásica que apunta unos bytes antes o después del inicio real, `Document::from_misaligned_xref(bytes, opciones)` permite corregir explícitamente el número de `startxref` en la copia recibida. Admite una desviación de hasta 64 bytes, una única revisión y un único candidato en el intervalo. Las comprobaciones habituales del lector siguen activas. La instantánea expuesta por `read_at` contiene la corrección. El archivo original permanece intacto.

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

## Imágenes y errores

El tipo de imagen ofrece `dimensions`, acceso por píxel y copias explícitas. Para adaptar un cliente que ya usa `image` se pueden pasar `width()`, `height()` y `as_raw()` a su constructor `from_raw`. Los errores del módulo `native` se gestionan por variante.

| Error | Significado |
| --- | --- |
| `Io`, `Pdf` | Error del sistema o de la estructura del documento |
| `Page`, `Size` | Página, región o escala inválida |
| `TooLarge`, `Limit` | Límite del archivo o de otro recurso |
| `Unsupported` | Función ausente, variante pendiente o perfil sin la opción requerida |
| `Cancelled` | Solicitud sustituida o cancelada. La sesión se puede reutilizar |
| `Render` | Fallo interno del dibujo |
