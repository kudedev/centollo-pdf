# Códecs de Centollo PDF 1.8.0 experimental

Centollo mantiene en el repositorio tres variantes del código de Hayro. Las opciones de compilación siguen siendo `ccitt`, `jbig2`, `jpeg2000` y `simd`. Cargo ya no resuelve paquetes de Hayro, ni siquiera a través de JBIG2. Los créditos, las licencias y las huellas de los paquetes originales figuran en los directorios de los [tres códecs](../vendor/README.md).

- [CCITT](../crates/ccitt/) escribe los tramos de negro directamente en filas de un bit por píxel. Respeta `BlackIs1` y deja a cero los bits sobrantes del último byte de cada fila.
- [JBIG2](../crates/jbig2/) convierte palabras de 32 bits a filas compactas, con la polaridad que espera PDF. Para las regiones MMR comparte el decodificador CCITT.
- [JPEG 2000](../crates/jpeg2000/) convierte por separado el color y la opacidad. Con `SMaskInData` ausente o igual a cero evita convertir el plano de opacidad. Si el PDF pide los cuatro componentes para el color, conserva los cuatro.

El motor expande las muestras monocromas por fila y reutiliza el espacio de cada hilo. Una imagen de 2.848 × 4.047 píxeles necesita 1.440.732 bytes en el búfer intermedio frente a 11.525.856 bytes en 1.7.0. El cálculo de los límites sigue contando el tamaño expandido y la cancelación continúa activa. La memoria máxima del proceso también incluye el documento, el decodificador y las superficies de dibujo.

## Medición local frente a 1.7.0

El 26 de diciembre de 2026 se compararon la versión 1.7.0 (`244cbf2`) y el árbol experimental. Se usó Linux con un Intel Core i9-14900K, ocho CPU lógicas, compilación `release` y las opciones predeterminadas. Se alternó el orden de los binarios en 20 rondas por archivo, con un proceso por versión y ronda. Las columnas muestran medianas en milisegundos. La CPU suma el tiempo de usuario y sistema de todos los hilos del proceso. El tiempo de dibujo lo comunica el motor. Se verificó el SHA-256 de cada imagen PPM en todas las rondas.

| PDF y lado mayor | Dibujo 1.7.0 | Dibujo 1.8.0 | Cambio | CPU 1.7.0 | CPU 1.8.0 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `perf_codecs_ccitt.pdf`, 1.000 px | 6,41 | 3,97 | −38,1 % | 15,29 | 13,24 |
| `perf_codecs_jbig2.pdf`, 1.000 px | 12,80 | 10,19 | −20,4 % | 21,66 | 19,23 |
| `perf_codecs_jpx.pdf`, 1.000 px | 61,13 | 61,56 | +0,7 % | 124,91 | 125,01 |
| `5163325.pdf`, 4.000 px | 33,01 | 31,02 | −6,0 % | 110,42 | 107,28 |
| JPEG 2000 sintético con alfa ignorado, 1.000 px | 84,95 | 69,39 | −18,3 % | 157,85 | 141,52 |
| JPEG 2000 sintético con alfa aplicado, 1.000 px | 93,83 | 80,90 | −13,8 % | 171,01 | 158,69 |

En la primera página del escaneo CCITT `5163325.pdf`, la mediana de la memoria máxima residente pasó de 117,09 a 96,54 MiB (−17,6 %). El caso JPEG 2000 sin alfa no mostró una mejora clara. Estos resultados describen los archivos medidos y pueden variar con el documento y el equipo.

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
