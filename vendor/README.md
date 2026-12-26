# Componentes incluidos en centollo-pdf

El repositorio incluye los siguientes componentes locales para procesar imágenes y flujos comprimidos.

| Componente | Modificaciones o función en el motor | Licencia |
| --- | --- | --- |
| [scan-inflate 0.1.0](scan-inflate/) | Lectura propia de bloques dinámicos, descompresión reanudable de Flate mediante `libz-rs-sys` y reducción RGB con AVX2 en x86-64 y NEON en ARM64 | [Apache-2.0](scan-inflate/LICENSE-APACHE) |
| [centollo-ccitt](../crates/ccitt/) | Grupos 3 y 4, salida de un bit por píxel y polaridad de PDF | [MIT](../crates/ccitt/LICENSE-MIT) o [Apache-2.0](../crates/ccitt/LICENSE-APACHE) |
| [centollo-jbig2](../crates/jbig2/) | JBIG2 con salida compacta y CCITT local para las regiones MMR | [MIT](../crates/jbig2/LICENSE-MIT) o [Apache-2.0](../crates/jbig2/LICENSE-APACHE) |
| [centollo-jpeg2000](../crates/jpeg2000/) | Paralelismo por filas de bloques y conversión independiente del canal de opacidad | [MIT](../crates/jpeg2000/LICENSE-MIT) o [Apache-2.0](../crates/jpeg2000/LICENSE-APACHE) |

