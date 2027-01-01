# Experimentos de rendimiento para la rama 2.2

En el Gigapixel de la ronda 261626800 de PDF Arena, el motor tarda **1,44 s
menos con ocho núcleos**. La ventaja depende de los bloques del flujo de imagen.
La [tabla por sesión](optimizacion-2.2.csv) contiene los tiempos, los picos de
memoria y el SHA-256 de cada imagen PPM.

## Cómo se midió

Se comparó 2.1.0 (`fd810dd`) con `df7772a` en Linux x86-64, con un Intel
Core i9-14900K, Rust 1.97.0 y el perfil `release`. Se usó la CPU lógica 4
para un núcleo y las ocho CPU pares de 0 a 14 para ocho núcleos. Cada
combinación de corpus y tamaño se calibró con la base contra una copia.

[variants.py](../checks/variants.py) alternó cinco bloques en orden
base, candidata, candidata, base. Las cifras son medianas de diez ejecuciones
por binario y combinan apertura y dibujo. Un porcentaje positivo indica ahorro
de tiempo respecto a la base. Se exigió al menos un 92 % de reposo antes de
cada ejecución. [performance.py](../checks/performance.py) mantuvo el margen
mínimo del 1 %, el factor 1,5 sobre el ruido, el margen adicional de 2 MiB para
memoria y la prueba de rangos con p < 0,01. Los tres bancos terminaron sin
avisos ni regresiones confirmadas. Todas las imágenes comparadas coinciden.

## Gigapixel

| PDF y lado mayor | Núcleos | 2.1.0 | Rama | Ahorro | Pico de memoria de 2.1.0 → rama |
|---|---:|---:|---:|---:|---:|
| Ronda nueva, 992 px | 1 | 10,676 s | 10,339 s | 3,15 % | 29,7 → 27,0 MiB |
| Ronda nueva, 992 px | 8 | 9,706 s | 8,271 s | 14,79 % | 58,9 → 58,3 MiB |
| Control, 992 px | 1 | 9,838 s | 9,537 s | 3,06 % | 30,0 → 27,0 MiB |
| Control, 992 px | 8 | 9,567 s | 1,345 s | 85,94 % | 109,1 → 100,7 MiB |
| Histórico, 1.008 px | 1 | 10,192 s | 9,879 s | 3,07 % | 29,4 → 26,1 MiB |
| Histórico, 1.008 px | 8 | 1,301 s | 1,335 s | −2,65 % | 122,9 → 92,5 MiB |

En la ronda nueva faltan puntos de corte fiables. La descompresión y la
reducción de filas se solapan con dos puestos aunque haya ocho disponibles.
En ese caso el tiempo total de CPU pasa de 11,01 a 11,10 s. El control
recomprime solo la imagen con zlib de nivel 1. Tiene suficientes cortes y
permite aprovechar los demás puestos. Ambos producen la misma imagen. La
mejora del control depende de esa compresión.

En el PDF histórico con ocho núcleos la mediana sube 34,4 ms (p = 0,124)
y el pico de memoria baja 30,4 MiB. Conviene conservar esa sesión como
control al cambiar el reparto del trabajo.

## Banco histórico

Suma de las medianas de cada sesión a 1.008 px.

| Sesiones | Núcleos | 2.1.0 | Rama | Ahorro |
|---|---:|---:|---:|---:|
| Las 16 | 1 | 23,791 s | 23,389 s | 1,69 % |
| Las 16 | 8 | 3,734 s | 3,761 s | −0,74 % |
| Las 15 sin Gigapixel | 1 | 13,599 s | 13,510 s | 0,66 % |
| Las 15 sin Gigapixel | 8 | 2,433 s | 2,426 s | 0,28 % |

Enigma tardaba un 1,4 % más con un núcleo en la primera candidata
(`02cc528`). Se confirmó al repetirla. Al procesar los vectores de muestras
independientes de ocho en ocho, el tiempo bajó de 2.839,6 a 2.790,8 ms
frente a 2.1.0 con un núcleo y de 403,1 a 395,8 ms con ocho.

