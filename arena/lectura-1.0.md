# Centollo PDF 1.0.0 en Linux

## Descompresión, recortes y sombreados tras el commit `6225375`

[Resumen](lectura-1.0/revision/resumen.csv) · [Sesiones](lectura-1.0/revision/sesiones.csv) · [Tandas](lectura-1.0/revision/tandas.csv) · [Latencias](lectura-1.0/revision/latencias.csv) · [Conformidad](lectura-1.0/revision/funciones.csv) · [Huellas](lectura-1.0/revision/huellas.txt)

El motor agrupa las coincidencias cortas de Flate y acumula cuatro filas RGB por pasada. El rasterizador especializa el cálculo de cobertura para cuatro y ocho muestras. Espera la salida de los trabajadores antes de reutilizar sus puestos en los recortes. La mezcla de subfilas puede aprovechar hasta 16 puestos en superficies de al menos dos megapíxeles. En las funciones de sombreado de tipo 4 se pueden repetir pasos cuadráticos sin volver a cargar toda la pila. El perfil portátil usa ThinLTO y una unidad de generación de código.

Medición local del 21 de diciembre de 2026 con [PDF Arena 07684c8](https://github.com/devruso-php-caca/pdf-arena/tree/07684c8da07464572e6955e7c218d5e2a065b71c), semilla 836952754, Linux x86-64, Intel Core i9-14900K, 32 CPU lógicas y Rust 1.97.0. Cada una de las seis tandas usa un orden distinto. Se suman las medianas de las 15 sesiones. El tiempo de proceso incluye la apertura, el dibujo, la salida PPM y el cierre. La CPU suma el tiempo de todos los hilos. La memoria indica el máximo RSS observado y excluye la parte de la instantánea privada que queda fuera de ese contador.

| Medida | [6225375](https://github.com/kudedev/centollo-pdf/commit/62253752cde081557d795e8d252b11eeee30991d) | Portátil | Local con PGO |
| --- | ---: | ---: | ---: |
| Proceso | 6,018 s | 5,6885 s | 5,6505 s |
| Dibujo | 5,138 s | 4,823 s | 4,763 s |
| CPU | 67,324 s | 62,983 s | 62,477 s |
| RSS máximo | 147 MiB | 146,69 MiB | 145,94 MiB |
| Fidelidad en las ocho referencias | 99,41 % | 99,41 % | 99,41 % |
| Conformidad | 33/33 | 33/33 | 33/33 |
| Interactividad | 91,16 % | 91,44 % | 93,29 % |
| Desplazamiento | 2,755 ms | 2,78 ms | 2,525 ms |

En las tandas, `v2` identifica el commit publicado, `base` la compilación portátil del candidato y `nuevo` la variante local con LTO completo, PGO y `target-cpu=native`. El entrenamiento usó otra semilla (421367208) y un lado de 13.000 píxeles para la imagen grande. La instalación normal con Cargo utiliza la configuración portátil.

**La compilación portátil reduce el tiempo de proceso un 5,48 % y la CPU acumulada un 6,45 %.** Mejora el tiempo de proceso en 12 de las 15 sesiones. Gigapixel pasa de 1,7135 a 1,5705 s de proceso. Los principales [ahorros en dibujo](lectura-1.0/revision/cambios.csv) corresponden a Gigapixel (141 ms), Firmamento (48 ms) y Oráculo (30 ms).

Se mantienen las mismas imágenes en las 270 ejecuciones, las 18 sesiones de interacción, [otra semilla](lectura-1.0/revision/semilla.csv) y [285 páginas y 21 recortes de documentos reales](lectura-1.0/revision/control.csv). El control real se limita a las páginas que ya se podían dibujar. El candidato superó los 24 casos estructurales de estabilidad de Arena.

En el [control de regresiones](lectura-1.0/revision/alertas.txt) no hubo aumentos por encima del 5 % en proceso, dibujo o memoria por sesión. La CPU acumulada subió un 5,48 % en Fractal y un 7,34 % en Guiones. En [24 pares adicionales](lectura-1.0/revision/pares.csv) se observaron medianas de CPU un 0,38 % y un 1,71 % menores, respectivamente.

En la prueba de interacción, el zoom a 4.000 px tardó 17,130 ms frente a 17,105 ms con el commit publicado. Al repetir [48 pares por tamaño](lectura-1.0/revision/zoom.csv) fuera de la sesión de interacción, el dibujo a 4.000 px mejoró de 17,395 a 16,226 ms. A 1.000 px pasó de 5,285 a 5,643 ms. Las imágenes de ambas resoluciones coincidieron en todos los pares.

Con afinidad para diez CPU, tanto el [muestreo](lectura-1.0/revision/workers.csv) como la [traza de creación y salida](lectura-1.0/revision/trazas10.csv) contaron como máximo diez hilos simultáneos en las 15 sesiones. En Cebolla, los 721 hilos creados durante el proceso terminaron antes de cerrarse el adaptador.

## Flate y JPEG 2000 tras el commit `71ee0e8`

[Resumen](lectura-1.0/deflate/resumen.csv) · [15 sesiones](lectura-1.0/deflate/sesiones.csv) · [Tandas](lectura-1.0/deflate/tandas.csv) · [Latencias](lectura-1.0/deflate/latencias.csv) · [Conformidad](lectura-1.0/deflate/funciones.csv) · [Imágenes](lectura-1.0/deflate/imagenes.csv) · [Controles por pares](lectura-1.0/deflate/control_pares.csv)

El motor integra la lectura en una pasada de los bloques dinámicos de Flate que caben en la reserva y reutiliza trabajadores entre subbandas de JPEG 2000. Conserva la lectura anterior para los demás bloques. La lista de dependencias y el formato de la salida se mantienen.

### PDF Arena

Se compararon tres compilaciones `release` de 1.0.0 en Linux x86-64, Intel Core i9-14900K, 32 CPU lógicas y Rust 1.97.0. [PDF Arena e1f43df](https://github.com/devruso-php-caca/pdf-arena/tree/e1f43dff9cd781d5fe7a87b93b43c2d73a4a7dce) usó la semilla 836952754. Se midieron los seis órdenes de ejecución el 21 de diciembre de 2026. Las cifras de proceso, dibujo y CPU suman las medianas de las 15 sesiones. La CPU suma el tiempo de todos los hilos. El pico recoge el mayor RSS observado.

| Medida | `71ee0e8` | Flate y JPX | Flate y JPX con parche en zlib-rs |
| --- | ---: | ---: | ---: |
| Proceso | 6,054 s | 6,002 s | 5,9525 s |
| Dibujo | 5,200 s | 5,123 s | 5,087 s |
| CPU | 74,060 s | 66,936 s | 67,214 s |
| RSS máximo | 141,56 MiB | 146,59 MiB | 147,23 MiB |
| Interactividad | 90,64 % | 91,71 % | 90,39 % |
| Desplazamiento | 2,760 ms | 2,700 ms | 2,855 ms |
| Fidelidad en ocho referencias | 99,4062 % | 99,4062 % | 99,4062 % |
| Conformidad | 33/33 | 33/33 | 33/33 |

En los CSV de las tandas, `v2` identifica el commit de partida, `base` la versión integrada y `nuevo` el experimento con copias AVX2 de 16 bytes en zlib-rs 0.6.10. Las [huellas](lectura-1.0/deflate/huellas.txt) cubren 46 PDF, ocho referencias y tres binarios. Los píxeles coinciden en los 270 procesos de las sesiones y los 18 recorridos de interactividad. La [comparación de documentos reales](lectura-1.0/deflate/control.csv) conserva las 285 páginas accesibles y 21 recortes. Las tres páginas cifradas siguen fuera de la comparación.

**Gigapixel** pasó de 1,454 a 1,326 s de dibujo (−8,80 %) y de 31,841 a 24,881 s de CPU (−21,86 %). El proceso completo de esa sesión bajó de 1,846 a 1,727 s. En el conjunto de Arena la mejora de CPU es del 9,62 %. El ahorro de 52 ms en tiempo de proceso queda dentro de la variación entre tandas. La versión integrada ganó en tres de las seis tandas frente al punto de partida. Es una mejora modesta en tiempo de espera.

Los [12 avisos superiores al 5 %](lectura-1.0/deflate/alertas.txt) afectaron a seis sesiones. En [114 pares alternados](lectura-1.0/deflate/pares.csv) de nueve sesiones, ninguna de las seis repitió un empeoramiento superior al 5 % en proceso o dibujo. En Infinito, página 1, apareció un incremento de CPU del 14,77 %. En [otros 40 pares](lectura-1.0/deflate/infinito.csv) pasó de 1.082 a 1.072 ms de CPU y de 221,31 a 224,10 ms de proceso.

**Parche de zlib-rs.** La variante experimental obtuvo el mejor total en esta serie. En [30 pares adicionales](lectura-1.0/deflate/parche.csv) frente a la versión integrada, el proceso de Gigapixel y Abismo mejoró un 1,55 % y un 1,20 %. Malla e Infinito empeoraron un 0,73 % y un 5,42 %. La dependencia se mantiene sin modificar por el resultado desigual y el coste de mantener una copia local.

### PDF con imágenes

Las 15 sesiones cronometradas de Arena usan Flate. El efecto de JPEG 2000 se midió por separado con [diez PDF sintéticos](lectura-1.0/deflate/fixtures.sha256), lado mayor de 1.000 píxeles y diez rondas alternadas. El tiempo de dibujo mide la página completa. Se suman las medianas por página.

| Medida | `71ee0e8` | Flate y JPX | Cambio |
| --- | ---: | ---: | ---: |
| Dibujo de seis JPEG 2000 | 763,24 ms | 438,63 ms | −42,53 % |
| CPU de seis JPEG 2000 | 2.664,01 ms | 2.667,07 ms | +0,11 % |
| JPEG 2000 con teselas | 328,02 ms | 139,83 ms | −57,37 % |
| JPEG 2000 RGB | 167,38 ms | 112,52 ms | −32,77 % |
| Dibujo de las diez páginas | 890,30 ms | 559,91 ms | −37,11 % |

Los cuatro JPEG ordinarios sirven de control. El código de JPEG se mantuvo intacto. Coinciden los píxeles en las [200 muestras](lectura-1.0/deflate/muestras.csv), a [1.703 píxeles](lectura-1.0/deflate/extra.csv) y en [60 variaciones](lectura-1.0/deflate/variety.csv) de tamaño, color, compresión y organización de los bloques.

Se contaron creaciones y salidas de hilos en procesos separados con [1](lectura-1.0/deflate/hilos1.csv), [4](lectura-1.0/deflate/hilos4.csv) y [12](lectura-1.0/deflate/hilos12.csv) CPU. Se respetaron los tres límites, incluido el hilo principal. Con doce CPU, las creaciones acumuladas para los seis JPEG 2000 bajaron de [729](lectura-1.0/deflate/prev12.csv) a 352. En el PDF con teselas pasaron de 222 a 198. Los trabajadores se reutilizan entre subbandas de cada componente y se liberan antes de reconstruirlo.

## JPEG 2000, JPEG y coste de los códecs

[Medianas por imagen](lectura-1.0/codecs/imagenes.csv) · [180 muestras](lectura-1.0/codecs/muestras.csv) · [Rutas de Arena](lectura-1.0/codecs/rutas.csv) · [Tiempos de Arena](lectura-1.0/codecs/resumen.csv) · [Sesiones](lectura-1.0/codecs/sesiones.csv) · [Alertas](lectura-1.0/codecs/alertas.txt)

En Linux x86-64, con un i9-14900K y Rust 1.97.0, se comparó el commit `aeecd5c` con las optimizaciones de los códecs y con el motor que además procesa directamente las filas RGB y grises. Los resultados del 21 de diciembre de 2026 corresponden a compilaciones release sin PGO ni instrucciones exclusivas de esta CPU.

### Diez PDF con imágenes

Se dibujó la primera página de cada PDF sintético con el lado mayor a 1.000 píxeles. Se alternaron los seis órdenes de los tres ejecutables. Cada cifra suma las medianas de las páginas indicadas. El tiempo de dibujo incluye la decodificación y la conversión al tamaño de salida. El de proceso incluye además el arranque, la apertura, la escritura del PPM y el cierre. La última columna compara la versión completa con el punto de partida.

| Medida | Original | Solo códecs | Códecs y reducción | Cambio |
| --- | ---: | ---: | ---: | ---: |
| Dibujo de seis JPEG 2000 | 1.836,30 ms | 813,32 ms | 751,45 ms | −59,08 % |
| Dibujo de cuatro JPEG | 200,15 ms | 170,94 ms | 123,81 ms | −38,14 % |
| Dibujo de las diez páginas | 2.036,45 ms | 984,26 ms | 875,26 ms | −57,02 % |
| Proceso completo | 2.077,56 ms | 1.024,96 ms | 914,95 ms | −55,96 % |
| CPU acumulada de los procesos | 2.271,60 ms | 2.869,93 ms | 2.776,62 ms | +22,23 % |

En los CSV de imágenes, `v2` identifica el original, `vendor` los códecs y `base` la versión completa. La página RGB con JPEG 2000 pasó de 682,54 a 171,37 ms. Nueve de los diez documentos mejoraron. La imagen de 101 × 77 pasó de 11,73 a 13,00 ms al ampliarla. Los diez PPM coinciden byte a byte entre versiones, también a [1.703 píxeles](lectura-1.0/codecs/extra.csv). Otras [60 combinaciones](lectura-1.0/codecs/variety.csv) dieron los mismos píxeles. Se probaron JPEG de grises, 4:2:0, 4:4:4, progresivo, JPEG 2000 con y sin pérdidas, codificación sin contenedor y mosaicos. El ahorro depende del tipo de documento.

### Comparación del decodificador aislado

Se midió desde la imagen comprimida en memoria hasta las muestras de ocho bits, sin abrir el PDF ni escribir el resultado. Se alternaron seis veces los tres participantes. OpenJPEG 2.5.4 se invocó con Pillow 12.1.1. Las cifras incluyen el coste de cada interfaz. El límite de 12 hilos de Centollo incluye al llamador. Para OpenJPEG se indica la configuración solicitada, sin asumir que distribuya el trabajo igual.

| Serie de seis imágenes | Hayro 0.6.0 original | Variante local, hasta 12 hilos | OpenJPEG vía Pillow |
| --- | ---: | ---: | ---: |
| [OpenJPEG predeterminado](lectura-1.0/codecs/openjpeg.csv) | 1.738,09 ms | 698,43 ms | 1.711,45 ms |
| [OPJ_NUM_THREADS=12](lectura-1.0/codecs/openjpeg12.csv) | 1.731,67 ms | 690,35 ms | 321,52 ms |

Los dos decodificadores Rust coinciden en todas las muestras. La salida de OpenJPEG coincide exactamente en las cinco imágenes sin pérdidas. La diferencia máxima en la imagen con pérdidas es de una unidad sobre 255. En los mosaicos, la segunda serie arroja 319,19 ms para la variante local y 93,05 ms para OpenJPEG.

Se midieron [seis límites de paralelismo](lectura-1.0/codecs/hilos_jpx.csv) en un prototipo antes de fijar el máximo en 12. Las trazas del proceso completo con [una](lectura-1.0/codecs/hilos1.csv), [cuatro](lectura-1.0/codecs/hilos4.csv) y [doce CPU](lectura-1.0/codecs/hilos12.csv) respetan el límite simultáneo. En el caso de mosaicos a doce CPU se registraron 222 altas y 222 salidas durante la página, incluido el trabajo ajeno al códec.

### Efecto global en PDF Arena

La traza independiente de la versión original registra uso de Flate en las 15 sesiones de tiempo de PDF Arena `e1f43df`. Ninguna llama a JPEG, JPEG 2000, CCITT ni JBIG2. En las 33 pruebas de conformidad se observó una llamada a JPEG y otra a CCITT. La columna de Flate cuenta entradas a las rutas instrumentadas, incluidas las tentativas que pueden volver al camino secuencial.

| Compilación | Proceso | Dibujo | Pico RSS | Fidelidad | Conformidad |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original | 6,1235 s | 5,2383 s | 141,82 MiB | 99,4062 % | 33/33 |
| Códecs y reducción | 6,0755 s | 5,2152 s | 141,74 MiB | 99,4062 % | 33/33 |
| Además, una unidad de generación de código para Flate | 6,0710 s | 5,1942 s | 141,35 MiB | 99,4062 % | 33/33 |

En [las seis tandas](lectura-1.0/codecs/tandas.csv) de Arena, `v2` es el original, `base` es la versión completa y `nuevo` añade el experimento de compilación con una unidad para `zlib-rs` y `scan-inflate`. Se usaron [los mismos 46 PDF y ocho referencias](lectura-1.0/codecs/huellas.txt) con semilla 836952754. Las salidas de las 270 sesiones y la navegación coinciden entre los tres binarios. La diferencia de 48 ms (−0,78 %) entre el primero y el segundo queda dentro de la variación de las tandas. La versión completa fue más rápida que la original en cuatro tandas y más lenta en dos. Los datos no demuestran una aceleración generalizable en Arena. Se conservan seis avisos superiores al 5 % y el perfil de compilación habitual.

### Repetir la prueba de imágenes en Linux

Los dos binarios han de tener nombres distintos y proceder de compilaciones release del mismo equipo. El [generador](../checks/codec_inputs.py) requiere NumPy y Pillow con JPEG y JPEG 2000. El [comparador](../checks/measure_codecs.py) necesita Python 3.11 o posterior. Se proporcionan las [huellas de las entradas](lectura-1.0/codecs/fixtures.sha256) para comprobar si se han generado los mismos PDF. Desde la raíz del proyecto, con un directorio de salida nuevo y el binario de `aeecd5c` guardado en la ruta indicada por `ANTERIOR`, se puede ejecutar lo siguiente.

```bash
cargo build --release --locked --bin centollo-arena
salida=$(mktemp -d)
python3 checks/codec_inputs.py "$salida/pdf"
cp "$ANTERIOR" "$salida/anterior"
python3 checks/measure_codecs.py "$salida/pdf" "$salida/tiempos.csv" "$salida/anterior" target/release/centollo-arena
```

## Apertura, descompresión y recortes por franjas

[Resumen](lectura-1.0/bloques/resumen.csv) · [Sesiones](lectura-1.0/bloques/sesiones.csv) · [Apertura y zoom](lectura-1.0/bloques/latencias.csv) · [Cambios de dibujo](lectura-1.0/bloques/cambios.csv) · [Tandas](lectura-1.0/bloques/tandas.csv) · [Controles](lectura-1.0/bloques/funciones.csv) · [Huellas](lectura-1.0/bloques/huellas.txt)

En el i9-14900K, las seis tandas de la compilación local con PGO, ThinLTO y CPU nativa tardaron entre **5,694 y 5,955 s**. La suma de medianas del proceso fue de **5,8285 s**. La compilación habitual pasó de 6,6085 a 6,1540 s (−6,88 %). Mejoró en 9 de las 15 sesiones por tiempo total y en 7 por dibujo. La apertura aporta 366 ms del ahorro global.

| Medida | Commit `674fd94` | Portátil | Local para i9-14900K |
| --- | ---: | ---: | ---: |
| Proceso completo | 6,6085 s | 6,1540 s | 5,8285 s |
| Apertura | 1,0576 s | 0,6914 s | 0,6463 s |
| Dibujo | 5,3742 s | 5,2687 s | 4,9936 s |
| CPU | 72,938 s | 74,050 s | 72,342 s |
| Máximo RSS | 147,18 MiB | 141,55 MiB | 141,61 MiB |
| Fidelidad de ocho referencias | 99,4062 % | 99,4062 % | 99,4062 % |
| Conformidad | 33/33 | 33/33 | 33/33 |
| Desplazamiento | 2,715 ms | 2,725 ms | 2,475 ms |
| Zoom a 4.000 px | 19,875 ms | 17,290 ms | 16,855 ms |
| Interactividad | 90,16 % | 91,13 % | 92,56 % |

### Dónde cambia el tiempo

- **Gigapixel.** La copia directa a la instantánea sellada de Linux reduce la apertura de 557,15 a 265,09 ms. Con más segmentos en paralelo y búferes de salida que crecen según la demanda, el dibujo baja de 1,531 a 1,447 s. El proceso pasa de 2,195 a 1,839 s. La copia densa sigue ocupando unos 2,5 GiB adicionales en el sistema, fuera del RSS medido.
- **Cebolla.** Las franjas se comunican los límites de recorte en lotes de 16 capas. Cada franja empieza a trabajar al recibir el primer lote. El dibujo baja de 549,44 a 452,24 ms (−17,69 %). La CPU sube un 8,89 %.
- **Abismo.** El RSS mediano baja de 114,38 a 101,23 MiB y la CPU de 3,269 a 3,210 s. El dibujo pasa de 679,43 a 668,20 ms. Con la apertura incluida, el proceso pasa de 722,0 a 731,5 ms.
- **Infinito.** El lector convierte las filas del índice según llegan. En la primera página el RSS mediano baja de 83,64 a 59,23 MiB. Mejoran los tres tiempos de proceso. Los tres tiempos de dibujo empeoran, incluido el recorrido del árbol.

El control de regresiones registra [diez avisos por encima del 5 %](lectura-1.0/bloques/alertas.txt) al comparar la versión portátil con la inicial. Los de tiempo total corresponden a Malla, Babel y Oráculo. Las alertas de CPU se refieren a Fractal y Cebolla. Se mantienen los cinco avisos de dibujo de Babel, Oráculo y las tres sesiones de Infinito.

### Fidelidad, zoom y límites

Las 15 imágenes y las salidas de navegación coinciden entre los tres binarios. La [segunda semilla](lectura-1.0/bloques/semilla.csv) también conserva los píxeles de las 15 sesiones entre el commit anterior y el perfil portátil. En [48 pares alternados por resolución](lectura-1.0/bloques/zoom.csv), el zoom a 1.000 px baja de 5,542 a 5,356 ms y a 4.000 px de 18,344 a 18,042 ms. En las cuatro pasadas de 1.000 páginas se repitieron exactamente las 1.000 imágenes. En las páginas 2 a 1.000, la mediana conjunta por versión pasa de 2,681 a 2,709 ms y el percentil 95 de 3,105 a 3,670 ms.

Con diez CPU, las altas de hilos pasan de [2.283](lectura-1.0/bloques/trazas-antes.csv) a [2.006](lectura-1.0/bloques/trazas.csv). Con 32 CPU pasan de [4.263](lectura-1.0/bloques/trazas-32-antes.csv) a [4.272](lectura-1.0/bloques/trazas-32.csv). En los dos casos las salidas coinciden con las altas y el pico simultáneo se mantiene dentro del límite en las 15 sesiones. Las trazas y el [muestreo](lectura-1.0/bloques/workers.csv) se tomaron aparte.

### Método

Linux x86-64, Intel Core i9-14900K, 32 CPU lógicas, Rust 1.97.0 y PDF Arena `e1f43df`, 21 de diciembre de 2026. El perfil portátil usa el modo release habitual. Las columnas `v2`, `base` y `nuevo` de la primera comparación corresponden al commit `674fd94`, al candidato portátil y al compilado para este procesador. Se ejecutaron los seis órdenes posibles. El tiempo total suma las medianas de cada sesión. El máximo RSS es el pico de las 90 sesiones de cada binario. El entrenamiento PGO utilizó la semilla `612009284` con Gigapixel a 12.000 × 12.000. La evaluación utilizó `836952754` y el documento completo. Los 46 PDF y las ocho referencias tienen las mismas huellas que en la ronda anterior. El perfil local requiere las instrucciones del procesador de compilación.

### Compilación con instrucciones estándar de x86-64

[Resumen de compilación](lectura-1.0/bloques/portable/resumen.csv) · [Tandas](lectura-1.0/bloques/portable/tandas.csv) · [Sesiones](lectura-1.0/bloques/portable/sesiones.csv) · [Huellas](lectura-1.0/bloques/portable/huellas.txt)

En una segunda serie de 270 ejecuciones se comparó el mismo código con tres configuraciones sin especializarlo para el i9. Cada fila suma las medianas de las 15 sesiones. Se alternaron los seis órdenes, con la misma semilla de evaluación y el mismo perfil de entrenamiento para PGO.

| Perfil | Proceso | Dibujo | Pico RSS | Tandas por debajo de 6 s |
| --- | ---: | ---: | ---: | ---: |
| Release habitual (`v2`) | 6,1025 s | 5,2680 s | 141,28 MiB | 0/6 |
| ThinLTO y una unidad de generación de código (`base`) | 6,0105 s | 5,1618 s | 142,02 MiB | 3/6 |
| ThinLTO y una unidad con PGO (`nuevo`) | 6,1370 s | 5,2672 s | 141,53 MiB | 1/6 |

ThinLTO sin PGO ahorró 92 ms frente a la compilación habitual en esta serie. Las tres configuraciones conservaron la fidelidad y la conformidad. Se mantiene la configuración predeterminada. El resultado de 5,8285 s corresponde exclusivamente al binario local de la primera serie.

### Pares de control

En [130 parejas adicionales](lectura-1.0/bloques/pares.csv) se alternó el orden de los binarios del commit anterior y del candidato portátil. Se comprobaron los píxeles de las 260 salidas. Se usaron 30 pares para Babel y Oráculo y diez para cada una de las otras siete sesiones. El cronómetro de proceso incluye el arranque y la salida del ejecutable. Estas pruebas sirven para contrastar los avisos de Arena y se presentan por separado.

- Malla repite la regresión de proceso, de 331,11 a 359,85 ms (+8,68 %). El dibujo pasa de 296,30 a 330,20 ms y la CPU de 2,872 a 3,390 s.
- En Babel el proceso pasa de 42,22 a 44,28 ms (+4,89 %) y en Oráculo de 103,42 a 105,90 ms (+2,40 %). En ambos casos la diferencia queda por debajo del umbral del 5 % en esta repetición.
- Cebolla conserva la mejora en tiempo de proceso (547,73 a 466,46 ms) con más CPU. En Abismo se repite el ahorro de memoria. El tiempo de proceso aumenta un 0,78 %.
- Las tres páginas de Infinito mejoran en proceso. El dibujo de la página 982.335 sigue por encima del umbral (+5,55 %). El aumento de CPU de Fractal queda en el 0,36 %.

Se conservan los diez avisos originales para poder contrastarlos con otras máquinas y compilaciones.

## Reutilización de hilos y descompresión de contenido

[Resumen](lectura-1.0/hilos/resumen.csv) · [Sesiones](lectura-1.0/hilos/sesiones.csv) · [Cambios de dibujo](lectura-1.0/hilos/cambios.csv) · [Latencias](lectura-1.0/hilos/latencias.csv) · [Tandas](lectura-1.0/hilos/tandas.csv) · [Huellas](lectura-1.0/hilos/huellas.txt) · [Funciones](lectura-1.0/hilos/funciones.csv)

En la misma máquina, el proceso de las 15 sesiones pasa de **6,8630 a 6,5385 s** en el perfil portátil. La suma de medianas baja un 4,73 % y el dibujo un 5,76 %. Mejoran 11 sesiones por tiempo de proceso y 12 por dibujo. Las seis tandas portátiles duran entre 6,496 y 6,605 s. La compilación local con PGO, ThinLTO y CPU nativa llega a 6,380 s. Todas las imágenes coinciden entre los tres binarios.

| Medida | Commit `89e0ff3` | Portátil | Local para i9-14900K |
| --- | ---: | ---: | ---: |
| Proceso completo | 6,8630 s | 6,5385 s | 6,3800 s |
| Dibujo | 5,628 s | 5,304 s | 5,142 s |
| CPU | 71,825 s | 71,719 s | 70,630 s |
| Máximo RSS | 146,71 MiB | 147,29 MiB | 146,69 MiB |
| Fidelidad de ocho referencias | 99,4062 % | 99,4062 % | 99,4062 % |
| Conformidad | 33/33 | 33/33 | 33/33 |
| Desplazamiento | 2,790 ms | 2,725 ms | 2,425 ms |
| Zoom a 4.000 px | 17,750 ms | 19,090 ms | 15,850 ms |
| Interactividad | 89,27 % | 90,93 % | 93,55 % |

En **Abismo**, el tiempo de dibujo pasa de 878,95 a 663,25 ms (−24,54 %). En [ocho parejas adicionales](lectura-1.0/hilos/pares.csv) pasa de 874,80 a 676,61 ms. La mejora tiene coste. En Arena, la CPU de esta sesión pasa de 2,407 a 3,192 s (+32,61 %) y la mediana de RSS de 67,15 a 114,90 MiB (+71,10 %). Son los dos [avisos superiores al 5 %](lectura-1.0/hilos/alertas.txt). Gigapixel sigue determinando el máximo RSS del conjunto y necesita además unos 2,5 GiB para la instantánea del archivo denso.

El intérprete reutiliza hilos durante la lectura de un flujo y conserva el orden de las operaciones. En flujos grandes compatibles con Flate puede descomprimir varios segmentos a la vez mientras empieza a dibujar. Si faltan recursos o no puede validar la división en segmentos, continúa por la vía secuencial. En [seis parejas con diez CPU](lectura-1.0/hilos/pares-10.csv), sin expansión paralela, la mediana de dibujo de Abismo baja de 829,46 a 806,29 ms y la de RSS de 66,56 a 64,99 MiB.

### Creación de hilos con diez CPU

| Sesión | Altas anteriores | Altas actuales | Máximo simultáneo actual |
| --- | ---: | ---: | ---: |
| Abismo | 5261 | 12 | 10 |
| Ovillo | 304 | 19 | 10 |
| Cebolla | 997 | 673 | 9 |
| Total de altas y máximo de las 15 sesiones | 8.141 | 2.283 | 10 |

La [traza anterior](lectura-1.0/hilos/trazas-antes.csv) corresponde al mismo binario e idénticas entradas de la ronda previa. La [traza actual](lectura-1.0/hilos/trazas.csv) registra un 71,96 % menos de altas. El máximo simultáneo incluye el hilo principal y respeta el límite en las 15 sesiones, tanto con [diez CPU](lectura-1.0/hilos/workers.csv) como con [32 CPU](lectura-1.0/hilos/trazas-32.csv). Con 32 CPU, Abismo crea 20 hilos y usa hasta 18 simultáneos. Cada alta tiene su salida registrada.

### Zoom y fidelidad

En Arena el zoom portátil a 4.000 px tarda 1,34 ms más que antes. En [48 pares alternados por resolución](lectura-1.0/hilos/zoom.csv) la diferencia se reduce a 0,12 ms (18,474 frente a 18,598 ms). A 1.000 px la mediana pasa de 5,765 a 5,298 ms. Estas repeticiones no permiten dar por resuelta la variación a 4.000 px.

Las 15 imágenes de la [segunda semilla](lectura-1.0/hilos/semilla.csv) coinciden píxel a píxel entre el binario anterior y el portátil. Esta comprobación mide la estabilidad entre revisiones. La cifra de fidelidad de la tabla procede de las ocho referencias independientes de Arena.

### Condiciones de medida

Medición del 21 de diciembre de 2026 con PDF Arena `e1f43df`, semilla `836952754`, en Linux x86-64 sobre un Intel Core i9-14900K con Rust 1.97.0. Las columnas internas `v2`, `base` y `nuevo` identifican el commit `89e0ff3`, el candidato portátil con el perfil release habitual y el candidato local. Los ejecutables se alternaron en los seis órdenes posibles. El RSS máximo es el pico de las 90 sesiones de cada binario. Para entrenar PGO se usó la semilla `612009284`, con Gigapixel reducido a 12.000 × 12.000 píxeles. El entrenamiento quedó fuera de las medidas.

## Algoritmos, fidelidad y memoria frente a 23b7abd

[Resumen](lectura-1.0/tres/resumen.csv) · [Sesiones](lectura-1.0/tres/sesiones.csv) · [Cambios de dibujo](lectura-1.0/tres/cambios.csv) · [Rondas](lectura-1.0/tres/tandas.csv) · [Latencias](lectura-1.0/tres/latencias.csv) · [Funciones](lectura-1.0/tres/funciones.csv) · [Huellas](lectura-1.0/tres/huellas.txt) · [Avisos](lectura-1.0/tres/alertas.txt)

En la misma máquina, la suma de medianas de las 15 sesiones pasa de **7,1985 s a 6,8915 s** con la compilación portátil. El tiempo de proceso baja un 4,26 %, el de dibujo un 5,41 % y el de CPU un 3,27 %. Mejoran 9 sesiones por tiempo de proceso y 8 por dibujo. Las seis tandas portátiles duran entre 6,779 y 7,021 s. La compilación específica del i9-14900K llega a 6,5660 s.

| Medida | Commit `23b7abd` | Portátil | Local para i9-14900K |
| --- | ---: | ---: | ---: |
| Proceso completo | 7,1985 s | 6,8915 s | 6,5660 s |
| Dibujo | 5,973 s | 5,650 s | 5,352 s |
| CPU | 74,862 s | 72,411 s | 70,305 s |
| Máximo RSS | 146,77 MiB | 147,00 MiB | 146,98 MiB |
| Fidelidad de ocho referencias | 99,3648 % | 99,4062 % | 99,4062 % |
| Conformidad | 33/33 | 33/33 | 33/33 |
| Cambio de página | 2,725 ms | 2,795 ms | 2,500 ms |
| Zoom a 4.000 px | 26,995 ms | 17,950 ms | 17,965 ms |
| Interactividad | 86,55 % | 89,43 % | 90,33 % |

| Dibujo | Commit | Portátil | Local | Cambio portátil |
| --- | ---: | ---: | ---: | ---: |
| Gigapixel | 1,520 s | 1,541 s | 1,458 s | 1,41 % |
| Malla | 0,525 s | 0,311 s | 0,281 s | -40,67 % |
| Ovillo | 0,398 s | 0,305 s | 0,302 s | -23,47 % |
| Cebolla | 0,569 s | 0,542 s | 0,533 s | -4,68 % |
| Infinito · 999.999 | 0,227 s | 0,242 s | 0,223 s | 6,70 % |
| Babel | 0,072 s | 0,066 s | 0,063 s | -8,97 % |
| Abismo | 0,874 s | 0,883 s | 0,835 s | 1,08 % |
| Enigma | 0,514 s | 0,525 s | 0,524 s | 2,11 % |

Medición del 21 de diciembre de 2026 con PDF Arena `e1f43df`, semilla `836952754`, en Linux x86-64 sobre un Intel Core i9-14900K con Rust 1.97.0. Las columnas internas `v2`, `base` y `nuevo` corresponden al commit `23b7abd`, el candidato portátil con el perfil release habitual y el mismo código con PGO, ThinLTO y CPU nativa. El perfil se entrenó con una revisión previa del candidato, semilla `612009284` y una reducción adicional de Gigapixel a partir de 12.000 × 12.000 px. Los ejecutables se alternaron en los seis órdenes posibles. El RSS máximo es el pico de las 90 sesiones de cada binario. La copia privada de Gigapixel ocupa además unos 2,5 GiB en el sistema.

Las 15 imágenes son reproducibles entre rondas y coinciden entre los dos perfiles nuevos. Trece mantienen los píxeles de la revisión anterior. Las dos huellas corregidas están en el manifiesto de imágenes del motor. El error RGB medio de Ovillo baja de 0,659 a 0,606 al integrar los tramos entre cruces de píxel. Malla mantiene la cuadrícula de las máscaras alineadas y reutiliza el sombreado previo a la composición. Arena no puntúa esta escena en fidelidad. Una [referencia separada](lectura-1.0/tres/malla.csv) por interpolación baricéntrica en doble precisión y mezcla de tono, sobre los 999.661 píxeles cubiertos por ambas mallas a 1.000 px, reduce el error medio de 0,121821 a 0,000555 y el máximo de 155 a 1 por canal. Las 339 muestras restantes quedan fuera de ese control.

En Infinito, página 999.999, las seis rondas dan dos avisos superiores al 5 % en dibujo (+6,70 %) y CPU (+6,79 %). Los [24 pares adicionales](lectura-1.0/tres/infinito.csv) no reproducen esa diferencia. El dibujo pasa de 236,06 a 231,97 ms, la CPU de 2,363 a 2,380 s y el RSS de 116,42 a 108,50 MiB. Se conservan ambos resultados. Los otros doce pares corresponden a la página 982.335.

En [122 pares de control](lectura-1.0/tres/pares.csv), Babel con zoom varía de 63,86 a 65,77 ms de dibujo (+3,0 %), por debajo del umbral de aviso. En la primera página de Babel baja de 54,80 a 38,21 ms. Fractal pasa de 46,21 a 46,39 MiB de RSS en doce pares. Gigapixel sigue siendo el mayor coste. En seis pares da 1,498 frente a 1,513 s. La mejora global procede sobre todo de Malla y Ovillo.

El zoom a 4.000 px conserva la misma imagen y pasa de 26,995 a 17,950 ms. La mediana de desplazamiento de Arena sube de 2,725 a 2,795 ms. En la prueba con afinidad para diez CPU, el [registro de altas y bajas](lectura-1.0/tres/trazas.csv) y el [muestreo](lectura-1.0/tres/workers.csv) coinciden en el máximo. La traza muestra 8.141 altas y el mismo número de salidas. El máximo simultáneo fue diez contando el hilo inicial. Se contabiliza desde la petición de creación hasta la llamada de salida. El resultado depende de la carga y no demuestra un límite universal. Solo Abismo crea 5.261 hilos a lo largo de su ejecución.

La [segunda semilla](lectura-1.0/tres/semilla.csv) produce imágenes idénticas entre ambos perfiles nuevos en las 15 sesiones. Las columnas `sha256_antes` y `sha256_despues` se refieren aquí a portátil y local. Abismo y Ovillo cambian respecto a la semilla de evaluación. En [tres tamaños adicionales](lectura-1.0/tres/cobertura.csv), las imágenes de Malla y Ovillo coinciden con una y ocho CPU, también con el perfil local a ocho CPU. Se comprobaron además [15 combinaciones de tamaño y página](lectura-1.0/tres/tamanos.csv) de Enigma, Abismo e Infinito frente al commit anterior.

La [guía de memoria](../docs/rendimiento.md) explica las reservas compartidas, la copia de apertura y los límites. Se puede repetir la traza en Linux con diez CPU disponibles, Python y `strace`, desde la raíz de la biblioteca.

```bash
python3 checks/thread_trace.py arena/nativo/imagenes.csv "$ARENA/out" target/release/centollo-arena hilos.csv
```

## Abismo, Enigma e Infinito

[Resumen](lectura-1.0/prioridades/resumen.csv) · [Sesiones](lectura-1.0/prioridades/sesiones.csv) · [Diferencias](lectura-1.0/prioridades/cambios.csv) · [Rondas](lectura-1.0/prioridades/tandas.csv) · [Latencias](lectura-1.0/prioridades/latencias.csv) · [Funciones](lectura-1.0/prioridades/funciones.csv) · [Huellas](lectura-1.0/prioridades/huellas.txt)

La versión portátil tarda **7,3230 s** frente a los **8,6655 s** del commit `775d4ef`. La duración del proceso baja un 15,49 %, el dibujo un 17,91 % y el tiempo de CPU un 19,79 %. De las 15 sesiones, mejora en 8 por tiempo total y en 9 por tiempo de dibujo. Las seis tandas individuales quedan entre 7,242 y 7,422 s. El perfil local para el i9-14900K tarda 7,1125 s.

| Medida | Commit `775d4ef` | Portátil | Local para i9-14900K |
| --- | ---: | ---: | ---: |
| Proceso completo | 8,6655 s | 7,3230 s | 7,1125 s |
| Dibujo | 7,287 s | 5,981 s | 5,785 s |
| CPU | 94,761 s | 76,008 s | 74,041 s |
| Máximo RSS | 147,1 MiB | 146,4 MiB | 146,3 MiB |
| Fidelidad | 99,36 % | 99,36 % | 99,36 % |
| Conformidad | 33/33 | 33/33 | 33/33 |
| Desplazamiento | 2,705 ms | 2,835 ms | 2,635 ms |
| Zoom a 4.000 px | 26,560 ms | 26,990 ms | 25,715 ms |
| Interactividad | 84,15 % | 86,05 % | 87,27 % |

| Dibujo | Commit | Portátil | Local | Ahorro portátil |
| --- | ---: | ---: | ---: | ---: |
| Abismo | 1,305 s | 0,894 s | 0,863 s | 31,52 % |
| Enigma | 1,146 s | 0,521 s | 0,533 s | 54,50 % |
| Infinito · 1 | 0,117 s | 0,118 s | 0,109 s | -0,28 % |
| Infinito · 982.335 | 0,437 s | 0,291 s | 0,288 s | 33,22 % |
| Infinito · 999.999 | 0,415 s | 0,267 s | 0,268 s | 35,81 % |

El tiempo de dibujo de Infinito incluye la localización de la página después de abrir el archivo. En la página 999.999 el proceso completo baja de 597,5 a 438,0 ms. La CPU de Abismo sube de 2,451 a 2,498 s. En el recorrido de interactividad el zoom a 4.000 px sube de 26,560 a 26,990 ms en la versión portátil. La mayor mejora se aprecia al mostrar la página gigante, que pasa de 1.310,35 a 888,31 ms. La instantánea sellada de Gigapixel sigue necesitando unos 2,5 GiB de memoria del sistema adicionales al RSS del proceso.

Se repitieron los seis órdenes de los tres ejecutables de Centollo 1.0.0 con PDF Arena `e1f43df`, semilla `836952754`, en Linux x86-64 sobre el mismo Intel Core i9-14900K y Rust 1.97.0. Las columnas internas `v2`, `base` y `nuevo` identifican el commit `775d4ef`, la nueva compilación portátil y la compilación local con PGO, ThinLTO y CPU nativa. El entrenamiento usó las mismas familias de escenas, semilla `612009284` y una imagen adicional de 12.000 × 12.000 píxeles. Se mantuvo el perfil PGO del primer candidato durante la mejora posterior de las curvas. El total suma las medianas de cada sesión. El máximo RSS corresponde al mayor valor observado.

Los tres binarios producen imágenes idénticas en las 15 sesiones y los recorridos de interactividad. La fidelidad usa las ocho referencias independientes de Arena. Se comprobaron también [otros tamaños](lectura-1.0/prioridades/tamanos.csv) y [otra semilla](lectura-1.0/prioridades/semilla.csv) entre el commit y la nueva compilación portátil. Los cambios se explican en la [guía de rendimiento](../docs/rendimiento.md#flujos-de-dibujo-e-índices-grandes).

Los dos avisos del umbral del 5 % corresponden a la página 2 de Babel con zoom. En Arena, el dibujo subió de 77,983 a 86,975 ms y el proceso de 76,5 a 84,5 ms. La diferencia no se reprodujo al aislar esa página. En 48 pares con orden alterno, las medianas de dibujo fueron 62,930 y 62,705 ms. La versión portátil ganó 23 pares y la mediana de las diferencias por pareja fue de +0,083 ms. En 16 pares de Ovillo el dibujo bajó de 400,997 a 371,548 ms. Abismo alcanzó 920,433 ms en seis pares adicionales, por lo que su margen frente al objetivo de 900 ms sigue siendo pequeño.

[Avisos de regresión](lectura-1.0/prioridades/alertas.txt) · [Comprobaciones por parejas](lectura-1.0/prioridades/pares.csv)

```sh
csv=arena/lectura-1.0/prioridades/sesiones.csv
python3 -B checks/regressions.py "$csv" "$csv" --before 775d4ef --after Portátil
```

## Imágenes grandes y navegación

[Resumen](lectura-1.0/flujo/resumen.csv) · [Sesiones](lectura-1.0/flujo/sesiones.csv) · [Cambios de dibujo](lectura-1.0/flujo/cambios.csv) · [Tandas](lectura-1.0/flujo/tandas.csv) · [Latencias](lectura-1.0/flujo/latencias.csv) · [Funciones](lectura-1.0/flujo/funciones.csv) · [Huellas](lectura-1.0/flujo/huellas.txt)

En la segunda medición, el motor solapa la descompresión y la reparación de bloques de imágenes grandes, aplaza la reserva de submuestras cuando el rasterizador usa intervalos y simplifica el cálculo de límites de triángulos. La compilación portátil reduce un **10,24 %** el tiempo de proceso y un **11,03 %** el de dibujo respecto a `6e51e59`. Gigapixel aporta 897 ms de los 898 ms ahorrados en dibujo. De las 15 sesiones, mejora en 9 por tiempo de proceso y en 7 por tiempo de dibujo.

| Medida | Commit `6e51e59` | Portátil | Local para i9-14900K |
| --- | ---: | ---: | ---: |
| Proceso completo | 9,5635 s | 8,5840 s | 8,3305 s |
| Dibujo | 8,142 s | 7,243 s | 6,940 s |
| Dibujo de Gigapixel | 2,428 s | 1,531 s | 1,473 s |
| CPU | 98,660 s | 94,894 s | 92,890 s |
| Máximo RSS | 146,9 MiB | 146,8 MiB | 147,1 MiB |
| Fidelidad | 99,36 % | 99,36 % | 99,36 % |
| Conformidad | 33/33 | 33/33 | 33/33 |
| Desplazamiento | 3,260 ms | 2,730 ms | 2,565 ms |
| Zoom a 4.000 px | 27,01 ms | 25,26 ms | 25,71 ms |
| Interactividad | 82,70 % | 84,50 % | 85,22 % |

Se repitieron los seis órdenes de los tres ejecutables en el mismo i9-14900K y con el corpus y el método de la primera comparación. Las posiciones `v2`, `base` y `nuevo` de las tandas y las huellas corresponden a `6e51e59`, Portátil y Local. El commit y la variante portátil se compilaron con el perfil `release`. La local añade PGO, ThinLTO, una unidad de generación de código e instrucciones nativas de este procesador. El entrenamiento de PGO usó las mismas familias de escenas, semilla 612009284 y una imagen adicional de 12.000 × 12.000 píxeles. La evaluación usó la semilla 836952754.

Las tres compilaciones coinciden byte a byte en las 15 sesiones y en interactividad. En cuatro recorridos de 1.000 páginas de Pergamino también coinciden las imágenes del commit y la versión portátil. La mediana de dibujo tras la primera página bajó de 3,307 a 2,687 ms. El RSS del proceso excluye hasta unos 2,5 GiB de memoria del sistema para la instantánea sellada de Gigapixel.

El control de regresiones detectó cuatro avisos superiores al 5 % en proceso y dibujo de Babel y Guiones. Se repitió cada sesión corta 32 veces por binario alternando el orden. Las medianas de dibujo de Babel pasaron de 45,013 a 44,740 ms y las de Guiones de 48,202 a 47,779 ms. La segunda página de Babel pasó de 62,730 a 62,973 ms. No se reprodujeron los aumentos en esta comprobación. Se conservan las alertas de las seis rondas.

[Avisos de regresión](lectura-1.0/flujo/alertas.txt) · [Comprobación de sesiones cortas](lectura-1.0/flujo/cortas.csv)

```sh
csv=arena/lectura-1.0/flujo/sesiones.csv
python3 -B checks/regressions.py "$csv" "$csv" --before 6e51e59 --after Portátil
```

## Primera comparación con 0.2.0

[Resumen](lectura-1.0/resumen.csv) · [Sesiones](lectura-1.0/sesiones.csv) · [Cambios de dibujo](lectura-1.0/cambios.csv) · [Seis rondas](lectura-1.0/tandas.csv) · [Latencias](lectura-1.0/latencias.csv) · [Conformidad](lectura-1.0/funciones.csv)

Se ha usado el corpus de [PDF Arena e1f43df](https://github.com/devruso-php-caca/pdf-arena/tree/e1f43dff9cd781d5fe7a87b93b43c2d73a4a7dce) con semilla 836952754. Las mediciones son locales, en Linux x86-64 sobre un Intel Core i9-14900K con 32 CPU lógicas, Rust 1.97.0 y perfil de compilación `release`. Se ejecutaron las 15 sesiones de 1.000 px en los seis órdenes de los tres binarios. La columna `Anterior` identifica el commit `66575ac` y `Actual` la compilación optimizada. [Huellas de entradas, referencias y binarios](lectura-1.0/huellas.txt).

| Versión | Proceso | Dibujo | CPU | Máximo RSS | Fidelidad | Funciones | Interactividad | Desplazamiento |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.2.0 | 11,221 s | 9,569 s | 108,287 s | 2782,5 MiB | 75,98 % | 33/33 | 73,42 % | 3,070 ms |
| 1.0.0 de partida | 10,074 s | 8,654 s | 105,189 s | 221,7 MiB | 99,36 % | 33/33 | 80,91 % | 4,140 ms |
| 1.0.0 optimizada | 9,480 s | 8,128 s | 98,704 s | 147,6 MiB | 99,36 % | 33/33 | 82,87 % | 3,245 ms |

El tiempo de proceso es la suma de las medianas de cada sesión, con apertura y salida incluidas. El máximo RSS corresponde al mayor valor observado en las seis rondas. La instantánea sellada de Linux también ocupa memoria del sistema. Con Gigapixel puede ocupar unos 2,5 GiB fuera de la cifra de RSS.

Respecto a la compilación de partida, el tiempo de proceso baja un 5,90 %, el dibujo un 6,08 %, el tiempo de CPU un 6,17 % y el máximo de memoria residente un 33,41 %. El dibujo es más rápido en 10 de las 15 sesiones frente a la base y en 7 frente a 0.2.0. Al medir el proceso completo son 12 y 8 respectivamente.

Las imágenes de las dos compilaciones 1.0.0 coinciden byte a byte en las 15 sesiones y en los recorridos de interactividad. La fidelidad corresponde a las ocho imágenes de referencia de Arena. La [lista de alertas](lectura-1.0/alertas.txt) recoge aumentos superiores al 5 % en proceso, dibujo, CPU o memoria. Una sesión rápida puede presentar bastante variación relativa incluso con pocos milisegundos de diferencia.

Para comprobar una comparación de medianas, pasar los CSV de sesiones al [control de regresiones](../checks/regressions.py). Devuelve 1 si hay avisos y 0 cuando todas las medidas están dentro de la tolerancia.

```sh
python3 -B checks/regressions.py arena/lectura-1.0/sesiones.csv arena/lectura-1.0/sesiones.csv --before Anterior
```
