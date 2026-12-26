# centollo-jbig2

Variante local de [hayro-jbig2 0.5.0](https://crates.io/crates/hayro-jbig2/0.5.0), de la [revisión original de Hayro](https://github.com/LaurenzV/hayro/tree/3edadef18b22fa36c9e836306beac99282fa1ff7/hayro-jbig2). Este paquete se mantiene en Centollo PDF y su versión se numera por separado.

Copyright (c) The Hayro Authors. Se conservan las licencias [Apache 2.0](LICENSE-APACHE) o [MIT](LICENSE-MIT).

SHA-256 del archivo `.crate` de origen en crates.io, antes de las modificaciones de Centollo

`6401fb0161ebf988b07b23e5b65589f130b3aa4cc812d474af5792729f468af6`

## Adaptaciones de Centollo

El decodificador de regiones MMR y la cancelación usan [centollo-ccitt](../ccitt/). Se han adaptado `src/cancel.rs` y `src/decode/generic.rs`. En `src/lib.rs`, `PageBitmap::store_packed_into` convierte las palabras del mapa de bits a filas PDF de un bit por píxel. Invierte la polaridad y descarta el relleno de cada palabra. Se excluye la integración opcional con `image`.

En `src/arithmetic_decoder.rs` se precalculan las transiciones de cada estado MQ para los dos símbolos posibles. En las cuatro plantillas predeterminadas de regiones genéricas, `src/decode/generic.rs` puede resolver una fila blanca entera cuando las filas de referencia están en blanco y el intervalo aritmético garantiza todos los símbolos sin renormalizar. El resto de las filas se procesa por palabras, bytes o píxeles.

El manifiesto declara el paquete local sin publicación en crates.io. Para probarlo desde la raíz del repositorio se puede ejecutar `cargo test --locked -p centollo-jbig2`.
