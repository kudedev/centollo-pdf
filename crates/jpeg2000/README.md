# centollo-jpeg2000

Variante local de [hayro-jpeg2000 0.6.0](https://crates.io/crates/hayro-jpeg2000/0.6.0), de la [revisión original de Hayro](https://github.com/LaurenzV/hayro/tree/3edadef18b22fa36c9e836306beac99282fa1ff7/hayro-jpeg2000). Este paquete se mantiene en Centollo PDF y su versión se numera por separado.

Copyright (c) The Hayro Authors. Se conservan las licencias [Apache 2.0](LICENSE-APACHE) o [MIT](LICENSE-MIT).

SHA-256 del archivo `.crate` de origen en crates.io, antes de las modificaciones de Centollo

`a290bb5f51468fc428edf8099674e85ce10fdf5257d9b3cc144a3b7eb94f1776`

## Adaptaciones de Centollo

- `src/j2c/decode.rs` reparte filas de bloques entre hilos y reutiliza el equipo entre subbandas. Los bloques ausentes en todas las capas escriben ceros en su propia región. Cuando una tesela cubre el canal entero sin recorte ni remuestreo, el motor reconstruye directamente sobre el plano de destino.
- `src/j2c/idwt.rs` alterna el plano de destino con un espacio auxiliar para las resoluciones intermedias. Las transformadas inversas 5/3 y 9/7 combinan los pasos horizontales y verticales por filas y mantienen el tratamiento simétrico de los bordes.
- `src/j2c/arithmetic_decoder.rs` precalcula las dos transiciones del contexto MQ. `src/j2c/bitplane.rs` comparte los datos de los paquetes y reinicia las marcas de cada columna al escribirla.
- `src/lib.rs` reordena los canales moviendo sus búferes y permite convertir por separado el último componente para las máscaras de opacidad de PDF.

Se excluyen el adaptador para `image`, el ejemplo de conversión a PNG y el perfil CMYK exclusivo del adaptador. Se conservan los [perfiles de color utilizados](assets/README.md) con su [aviso CC0](assets/LICENSE.txt).

El manifiesto declara el paquete local sin publicación en crates.io. Para probarlo desde la raíz del repositorio se puede ejecutar `cargo test --locked -p centollo-jpeg2000`.