Los tres decodificadores proceden de [Hayro, revisión `3edadef`](https://github.com/LaurenzV/hayro/tree/3edadef18b22fa36c9e836306beac99282fa1ff7). Copyright (c) The Hayro Authors. Cada directorio conserva las dos licencias, documenta las modificaciones y registra la versión y el SHA-256 del paquete de origen. Los [perfiles de JPEG 2000](../crates/jpeg2000/assets/README.md) conservan su [aviso CC0](../crates/jpeg2000/assets/LICENSE.txt).

## Recursos

- [Chrom Serif OTF](../assets/chromserif/ChromSerif.cff) se usa para la fuente estándar Times-Roman sin incrustar. El programa CFF procede de [PDFium, FoxitSerif.cpp](https://pdfium.googlesource.com/pdfium/+/8d9f8aba18d48f3433103eae6851cde525821a26/core/fxge/fontdata/chromefontdata/FoxitSerif.cpp). Se conserva sin modificar el contenido binario de `kFoxitSerifFontData` (19 469 bytes, SHA-256 `4f57d2b9d884af8f907bf22df6019b52d86cbf6214fdbd02b1ae05472a543f35`). Incluye los [avisos y la licencia BSD de tres cláusulas](../assets/chromserif/LICENSE) al distribuir un binario con `fonts`.

- [Chrom Symbol OTF](../assets/symbols/ChromSymbol.cff) y [Chrom Dingbats OTF](../assets/symbols/ChromDingbats.cff) sustituyen a Symbol y ZapfDingbats sin incrustar. Proceden de PDFium, revisión `8d9f8aba18d48f3433103eae6851cde525821a26`, archivos [FoxitSymbol.cpp](https://pdfium.googlesource.com/pdfium/+/8d9f8aba18d48f3433103eae6851cde525821a26/core/fxge/fontdata/chromefontdata/FoxitSymbol.cpp) y [FoxitDingbats.cpp](https://pdfium.googlesource.com/pdfium/+/8d9f8aba18d48f3433103eae6851cde525821a26/core/fxge/fontdata/chromefontdata/FoxitDingbats.cpp). Se conserva sin modificar su contenido binario (16 729 bytes, SHA-256 `47967d055530e7357088a08403115425643ec2cdfd6201ba8af0fbd7116c1539`, y 29 513 bytes, SHA-256 `845c752392b6c914fb989c75a08b7792b88f542d2499042ef2889f8c814a16ed`). Se distribuyen con la misma [licencia BSD de tres cláusulas](../assets/chromserif/LICENSE) que Chrom Serif, que hay que incluir en un binario con `fonts`.

- [DejaVu Sans](../assets/symbols/DejaVuSans.ttf) aporta los símbolos al recomponer texto con `write` y `fonts`. Fuente sin modificar del paquete fonts-dejavu-core, con su [licencia](../assets/symbols/LICENSE).

- [Liberation Fonts 2.1.5](https://github.com/liberationfonts/liberation-fonts/releases/tag/2.1.5) aporta las familias Sans, Serif y Mono. Los [12 archivos TrueType](../assets/liberation/) proceden del paquete `fonts-liberation` 1:2.1.5-3build1 y se distribuyen sin modificar. El [aviso y la licencia SIL OFL 1.1](../assets/liberation/OFL.txt) acompañan a las fuentes. Incluye ese aviso al distribuir un binario con `fonts`.
- [Noto Sans Arabic Regular](../assets/arabic/NotoSansArabic-Regular.ttf) se incluye sin modificaciones desde el paquete `fonts-noto-core`. Distribuye su [aviso y licencia SIL OFL 1.1](tests/fonts/OFL.txt) y la [licencia MIT de HarfRust](LICENSE-HARFRUST) cuando actives `arabic`.
- El repositorio conserva [Noto Sans Regular](tests/fonts/NotoSans-Regular.ttf) bajo la [SIL Open Font License](tests/fonts/OFL.txt) y cuatro [PDF sintéticos](tests/pdfs/) de tamaño reducido.
- Los [mapas de Adobe](../assets/cjk/) proceden de `poppler-data` 0.4.12-1build1. Se distribuyen como tablas de rangos comprimidas con sus [avisos de Adobe](../assets/cjk/ADOBE.txt). Droid Sans Fallback procede de `fonts-droid-fallback` 1:8.1.0r7-1~1.gbp36536bbuild1 y se almacena comprimida sin cambiar los datos TrueType. La fuente utiliza [Apache 2.0](../LICENSE). Incluye los avisos de Adobe y [NOTICE](../NOTICE) al distribuir `cjk`.
- [Los PDF de prueba de contraseña](../tests/data/) se generan con [checks/protected.py](../checks/protected.py) y pikepdf 10.18.5. Solo hace falta el generador para crear nuevas muestras.

Para regenerar los recursos en un equipo con los dos paquetes de datos se puede ejecutar `python3 -B checks/cjk.py /usr/share/poppler/cMap /usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf`. El binario usa los recursos incluidos y prescinde de Poppler al abrir y dibujar.

## Dependencias

El [inventario de licencias](licencias-independiente.csv) enumera los paquetes y sus licencias declaradas, incluidos los opcionales y de pruebas. Para regenerarlo desde ese paquete se usa `python3 -B checks/licenses.py`. Las entradas del propio árbol se identifican por nombre y versión. Para los paquetes de registro se incluye la suma de Cargo.lock.

Los paquetes locales `centollo-syntax`, `centollo-raster` y `centollo-gpu` se distribuyen con la licencia [Apache 2.0](../LICENSE) del repositorio. En el perfil mínimo los dos primeros usan solo la biblioteca estándar. El tercero solo entra con `offload` o `gpu`. Con `passwords`, el lector de sintaxis utiliza [pdf-crypt](https://docs.rs/pdf-crypt/0.1.0-alpha.2/pdf_crypt/) para autenticar la contraseña y leer los datos protegidos. Esta dependencia está en fase alfa. Los datos Unicode cuentan con su [aviso de licencia](LICENSE-UNICODE).

| Componente opcional | Uso | Licencia declarada en el manifiesto fijado |
| --- | --- | --- |
| pdf-crypt 0.1.0-alpha.2 | Manejador estándar de contraseñas | MIT o Apache-2.0 |
| unicode-bidi 0.3.18 | Orden de lectura por línea | MIT o Apache-2.0 |
| unicode-normalization 0.1.26 | Equivalencias de búsqueda | MIT o Apache-2.0, y Unicode-3.0 |
| unicode-segmentation 1.14.0 | Grafemas y límites de palabra | MIT o Apache-2.0 |
| harfrust 0.15.0 | Formas contextuales y ligaduras de la fuente árabe de sustitución | [MIT](LICENSE-HARFRUST) |
| skrifa 0.50.0 | Métricas y contornos, incluida la opción Type 1 | MIT o Apache-2.0 |
| zune-jpeg 0.5.17 | JPEG | MIT, Apache-2.0 o Zlib |
| brotli-decompressor 5.0.3, con alloc-no-stdlib 2.0.4 y alloc-stdlib 0.2.4 | Flujos comprimidos con Brotli | BSD-3-Clause o MIT |
| fearless_simd 1.3.0 | Evaluación por lotes de funciones | Apache-2.0 o MIT |
| [roxmltree 0.21.3](LICENSE-ROXMLTREE) | Lectura estructural de paquetes XMP durante la escritura | MIT o Apache-2.0 |
| zlib-rs 0.6.10 | Compresión de flujos PDF en la copia optimizada | Zlib |
| libz-rs-sys 0.6.10 | Interfaz de zlib-rs para scan-inflate | Zlib |
| rsa 0.10.0, p256 0.14.0 y p384 0.14.0 | Comprobación de firmas con `verification`. Solo usan claves públicas | MIT o Apache-2.0 |
| sha1 0.11.0 | Firmas antiguas y respuestas OCSP con `verification` | MIT o Apache-2.0 |
| wgpu 30.0.2, con naga 30.0.2 | Acceso a Vulkan, Metal o DirectX 12 con `gpu` | MIT o Apache-2.0 |
| bytemuck 1.25 | Copia de enteros a los búferes de la GPU con `gpu` | Zlib, Apache-2.0 o MIT |

Desde 1.8.0, [el inventario de dependencias](../checks/dependencies.py) comprueba que ningún perfil incorpora paquetes externos `hayro` o `hayro-*`. El árbol de cada perfil se comprueba desde un [consumidor externo](../checks/consumer.py). Los documentos que genera [la comparación de texto](../checks/compare.py) usan fuentes locales de la máquina de pruebas. Poppler y Ghostscript se ejecutan como procesos de referencia independientes.

La opción `icc`, incluida en `habitual`, usa `moxcms` 0.8.2 con la característica `lut` (BSD-3-Clause o Apache-2.0) para transformar muestras de imágenes, trazos y rellenos. La conversión predeterminada de DeviceCMYK usa una copia de [CGATS001Compat-v2-micro.icc](../assets/icc/CGATS001Compat-v2-micro.icc) de Compact ICC Profiles, [CC0-1.0](../assets/icc/CGATS_LICENSE.txt). Las pruebas RGB y de gris generan sus perfiles en memoria.

Con `arabic`, HarfRust usa `read-fonts` 0.46.0 y skrifa usa 0.47.0. Se conservan las dos versiones para mantener el soporte Type 1. El perfil `habitual` prescinde de HarfRust y de la fuente árabe.

La opción `write` usa `tempfile` para publicar copias sin sobrescribir destinos y `getrandom` para renovar el segundo identificador de un PDF que ya tiene el par de identificadores. La lectura de XMP emplea `roxmltree` y la optimización con `flate` usa `zlib-rs`. Las bibliotecas figuran en el [inventario de licencias](licencias-independiente.csv). Las herramientas de verificación externa de [escritura](../docs/escritura.md) se ejecutan por separado.
