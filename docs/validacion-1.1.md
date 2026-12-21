# Validación de Centollo PDF 1.1.0-alpha.1

Esta primera medición precede a la [ampliación de lectura y documentos protegidos](validacion-lectura.md).

Prueba local del 21 de diciembre de 2026 con Linux x86-64, Intel Core i9-14900K y Rust 1.97.0. La base es la versión 1.0.0 en `d673edf`. Los dos ejecutables se compilaron con `cargo build --release --locked --bin centollo-arena` y los perfiles predeterminados.

## Fidelidad de dibujo

| Prueba | 1.0.0 | 1.1.0-alpha.1 |
| --- | ---: | ---: |
| Comparaciones dentro de tolerancia | 40/56 | 56/56 |
| Páginas dibujadas en los 17 PDF iniciales | 285/288 | 285/288 |
| Páginas dibujadas en 10 PDF adicionales | 11/24 | 24/24 |
| Total de páginas dibujadas en 27 PDF | 296/312 | 309/312 |
| Error absoluto medio RGB en las 296 páginas comunes | 6,14047 | 6,11726 |

La matriz externa de 14 muestras sintéticas usa dos resoluciones, 144 y 288 ppp, y dos lectores de referencia, Poppler 26.01.0 y Ghostscript 10.06.0. El criterio es la peor celda de 8 puntos de lado tras el suavizado, con el mismo límite por caso en ambas versiones. La 1.0.0 dejó 12 comparaciones sin dibujo y cuatro fuera de tolerancia. La versión experimental usa directamente `Renderer` y las fuentes incluidas.

La segunda prueba usa [ordinary.py](../checks/ordinary.py) con el lado mayor a 448 píxeles. La comparación con Poppler se hace en el área común, con igual peso por página. Se cotejan la huella SHA-256 del documento y el número de página. El error baja en nueve páginas, se mantiene en 287 y no sube en ninguna de las comparables, con cinco decimales. Las 13 páginas recuperadas tienen un error medio de 2,93. Las tres pendientes corresponden a un único documento cifrado.

El conjunto adicional incluye siete plantillas de CUPS, dos documentos técnicos y un PDF anotado. La medición no redistribuye los 27 documentos. Para contrastar dos versiones con los mismos documentos, guarda una ruta por línea en `pdfs.txt` y ejecuta estos comandos con Bash, Poppler, NumPy y Pillow.

```bash
mapfile -t pdfs < pdfs.txt
python3 -B checks/ordinary.py "$BASE" salida-base "${pdfs[@]}"
python3 -B checks/ordinary.py target/release/centollo-arena salida-alpha "${pdfs[@]}"
```

En [las pruebas nativas](../tests/native.rs) hay casos reproducibles de CMYK, perfiles compartidos, tipografías, codificación MacRoman y anotaciones vacías. Las [pruebas de revisiones](../crates/syntax/tests/revisions.rs) verifican el cierre de una actualización vacía y el rechazo de cierres ambiguos.

## Tamaño y distribución

