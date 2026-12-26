# Códecs de Centollo PDF 1.8.0 experimental

Centollo mantiene en el repositorio tres variantes del código de Hayro. Las opciones de compilación siguen siendo `ccitt`, `jbig2`, `jpeg2000` y `simd`. Cargo ya no resuelve paquetes de Hayro, ni siquiera a través de JBIG2. Los créditos, las licencias y las huellas de los paquetes originales figuran en los directorios de los [tres códecs](../vendor/README.md).

- [CCITT](../crates/ccitt/) escribe los tramos de negro directamente en filas de un bit por píxel. Respeta `BlackIs1` y deja a cero los bits sobrantes del último byte de cada fila.
- [JBIG2](../crates/jbig2/) convierte palabras de 32 bits a filas compactas, con la polaridad que espera PDF. Para las regiones MMR comparte el decodificador CCITT.
- [JPEG 2000](../crates/jpeg2000/) convierte por separado el color y la opacidad. Con `SMaskInData` ausente o igual a cero evita convertir el plano de opacidad. Si el PDF pide los cuatro componentes para el color, conserva los cuatro.

El motor procesa las muestras monocromas por filas y reutiliza el espacio de cada hilo. Una imagen de 2.848 × 4.047 píxeles necesita 1.440.732 bytes en el búfer intermedio frente a 11.525.856 bytes en 1.7.0. El cálculo de los límites sigue contando el tamaño expandido y la cancelación continúa activa. La memoria máxima del proceso también incluye el documento, el decodificador y las superficies de dibujo.

## Primera medición frente a 1.7.0

El 26 de diciembre de 2026 se compararon la versión 1.7.0 (`244cbf2`) y la primera revisión experimental de 1.8.0 (`8419ab2`). Se usó Linux con un Intel Core i9-14900K, ocho CPU lógicas, compilación `release` y las opciones predeterminadas. Se alternó el orden de los binarios en 20 rondas por archivo, con un proceso por versión y ronda. Las columnas muestran medianas en milisegundos. La CPU suma el tiempo de usuario y sistema de todos los hilos del proceso. El tiempo de dibujo lo comunica el motor. Se verificó el SHA-256 de cada imagen PPM en todas las rondas.

| PDF y lado mayor | Dibujo 1.7.0 | Dibujo 1.8.0 | Cambio | CPU 1.7.0 | CPU 1.8.0 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `perf_codecs_ccitt.pdf`, 1.000 px | 6,41 | 3,97 | −38,1 % | 15,29 | 13,24 |
| `perf_codecs_jbig2.pdf`, 1.000 px | 12,80 | 10,19 | −20,4 % | 21,66 | 19,23 |
| `perf_codecs_jpx.pdf`, 1.000 px | 61,13 | 61,56 | +0,7 % | 124,91 | 125,01 |
| `5163325.pdf`, 4.000 px | 33,01 | 31,02 | −6,0 % | 110,42 | 107,28 |
| JPEG 2000 sintético con alfa ignorado, 1.000 px | 84,95 | 69,39 | −18,3 % | 157,85 | 141,52 |
| JPEG 2000 sintético con alfa aplicado, 1.000 px | 93,83 | 80,90 | −13,8 % | 171,01 | 158,69 |

En la primera página del escaneo CCITT `5163325.pdf`, la mediana de la memoria máxima residente pasó de 117,09 a 96,54 MiB (−17,6 %). El caso JPEG 2000 sin alfa no mostró una mejora clara. Estos resultados describen los archivos medidos y pueden variar con el documento y el equipo.

## Segunda medición de JPEG 2000

Se comparó `8419ab2` con el decodificador que reconstruye cada plano por filas. El nuevo código también evita copiar los canales al ordenarlos y precalcula las transiciones del decodificador aritmético MQ. El perfil de CPU, el equipo y el método son los de la primera medición. Cada columna de tiempos corresponde a una nueva serie de 20 rondas alternas a 1.000 px. Los cambios se calculan antes de redondear las medianas.

