# Lectura y documentos protegidos en 1.1.0-alpha.1

Prueba local del 21 de diciembre de 2026 con Linux x86-64, Intel Core i9-14900K y Rust 1.97.0. Se comparan dos estados de la misma rama experimental. La base incluye las mejoras de color y fuentes de la [primera validación](validacion-1.1.md). La segunda medición incorpora el acceso con contraseña, los mapas CJK y las mejoras de extracción y búsqueda.

## Documentos reales

Se usaron los mismos 27 archivos y el mismo número de página por huella SHA-256. [ordinary.py](../checks/ordinary.py) dibuja con 448 píxeles en el lado mayor y contrasta el área común con Poppler. El error RGB es la media de las diferencias absolutas entre canales de 8 bits con igual peso por página.

| Medida | Base experimental | Lectura ampliada |
| --- | ---: | ---: |
| Páginas dibujadas | 309/312 | 312/312 |
| Error RGB medio en las 309 comunes | 5,98320 | 5,98320 |
| Páginas con texto extraído no vacío | 305 | 308 |
| Páginas con texto igual a Poppler tras normalizar | 125 | 125 |
| Páginas con igual recuento por carácter | 247 | 247 |
| Caracteres comunes con la referencia, sin exigir el mismo orden | 373.552 | 385.777 |

En las 309 páginas comunes, la extracción de cada página coincide byte por byte con la anterior y el error RGB por página se mantiene a cinco decimales. En el conjunto de 312 páginas el error RGB medio es 6,03506. Hay 124 páginas con dimensiones distintas de las de Poppler. La métrica excluye las filas o columnas sin equivalente.

El esquema de tres páginas que antes fallaba admite una contraseña de lectura vacía y usa un mapa UniGB. La primera página contiene enlaces con `Border []`. Se conserva el destino sin pintar un borde. Las tres páginas tienen errores RGB de 16,32676, 5,18292 y 12,61762.

El mismo esquema superpone rótulos con coordenadas ligeramente redondeadas. Antes de reconocer las repeticiones había 2.343 caracteres de más frente a Poppler. Tras el ajuste quedan 25, con los 12.225 caracteres de referencia presentes en el recuento. La extracción literal conserva los operadores originales.

## Orden del texto

La comparación normaliza a NFC y descarta los espacios para las métricas por carácter. El orden se mide con la [subsecuencia común más larga](../checks/fidelity.py) de cada página. Se suman las longitudes de las subsecuencias, se multiplican por dos y se dividen por la suma de las longitudes de ambos textos. Para palabras se separa el texto por espacios antes de comparar.

| Páginas | Por carácter | Por palabra |
| --- | ---: | ---: |
| 309 comunes, ambos estados | 84,29 % | 77,39 % |
| Tres recuperadas, antes de agrupar rótulos | 50,89 % | 28,35 % |
| Tres recuperadas, después de agrupar rótulos | 52,46 % | 30,94 % |
| Total de 312 tras el ajuste | 83,28 % | 76,23 % |

La disposición de rótulos en esquemas técnicos sigue siendo el principal problema observado al copiar párrafos. Encontrar los mismos caracteres en la página aporta poca información sobre la secuencia de lectura. La coincidencia con Poppler tampoco garantiza el orden que elegiría una persona.

## PDF Arena

Se usó la revisión `e1f43df` de PDF Arena, semilla `860008013`, lado mayor de 1.000 píxeles y el perfil de distribución predeterminado. Se ejecutaron tres rondas por binario en orden A, B, B, A, A, B. La tabla indica la mediana de la suma de tiempos por ronda y el mayor pico RSS registrado entre las sesiones de las tres rondas.

| Medida | A · Base experimental | B · Lectura ampliada |
| --- | ---: | ---: |
| Sesiones completadas por ronda | 15/15 | 15/15 |
| Tiempo total | 5,967 s | 6,007 s |
| Dibujo | 5,159 s | 5,211 s |
| Mayor pico RSS | 146,3 MiB | 146,1 MiB |
| Tamaño del ejecutable en Linux | 8,89 MiB | 11,77 MiB |

Los totales de A fueron 5,988, 5,967 y 5,894 segundos. Los de B fueron 5,979, 6,017 y 6,007 segundos. La diferencia de medianas fue de 40 ms (+0,67 %). Las 15 huellas de imágenes y las ocho comparaciones con referencias coinciden en las seis rondas. Esta prueba mide el dibujo del corpus de Arena. La búsqueda y las contraseñas se prueban aparte. Los recursos CJK y la dependencia de contraseñas son opcionales y quedan fuera de `habitual`.

## Reproducción y alcance

En los dos estados se compilaron los mismos ejecutables con `cargo build --release --locked --example text_pages --bin centollo-arena`. Con Bash, Poppler, NumPy y Pillow se puede repetir la comparación local indicando una ruta por línea en `pdfs.txt` y eligiendo una salida nueva para cada versión. Los documentos reales no se redistribuyen.

```bash
mapfile -t pdfs < pdfs.txt
python3 -B checks/ordinary.py target/release/centollo-arena lectura-actual "${pdfs[@]}" \
  --text-binary target/release/examples/text_pages
python3 -B checks/fidelity.py "$EXTRACTOR_ANTERIOR" lectura-actual "${pdfs[@]}"
python3 -B arena/medir.py --arena "$ARENA" --pdfs "$PDFS_ARENA" --salida ronda-1
```

El resumen automático de `fidelity.py` compara solo las páginas extraídas por ambas versiones. Para medir también las recuperadas, se aplicaron sus funciones `words` y `metrics` a las salidas de la nueva versión y de `pdftotext -enc UTF-8` por página.

- [Pruebas de texto](../tests/text_access.rs) con búsqueda normalizada, coordenadas giradas, sustituciones, hebreo, árabe, rótulos superpuestos y los 16 nombres de mapa CJK.
- [Pruebas de apertura](../tests/protected.rs) con dos documentos sintéticos, permisos de usuario y propietario, contraseñas incorrectas, metadatos, imágenes y regiones. El alcance está detallado en la [guía de formatos](formatos.md).
- [Controles locales](../checks/local.py) en seis perfiles, instalación, consumidores externos, Clippy y documentación. Las pruebas del espacio de trabajo dieron 178 aprobadas. Se ejecutaron aparte las dos pruebas de permanencia y de capacidad de 2.816 MiB. En estos controles de integración se desactivó LTO y se usaron 16 unidades de generación de código. Las mediciones de Arena mantuvieron el perfil de distribución.
- Se comprobó la compilación con Rust 1.95 en Linux y se ejecutó `cargo check` con `codecs` para Android ARM64 y Linux ARM64. Estos controles cruzados no incluyen ejecución en dispositivo.
