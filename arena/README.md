# Centollo PDF en PDF Arena

[Rendimiento durante el desarrollo de 2.2.0](optimizacion-2.2.md) · [Centollo 1.0.0](lectura-1.0.md) · [Sesiones](lectura-1.0/revision/sesiones.csv) · [Lectura y zoom de planos](planos.md) · [Fidelidad de texto y dibujo](fidelidad.md)

## Texto en Centollo PDF 2.2.0

El 2 de enero de 2027 se probaron localmente cinco rondas de Texto con `centollo-arena` 2.2.0, compilado en modo `release` con las opciones predeterminadas. Se usaron el generador `letras.py` y el evaluador `medir/texto.py` de PDF Arena (`ef7b0551c`). Solo se adaptó la llamada al ejecutable. El evaluador mantuvo sus tolerancias de forma, posición y color.

| Semilla | Lado mayor | Páginas superadas | Letras correctas | De ellas, en el grupo Unicode |
|---|---:|---:|---:|---:|
| 980886247 | 808 px | 177/177 | 73.444/73.444 | 10.377/10.377 |
| 261626800 | 800 px | 177/177 | 72.775/72.775 | 10.302/10.302 |
| 202701002 | 792 px | 177/177 | 71.721/71.721 | 10.143/10.143 |
| 584385312 | 808 px | 177/177 | 73.256/73.256 | 10.336/10.336 |
| 793120861 | 800 px | 177/177 | 72.404/72.404 | 10.293/10.293 |
| **Total** | | **885/885** | **363.600/363.600** | **51.451/51.451** |

Cada ronda incluye 31 páginas del grupo Unicode. El recuento incluye letras repetidas y combinaciones de caracteres. Estos resultados describen el dibujo de las muestras del banco y no garantizan la representación de todos los caracteres con cualquier fuente.

En una prueba independiente de extracción, un PDF de 272 páginas asignó los 1.112.064 valores escalares de Unicode mediante entradas `bfchar` de `ToUnicode`. El ejemplo [`text_pages`](../examples/text_pages.rs) con `--raw` recuperó la secuencia completa sin diferencias.

## Motor nativo

La [medición de Centollo 1.1.0](lectura-1.1.md) usa las 16 sesiones de PDF Arena `f7bdc97`. Incluye los resultados de conformidad, estabilidad y primera vista de imágenes grandes. Las instrucciones y tablas de las secciones siguientes corresponden a revisiones anteriores.

En la [medición de 1.0.0](lectura-1.0.md) con PDF Arena 07684c8, la compilación portátil baja de 6,018 a 5,6885 s de proceso y de 67,324 a 62,983 s de CPU acumulada. Los tres binarios superan los 33 controles de conformidad. Conservamos también la [medición nativa anterior](motor-nativo.md).

### Medición anterior

