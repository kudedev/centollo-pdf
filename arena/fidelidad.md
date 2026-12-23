# Centollo PDF · Fidelidad de lectura y dibujo

**20 de diciembre de 2026** · [Guía de la API](../docs/API.md#copiar-y-buscar-en-el-orden-de-lectura) · [Lectura por página](fidelidad/lectura.csv) · [Dibujo por página](fidelidad/documentos.csv)

Se contrastaron los mismos 17 PDF y las mismas 288 páginas de la primera muestra. Las huellas de los originales coinciden. El perfil utilizado en Linux x86-64 fue `codecs,arena` sin las características predeterminadas, con Rust 1.97.0 y Poppler 26.01.0. Todas las páginas que ya se dibujaban produjeron archivos PPM idénticos a los de la compilación anterior a 448 px. La comparación de texto enfrenta la salida disponible antes de esta revisión con el nuevo modo de lectura. La extracción por orden de operadores sigue disponible.

## Resultados

| Medida | Antes | Ahora |
| --- | ---: | ---: |
| Páginas con imagen | 282/288 | 285/288 |
| Páginas con extracción completada | 285/288 | 285/288 |
| Texto exacto tras normalizar y quitar espacios | 58/285 | 116/285 |
| Misma cantidad de cada carácter sin exigir orden | 142/285 | 226/285 |
| Similitud de caracteres en orden | 73,69 % | 80,45 % |
| Similitud de palabras en orden | 35,29 % | 72,36 % |
| Apariciones del carácter de sustitución U+FFFD | 1.034 | 0 |

La comparación usa `pdftotext -enc UTF-8`. Se aplica NFC, se separan palabras por espacios en blanco y se mantienen mayúsculas, signos y ligaduras. Para caracteres se concatenan las palabras. Las coincidencias completas incluyen las páginas sin texto. Ninguna de las 58 páginas que coincidían íntegramente perdió esa condición. Las otras 169 páginas siguen teniendo alguna discrepancia. Comparando en cambio `--raw` con `pdftotext -raw`, coinciden 237 de las 285 tanto antes como después.

La similitud usa la subsecuencia común más larga (LCS) de cada página. Se suman sus longitudes y se divide el doble de la suma por la cantidad de elementos de ambos lectores. Una palabra añadida o perdida afecta a la puntuación y las páginas largas pesan más. Se verificó el cálculo contra programación dinámica en 3.969 parejas de cadenas cortas.

**Límites de la comparación.** La cantidad de palabras comunes en orden aumentó en 248 páginas, disminuyó en 27 y no varió en 10. En caracteres las cifras fueron 130, 8 y 147. Los planos con etiquetas dispersas concentran las discrepancias. Como diagnóstico adicional, al separar las 85 páginas de `CM5_MINIMA_3.pdf`, `vme-wren.pdf` y `demoboard-prelim-v1-0-3.pdf`, la similitud de palabras del resto subió del 44,83 % al 97,68 %. Las cifras de la tabla incluyen también esos planos. En varias cabeceras de manuales Poppler intercala el título central antes del extremo izquierdo. Se ha conservado la lectura visual de izquierda a derecha. Coincidir con un único lector no demuestra corrección.

## Cambios

- `Document::reading_page` reconstruye los espacios entre fragmentos, reúne líneas, reconoce dos columnas separadas y diferencia tablas de claves cortas. Conserva los índices pegados a la línea y las posiciones de búsqueda y selección. Evita repetir etiquetas superpuestas con el mismo texto y geometría. La unión de palabras partidas por guion es heurística.
- `Document::text_page` y `Document::text` mantienen el orden de los operadores. Conviene consultarlos para texto técnico y diseños ambiguos. En páginas con CID vertical o caracteres hebreos y árabes se conserva ese orden también al solicitar el modo de lectura.
- Las sustituciones `ActualText` nombradas, directas y anidadas conservan los cuadriláteros de todos los glifos asociados. Se aprovechan los anchos declarados aunque no se pueda dibujar el glifo. Se recuperaron tabulaciones y etiquetas UTF-16BE de texto invisible de fuente simple, entre ellas `±1%`.
- `form_english.pdf` y `form_russian.pdf` tenían grupos con calado cuyo flujo descomprimido estaba vacío. Se comprueba el contenido antes de omitirlos. Si hay marcas, la función continúa indicando que falta esa modalidad de composición.
- `default-testpage.pdf` se dibuja con la sobreimpresión de negro de proceso al 100 % en RGB. Las tintas parciales que no se pueden simular se pintan sin sobreimpresión (ISO 32000-2, 8.6.7). La prueba no acredita separaciones de imprenta.
- Las tres páginas de `STM32H7XX_M_schematics.pdf` siguen sin abrirse por cifrado. No se contabilizan como vacías ni como extracciones correctas.

## Trazos finos

El error medio RGB a 448 px puede estar dominado por el grosor mínimo de trazo del lector de referencia. Se comparó la misma salida de Centollo con Poppler a 448 px y con el promedio de bloques de 4 × 4 y 8 × 8 de referencias generadas a 1.792 y 3.584 px. Cada comparación usa la parte común con píxeles completos. Se conservan las tres mediciones de ocho páginas en el [CSV](fidelidad/lectura.csv).

| Página | Referencia directa | Promedio 4 × 4 | Promedio 8 × 8 |
| --- | ---: | ---: | ---: |
| `vme-wren.pdf`, 3 | 39,54 | 3,80 | 4,38 |
| `vme-wren.pdf`, 13 | 27,60 | 2,13 | 3,14 |
| `form_english.pdf`, 1 | 4,99 | 1,27 | 0,74 |
| `form_russian.pdf`, 1 | 6,77 | 1,63 | 0,91 |

Los resultados dependen del muestreo. Se mantiene el trazado a escala del documento. Siguen pendientes la evaluación de regiones ampliadas de los planos y la validación del orden en diseños complejos.

## Cómo repetir la prueba

Se necesita el ejecutable `text_pages` de la revisión anterior en `$ANTERIOR`, las herramientas de Poppler y Python con NumPy y Pillow. El primer documento se puede generar con `checks/compare.py`, que también utiliza Cairo y Ghostscript. Preparar `pdfs.txt` con las 17 rutas locales, una por línea, en orden de primera aparición en el CSV. Los archivos originales no se redistribuyen.

```sh
cargo build --release --locked --no-default-features --features codecs,arena --bin centollo-arena --example text_pages
mapfile -t pdfs < pdfs.txt
python3 -B checks/ordinary.py target/release/centollo-arena resultados "${pdfs[@]}" --text-binary target/release/examples/text_pages
python3 -B checks/fidelity.py "$ANTERIOR" resultados "${pdfs[@]}" \
  --sample vme-wren.pdf@1 --sample vme-wren.pdf@3 --sample vme-wren.pdf@13 \
  --sample default-testpage.pdf@1 --sample form_english.pdf@1 --sample form_russian.pdf@1 \
  --sample libtasn1.pdf@8 --sample manual.pdf@8
```

El primer guion crea una carpeta nueva y guarda `pages.csv` y los archivos intermedios. El segundo comprueba las huellas y el orden de las entradas, escribe `fidelity.csv` y calcula los indicadores. Las celdas vacías denotan una operación no completada o una escala sin medir.

Las pruebas de Linux incluyeron el guion local de cinco perfiles, clientes externos, formato, documentación, Clippy, 77 pruebas de `codecs,arena` y 480 del espacio de trabajo predeterminado. Las cifras se solapan. La prueba pesada que se omite de forma predeterminada pasó por separado con un documento de 2.816 MiB.