El adaptador de Linux pasa de 5,19 a 8,89 MiB. Las doce fuentes Liberation aportan 4.360.440 bytes. Si se usa el perfil `habitual`, las tres variantes regulares ocupan 1.124.136 bytes. Ese perfil también omite varios códecs. Consulta las [opciones de compilación](API.md#elegir-una-compilación) y los [avisos de distribución](../vendor/README.md#recursos).

## PDF Arena

Se usó [PDF Arena e1f43df](https://github.com/devruso-php-caca/pdf-arena/tree/e1f43dff9cd781d5fe7a87b93b43c2d73a4a7dce) con la semilla `860008013` y el lado mayor a 1.000 píxeles. Se alternó qué versión se ejecutaba primero en cuatro parejas de rondas. Cada ronda suma los tiempos de las 15 sesiones de [medir.py](../arena/medir.py) y toma el mayor RSS. La tabla muestra las medianas de los cuatro resultados de cada versión.

| Indicador | 1.0.0 | 1.1.0-alpha.1 |
| --- | ---: | ---: |
| Sesiones completadas por ronda | 15/15 | 15/15 |
| Tiempo total | 6,6255 s | 6,6740 s |
| Dibujo | 5,7487 s | 5,8255 s |
| RSS máximo por ronda | 146,2 MiB | 147,5 MiB |

Los tiempos totales por ronda fueron 6,718, 6,781, 6,493 y 6,533 s en la base y 6,787, 6,694, 6,578 y 6,654 s en la versión experimental. La diferencia de medianas del 0,73 % queda dentro de la dispersión de estas rondas.

Las ocho imágenes que cuentan con referencia mantienen el mismo error absoluto medio RGB. Los píxeles son reproducibles entre rondas de cada versión. Entre versiones cambian cuatro imágenes sin referencia, una de Abismo y tres de Infinito. Ambas pruebas usan Helvetica sin incrustar. Estas cuatro imágenes carecen de veredicto visual independiente en esta medición.

## Texto, transparencia, tintas y formularios híbridos

Revisión de la rama experimental el 21 de diciembre de 2026. La ejecución de `cargo test --release --workspace --locked` en Linux x86-64 pasó 280 pruebas. Se ejecutaron aparte las dos pruebas de documento grande y navegación prolongada. El control `python3 checks/local.py` pasó en los siete perfiles, con sus consumidores, Clippy, generación de documentación y adaptador instalado.

| Muestra sintética | Qué se comprobó |
| --- | --- |
| [Texto horizontal y vertical](../tests/editing.rs) | Un párrafo árabe con diacríticos y cifras, caracteres chinos y japoneses, texto latino y escala horizontal original del 70 %. Tres columnas CJK en una segunda página de prueba. Se verificaron la extracción tras la reapertura, los avances y el orden de lectura. |
| [Calado y máscaras](../tests/native.rs) | Rellenos semitransparentes sobre un fondo de color con y sin aislamiento. El calado con opacidad cero retira la pintura anterior. La máscara de luminosidad incluye fondo, transferencia y muestras exteriores. |
| [Tintas](../tests/native.rs) | Tinta invisible y recorte, registro, separación de proceso sobre otro color, cinco componentes por función de cálculo y cuatro por tabla muestreada, incluida una tabla incompleta. |
| [XFA](../tests/xfa.rs) | Flujo completo, paquete separado, UTF-16, sincronización de valor y apariencia y rechazo de vínculos ambiguos, lógica de plantilla, firmas, XML inválido y solo lectura. |

Contraste a 144 ppp. El error medio absoluto por canal en escala de 0 a 255 del texto horizontal fue 0,74 frente a Poppler y 0,85 frente a Ghostscript. En vertical fue 0,70 y 0,57 respectivamente. En el formulario híbrido fue 5,97 y 3,17. Los tres lectores mostraron el control en la misma región con una diferencia máxima de un píxel en los límites.

Con calado y dos rectángulos superpuestos, Ghostscript y Centollo dieron RGB (0, 191, 64) en el centro. Poppler dio (63, 127, 64), el mismo resultado que sin calado. Ocurrió con y sin aislamiento. Estos resultados describen ejemplos concretos, sin establecer la conformidad de todos los grupos de transparencia ni de las plantillas XFA.

### Cobertura de plataformas

En un Pixel 8 Pro con Android 17 ARM64 se ejecutaron 165 pruebas en modo optimizado, repartidas entre `native`, `editing`, `forms`, `writing`, `protected`, `text_access` y `xfa`. Se verificó la compilación con `cargo check --release --locked --target aarch64-unknown-linux-gnu --tests` desde Linux x86-64.

La [matriz de ejecución](../.github/workflows/native.yml) incluye Linux x86-64 y ARM64, Windows, macOS y un trabajo separado para [el simulador iOS](../checks/ios.py). Los [ejecutores de GitHub](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) y los [destinos iOS de Rust](https://doc.rust-lang.org/rustc/platform-support/apple-ios.html) distinguen arquitectura y simulación. Para ejecutar las siete suites del simulador en un Mac con Apple Silicon, Xcode y una imagen de iPhone instalada, usa `rustup target add --toolchain stable aarch64-apple-ios-sim` y `python3 checks/ios.py`. En esta revisión local quedaron pendientes la ejecución de esos trabajos y una prueba en iPhone físico.
