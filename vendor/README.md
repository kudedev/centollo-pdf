# Componentes incluidos en centollo-pdf

Estos paquetes se compilan desde el repositorio. Sus manifiestos apuntan a las demás bibliotecas locales mediante rutas relativas para que un consumidor de `centollo-pdf` use las mismas adaptaciones. Las versiones identifican el código de partida. Se conservan las licencias y los avisos de cada paquete.

| Componente | Modificaciones o función en el motor | Licencia |
| --- | --- | --- |
| [hayro-syntax 0.10.0](hayro-syntax/) | Índice diferido de páginas, referencias grandes, lectura de flujos y grupo de hilos | [MIT](hayro-syntax/LICENSE-MIT) o [Apache-2.0](hayro-syntax/LICENSE-APACHE) |
| [hayro-font 0.6.0](hayro-font/) | Lectura de fuentes. Se ha adaptado el manifiesto para compartir `hayro-syntax` | [MIT](hayro-font/LICENSE-MIT) o [Apache-2.0](hayro-font/LICENSE-APACHE) |
| [hayro-interpret 0.10.0](hayro-interpret/) | Índice espacial, formularios, mallas y evaluación de funciones de sombreado | [MIT](hayro-interpret/LICENSE-MIT) o [Apache-2.0](hayro-interpret/LICENSE-APACHE) |
| [hayro 0.10.0](hayro/) | Cachés adaptativas de detalle y formularios, imágenes por franjas, patrones, recortes y cobertura de trazados | [MIT](hayro/LICENSE-MIT) o [Apache-2.0](hayro/LICENSE-APACHE) |
| [vello_cpu 0.4.0](vello_cpu/) | Procesamiento paralelo de trazados independientes y composición en orden | [MIT](vello_cpu/LICENSE-MIT) o [Apache-2.0](vello_cpu/LICENSE-APACHE) |
| [scan-inflate 0.1.0](scan-inflate/) | Descompresión reanudable de flujos Flate mediante `libz-rs-sys` y reducción RGB con NEON en ARM64 | [Apache-2.0](scan-inflate/LICENSE-APACHE) |

Los cuatro primeros paquetes proceden de [Hayro](https://github.com/LaurenzV/hayro). El rasterizador `vello_cpu` procede de [Vello](https://github.com/linebender/vello). Los manifiestos se han ajustado a las fuentes y recursos incluidos aquí. Las demás dependencias de compilación se identifican en [Cargo.lock](../Cargo.lock).

## Recursos

- Las fuentes de sustitución de [hayro-font](hayro-font/assets/README.md) conservan el [aviso de PDFium y Foxit](hayro-font/assets/LICENSE_FOXIT).
- Los [perfiles ICC de color](hayro-interpret/assets/README.md) se distribuyen bajo CC0-1.0.
- Las pruebas usan [Noto Sans Regular](tests/fonts/NotoSans-Regular.ttf) bajo la [SIL Open Font License](tests/fonts/OFL.txt) y cuatro [PDF sintéticos](tests/pdfs/) de tamaño reducido.
- La [documentación de las mediciones](../arena/README.md) identifica la versión y la licencia de PDF Arena.
