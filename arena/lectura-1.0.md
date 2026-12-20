# Centollo PDF 1.0.0 en Linux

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
