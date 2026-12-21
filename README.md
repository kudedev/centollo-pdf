# CENTOLLO PDF

Motor de lectura y renderizado de PDF en Rust. Convierte una página completa o una región en una imagen RGB de 8 bits por canal, sobre fondo blanco. Trabaja en CPU y se puede usar como biblioteca o desde la línea de comandos.

[API](docs/API.md) · [Formatos y límites](docs/formatos.md) · [Rendimiento](docs/rendimiento.md) · [PDF Arena](arena/README.md) · [Licencia MIT](LICENSE)

## Motor nativo

El lector de objetos, el intérprete gráfico y el rasterizador se implementan en Rust en este repositorio. La biblioteca y el adaptador de Arena usan el mismo motor. El perfil predeterminado activa `codecs,arena`. El perfil mínimo usa solo la biblioteca estándar y los dos paquetes locales de sintaxis y rasterización. Elige el perfil según los [formatos admitidos](docs/formatos.md#alcance-actual).

La versión **1.0.0** está en preparación. El motor nativo devuelve imágenes de tipo `centollo_pdf::RgbImage`. Las comparativas con la versión publicada 0.2.0 identifican cada ejecutable por su huella.

[Comparativa de 1.0.0 con 0.2.0](arena/lectura-1.0.md) · [Planos, bloques y zoom](arena/planos.md) · [Fidelidad de texto y dibujo](arena/fidelidad.md) · [Controles locales](checks/local.py)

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

Esta versión se centra en lectura y rasterización. El índice diferido ahorra trabajo al recorrer las páginas, aunque el primer salto a una página lejana puede recorrer hojas anteriores.

- Hasta 2816 MiB de entrada y 1 000 000 de páginas, según la memoria disponible.
- De 1 a 4096 píxeles por lado de salida. La región debe empezar dentro de la página.
- La API abre documentos que se pueden leer sin proporcionar una contraseña.
- La reproducción de algunas transparencias, patrones y trazos muy finos puede variar respecto a otros motores.

## Licencia

El código de `centollo-pdf` se distribuye bajo [MIT](LICENSE). Las bibliotecas y los recursos incluidos conservan sus [licencias y avisos](vendor/README.md).
