# centollo-ccitt

Variante local de [hayro-ccitt 0.6.0](https://crates.io/crates/hayro-ccitt/0.6.0), de la [revisión original de Hayro](https://github.com/LaurenzV/hayro/tree/3edadef18b22fa36c9e836306beac99282fa1ff7/hayro-ccitt). Este paquete se mantiene en Centollo PDF y su versión se numera por separado.

Copyright (c) The Hayro Authors. Se conservan las licencias [Apache 2.0](LICENSE-APACHE) o [MIT](LICENSE-MIT).

SHA-256 del archivo `.crate` de origen en crates.io, antes de las modificaciones de Centollo

`7386a71562102ab9cdf8c0d48b30112f0fcd44660539c6b671a1d48a91c58833`

## Adaptaciones de Centollo

Los grupos 3 y 4 usan el mismo decodificador de cambios de color. La función `decode_packed_into` escribe los intervalos negros en filas de un bit por muestra, con la polaridad que indica el PDF. Comprueba el tamaño de salida y exige que lleguen las filas declaradas. El código añadido está en `src/packed.rs` y se exporta desde `src/lib.rs`.

En las filas bidimensionales, `src/codes.rs` identifica el modo y la longitud del código mediante una tabla de siete bits. Cuando se encadenan varios códigos verticales sin desplazamiento, `src/context.rs` copia en bloque los cambios de color que coinciden con la fila anterior. El borde derecho limita cuántos bits se consumen, incluso si la fila siguiente empieza con el mismo código.

El manifiesto declara el paquete local sin publicación en crates.io. Para probarlo desde la raíz del repositorio se puede ejecutar `cargo test --locked -p centollo-ccitt`.
