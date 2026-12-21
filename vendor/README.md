# Componentes incluidos en centollo-pdf

El repositorio incluye los siguientes componentes locales para procesar imágenes y flujos comprimidos.

| Componente | Modificaciones o función en el motor | Licencia |
| --- | --- | --- |
| [scan-inflate 0.1.0](scan-inflate/) | Lectura propia de bloques dinámicos, descompresión reanudable de Flate mediante `libz-rs-sys` y reducción RGB con AVX2 en x86-64 y NEON en ARM64 | [Apache-2.0](scan-inflate/LICENSE-APACHE) |
| [hayro-jpeg2000 0.6.0](hayro-jpeg2000/) | Procesamiento paralelo por filas de bloques con reutilización de hilos entre subbandas | [MIT](hayro-jpeg2000/LICENSE-MIT) o [Apache-2.0](hayro-jpeg2000/LICENSE-APACHE) |

El paquete base de [hayro-jpeg2000 0.6.0](https://crates.io/crates/hayro-jpeg2000/0.6.0) tiene SHA-256 `a290bb5f51468fc428edf8099674e85ce10fdf5257d9b3cc144a3b7eb94f1776` y corresponde a la revisión `3edadef18b22fa36c9e836306beac99282fa1ff7`. Se conservan las licencias y los dos [perfiles de color utilizados](hayro-jpeg2000/assets/README.md) con su [aviso CC0](hayro-jpeg2000/assets/LICENSE.txt). Se ha adaptado el manifiesto para incluir el decodificador sin el adaptador opcional para `image`, el ejemplo ni el perfil CMYK exclusivo del adaptador. Las modificaciones en `src/lib.rs`, `src/j2c/bitplane.rs` y `src/j2c/decode.rs` están marcadas en sus cabeceras.

## Recursos

- Las pruebas usan [Noto Sans Regular](tests/fonts/NotoSans-Regular.ttf) bajo la [SIL Open Font License](tests/fonts/OFL.txt) y cuatro [PDF sintéticos](tests/pdfs/) de tamaño reducido.

## Dependencias

El [inventario de licencias](licencias-independiente.csv) enumera los paquetes y sus licencias declaradas, incluidos los opcionales y de pruebas. Para regenerarlo desde ese paquete se usa `python3 -B checks/licenses.py`. Las entradas del propio árbol se identifican por nombre y versión. Para los paquetes de registro se incluye la suma de Cargo.lock.

Los paquetes locales `centollo-syntax` y `centollo-raster` se distribuyen con la licencia MIT del repositorio. Los dos dependen solo de la biblioteca estándar. La opción `fonts` utiliza la fuente de sustitución Noto Sans indicada arriba y su aviso OFL también en tiempo de ejecución.

| Componente opcional | Uso | Licencia declarada en el manifiesto fijado |
| --- | --- | --- |
| skrifa 0.50.0 | Métricas y contornos, incluida la opción Type 1 | MIT o Apache-2.0 |
| zune-jpeg 0.5.17 | JPEG | MIT, Apache-2.0 o Zlib |
| hayro-ccitt 0.6.0 | CCITT | Apache-2.0 o MIT |
| hayro-jbig2 0.5.0 | JBIG2 | Apache-2.0 o MIT |
| fearless_simd 1.3.0 | Evaluación por lotes de funciones | Apache-2.0 o MIT |
| libz-rs-sys 0.6.10 | Interfaz de zlib-rs para scan-inflate | Zlib |

Los tres códecs de la familia Hayro se usan por separado. El árbol de cada perfil se comprueba desde un [consumidor externo](../checks/consumer.py). Los documentos que genera [la comparación de texto](../checks/compare.py) usan fuentes locales de la máquina de pruebas. Poppler y Ghostscript se ejecutan como procesos de referencia independientes.

La opción `icc`, incluida en `habitual`, usa `moxcms` 0.8.2 con la característica `lut` (BSD-3-Clause o Apache-2.0) para transformar imágenes con perfil de color. La prueba CMYK usa una copia de [CGATS001Compat-v2-micro.icc](../tests/data/CGATS001Compat-v2-micro.icc) de Compact ICC Profiles, [CC0-1.0](../tests/data/CGATS_LICENSE.txt). Las pruebas RGB y de gris generan sus perfiles en memoria.
