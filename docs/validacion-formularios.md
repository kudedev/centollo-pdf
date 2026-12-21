# Formularios, composición y lectura de planos

Validación local del 21 de diciembre de 2026 con Linux x86-64, Intel Core i9-14900K y Rust 1.97. Se comparan dos estados consecutivos de `1.1.0-alpha.1`. La base A es la [primera ampliación de lectura](validacion-lectura.md). La revisión B añade los cambios descritos en este informe. Las dos compilaciones de medición utilizan `cargo build --release --locked --example text_pages --bin centollo-arena`.

## Texto y dibujo en documentos reales

El corpus de 27 documentos contiene 312 páginas. Los 312 mapas de píxeles de [ordinary.py](../checks/ordinary.py) coinciden byte a byte entre A y B con el lado mayor a 448 píxeles. El error RGB medio sobre la superficie común con Poppler permanece en 6,03506. Se conserva el mismo recuento por página de caracteres extraídos. La igualdad de imágenes de este corpus no cubre por sí sola el dibujo de árabe ni los modos de fusión nuevos.

| Comparación con Poppler | A | B |
| --- | ---: | ---: |
| Páginas dibujadas | 312/312 | 312/312 |
| Igualdad exacta del texto normalizado | 125/312 | 125/312 |
| Coincidencia de secuencia por caracteres | 83,283 % | 83,675 % |
| Coincidencia de secuencia por palabras | 76,229 % | 76,550 % |
| Secuencia por palabras en el esquema de tres páginas | 30,93 % | 33,76 % |
| Secuencia por palabras en el conjunto de 73 páginas de planos | 49,18 % | 49,89 % |

Se evaluaron 71 combinaciones de criterios de separación, ejes y proporciones de rótulos cortos. La solución conserva la división por franjas vacías. Admite leyendas de hasta tres cuartas partes del ancho si abundan los rótulos cortos. Al detectar columnas se excluyen fragmentos que solo contienen puntuación o espacios. Con ello las etiquetas de dos formularios de prueba vuelven a conservar sus signos finales.

La extracción coincide byte a byte en 307 páginas. Tres mejoran la subsecuencia común más larga y en dos solo cambian separadores. Se aplicó la [misma métrica](../checks/fidelity.py) a página completa tras normalización NFC. Los diagramas con etiquetas giradas y señales muy próximas siguen siendo difíciles de ordenar. La comparación usa la salida de Poppler como referencia y el mismo corpus para elegir los criterios y medir el cambio.

## Casos específicos

- [Texto y selección](../tests/text_access.rs). La prueba de sustitución árabe contrasta una palabra unida con letras dibujadas por separado, comprueba los avances de la fuente, diacríticos, texto invisible y recortes por teselas. Es un caso sintético con mapa Unicode y sin programa de fuente incrustado.
- [Formularios](../tests/forms.rs). Se comprueban campos heredados, casillas, grupos de botones, listas y desplegables, controles ocultos, ciclos de padres, contraseña, solo lectura, límite de longitud, vistas independientes y dibujo por regiones. Las [operaciones disponibles](API.md#formularios-acroform) son de consulta y previsualización en memoria.
- [Fusión](../tests/composition.rs). Se prueban extremos, tonos intermedios, opacidad parcial, selección de modo en una lista y teselas. [blends.py](../checks/blends.py) genera 256 parches por cada uno de los modos `SoftLight`, `ColorDodge` y `ColorBurn`. Los 768 parches coinciden con Ghostscript con un error máximo de un nivel por canal. Poppler también coincide dentro de dos niveles salvo en cuatro canales extremos de las combinaciones blanco sobre negro y negro sobre blanco. Allí los lectores difieren en 255 niveles. Centollo conserva la respuesta de Ghostscript en esos extremos.

```bash
python3 -B checks/local.py
cargo test --release --workspace --locked
cargo test --release --locked --test longevity --test large_document -- --ignored
cargo build --release --locked --bin centollo-arena
python3 -B checks/blends.py target/release/centollo-arena
```

El contraste de colores necesita NumPy, Pillow, Ghostscript y Poppler. Se ejecutaron 187 pruebas del espacio de trabajo más las dos de permanencia y de capacidad de 2.816 MiB. Los controles locales incluyeron seis perfiles, consumidores externos, instalación, formato, Clippy y documentación. Para esos controles se desactivó LTO y se usaron 16 unidades de generación de código. Se comprobó Rust 1.95 con `cargo check --release --locked --all-targets` en Linux. Para Linux y Android ARM64 se ejecutó `cargo check` con `codecs`. Queda pendiente la ejecución nativa fuera de Linux x86-64.

## PDF Arena y tamaño

Se usaron la revisión `e1f43df`, la semilla `860008013` y el lado mayor de 1.000 píxeles. Las rondas se alternaron en orden A, B, B, A, A, B. Se presentan las medianas de los tiempos por ronda y el mayor pico RSS entre las sesiones de las tres rondas por binario.

| Medida | A | B |
| --- | ---: | ---: |
| Sesiones completadas por ronda | 15/15 | 15/15 |
| Tiempo total | 6,775 s | 6,687 s |
| Dibujo | 5,952 s | 5,843 s |
| Mayor pico RSS | 146,2 MiB | 146,7 MiB |
| Adaptador completo en Linux | 11,77 MiB | 13,33 MiB |

Los tiempos de A fueron 6,689, 6,903 y 6,775 segundos. Los de B fueron 6,648, 6,863 y 6,687 segundos. Las 15 huellas de imágenes y las ocho comparaciones con referencia coinciden en todas las rondas. La diferencia de medianas de 88 ms es menor que la dispersión de cada grupo. Para comparar cambios de código se usan los dos binarios medidos en esta sesión. El informe anterior corresponde a otro momento de carga del equipo.

El perfil completo incorpora Noto Sans Arabic, HarfRust y su versión de `read-fonts`. Se pueden excluir esos recursos eligiendo `habitual` o activando solo las opciones necesarias. [dependencies.py](../checks/dependencies.py) verifica el grafo para 17 perfiles y cinco destinos. El perfil mínimo conserva las dos dependencias locales de sintaxis y rasterización.