| PDF | Dibujo anterior (ms) | Dibujo actual (ms) | Cambio | Cambio de CPU | Cambio de RSS máxima |
| --- | ---: | ---: | ---: | ---: | ---: |
| `perf_codecs_jpx.pdf` | 60,40 | 42,67 | −29,4 % | −19,9 % | −15,2 % |
| `jpx_gray.pdf` | 55,12 | 47,79 | −13,3 % | −4,0 % | −24,2 % |
| `jpx_lossy.pdf` | 71,62 | 54,93 | −23,3 % | −11,3 % | −15,1 % |
| `jpx_raw.pdf` | 20,66 | 18,39 | −11,0 % | −3,4 % | −17,8 % |
| `jpx_rgb.pdf` | 121,20 | 110,86 | −8,5 % | −4,0 % | −13,8 % |
| `jpx_rgba_0.pdf` | 70,04 | 39,69 | −43,3 % | −27,3 % | −38,8 % |
| `jpx_rgba_1.pdf` | 75,69 | 45,96 | −39,3 % | −25,4 % | −36,5 % |
| `jpx_small.pdf` | 3,35 | 3,47 | +3,5 % | +6,0 % | 0,0 % |
| `jpx_tiles.pdf` | 114,71 | 111,10 | −3,1 % | −2,0 % | +0,1 % |

En `perf_codecs_jpx.pdf` el tiempo de CPU pasó de 123,60 a 99,00 ms y la mediana de la RSS máxima de 104,66 a 88,73 MiB. En `jpx_small.pdf` la diferencia de 0,12 ms cambió de signo en tres repeticiones de 30 rondas (−1,3 %, −2,2 % y −2,7 %). En esa imagen de 101 × 77 píxeles no se aprecia una diferencia estable.

Los nueve PDF produjeron imágenes idénticas en todas las rondas. También coincidieron las primeras páginas de los 813 documentos reales y los 696 dibujos de interactividad con la primera revisión de 1.8.0. Las pruebas del códec cubren los dos símbolos de cada estado MQ y la reconstrucción de columnas con orígenes pares e impares. La prueba `jpeg2000_odd_tiles_keep_blank_blocks_clear` comprueba además que una tesela no hereda muestras de otra al reutilizar la memoria.

Para repetir la serie, guarda el adaptador de `8419ab2` como `target/antes`. Usa directorios nuevos con [el generador](../checks/codec_inputs.py), una vez con las opciones predeterminadas y otra con `--opacity`. Reúne los ocho archivos `jpx_*.pdf` junto a `perf_codecs_jpx.pdf` del corpus de PDF.js y ejecuta [el comparador](../checks/measure_codecs.py) con `--rounds 20 --side 1000` y los dos binarios.

## Segunda medición de CCITT y JBIG2

Se comparó `42a1569`, que ya incluye los cambios de JPEG 2000, con tres mejoras adicionales.

- CCITT identifica los códigos de dos dimensiones mediante una tabla y agrupa los cambios de color que coinciden con la fila anterior.
- JBIG2 precalcula las transiciones aritméticas y procesa filas blancas completas cuando lo permiten el contexto y el intervalo del decodificador.
- [La reducción de imágenes monocromas](../src/native/images/cells.rs) cuenta las muestras encendidas directamente sobre los bits empaquetados. Calcula la media exacta de celdas completas de hasta 8 × 8 muestras, también con `Decode [1 0]`. Las celdas que llegan en varios bloques, los perfiles de color, las paletas y las transparencias conservan el cálculo general.

Se hicieron tres series de 20 rondas alternas por archivo y resolución en el mismo equipo y perfil de CPU. Los tiempos son las medianas de los 60 dibujos de la primera página, en milisegundos. Los porcentajes comparan las medianas sin redondear. La última columna cuenta cuántas veces el dibujo tardó menos en la misma ronda.