## Clasificación de operadores de dibujo

Se conserva el intérprete de `02cc528`. En una copia se probó a clasificar una
sola vez los 70 nombres de operador de `draw/operators.rs`. El despachador
usaba una enumeración para seleccionar la familia y le entregaba los bytes
originales. Se comparó con una segunda compilación del mismo árbol, en la
misma ruta y sin esta modificación.

Se midieron las 15 sesiones históricas sin Gigapixel a 1.008 px. Las imágenes
coincidieron. El ensayo usó cinco bloques alternados por sesión y una
calibración previa del mismo ejecutable contra una copia.

| Suma de medianas del motor | Actual | Prototipo | Ahorro de tiempo |
|---|---:|---:|---:|
| Un núcleo | 13.601,3 ms | 13.635,2 ms | −0,2 % |
| Ocho núcleos | 2.431,2 ms | 2.429,2 ms | +0,1 % |

Ambas diferencias quedan dentro del margen del 1 %. Abismo con un núcleo
tardó un 2,2 % más en el primer ensayo y un 1,7 % más al repetirlo
(2.314,7 frente a 2.354,6 ms, p = 0,0002). Esa regresión descarta el
prototipo. La comparación mide el efecto de cambiar el ejecutable completo
y no permite atribuirlo a una instrucción concreta.

## Escrituras alternativas de PDF Arena

Se comparó la misma página de cada PDF de la ronda 261626800 a 992 px y con
ocho núcleos. Cada par de ejecutables produjo los mismos píxeles y el mismo
recuento de operaciones. Esta prueba complementaria mide solo el dibujo.
Se usaron cinco bloques alternados para Cebolla y los originales. Las tres
variantes de Helipuerto tienen un bloque por variante, con dos ejecuciones
por binario, así que sus tiempos son orientativos.

| Documento | Dibujo 2.1.0 | Dibujo rama | Pico de memoria de 2.1.0 → rama |
|---|---:|---:|---:|
| Cebolla original | 0,166 s | 0,166 s | 241,4 → 239,0 MiB |
| Cebolla 1 | 2,164 s | 0,228 s | 87,4 → 101,8 MiB |
| Cebolla 2 | 2,265 s | 0,343 s | 109,7 → 116,6 MiB |
| Cebolla 3 | 0,167 s | 0,167 s | 240,0 → 245,1 MiB |
| Helipuerto original | 0,227 s | 0,232 s | 178,3 → 172,7 MiB |
| Helipuerto 1 | 16,629 s | 5,407 s | 260,2 → 250,7 MiB |
| Helipuerto 2 | 15,265 s | 3,817 s | 129,8 → 116,1 MiB |
| Helipuerto 3 | 16,912 s | 5,049 s | 1.299,8 → 1.298,1 MiB |

Los dos casos lentos de Cebolla consumen 14,5 y 6,9 MiB más al procesar
los lotes de geometría dentro de los formularios. Helipuerto 3 conserva
un pico próximo a 1,3 GiB. Son los principales costes de memoria que
conviene vigilar en futuras pruebas.

## Documentos que superaban los 45 segundos

Se volvieron a ejecutar los ocho casos de la ronda nueva con el mismo límite
de tiempo. Dos producen una imagen. Los seis restantes devuelven el error
de presupuesto de operaciones. Los tiempos incluyen la creación del proceso.

| Caso | Resultado | Tiempo |
|---|---|---:|
| `mosaico_sin_paso` | Imagen | 4 ms |
| `fuentes_miles` | Imagen | 112 ms |
| `forms_cuartos`, `forms_diez_veces`, `forms_curva`, `forms_fusion` | Límite de operaciones | 1–2 ms |
| `patrones_dobles` | Límite de operaciones | 5 ms |
| `tinta_repetida` | Límite de operaciones | 58 ms |
