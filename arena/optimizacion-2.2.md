# Experimentos de rendimiento para la rama 2.2

En el Gigapixel de la ronda 261626800 de PDF Arena, el motor tarda **1,38 s
menos con ocho núcleos**. La ventaja depende de los bloques del flujo de imagen.
La [tabla por sesión](optimizacion-2.2.csv) contiene los tiempos, los picos de
memoria y el SHA-256 de cada imagen PPM.

## Cómo se midió

Se comparó 2.1.0 (`fd810dd`) con `6ea9e3f` en Linux x86-64, con un Intel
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
regresiones confirmadas. Hubo un aviso en la ronda nueva, detallado abajo.
Todas las imágenes comparadas coinciden.

## Gigapixel

| PDF y lado mayor | Núcleos | 2.1.0 | Rama | Ahorro | Pico de memoria de 2.1.0 → rama |
|---|---:|---:|---:|---:|---:|
| Ronda nueva, 992 px | 1 | 10,659 s | 10,368 s | 2,73 % | 29,9 → 27,1 MiB |
| Ronda nueva, 992 px | 8 | 9,661 s | 8,281 s | 14,29 % | 58,0 → 58,4 MiB |
| Control, 992 px | 1 | 9,841 s | 9,490 s | 3,57 % | 29,8 → 27,0 MiB |
| Control, 992 px | 8 | 9,538 s | 1,313 s | 86,23 % | 109,1 → 110,5 MiB |
| Histórico, 1.008 px | 1 | 10,209 s | 9,839 s | 3,62 % | 29,3 → 26,1 MiB |
| Histórico, 1.008 px | 8 | 1,261 s | 1,240 s | 1,64 % | 121,3 → 103,0 MiB |

En la ronda nueva faltan puntos de corte fiables. La descompresión y la
reducción de filas se solapan con dos puestos aunque haya ocho disponibles.
En ese caso el tiempo total de CPU pasa de 11,00 a 11,13 s. El aumento del
1,22 % generó un aviso. Al repetir los cinco bloques, el tiempo de CPU subió
un 1,0 % y el tiempo del motor bajó un 14,7 %. El aviso quedó sin confirmar.

El control recomprime solo la imagen con zlib de nivel 1. Tiene suficientes
cortes y permite aprovechar los demás puestos. Ambos producen la misma
imagen. La mejora del control depende de esa compresión.

En el PDF histórico se confirmó una pérdida del 1,8 % de tiempo de reloj
con ocho núcleos al mantener diez segmentos en curso (`ccd9d1b`). Se probó
con once segmentos y con diferentes tamaños de segmento y de búfer. La
rama recupera la cola original de doce para ocho núcleos. El ahorro de
tiempo del 1,64 % queda dentro del ruido de esa sesión (±2,6 %). El pico
de memoria baja 18,3 MiB.

## Banco histórico

Suma de las medianas de cada sesión a 1.008 px.

| Sesiones | Núcleos | 2.1.0 | Rama | Ahorro |
|---|---:|---:|---:|---:|
| Las 16 | 1 | 23,814 s | 23,344 s | 1,97 % |
| Las 16 | 8 | 3,735 s | 3,673 s | 1,65 % |
| Las 15 sin Gigapixel | 1 | 13,606 s | 13,506 s | 0,73 % |
| Las 15 sin Gigapixel | 8 | 2,474 s | 2,433 s | 1,66 % |

Enigma tardaba un 1,4 % más con un núcleo en la primera candidata
(`02cc528`). Se confirmó al repetirla. Al procesar los vectores de muestras
independientes de ocho en ocho, el tiempo de la versión final bajó de
2.846,7 a 2.792,7 ms frente a 2.1.0 con un núcleo y de 406,5 a 395,1 ms
con ocho.

## Clasificación de operadores de dibujo

Se conservó el reparto por familias. En una copia de `02cc528` se probó a clasificar una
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
| Cebolla original | 0,171 s | 0,168 s | 244,5 → 244,5 MiB |
| Cebolla 1 | 2,167 s | 0,231 s | 87,6 → 101,6 MiB |
| Cebolla 2 | 2,260 s | 0,340 s | 109,5 → 116,7 MiB |
| Cebolla 3 | 0,163 s | 0,164 s | 243,8 → 238,8 MiB |
| Helipuerto original | 0,223 s | 0,220 s | 173,6 → 177,1 MiB |
| Helipuerto 1 | 16,496 s | 5,391 s | 259,6 → 250,4 MiB |
| Helipuerto 2 | 15,052 s | 3,823 s | 115,2 → 117,4 MiB |
| Helipuerto 3 | 16,403 s | 5,059 s | 1.298,8 → 1.298,0 MiB |

Los dos casos lentos de Cebolla consumen 13,9 y 7,2 MiB más al procesar
los lotes de geometría dentro de los formularios. Helipuerto 3 conserva
un pico próximo a 1,3 GiB. Son los principales costes de memoria que
conviene vigilar en futuras pruebas.

## Documentos que superaban los 45 segundos

