# Interactividad de Centollo PDF 1.9.0 experimental

Centollo 1.9.0 alcanza un **90,45 % de interactividad**. La versión 1.8.0, medida de nuevo en el mismo equipo, obtiene un 88,18 %. GraimitoPDF 0.1.3 obtiene el 97,21 %. Las mediciones corresponden a este equipo y a esta ronda de PDF Arena.

## Lectura en documentos de Internet

Tiempos en milisegundos. La variación compara 1.9 con 1.8. Una reducción indica que la acción termina antes. El percentil 90 permite ver cuánto tardan las páginas más lentas.

| Latencia en ms | Centollo 1.8.0 | Centollo 1.9.0 | GraimitoPDF 0.1.3 | Variación |
| --- | ---: | ---: | ---: | ---: |
| Pasar página · mediana | 4,085 | 2,931 | 2,070 | -28,2 % |
| Pasar página · P90 | 10,695 | 9,479 | 8,512 | -11,4 % |
| Abrir y dibujar · mediana | 6,416 | 5,001 | 4,067 | -22,1 % |
| Abrir y dibujar · P90 | 20,850 | 20,405 | 13,180 | -2,1 % |
| Ampliar · mediana | 14,481 | 12,401 | 7,913 | -14,4 % |
| Ampliar · P90 | 45,150 | 39,334 | 25,388 | -12,9 % |

| Puntuación | Centollo 1.8.0 | Centollo 1.9.0 | GraimitoPDF 0.1.3 |
| --- | ---: | ---: | ---: |
| Pasar página | 91,80 % | 93,44 % | 97,90 % |
| Abrir y dibujar | 86,40 % | 87,97 % | 98,04 % |
| Ampliar | 76,57 % | 82,52 % | 96,42 % |
| Interactividad | 88,18 % | 90,45 % | 97,21 % |

| Tiempo acumulado en ms | Centollo 1.8.0 | Centollo 1.9.0 | GraimitoPDF 0.1.3 | Variación |
| --- | ---: | ---: | ---: | ---: |
| Pasar página (576) | 3259,51 | 2716,03 | 2041,91 | -16,7 % |
| Abrir y dibujar (60) | 669,58 | 617,49 | 375,86 | -7,8 % |
| Ampliar (60) | 1278,90 | 1046,46 | 646,89 | -18,2 % |

Centollo 1.9.0 tarda menos que 1.8.0 en 667 de las 696 páginas cronometradas y supera a Graimito en 139. La interactividad puntúa cada página frente a su referencia y da peso adicional a las peores puntuaciones. El tiempo acumulado de las 696 páginas baja de 5,208 a 4,380 s, un 15,9 %. Pasan el control visual las 673 páginas de esta serie con consenso entre los lectores de referencia.

| CPU acumulada en segundos | Centollo 1.8.0 | Centollo 1.9.0 | GraimitoPDF 0.1.3 | Variación |
| --- | ---: | ---: | ---: | ---: |
| Pasar página | 6,72 | 6,02 | 6,49 | -10,4 % |
| Abrir y dibujar | 1,26 | 1,18 | 1,25 | -6,3 % |
| Ampliar | 4,15 | 3,82 | 3,45 | -7,8 % |

## Control de las ampliaciones con una y ocho CPU

En una segunda prueba se repitieron las 60 ampliaciones tres veces por configuración, alternando lectores y afinidad de CPU. Se sumaron las medianas de dibujo por página. El pico de RSS es el mayor observado en las 180 ejecuciones de cada configuración.

| CPU lógicas | Dibujo 1.8 | Dibujo 1.9 | Variación | Pico RSS 1.8 | Pico RSS 1.9 |
|---|---:|---:|---:|---:|---:|
| 1 | 3.160,88 ms | 2.752,80 ms | −12,9 % | 153,50 MiB | 153,63 MiB |
| 8 | 1.306,64 ms | 1.044,23 ms | −20,1 % | 148,79 MiB | 148,09 MiB |

En la página 1 de `7132852.pdf`, con grupos de transparencia, el tiempo con ocho CPU bajó de 80,07 a 31,46 ms y la mediana de RSS de 125,02 a 78,71 MiB. En la primera página de `3078910.pdf`, con varias fotografías, pasó de 73,80 a 45,41 ms. Con una sola CPU, esta última página pasó de 144,74 a 138,95 ms.