En Linux x86-64, las 15 sesiones de [PDF Arena e1f43df](https://github.com/devruso-php-caca/pdf-arena/tree/e1f43dff9cd781d5fe7a87b93b43c2d73a4a7dce) dieron una suma de medianas de **10,019 s** de proceso para Centollo nativo y **11,123 s** para la versión publicada 0.2.0. El [informe](motor-nativo.md) detalla las seis rondas, el equipo, la memoria y las limitaciones. Se midieron estas revisiones antes del cambio de numeración a 1.0.0.

## Reproducir la medición

El orquestador requiere Linux o macOS y Python con NumPy y Pillow. La generación de los trece PDF y sus imágenes de referencia requiere varios GiB de disco libre. Ejecuta los comandos desde la raíz de `centollo-pdf`.

```sh
cargo build --release --locked --bin centollo-arena
git clone https://github.com/devruso-php-caca/pdf-arena.git ../pdf-arena
git -C ../pdf-arena checkout 07684c8da07464572e6955e7c218d5e2a065b71c
python3 -m venv ../entorno-arena
. ../entorno-arena/bin/activate
python -m pip install numpy pillow
python ../pdf-arena/generar.py todos --semilla 836952754
python ../pdf-arena/medir/referencia.py
python arena/medir.py --arena ../pdf-arena --salida arena/run
```

Abre `arena/run/hoja.png` para revisar el resultado y `arena/run/resultados.jsonl` para consultar los tiempos completos. La salida debe ser una carpeta nueva. Si ya tienes un corpus generado, puedes indicarlo con `--pdfs CARPETA`. El programa copia las referencias que encuentre en `CARPETA/medidas`, también las de cada ronda en `medidas/referencias`, y mantiene separados los resultados locales y los de PDF Arena. El límite por sesión es el que fija la versión de PDF Arena que se indique.

En Linux se puede repetir la comparación de [huellas de imagen](nativo/imagenes.csv) con diez CPU lógicas mediante `python3 -B checks/workers.py target/release/centollo-arena ../pdf-arena/out target/hilos.csv`. Una diferencia de huella requiere revisar los píxeles y la plataforma de ejecución.

Para contar también las altas y bajas entre muestras, instala `strace` y ejecuta la comprobación aparte. Ajusta `--cpus` a la afinidad que quieras medir. El valor predeterminado es diez.

```bash
python3 -B checks/thread_trace.py arena/nativo/imagenes.csv ../pdf-arena/out target/trazas.csv --cpus 10
```

## Adaptador

El [adaptador de Centollo](../src/bin/centollo-arena.rs) sigue el protocolo de PDF Arena. Abre el documento una sola vez por invocación y reutiliza el renderizador para las páginas solicitadas.

```text
centollo-arena FICHERO.pdf LADO_PX PREFIJO PAGINA [PAGINA...]
```

Cada página genera un archivo `PREFIJO_pN.ppm` en formato P6 y una línea JSON. Si falla una página, el adaptador informa del error, intenta procesar las restantes y termina con un código distinto de cero.

Las pruebas y las referencias proceden de [PDF Arena](https://github.com/devruso-php-caca/pdf-arena), de devruso y colaboradores, bajo [licencia MIT](LICENSE-PDF-Arena).

## Histórico del 20 de diciembre de 2026

[PDF Arena 9253948](https://github.com/devruso-php-caca/pdf-arena/tree/9253948cd629e2c96bf3e140a1ed6550c194b578) incluye nuevas representaciones de trazados. En Linux x86-64, con un i9-14900K y Rust 1.97.0 en modo `release`, se completaron las **15 sesiones** en cada pasada a 1.000 px. La [tabla completa en CSV](mediciones-2026-12-20.csv) recoge las tres rondas por versión con la semilla publicada y una ronda por versión con la semilla de control. Cada fila incluye tiempos en segundos, RSS en MiB, huella del PPM y el error medio RGB cuando hay referencia.

| Semilla | Dibujo inicial | Dibujo actualizado | Proceso inicial | Proceso actualizado |
| --- | ---: | ---: | ---: | ---: |
| 836952754 | 19,434 s | 9,228 s | 20,865 s | 10,436 s |
| 612009284 | 19,779 s | 9,395 s | 21,189 s | 10,681 s |

La versión inicial corresponde a [b5f715c](https://github.com/kudedev/centollo-pdf/tree/b5f715ca261912e042ddb2b2d1b2580345604845). Las series `a` usan esa revisión y las `b` usan las mejoras locales. Las cifras suman las medianas de cada sesión. El proceso incluye la apertura, escritura y salida. Las mediciones son locales y la clasificación pública se realiza en otra máquina.

Las mayores ganancias proceden de reconocer segmentos rectos escritos como curvas en Ovillo, agrupar operaciones del intérprete en Enigma y repartir los recortes de Cebolla entre franjas. En Infinito, la representación compacta de hojas intermedias reduce el pico al saltar a la página 999.999 de 444 a 322 MiB. Gigapixel sigue necesitando unos 2,7 GiB. Las ocho comparaciones con referencia mejoran o igualan su error medio en las dos semillas. Persiste una diferencia visible en Ovillo, con un centro más oscuro y un error de 13,92 sobre 255.

Para repetir la prueba sigue las [instrucciones de generación y medición](#reproducir-la-medición) con la revisión y las semillas de esta sección. Usa una carpeta de salida nueva para cada pasada.

## Histórico del 19 de diciembre de 2026

Se ha ejecutado [PDF Arena en la revisión c2ac7fd](https://github.com/devruso-php-caca/pdf-arena/tree/c2ac7fd0cbca998127f2110a9062e82a2e797dc8) el 19 de diciembre de 2026. **Las dos rondas completaron las 15 sesiones** y produjeron imágenes de las dimensiones esperadas, con más de un color. Los tiempos se han medido localmente y pueden variar según el equipo y la carga.

| Semilla | Medición por proceso | Comparación visual | Diferencias con las referencias | Huellas de los PPM |
| --- | --- | --- | --- | --- |
| 860008013 | [JSONL](860008013/resultados.jsonl) | [Miniaturas](860008013/hoja.png) | [CSV](860008013/errores.csv) | [SHA-256](860008013/imagenes.sha256) |
| 1375641 | [JSONL](1375641/resultados.jsonl) | [Miniaturas](1375641/hoja.png) | [CSV](1375641/errores.csv) | [SHA-256](1375641/imagenes.sha256) |

[![Fila superior con las referencias disponibles y fila inferior con la salida del motor](860008013/hoja.png)](860008013/hoja.png)

La fila superior muestra las ocho referencias calculadas por Arena. En las otras siete columnas aparece «no calculada». Los CSV miden el error absoluto medio de todos los canales RGB en la escala de 0 a 255. En la primera ronda el mayor error corresponde a Ovillo (13,92), con un centro más oscuro. También hay diferencias en las zonas con patrones pequeños de Babel (11,20 en la primera página y 7,41 en la segunda). La finalización de la sesión por sí sola no certifica la fidelidad visual.

## Tiempos por sesión

La apertura, el dibujo, el tiempo total de proceso y el pico de memoria corresponden a la semilla **860008013**. La última columna indica el tiempo total de proceso con la semilla de control **1375641**.

| PDF | Página | Abrir (s) | Dibujar (s) | Total (s) | RSS (MiB) | Control (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fractal | 1 | 0,002 | 0,271 | 0,277 | 41 | 0,273 |
| Gigapixel | 1 | 0,739 | 2,006 | 2,981 | 2784 | 4,464 |
| Abismo | 1 | 0,030 | 2,475 | 2,566 | 1590 | 2,622 |
| Malla | 1 | 0,121 | 0,830 | 0,975 | 334 | 0,851 |
| Infinito | 1 | 0,218 | 0,096 | 0,341 | 116 | 0,476 |
| Babel | 1 | 0,001 | 0,034 | 0,038 | 40 | 0,041 |
| Oráculo | 1 | 0,001 | 0,139 | 0,143 | 40 | 0,130 |
| Firmamento | 1 | 0,001 | 0,467 | 0,472 | 40 | 0,475 |
| Enigma | 1 | 0,002 | 6,295 | 6,301 | 52 | 6,041 |
| Guiones | 1 | 0,001 | 0,041 | 0,045 | 40 | 0,054 |
| Ovillo | 1 | 0,008 | 0,612 | 0,626 | 121 | 0,593 |
| Cebolla | 1 | 0,015 | 2,325 | 2,347 | 102 | 2,339 |
| Infinito | 982335 | 0,196 | 0,519 | 0,773 | 442 | 0,752 |
| Infinito | 999999 | 0,189 | 0,485 | 0,734 | 447 | 0,728 |
| Babel | 2 | 0,001 | 0,089 | 0,094 | 40 | 0,094 |
| **Suma** | | **1,526** | **16,685** | **18,713** | | **19,933** |

- Intel Core i9-14900K, 123,2 GiB de RAM, Linux 7.0.0-48-generic, Rust 1.97.0 en modo `release`. Python 3.14.4, NumPy 2.5.5 y Pillow 12.1.1.
- Un proceso por sesión, lado mayor de 1000 px, 300 s y 24 GiB de límite por proceso. El tiempo total incluye la escritura de la imagen y la terminación. El tiempo de dibujo excluye la escritura del PPM.
- [medir.py](medir.py) usa las sesiones, los límites y la hoja de comparación del orquestador original. En Linux convierte los KiB de `wait4` a bytes y vigila la memoria residente y la paginada del proceso mediante `/proc`. El motor trabaja con hilos dentro de ese proceso.

## Memoria de documentos grandes

Las [24 muestras individuales](memoria.csv) comparan la versión base `dc27528` con la versión optimizada en el mismo equipo Linux. Cada celda es la mediana de cuatro procesos independientes por versión y página. El orden se alternó en cada pareja, con la semilla 860008013, sin vaciar la caché del sistema. El tiempo total se midió con GNU time, con resolución de 0,01 s. Los PPM de cada pareja coincidieron byte por byte.

| Documento y página | RSS base (MiB) | RSS actual (MiB) | Apertura base (s) | Apertura actual (s) | Total base (s) | Total actual (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Infinito, 1 | 422,60 | 116,15 | 0,207 | 0,186 | 0,320 | 0,305 |
| Infinito, 999999 | 676,05 | 444,35 | 0,205 | 0,182 | 0,760 | 0,720 |
| Gigapixel, 1 | 2787,15 | 2784,40 | 0,945 | 0,820 | 3,080 | 3,055 |

El RSS refleja la memoria residente del proceso. En Linux, parte de la memoria de la copia sellada puede quedar fuera de esa cuenta. En Gigapixel, dibujar la portada recorre prácticamente toda la imagen comprimida y el pico apenas cambia. Las mediciones por parejas son independientes de las sesiones completas de la tabla anterior.

Los tiempos de macOS deben medirse en cada arquitectura. En GitHub Actions, abre **Centollo en macOS**, selecciona **Run workflow** y activa la opción de PDF Arena. Los artefactos `arena-macos-arm64` y `arena-macos-x86_64` contienen los datos de cada ejecución, las huellas, la hoja de comparación y los errores por canal.

### Repetir las mediciones del 19 de diciembre

Para reproducir el histórico del 19 de diciembre, usa la revisión `c2ac7fd0cbca998127f2110a9062e82a2e797dc8` de PDF Arena con la semilla `860008013` y la compilación correspondiente de Centollo. En Linux se pueden contrastar los PPM de esa medición con el siguiente comando. Una diferencia de huella indica que hay que comparar las imágenes. El redondeo puede variar entre arquitecturas.

```sh
(cd arena/run/medidas && sha256sum -c ../../860008013/imagenes.sha256)
```

Para la segunda ronda en una carpeta independiente, genera los PDF de control y sus referencias.

```sh
python ../pdf-arena/generar.py todos --semilla 1375641 --out ../pdf-arena/control
mkdir -p ../pdf-arena/control/medidas
cp ../pdf-arena/out/medidas/referencia_*.ppm ../pdf-arena/control/medidas/
python arena/medir.py --arena ../pdf-arena --pdfs ../pdf-arena/control --salida arena/run-control
```
