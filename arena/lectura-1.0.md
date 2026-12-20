# Centollo PDF 1.0.0 en Linux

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