En la ronda principal, 59 ampliaciones fueron más rápidas. La página 1 de `1716491.pdf` pasó de 20,57 a 22,40 ms. El aumento no se repitió en el control con ocho CPU, donde bajó de 20,96 a 18,85 ms. En la página 2 de `5612807.pdf` sigue habiendo margen. Graimito tardó 11,89 ms y Centollo 1.9.0 tardó 50,88 ms en la ronda principal.

## Desplazamiento, salto y ampliación sintéticos

| Mediana en ms | Centollo 1.8.0 | Centollo 1.9.0 | GraimitoPDF 0.1.3 | Variación |
| --- | ---: | ---: | ---: | ---: |
| Desplazamiento | 1,75 | 1,73 | 1,06 | -1,1 % |
| Salto | 3,53 | 3,58 | 2,83 | +1,4 % |
| Zoom sintético | 10,23 | 9,47 | 6,98 | -7,4 % |
| Documento gigante | 414,56 | 417,78 | 519,11 | +0,8 % |

## Sesiones de estrés

| Medición | Centollo 1.8.0 | Centollo 1.9.0 | GraimitoPDF 0.1.3 |
| --- | ---: | ---: | ---: |
| Dibujo acumulado en segundos | 3,67 | 3,81 | 12,95 |
| CPU acumulada en segundos | 22,52 | 23,16 | 75,15 |
| Mayor mediana de RSS en MiB | 259,23 | 262,18 | 479,56 |
| Fidelidad de las 14 sesiones con referencia | 98,02 % | 98,10 % | 98,91 % |

La siguiente tabla muestra el error medio absoluto por canal en una escala de 0 a 255. Un error más bajo indica mayor cercanía a la referencia de Arena.

| Portada | Error 1.8 | Error 1.9 | Dibujo 1.8 en ms | Dibujo 1.9 en ms |
| --- | ---: | ---: | ---: | ---: |
| Fractal | 0,672 | 0,657 | 47,72 | 54,79 |
| Infinito | 0,353 | 0,316 | 88,20 | 90,18 |
| Ovillo | 0,658 | 0,537 | 223,22 | 288,67 |

Centollo 1.9.0 terminó las 16 sesiones con una mediana inferior a la de Graimito en cada una. Frente a 1.8.0, el tiempo acumulado de dibujo aumentó un 3,8 % y la CPU un 2,8 %. Se mantuvo el muestreo más fino por su efecto en la fidelidad. En Ovillo, el error bajó un 18,4 % a cambio de 65,45 ms adicionales. En la portada de Babel el error aumentó de 0,321 a 0,322.

## Qué se ha cambiado

1. **Salida RGB al ampliar.** Los rellenos pendientes se componen por franjas junto con la reducción de las cuatro subfilas. Si las cuatro muestras de una imagen son iguales y la fila carece de otras marcas, basta con pintar una vez.
2. **Fotografías en paralelo.** Las imágenes JPEG que no dependen de otras se pueden decodificar simultáneamente. Se conserva el orden al pintarlas. Las imágenes con máscaras, cifrado o recortes complejos siguen su ruta habitual.
3. **Transparencia.** Los grupos RGB sencillos pueden evitar una capa intermedia. Se comprueba que no necesiten leer el fondo y se conservan las capas para los modos de mezcla que lo requieren.
4. **Reutilización de geometría, formularios y fuentes.** Durante un dibujo se guardan contornos de glifos a la escala de la página. Entre páginas se conservan más formularios y fuentes dentro del mismo presupuesto total. En las 24 secuencias de navegación, la suma de `font_hits` al final de cada secuencia pasó de 1.499 a 1.975.
5. **Páginas corrientes.** El rasterizador reparte las franjas finales según el trabajo pendiente. Puede emplear el almacenamiento de una imagen expulsada cuando ya no tiene otros propietarios. El intérprete guarda los operadores cortos en la propia lista de instrucciones.
6. **Bordes compartidos.** Dos rectángulos opacos consecutivos que comparten recorte, altura y un borde vertical fraccionario pueden cubrir juntos la columna completa. En esa columna se evita mezclar el blanco del papel dos veces. La corrección se limita a este caso.
7. **Grupos girados y líneas subpíxel.** El montaje de grupos repetidos puede usar cuatro muestras por eje manteniendo el límite de textura. En tramas densas de piezas finas se eleva de ocho a doce el objetivo de filas de muestreo por píxel si hay memoria suficiente.

