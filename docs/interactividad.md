# Interactividad en PDF Arena

La primera ronda compara el motor de CPU de [Centollo 1.6.1](https://github.com/kudedev/centollo-pdf/commit/612d7f6015bae83fc474685efe32c67f6c781170) con la [primera revisión experimental](https://github.com/kudedev/centollo-pdf/commit/5a0c572cee8ec31528627e5ac49773c89c74bf9e). La [segunda ronda](#segunda-ronda) vuelve a medir ambas junto con las mejoras posteriores. El objetivo es que un zoom a 4000 px conserve la resolución y el orden de pintura sin expandir toda la página a cuatro muestras por píxel cuando basta con resolverla por filas.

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

## Diagnóstico tras la primera ronda

De las 60 ampliaciones, 48 tardaron menos. En las 57 con consenso, el percentil 90 pasó de 65,1 a 49,7 ms. La página que más penalizó el zoom fue `5612807` página 2, que combina texto, imágenes y composición. Su pico RSS subió de 223,8 a 231,7 MiB. Le siguieron `4912699` página 1 y `5163325` página 1. En la segunda ronda se examinó por separado la composición y el coste de pasar de los tramos de imagen a las muestras de toda la página.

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

## Segunda ronda

Se repitió la medición con tres compilaciones de Centollo en el mismo equipo, alternando su orden junto con MuPDF, PDFium y Poppler. Para comparar las dos revisiones experimentales se usa el valor de `5a0c572` de esta ronda. Los tiempos absolutos y los de las referencias cambian entre ejecuciones.

| Interactividad local | 1.6.1 | `5a0c572` | Segunda revisión |
|---|---:|---:|---:|
| **Nota global estimada** | **80,93 %** | **83,33 %** | **84,06 %** |
| Ampliar | 62,57 % | 71,06 % | 72,56 % |
| Abrir | 78,82 % | 79,21 % | 80,38 % |
| Pasar páginas | 84,20 % | 84,80 % | 85,65 % |

El cálculo principal toma la mediana de los tres tiempos de cada página y lector. Con esas medianas se calcula la nota de Internet y se combina con cada una de las tres mediciones de Pergamino y Abismo. La tabla muestra la mediana de esas tres notas globales. Como control adicional, si se puntúa cada vuelta completa por separado, la segunda revisión gana 0,70, 0,91 y 0,45 puntos porcentuales frente a `5a0c572`.

| Suma de medianas por página | 1.6.1 | `5a0c572` | Segunda revisión | Cambio frente a `5a0c572` |
|---|---:|---:|---:|---:|
| Ampliar 60 páginas | 2,198 s | 1,635 s | 1,590 s | −2,74 % |
| Abrir 60 documentos | 0,774 s | 0,754 s | 0,737 s | −2,32 % |
| Pasar 576 páginas | 4,447 s | 4,251 s | 4,181 s | −1,64 % |
| **Total de 696 páginas** | **7,418 s** | **6,640 s** | **6,508 s** | **−1,99 %** |

En apertura, `6347395` página 1 pasó de 20,41 a 2,85 ms. Este caso por sí solo explica casi todo el ahorro de tiempo del grupo. Al pasar páginas, `0064966` página 14 bajó de 27,82 a 21,26 ms, mientras que `0760840` página 18 pasó de 29,15 a 29,38 ms. El percentil 90 de las 564 páginas con consenso bajó de 13,27 a 12,83 ms.

### Cambios a partir de los perfiles

- **Fuentes.** Al abrir `6347395` se encontraban tres mapas ToUnicode con un intervalo de 65.536 códigos cada uno. El lector conserva el primer intervalo largo de una unidad UTF-16 cuando el mapa está vacío y resuelve cada carácter al consultarlo. Las excepciones posteriores tienen prioridad. Las fuentes simples y de sustitución siguen recibiendo el mapa completo.
- **Transparencias.** Al cerrar un grupo con cuatro muestras verticales, una opacidad común permite calcular la media de los colores directamente. Con opacidades distintas se conserva la media ponderada. Una máscara alineada sin interpolación ni color de fondo premultiplicado se copia o se repite por bloques enteros.
- **Dibujo y sobreimpresión.** En los tramos con mezcla Multiply solo los extremos fraccionarios necesitan calcular la cobertura. Se mantiene la conversión de color de PDF/X. Los tramos grises largos se rellenan por bytes.
- **Escaneos.** Las filas de gris de ocho bits con una o dos muestras por celda y las filas RGB sin reducción horizontal pueden pasar directamente a RGBA. Se conservan el redondeo y la inversión de Decode. Las filas que cruzan bloques y las conversiones de color complejas mantienen la suma por áreas.
- **Memoria y salida.** Una imagen opaca que sustituye toda la superficie puede descartar el dibujo pendiente y guardar una fila por píxel hasta que haga falta expandirla. En páginas grandes, el presupuesto interno de tramos deja margen para las filas y sus índices además de los cuatro bytes de cada muestra RGBA. Sigue acotado por la memoria disponible de la superficie. La salida en paralelo también puede recuperar puestos ocupados por analizadores inactivos.

Las 696 imágenes PPM coincidieron byte por byte con las de `5a0c572`, incluidas las 23 sin consenso. Se mantuvieron los 673 aciertos en las páginas con consenso y los resultados de páginas corrientes, conformidad, estabilidad, mutaciones y PDF.js de la primera ronda. El banco ISO original mantuvo seis apartados sin cobertura completa y cero fallos. El ampliado volvió a cubrir 379/379 apartados y 123/123 obligaciones.

### Ampliaciones que motivaron esta ronda

Se eligieron por su puntuación en la primera ronda. Los tiempos se expresan en milisegundos. La variación de la última columna toma como referencia `5a0c572`.

| Documento y página | 1.6.1 | `5a0c572` | Segunda revisión | Variación |
|---|---:|---:|---:|---:|
| `5612807`, pág. 2 | 71,77 | 77,10 | 72,09 | −6,5 % |
| `4912699`, pág. 1 | 56,63 | 42,06 | 39,86 | −5,2 % |
| `5163325`, pág. 1 | 59,40 | 57,81 | 36,83 | −36,3 % |
| `0297821`, pág. 1 | 30,98 | 32,78 | 31,46 | −4,0 % |
| `7132852`, pág. 1 | 123,56 | 122,56 | 115,80 | −5,5 % |
| `7719563`, pág. 2 | 61,42 | 56,94 | 56,62 | −0,6 % |

De las 60 ampliaciones, 38 fueron más rápidas. En `5163325` el pico RSS bajó de 181,4 a 117,2 MiB. En `7719563` los tiempos oscilaron en las dos direcciones y la diferencia entre medianas fue pequeña. La página PDF/X `5163761` pasó de 27,55 a 26,70 ms, aún por encima de los 17,66 ms de 1.6.1 con la sobreimpresión anterior.

| Recurso en las 60 ampliaciones, pasada independiente | 1.6.1 | `5a0c572` | Segunda revisión |
|---|---:|---:|---:|
| CPU acumulada | 7,44 s | 5,77 s | 5,62 s |
| Media de los picos RSS | 140,31 MiB | 111,18 MiB | 109,83 MiB |
| Pico RSS máximo | 276,22 MiB | 248,72 MiB | 249,76 MiB |

### Sesiones y variabilidad

En una pasada de las 16 sesiones de rendimiento, ambas revisiones completaron las 16 y produjeron archivos PPM idénticos. El tiempo total pasó de 3,755 a 3,706 s y la CPU acumulada de 22,214 a 21,874 s. Esta medición es independiente de la nota de interactividad.

Se repitieron de forma aislada las páginas con mayores retrocesos de zoom y la prueba sintética de Abismo. Se alternó el orden de las compilaciones. La nota global conserva los valores de la ronda completa.

| Caso | Ronda completa en ms, anterior → nueva | Repetición aislada en ms, anterior → nueva | Pasadas aisladas |
|---|---:|---:|---:|
| Abismo | 394,50 → 432,51 | 361,21 → 362,75 | 12 |
| `3078910`, pág. 1 | 100,07 → 111,93 | 76,7 → 76,5 | 15 |
| `6347408`, pág. 1 | 22,16 → 25,13 | 20,2 → 20,4 | 15 |
| `4912699`, pág. 1 | 42,06 → 39,86 | 36,4 → 36,3 | 15 |
| `5163325`, pág. 1 | 57,81 → 36,83 | 48,9 → 31,3 | 15 |

La mejora del escaneo `5163325` se repitió. Las diferencias de Abismo y de las otras tres páginas fueron pequeñas en las repeticiones aisladas. Los casos con más margen frente a la referencia más rápida siguen siendo la composición con texto de `5612807` y los contornos de texto de `4912699`.
