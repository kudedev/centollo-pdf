# CENTOLLO PDF

Motor de lectura y renderizado de PDF en Rust. Convierte una página completa o una región en una imagen RGB de 8 bits por canal, sobre fondo blanco. Trabaja en CPU y se puede usar como biblioteca o desde la línea de comandos.

**Versión 0.2.0** · [Licencia MIT](LICENSE) · [Pruebas de PDF Arena](arena/README.md) · [Componentes y licencias](vendor/README.md)

## Compilar y probar

Se necesita Rust 1.95 o posterior con Cargo y un enlazador para la plataforma. La primera compilación descarga las dependencias de crates.io.

```sh
git clone https://github.com/kudedev/centollo-pdf.git
cd centollo-pdf
cargo build --release --locked
cargo test --release --locked --workspace
```

El binario se genera en `target/release/centollo-arena` y lleva la extensión `.exe` en Windows. Para probarlo con un PDF de una página incluido en el repositorio, ejecuta desde la raíz del proyecto lo siguiente.

```sh
cargo run --release --locked --bin centollo-arena -- vendor/tests/pdfs/custom/text_with_rise.pdf 1000 prueba 1
```

El comando crea `prueba_p1.ppm` de 773 × 1000 píxeles. La salida estándar contiene una línea JSON con la versión del motor, otra con la apertura y una por cada página.

## Características

- **Lectura desde archivo o memoria.** Consulta el número de páginas y sus dimensiones tras aplicar el recorte y la rotación.
- **Documentos extensos.** En árboles compatibles a partir de 4096 páginas se resuelven las hojas a medida que se solicitan. Volver a una hoja ya visitada aprovecha el índice.
- **Zoom por regiones.** `render_region` dibuja el rectángulo solicitado a la escala elegida. Para páginas completas ampliadas se usan teselas de 512 × 512 píxeles con margen para el filtrado.
- **Caché por documento.** Un mismo `Renderer` reutiliza recursos de dibujo entre llamadas, incluidas fuentes, imágenes y formas.
- **Imágenes y vectores.** Descompresión por franjas de grandes imágenes Flate compatibles, selección de trazados visibles y trabajo paralelo en CPU con hasta 24 hilos.

El motor utiliza versiones adaptadas de [Hayro y Vello CPU](vendor/README.md). Cargo resuelve esas versiones por rutas relativas dentro del repositorio.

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

## Rendimiento en PDF Arena

En Linux con un Intel Core i9-14900K, Centollo completó **15 de 15 sesiones con cada una de dos semillas**. Cada sesión arranca un proceso y genera una imagen de 1000 píxeles de lado mayor.

| Semilla | Sesiones completas | Suma de tiempos de proceso | Pico de memoria RSS |
| --- | ---: | ---: | ---: |
| [860008013](arena/860008013/resultados.jsonl) | 15/15 | 18,713 s | 2784,0 MiB |
| [1375641](arena/1375641/resultados.jsonl) | 15/15 | 19,933 s | 2784,7 MiB |

Son mediciones locales. Arena ofrece referencias matemáticas para 8 de las 15 imágenes. Se aprecian diferencias de tono en *Ovillo* y de detalle en *Babel*. Consulta los [tiempos por prueba, las diferencias visuales y los pasos para reproducir la medición](arena/README.md).

[![Referencias de PDF Arena arriba y renderizados de centollo-pdf debajo](arena/860008013/hoja.png)](arena/860008013/hoja.png)

## Archivos grandes y memoria

`Document::open` conserva una versión privada del PDF. Si el original se modifica o se elimina después de abrirlo, el documento en uso conserva su contenido.

- **macOS**. A partir de 32 MiB se intenta crear un [clon de copia en escritura](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2) en un directorio temporal privado. En un mismo volumen APFS, el clon comparte los bloques con el original. Tras quitar el enlace temporal, el motor mapea el clon en modo de solo lectura y el sistema carga las partes que se consultan.
- **Linux**. A partir de 32 MiB se reutiliza una fuente inmutable compatible o se copia el archivo completo a memoria compartida sellada (`memfd`). La copia cuenta para el consumo del sistema. El proceso incorpora páginas a su memoria residente al consultarlas.
- **Ruta portable**. Para archivos pequeños, en otras plataformas o si falla el mapa privado, se usa una copia completa en memoria. Esto incluye, por ejemplo, un PDF de una unidad externa que APFS no pueda clonar en el volumen temporal.
- **Zoom e imágenes**. Cada renderizador adapta las cachés de detalle de escaneos y de formularios a la memoria estimada disponible. La vista general, las fuentes, los índices y los búferes de trabajo se contabilizan aparte. En Apple Silicon se emplea NEON para reducir grupos de ocho píxeles RGB con sumas enteras.

En la [prueba de memoria](arena/README.md#memoria-de-documentos-grandes) de Linux, la mediana del pico residente al abrir y dibujar la portada de un millón de páginas bajó de 423 a 116 MiB. Si la página requiere leer todos los datos de una imagen gigante, el pico puede seguir siendo similar al tamaño del PDF.

### Comprobar macOS

El [flujo de GitHub Actions](.github/workflows/macos.yml) compila y ejecuta las pruebas en Apple Silicon e Intel con cada cambio en `main` y en las solicitudes de incorporación. La ejecución manual permite activar las 15 sesiones de PDF Arena y descargar los resultados de cada arquitectura.

La prueba de capacidad crea un archivo disperso de 2816 MiB, abre contenido situado más allá de los 2 GiB y comprueba la página y el zoom después de truncar el original. Fuera de APFS puede consumir varios GiB. Para repetirla por separado ejecuta el siguiente comando.

```sh
cargo test --release --locked --test large_document -- --ignored --nocapture
```

## Alcance y límites

Esta versión se centra en lectura y rasterización. El índice diferido ahorra trabajo al recorrer las páginas, aunque el primer salto a una página lejana puede recorrer hojas anteriores.

- Hasta 2816 MiB de entrada y 1 000 000 de páginas, según la memoria disponible.
- De 1 a 4096 píxeles por lado de salida. La región debe empezar dentro de la página.
- La API abre documentos que se pueden leer sin proporcionar una contraseña.
- La reproducción de algunas transparencias, patrones y trazos muy finos puede variar respecto a otros motores.

## Licencia

El código de `centollo-pdf` se distribuye bajo [MIT](LICENSE). Las bibliotecas y los recursos incluidos conservan sus [licencias y avisos](vendor/README.md).