Se volvieron a ejecutar los ocho casos de la ronda nueva con el mismo límite
de tiempo. Dos producen una imagen. Los seis restantes devuelven el error
de presupuesto de operaciones. Los tiempos incluyen la creación del proceso.

| Caso | Resultado | Tiempo |
|---|---|---:|
| `mosaico_sin_paso` | Imagen | 5 ms |
| `fuentes_miles` | Imagen | 107 ms |
| `forms_cuartos`, `forms_diez_veces`, `forms_curva`, `forms_fusion` | Límite de operaciones | 1–2 ms |
| `patrones_dobles` | Límite de operaciones | 6 ms |
| `tinta_repetida` | Límite de operaciones | 59 ms |

## Interactividad

PDF Arena repitió cinco veces las 696 acciones de la ronda 261626800.
Las huellas de los píxeles y los veredictos de la primera ronda coinciden.
La puntuación de interactividad pasó de 99,49 a 99,51 sobre 100. Las
diferencias son pequeñas. La tabla suma las medianas de cada acción.

| Acción | Casos | 2.1.0 | Rama |
|---|---:|---:|---:|
| Paso de página | 576 | 2.109,2 ms | 2.112,9 ms |
| Apertura | 60 | 487,6 ms | 483,5 ms |
| Zoom | 60 | 725,1 ms | 722,9 ms |

## Extracción de texto

Se midió `text_pages --raw` en los 1.161 documentos con una extracción
de al menos 5 ms en el informe de la base. Se alternaron los ejecutables en
la CPU lógica 4 durante cinco rondas, con nombres de igual longitud para
ambos y variando la longitud de la ruta de salida entre rondas. Se sumó la
mediana de CPU por documento. Los estados de salida y los textos coinciden.

| Documentos | 2.1.0 | Rama | Ahorro de CPU |
|---|---:|---:|---:|
| 1.100 con extracción completa | 22,584 s | 21,074 s | 6,68 % |
| 61 con error en ambas versiones | 19,521 s | 17,686 s | 9,40 % |
| Los 1.161 | 42,104 s | 38,760 s | 7,94 % |

Fractal tarda casi 19 s en llegar al límite de texto en la base. De ahí que
convenga separar las extracciones completadas del tiempo hasta el error. El
pico de memoria de las completadas pasa de 183,3 a 183,5 MiB.

En una compilación aparte con la característica `trace`, la interpretación
representó el 48,9 % del tiempo interno de las extracciones completas, la
descompresión el 38,2 % y la etapa de texto que incluye `Fonts::show` el
3,8 %. La mejora se centró en el intérprete. Se evita preparar series de
dibujo durante la extracción y llenar la caché con largas listas de flujos
de página. El lector conserva el recuento de operadores y el estado del
texto entre flujos. Helipuerto pasó de 2,693 a 1,810 s de CPU y
`contenidos_miles` de 170,4 a 163,3 ms.

## Edición y guardado

Se repitió `identity_probe edits` en la CPU lógica 4, con el mismo criterio
de 5 ms, cinco rondas y rutas de longitud equivalente. En 1.495 documentos
coinciden los estados de salida y los nombres de los archivos. Completaron
la edición 1.474 en ambas versiones. La comparación del contenido se hizo por
separado con el manifiesto completo de identidad.

La suma de medianas de CPU pasó de 76,447 a 76,343 s. La diferencia del
0,14 % es menor que la variación de la base entre rondas, de hasta el 0,84 %.
El máximo de las medianas de memoria pasó de 315,2 a 315,3 MiB.

## Identidad y compatibilidad

[identity.py](../checks/identity.py) comparó la rama con 2.1.0 en dos pasadas,
una con un hilo y otra con ocho. En cada una hubo cero avisos para 1.709
documentos, 11.968 páginas, 34.662 textos y 15.264 archivos de edición.
En los guardados se normaliza el segundo identificador del tráiler de la
última revisión.

El banco ISO conserva los 7.046 veredictos originales y los 7.104 ampliados
de la referencia histórica 2.0.0. El banco original mantiene 373 de 379
apartados y el ampliado, 379 de 379. RustPDF compila con el motor local.

## Comprobación local de la rama

Se recompilaron los tres ejecutables de la prueba de identidad y se comprobó
que coincidían byte a byte con los medidos. Se ejecutaron las 36 órdenes
de [local.py](../checks/local.py) en cuatro grupos y se contrastó la lista
completa al terminar. No faltó ni se duplicó ninguna orden.

- Pasaron los 13 perfiles de compilación y los 13 programas consumidores.
  El perfil por defecto ejecutó 685 pruebas. La instalación de prueba del
  adaptador generó la imagen esperada.
- Las pruebas de capacidad con 2.816 MiB y de permanencia con vistas en
  paralelo se ejecutaron aparte con el perfil por defecto. Ambas pasaron.
- Clippy pasó en los 13 perfiles. Las 89 pruebas de Python de los
  comprobadores también pasaron.
- La validación local de GPU usó Vulkan con llvmpipe. Los tiempos de
  dibujo de este informe se midieron en CPU. No se midió el rendimiento
  de GPU física ni el de otros procesadores.