La tabla de contornos y el aplanado de curvas pueden cambiar píxeles individuales. En una comparación de las 60 ampliaciones a 4.000 px, la mediana del error absoluto medio entre 1.8 y 1.9 fue de 0,0103 por canal sobre 255. El máximo por página fue 0,0554. Esta medida compara versiones entre sí. Para valorar el acierto visual se usan las referencias independientes.

## Controles de compatibilidad

| Prueba local de 1.9.0 | Resultado |
|---|---:|
| Páginas corrientes | 320/320 |
| Conformidad | 99/99 |
| Estabilidad sin ASan | 142/142 |
| Mutaciones | 150/150 |
| Páginas de PDF.js dibujadas | 795/795 |
| Páginas de Internet dibujadas | 2.429/2.429 |
| Páginas con consenso dentro de tolerancia | 2.884/2.884 |
| Apartados del banco ISO ampliado | 379/379 |
| Obligaciones del banco ISO ampliado | 123/123 |

La evaluación visual de PDF.js e Internet se realiza a 800 px con PDFium, MuPDF y Poppler. Las 340 páginas sin consenso se excluyen del porcentaje de acierto. Los resultados del [banco ISO](../checks/iso/README.md) describen las pruebas internas del proyecto. No equivalen a una certificación independiente.

La batería de Cargo completó 530 pruebas en depuración y otras 530 en `release`. Se ejecutaron aparte 97 pruebas del rasterizador, 80 de la biblioteca mínima y la de permanencia de lectores paralelos. La prueba opcional con un archivo de 2.816 MiB quedó fuera. Se corrigió un desbordamiento de pila de la compilación de depuración al evaluar funciones de tipo 4. La compilación optimizada mantiene la especialización SIMD.

## Cómo se midió

Prueba local del 26 de diciembre de 2026 con [PDF Arena](https://github.com/devruso-php-caca/pdf-arena/tree/3cfc00f7b3d63d64b9323bd613d35c5900aee5d4), [Centollo 1.8.0](https://github.com/kudedev/centollo-pdf/commit/7a18a2bc1b8122418cb44a3bfafcfacafa105dbf), el árbol experimental de 1.9.0 y [GraimitoPDF 0.1.3](https://github.com/frank-graimito/GraimitoPDF/commit/bcb8d74ad60a203f511b9fcea3c015720dfd9072). Linux, Intel Core i9-14900K, ocho CPU lógicas fijadas con `taskset` en 0, 2, 4, 6, 8, 10, 12 y 14. Adaptadores compilados con Rust `nightly-2026-11-01`, perfil de CPU predeterminado, `--release --locked` y sin GPU.

- Se rotó el orden de los tres lectores en tres rondas. Se usa la mediana de cada página o sesión. El control visual de interactividad se aplicó en la primera ronda.
- Las 576 páginas de navegación y las 60 aperturas se dibujan a 1.000 px. La apertura incluye abrir el PDF y dibujar la página. Las 60 ampliaciones se dibujan a 4.000 px.
- La [nota de interactividad](https://github.com/devruso-php-caca/pdf-arena/blob/3cfc00f7b3d63d64b9323bd613d35c5900aee5d4/medir/interactividad.py) asigna un 25 % a cada una de las tres acciones en Internet. El 25 % restante se reparte entre desplazamiento, salto, zoom y documento gigante. Puntúan 575 páginas consecutivas, 57 aperturas y 60 ampliaciones. Los tiempos acumulados incluyen las 696 páginas.
- Las 16 sesiones de estrés usan la semilla `525608750` y un lado de 1.008 px. Hay imágenes de referencia en 14 sesiones. Los tiempos de dibujo excluyen la escritura del archivo de salida. Las cifras de CPU y RSS corresponden al proceso del adaptador.
