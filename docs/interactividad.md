# Interactividad en PDF Arena

Comparamos el motor de CPU de [Centollo 1.6.1](https://github.com/kudedev/centollo-pdf/commit/612d7f6015bae83fc474685efe32c67f6c781170) con la rama experimental sobre las mismas páginas. El objetivo es que un zoom a 4000 px conserve la resolución y el orden de pintura sin expandir toda la página a cuatro muestras por píxel cuando basta con resolverla por filas.

## Qué aprovechamos de otros lectores

- [Teseo](https://github.com/aintoniodev/teseo-blood/blob/2ea5947052407ccdb801c12bf2e9dfac54d09a5f/fastr/plan.blood#L1-L14) reparte la escena en bandas de 16 filas, o de 4 con sombreados caros. En las [imágenes sin giro](https://github.com/aintoniodev/teseo-blood/blob/2ea5947052407ccdb801c12bf2e9dfac54d09a5f/fastr/image_straight.blood) resuelve los ejes por separado y reutiliza muestras.
- [goPDF](https://github.com/antooro/goPDF/blob/913559afa1fb8a6ebe9f02e1b3b71757f7959706/render/page.go#L298-L365) limita la altura de las bandas según el ancho de salida y la memoria de trabajo. Usa una [cola de pintura](https://github.com/antooro/goPDF/blob/913559afa1fb8a6ebe9f02e1b3b71757f7959706/render/cola.go) y abandona el reparto cuando resulta demasiado caro.

Centollo ya repartía el dibujo vectorial. El perfil de la 1.6.1 atribuyó unos 520 ms a imágenes y 443 ms a la salida RGB en una pasada de 2018 ms por las ampliaciones. Una imagen pequeña podía exigir reservar, inicializar y recorrer las cuatro subfilas de toda la página.

La implementación en Rust intercala los tramos visibles de imagen con los rellenos y conserva las muestras comunes de cada banda. Así dos filas que usan el mismo color de origen pueden tener fondos distintos. El cálculo del reparto incluye las columnas que se van a mezclar. Si se agota el presupuesto o la composición requiere acceso a la superficie completa, se ejecutan las operaciones pendientes en orden y se continúa por la vía general. Se mantienen los límites de memoria, los controles de cancelación y las cuatro muestras.

## Cómo se mide

La [fórmula de Arena](https://github.com/devruso-php-caca/pdf-arena/blob/24d6b88cb5d860f0331591630ef2b47f406a0247/medir/interactividad.py#L272-L279) asigna el 75 % a documentos de Internet y el resto a Pergamino y Abismo. En cada prueba con documentos de Internet, [el 10 % con peor puntuación aporta la mitad de la nota](https://github.com/devruso-php-caca/pdf-arena/blob/24d6b88cb5d860f0331591630ef2b47f406a0247/medir/internet.py#L394-L407). Arena compara cada página con el lector de referencia más rápido en esa página.

La medición local utiliza Linux, un Core i9-14900K y ocho CPU lógicas, con afinidad a un hilo de cada núcleo de rendimiento. Se compilaron las dos variantes con `--release --locked` y las características predeterminadas. Se utilizó el [corpus de la revisión 24d6b88c](https://github.com/devruso-php-caca/pdf-arena/blob/24d6b88cb5d860f0331591630ef2b47f406a0247/medir/internet_corpus.json). Las pruebas sintéticas usan la semilla `525608750` y un lado de 1008 px, que se multiplica por cuatro en el zoom de Pergamino.

En tres pasadas se alternó el orden de los lectores sobre cada documento dentro de un contenedor sin red. Se usaron MuPDF, PDFium y Poppler, además de las dos variantes de Centollo. Cada tiempo total suma las medianas por página. Al pasar páginas se mantiene el documento abierto durante 24 páginas seguidas. Al abrir se añade el coste de apertura al de dibujar la página. Cada ampliación arranca un proceso independiente. La memoria se mide por separado con el pico RSS de cada proceso en Linux.

## Resultados locales

La mediana de la nota de interactividad pasó de **82,83 % a 85,02 %**. Esta estimación aplica el cálculo de Arena con los tiempos de referencia medidos en este equipo y las páginas con consenso local. La ronda oficial utiliza otro equipo y dispone de PDFKit.

| Prueba | Tiempo 1.6.1 | Tiempo experimental | Variación | Nota 1.6.1 | Nota experimental |
|---|---:|---:|---:|---:|---:|
| Ampliar 60 páginas a 4000 px | 1,845 s | 1,339 s | −27,4 % | 67,19 % | 76,14 % |
| Pasar 576 páginas a 1000 px | 4,119 s | 3,951 s | −4,1 % | 85,56 % | 86,06 % |
| Abrir y dibujar 60 páginas a 1000 px | 0,739 s | 0,742 s | +0,3 % | 79,66 % | 78,98 % |

Las sumas incluyen todas las páginas cronometradas. Las notas usan solo las que se pudieron juzgar. La siguiente tabla recoge una pasada independiente de las 60 ampliaciones.

| Recurso | 1.6.1 | Experimental | Variación |
|---|---:|---:|---:|
| CPU acumulada | 7,59 s | 5,89 s | −22,4 % |
| Media de los picos RSS | 140,2 MiB | 111,4 MiB | −20,5 % |
| Pico RSS máximo | 271,45 MiB | 249,22 MiB | −8,2 % |

## Las seis ampliaciones investigadas

Se eligieron por su impacto en la [ronda de Arena de Centollo 1.6.0](https://github.com/devruso-php-caca/pdf-arena/blob/24d6b88cb5d860f0331591630ef2b47f406a0247/medir/internet.jsonl). Los tiempos de esta tabla corresponden a las dos compilaciones locales.

| Documento y página | 1.6.1 | Experimental | Trabajo identificado |
|---|---:|---:|---|
| `6152984`, pág. 1 | 201,7 ms | 49,3 ms | Letras con relleno y contorno. El trazo cerrado se construye con sus dos bordes. |
| `0760925`, pág. 1 | 47,2 ms | 19,8 ms | Dos imágenes interpoladas y recortes repetidos. Se muestrean solo las filas visibles. |
| `0064401`, pág. 2 | 51,6 ms | 40,7 ms | JPEG con perfil ICC y texto. El zoom comparte muestras entre filas consecutivas. |
| `7384872`, pág. 1 | 74,9 ms | 60,3 ms | Patrones y máscaras de imagen. Se omiten los tramos sin cobertura cuando no hay calado. |
| `3949439`, pág. 11 | 60,5 ms | 60,8 ms | Grupos de transparencia y gris CMYK. Se mantiene la imagen de 1.6.1. |
| `5163761`, pág. 1 | 15,7 ms | 27,9 ms | Sobreimpresión de negro en PDF/X. La conversión de color añade tiempo. |

Al sobreimprimir negro de proceso en modo 1, se consulta el perfil CMYK del destino PDF/X y se conserva la curva de la tinta negra para el resto del dibujo. En `5163761`, la proporción de bloques distintos frente a PDFium y Poppler pasó del 2,70 % y el 2,82 % al 0 % en ambos casos. Frente a MuPDF pasó del 0 % al 4,91 %. La conversión se aplica al pintar. Así se evita cargar el perfil cuando solo se selecciona la tinta o no se usa la sobreimpresión, como en la página 23 de `0840389`.

En la página 23 de `0840389` la apertura fue variable. En la ronda de tres pasadas se midieron 16,21 ms en 1.6.1 y 24,22 ms en la rama experimental. La nota incluye esos tiempos. En otras 13 repeticiones aisladas sobre el mismo equipo se midieron 16,42 ms en 1.6.1, 25,43 ms en una versión intermedia que cargaba el perfil al seleccionar la tinta y 16,74 ms en la versión final. Las tres producen los mismos píxeles en esa página.

## Dónde queda margen

De las 60 ampliaciones, 48 tardaron menos. En las 57 con consenso, el percentil 90 pasó de 65,1 a 49,7 ms. La página que más penaliza ahora el zoom local es `5612807` página 2, que combina texto, imágenes y composición. Su pico RSS subió de 223,8 a 231,7 MiB. Le siguen `4912699` página 1 y `5163325` página 1. La siguiente revisión debería medir por separado la composición y el coste de pasar de los tramos de imagen a las muestras de toda la página.

## Controles visuales y de compatibilidad

Centollo produjo las 696 imágenes de las tres pruebas. Las dos compilaciones quedaron dentro de tolerancia en las 673 con consenso local de MuPDF, PDFium y Poppler. Faltó consenso en 12 de lectura, 8 de apertura y 3 de ampliación. El [criterio visual de Arena](https://github.com/devruso-php-caca/pdf-arena/blob/24d6b88cb5d860f0331591630ef2b47f406a0247/medir/reales.py#L218-L229) requiere tres referencias de familias distintas. PDFKit no está disponible en este equipo.

Los PPM de 693 páginas coincidieron byte por byte con los de 1.6.1. En `3949072` página 13 y `4471199` página 12 la diferencia máxima por canal fue de 2 y 1 niveles sobre 255, respectivamente. El tercer cambio fue `5163761` página 1. En las tres ampliaciones sin consenso la nueva imagen queda dentro de tolerancia con PDFium y Poppler. En `3949439` página 11 y `5436004` página 1 ya ocurría en 1.6.1.

| Control local | Resultado |
|---|---:|
| Sesiones de rendimiento | 16/16 |
| Páginas corrientes | 320/320 |
| Conformidad | 99/99 |
| Estabilidad sin ASan | 127/127 |
| Mutaciones | 150/150 |
| Primeras páginas de PDF.js renderizadas | 813/813 |
| Páginas de PDF.js con consenso dentro de tolerancia | 721/721 |
| Banco ISO original | 373/379 apartados, 6 sin cobertura completa, 0 fallos |
| Banco ISO ampliado | 379/379 apartados y 123/123 obligaciones |

Las 16 sesiones de la rama experimental sumaron 3,622 s de tiempo real y 21,614 s de CPU en una ronda. Los tiempos de Pergamino quedaron por debajo del umbral de puntuación máxima en las dos versiones. En Abismo, las medianas de tres pasadas fueron 355,71 y 355,80 ms.

El banco ISO es interno y su alcance se limita a las comprobaciones implementadas en [checks/iso](../checks/iso). Las pruebas de equivalencia del rasterizador comparan la salida diferida con la inmediata, también cuando se agota el espacio a mitad del dibujo. Se comprueban los ingletes, los recortes, el orden de las operaciones, los bordes de las máscaras y el tratamiento de un perfil ICC ilegible.

## Comprobaciones de desarrollo

El reparto de hilos con descompresión compartida podía descontar también los hilos que esperaban turno. En un flujo de geometría con cuatro puestos, un grupo de tres trabajadores podía coincidir con solo dos puestos disponibles. Ahora se reserva siempre el puesto del intérprete. La prueba `streamed_geometry_matches_serial_including_mixed_content_and_budget` reproduce la aserción de la 1.6.1 en depuración y pasa con el cambio.

Con Rust 1.97.0, la prueba de funciones largas `an_analysed_function_is_kept_reduced_and_gives_the_same_pixels` agotó la pila de depuración también en la 1.6.1. La batería de integración nativa se verificó en depuración con `RUST_MIN_STACK=16777216` y en `release` con la pila predeterminada. El ajuste solo se usó al ejecutar las pruebas de depuración.
