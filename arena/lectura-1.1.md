# Centollo PDF 1.1.0 en PDF Arena

22 de diciembre de 2026 · [Versión del corpus](https://github.com/devruso-php-caca/pdf-arena/tree/f7bdc976cb945c500fc179bf0616a01306a25c19) · [Implementación de la descompresión](../docs/rendimiento.md)

El dibujo de Gigapixel tarda un **39,5 % menos**. Se comparó la [revisión 30b9163](https://github.com/kudedev/centollo-pdf/commit/30b9163b56877d9d1f6e379f18aee11a6641ee2e) con el código final de 1.1.0. Ambas compilaciones indican el mismo número de versión. Las 16 imágenes coinciden byte a byte entre las dos compilaciones y en todas las repeticiones.

## Resultados locales en Linux

| Mediana | Antes | 1.1.0 |
| --- | ---: | ---: |
| Gigapixel, apertura | 0,199 s | 0,203 s |
| Gigapixel, dibujo | 2,008 s | 1,215 s |
| Gigapixel, proceso completo | 2,328 s | 1,528 s |
| Gigapixel, CPU acumulada | 12,952 s | 9,093 s |
| Gigapixel, pico RSS por proceso¹ | 95,4 MiB | 87,8 MiB |
| 16 sesiones, dibujo | 7,556 s | 6,664 s |
| 16 sesiones, tiempo real | 8,202 s | 7,301 s |
| 16 sesiones, CPU acumulada | 38,453 s | 34,286 s |
| Interactividad | 91,65 % | 91,74 % |

¹ Mediana de cuatro procesos independientes por compilación con GNU time. El RSS del proceso excluye parte de la memoria que el sistema operativo usa para la instantánea del archivo. Es una medida distinta del consumo total del sistema.

Se efectuaron cuatro rondas por compilación en orden alternado A, B, B, A, B, A, A, B. Se sumó el tiempo de las sesiones dentro de cada ronda antes de calcular la mediana. En 1.1.0 se observaron 7,308, 7,134, 7,614 y 7,293 s de tiempo real. El intervalo de la base fue de 7,907 a 8,418 s. La máquina estaba compartida. Los tiempos dependen de la CPU, el almacenamiento y la carga.

## Conformidad y estabilidad

- Los 56 casos de conformidad pasan a 1.000 px, a 1.008 px con semilla 186718383 y a 992 px con semilla 941007. El color central y el error de cada caso se mantienen.
- Se completan las 16 sesiones y el evaluador local acepta 14. Los dos rechazos corresponden a Enigma y Cebolla, con errores medios de 84,680 y 16,877 frente al límite de 16. Las imágenes y los errores se mantienen respecto de la base. El total de tiempo incluye ambas sesiones.
- En Linux con Python 3.14 se generó la referencia original de Enigma con procesos que heredan el ancho de 1.008 px. Si los procesos usan el ancho inicial de 1.000 px se obtiene un error diferente y el mismo rechazo. Se mantuvo la fórmula de referencia de Arena.
- El motor superó los 26 documentos hostiles y 150 mutaciones, sin instrumentación de sanitizadores.

## Repetir Gigapixel

Se usaron un Intel Core i9-14900K, ocho CPU lógicas, Rust 1.97.0, Python 3.14.4, NumPy 2.5.5 y un directorio temporal en memoria. Cada grupo de pruebas se limitó a 12 GiB sin intercambio. La semilla y el tamaño importan al comparar salidas. En una copia de Arena situada en la revisión indicada y con NumPy instalado, generar el PDF una vez. Desde la raíz de Centollo se puede ejecutar el siguiente ejemplo en Linux, ajustando la afinidad a las CPU disponibles.

```bash
cargo build --release --locked --bin centollo-arena
python3 ../pdf-arena/generar.py gigapixel --semilla 186718383
/usr/bin/time -f 'real %e s, RSS %M KiB' taskset -c 1,2,4,6,8,10,13,14 \
  target/release/centollo-arena ../pdf-arena/out/singularidad_gigapixel.pdf 1008 muestra 1
sha256sum muestra_p1.ppm
```

La imagen PPM en este equipo tiene la huella SHA-256 `c5a9c3ed3a80374546c759ab7d37c8960e8e826a80a62af387e59d782b1be562`. El tiempo de dibujo se obtiene del campo `s` del evento `pagina`. El tiempo real incluye abrir el archivo, escribir la imagen y cerrar el proceso.
