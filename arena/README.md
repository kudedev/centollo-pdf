# centollo-pdf en PDF Arena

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
| Fractal | 1 | 0,001 | 0,273 | 0,279 | 41 | 0,286 |
| Gigapixel | 1 | 2,281 | 2,102 | 4,513 | 2788 | 4,510 |
| Abismo | 1 | 0,108 | 2,642 | 2,799 | 1594 | 2,673 |
| Malla | 1 | 0,082 | 0,885 | 0,989 | 335 | 1,103 |
| Infinito | 1 | 0,354 | 0,096 | 0,473 | 422 | 0,464 |
| Babel | 1 | 0,002 | 0,043 | 0,048 | 39 | 0,040 |
| Oráculo | 1 | 0,002 | 0,163 | 0,169 | 39 | 0,171 |
| Firmamento | 1 | 0,006 | 0,555 | 0,566 | 39 | 0,486 |
| Enigma | 1 | 0,003 | 6,774 | 6,782 | 51 | 6,486 |
| Guiones | 1 | 0,003 | 0,058 | 0,065 | 39 | 0,045 |
| Ovillo | 1 | 0,009 | 0,601 | 0,615 | 122 | 0,573 |
| Cebolla | 1 | 0,016 | 2,398 | 2,420 | 102 | 2,430 |
| Infinito | 982335 | 0,316 | 0,543 | 0,900 | 675 | 0,943 |
| Infinito | 999999 | 0,322 | 0,507 | 0,861 | 669 | 0,886 |
| Babel | 2 | 0,002 | 0,111 | 0,117 | 39 | 0,101 |
| **Suma** | | **3,507** | **17,752** | **21,596** | | **21,197** |

- Intel Core i9-14900K, 123,2 GiB de RAM, Linux 7.0.0-48-generic, Rust 1.97.0 en modo `release`. Python 3.14.4, NumPy 2.5.5 y Pillow 12.1.1.
- Un proceso por sesión, lado mayor de 1000 px, 300 s y 24 GiB de límite por proceso. El tiempo total incluye la escritura de la imagen y la terminación. El tiempo de dibujo excluye la escritura del PPM.
- [medir.py](medir.py) usa las sesiones, los límites y la hoja de comparación del orquestador original. En Linux convierte los KiB de `wait4` a bytes y vigila la memoria residente y la paginada del proceso mediante `/proc`. El motor trabaja con hilos dentro de ese proceso.

## Reproducir la medición

El orquestador requiere Linux o macOS y Python con NumPy y Pillow. La generación de los doce PDF y sus imágenes de referencia requiere varios GiB de disco libre. Ejecuta los comandos desde la raíz de `centollo-pdf`.

```sh
cargo build --release --locked --bin centollo-arena
git clone https://github.com/devruso-php-caca/pdf-arena.git ../pdf-arena
git -C ../pdf-arena checkout c2ac7fd0cbca998127f2110a9062e82a2e797dc8
python3 -m venv ../entorno-arena
. ../entorno-arena/bin/activate
python -m pip install numpy pillow
python ../pdf-arena/generar.py todos --semilla 860008013
python ../pdf-arena/medir/referencia.py
python arena/medir.py --arena ../pdf-arena --salida arena/run
```

Abre `arena/run/hoja.png` para revisar el resultado y `arena/run/resultados.jsonl` para consultar los tiempos completos. La salida debe ser una carpeta nueva. Si ya tienes un corpus generado, puedes indicarlo con `--pdfs CARPETA`. El programa copia las referencias que encuentre en `CARPETA/medidas` y mantiene separados los resultados locales y los de PDF Arena.

Para contrastar los PPM con los de esta medición en Linux, usa el siguiente comando. Una diferencia de huella indica que hay que comparar las imágenes. El redondeo puede variar entre arquitecturas.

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

## Adaptador

El [adaptador de Centollo](../src/bin/centollo-arena.rs) sigue el protocolo de PDF Arena. Abre el documento una sola vez por invocación y reutiliza el renderizador para las páginas solicitadas.

```text
centollo-arena FICHERO.pdf LADO_PX PREFIJO PAGINA [PAGINA...]
```

Cada página genera un archivo `PREFIJO_pN.ppm` en formato P6 y una línea JSON. Si falla una página, el adaptador informa del error, intenta procesar las restantes y termina con un código distinto de cero.

Las pruebas y las referencias proceden de [PDF Arena](https://github.com/devruso-php-caca/pdf-arena), de devruso y colaboradores, bajo [licencia MIT](LICENSE-PDF-Arena).
