# Motor nativo en PDF Arena

**20 de diciembre de 2026** · [Resumen](nativo/resumen.csv) · [Sesiones](nativo/sesiones.csv) · [Tandas](nativo/tandas.csv) · [Latencias](nativo/latencias.csv) · [Huellas](nativo/huellas.txt)

El motor nativo terminó antes que la versión publicada en las seis tandas completas. Se redujo un 9,9 % el tiempo de proceso frente a 0.2.0 y un 26,7 % frente a la revisión nativa de partida. Las imágenes de las dos revisiones nativas coincidieron en las 15 sesiones y en las secuencias de navegación.

| Motor | Proceso | Dibujo | CPU | Pico RSS mediano | Fidelidad | Funciones | Interactividad |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.2.0 publicada | 11,123 s | 9,562 s | 109,169 s | 2.781,4 MiB | 75,98 % | 33/33 | 73,49 % |
| Nativo anterior | 13,664 s | 12,314 s | 100,583 s | 239,6 MiB | 99,36 % | 33/33 | 76,48 % |
| Nativo actual | **10,019 s** | **8,654 s** | **105,581 s** | **220,3 MiB** | **99,36 %** | **33/33** | **80,92 %** |

## Alcance

Linux x86-64, Intel Core i9-14900K, 32 CPU lógicas, Rust 1.97.0 en modo `release`. Se preparó el corpus de [PDF Arena e1f43df](https://github.com/devruso-php-caca/pdf-arena/tree/e1f43dff9cd781d5fe7a87b93b43c2d73a4a7dce) con la semilla 836952754. Se ejecutaron las 15 sesiones a 1.000 px en los seis órdenes posibles para los tres binarios. La revisión de desarrollo se distingue de la publicada por su huella. Las columnas `v2`, `base` y `nuevo` siguen el mismo orden que las filas de esta tabla.

Los tiempos suman las medianas de cada sesión. La CPU suma trabajo de varios hilos. El RSS se obtiene con `wait4` y se muestra el mayor pico mediano por sesión. El máximo absoluto de la nueva revisión fue 221,41 MiB. La copia privada de entrada de Gigapixel ocupa unos 2,5 GiB adicionales de almacenamiento. La fidelidad corresponde a ocho referencias matemáticas. La conformidad comprueba el color esperado en 33 PDF. La interactividad es la mediana de seis notas de Arena. Son medidas locales.

## Resultados y límites

- Los rellenos por lotes y el recorte por franjas conservan el orden de pintura. Frente a la revisión nativa anterior, Abismo bajó de 2,603 a 1,285 s y Cebolla de 1,336 a 0,547 s de dibujo.
- El procesamiento por bloques de imágenes RGB grandes redujo el dibujo de Gigapixel de 2,388 a 2,256 s. Sigue por encima de los 1,780 s de 0.2.0. El pico mediano en esta sesión aumentó 26,6 MiB frente a la revisión nativa anterior.
- El zoom a 4.000 px pasó de 54,89 ms en la versión publicada a 26,69 ms. El desplazamiento tardó 4,16 ms frente a 3,11 ms. Dos sesiones tuvieron mayor tiempo de dibujo que en la anterior revisión nativa, Guiones e Infinito en la página 1.
- El consumo de CPU cayó un 3,3 % frente a 0.2.0 y aumentó un 5,0 % frente al nativo anterior. Siguen pendientes la reducción del coste de imágenes grandes, las mallas y el acceso a páginas distantes.

Se comprobó [el umbral previo](nativo/umbral.csv) en dos tandas alternas antes de retirar la implementación anterior. La tabla principal se midió después de la retirada, con el perfil predeterminado. Las [semillas adicionales](nativo/semillas.csv) se cronometraron por separado y quedan fuera de esas seis tandas.

## Reparto entre vistas

Tras las seis tandas se ajustó el reparto de trabajadores entre vistas simultáneas. En el recorrido sintético de 1.000 páginas con dos vistas de 1.280 × 900 y teselas de 512 px, el p95 de detalle pasó de 13,19 a 4,918 ms al cambiar de página y de 22,692 a 9,878 ms al ampliar. Se conserva el mismo número de aciertos de caché. Los resúmenes de [antes](nativo/doble-antes.csv) y [después](nativo/doble-despues.csv) recogen las 5.398 peticiones por recorrido. Se puede repetir con `cargo build --release --example reading --locked` y `python3 -B checks/reading.py target/release/examples/reading prueba-doble --pair` con un directorio de salida nuevo.

En [dos tandas finales](nativo/final.csv), el binario con este ajuste tardó 9,898 y 10,058 s frente a 11,134 y 11,177 s de 0.2.0. Conservó los píxeles de las quince sesiones y de la navegación. La [lista de huellas](nativo/final-huellas.txt) identifica esta compilación como `candidato`.

## Ejecutar una prueba

Para generar un binario a partir de las fuentes, ejecuta `cargo build --release --locked --bin centollo-arena`. El comando `target/release/centollo-arena archivo.pdf 1000 salida 1` crea `salida_p1.ppm` y emite por la salida estándar los tiempos de apertura y dibujo. La [guía del motor](../docs/API.md) describe los perfiles y formatos disponibles.

[Licencia de PDF Arena](LICENSE-PDF-Arena) · [Índice de pruebas](README.md)