| PDF y lado mayor | Dibujo anterior | Dibujo actual | Cambio | Cambio de CPU | Rondas más rápidas |
| --- | ---: | ---: | ---: | ---: | ---: |
| `perf_codecs_ccitt.pdf`, 1.000 px | 5,16 | 3,82 | −26,0 % | −19,5 % | 59/60 |
| `perf_codecs_jbig2.pdf`, 1.000 px | 11,28 | 9,91 | −12,2 % | −16,2 % | 59/60 |
| `5163325.pdf`, 1.000 px | 6,46 | 5,60 | −13,3 % | −14,9 % | 56/60 |
| `5163325.pdf`, 4.000 px | 37,96 | 36,97 | −2,6 % | −2,3 % | 35/60 |

A 4.000 px el escaneo se dibuja casi a tamaño original. En las tres series, la diferencia de tiempo de dibujo fue de +0,4 %, −1,0 % y −2,9 %. La ganancia a esa escala es incierta. La mediana de la RSS máxima pasó de 96,44 a 96,55 MiB. A 1.000 px la mediana de la RSS se mantuvo en los tres documentos.

Las imágenes coincidieron byte por byte con `42a1569` en todas las rondas, en las primeras páginas de los 813 PDF de PDF.js y en los 696 dibujos de interactividad. También coincidieron las salidas compactas de 108 imágenes sintéticas CCITT de grupo 4 y 111 variantes de codificación JBIG2. Se repitieron las baterías locales de Arena e ISO con los resultados indicados a continuación.

Para repetir la medición, guarda los dos adaptadores `release` con nombres distintos y usa [el comparador](../checks/measure_codecs.py) con `--rounds 20 --side 1000` tres veces, con una ruta CSV nueva por serie. Repite con `--side 4000` para el escaneo. Cada ronda verifica el SHA-256 de ambas imágenes.

## Comprobaciones de compatibilidad

- Las dos versiones produjeron imágenes idénticas en las primeras páginas de 813 PDF de [PDF.js](https://github.com/mozilla/pdf.js/tree/fee7cd0a70f98f3b3daed070ea6a3e16596b842d/test/pdfs) a 800 px. Con PDFium, MuPDF y Poppler como referencias, 721 páginas obtuvieron consenso y las 721 quedaron dentro de la tolerancia de Arena. Las otras 92 se excluyen del porcentaje de fidelidad.
- Coincidieron también los 696 dibujos del conjunto de interactividad de documentos públicos, con 60 aperturas y 576 pasos de página a 1.000 px y 60 ampliaciones a 4.000 px.
- La ejecución local de Arena con semilla `525608750` completó 16/16 sesiones y superó 320/320 páginas corrientes, 99/99 casos de conformidad, 127/127 de estabilidad y 150/150 mutaciones.
- El [banco ISO](../checks/iso/README.md) original cubrió 373/379 apartados, con seis pendientes. El ampliado cubrió 379/379 apartados y 123/123 obligaciones. Ambos terminaron sin fallos. La evaluación es interna.
- [El inventario de dependencias](../checks/dependencies.py) examinó 26 perfiles para cinco destinos de Cargo. La compilación y el renderizado se probaron localmente en Linux.

## Repetir la comparación con opacidad

Guarda el adaptador `release` de 1.7.0 como `target/centollo170`. El generador requiere NumPy y Pillow con JPEG 2000. El comparador usa Python 3.11 o posterior en Linux y se detiene si cambia un solo píxel. Para medir otros documentos, sustituye la carpeta de entrada por otra con archivos PDF y elige una ruta CSV nueva.

```sh
cargo build --release --locked --bin centollo-arena
salida=$(mktemp -d)
python3 -B checks/codec_inputs.py --opacity "$salida/pdf"
taskset --cpu-list 0,2,4,6,8,10,12,14 python3 -B checks/measure_codecs.py \
    "$salida/pdf" "$salida/tiempos.csv" target/centollo170 target/release/centollo-arena \
    --rounds 20 --side 1000
```
