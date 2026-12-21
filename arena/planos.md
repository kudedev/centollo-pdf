# Centollo PDF · Planos, lectura por bloques y zoom

**20 de diciembre de 2026** · [Revisión anterior](fidelidad.md) · [Texto](planos/lectura.csv) · [Dibujo](planos/documentos.csv) · [Regiones y teselas](planos/zoom.csv)

Se ha comparado el motor propio de esta rama con el estado de la revisión de fidelidad, en Linux x86-64, Rust 1.97.0 y Poppler 26.01.0. Se usaron `--no-default-features --features codecs,arena` y los mismos 17 documentos locales. Se verificaron las huellas SHA-256 y el orden de las 288 páginas. Se pudieron leer y dibujar 285. Las tres de `STM32H7XX_M_schematics.pdf` siguen indicando cifrado sin soporte. Los resultados son locales y no dan una posición en PDF Arena.

## Lectura

| Medida respecto a `pdftotext` | Anterior | Actual |
| --- | ---: | ---: |
| Similitud de palabras en orden, 285 páginas | 72,36 % | 76,94 % |
| Las 85 páginas de los tres planos más densos | 37,40 % | 48,32 % |
| Otras 200 páginas | 97,68 % | 97,69 % |
| Similitud de caracteres en orden, 285 páginas | 80,45 % | 83,98 % |
| Texto idéntico tras normalizar y quitar blancos | 116 | 117 |
| Mismo recuento por carácter | 226 | 226 |
| Caracteres de sustitución U+FFFD | 0 | 0 |

La [métrica de la revisión anterior](fidelidad.md#resultados) suma la longitud de las subsecuencias comunes más largas por página y calcula el doble de la suma entre el total de elementos de ambos lectores. El orden de los operadores sigue disponible en `text_page`. En `reading_page` se compararon la ordenación por filas, las cuadrículas fijas y la partición por franjas sin texto. Se eligió esta última para páginas de rótulos dispersos. La escala procede del tamaño mediano de letra. Se proyectan las cajas de todos los glifos y se divide el conjunto hasta 24 niveles. Una zona con muchos rótulos girados favorece los canales verticales. La orientación local permite reunir palabras vecinas de distintos objetos de texto sin perder las posiciones de selección.

En prosa se conservan las líneas y las claves de tablas sencillas. Se separan algunas leyendas laterales y columnas desalineadas cuando hay líneas largas a ambos lados de un canal libre. La prueba con `Hardware_Cartridge_Design_Guide.pdf` mantiene unido el párrafo de especificaciones y sitúa después las leyendas `PIN 1` y `Top view`.

En **80 páginas** aumenta el número de palabras en orden, en **202** se mantiene y en **3** baja. Las tres son `CM5_MINIMA_3.pdf` página 6 (83 a 78) y `vme-wren.pdf` páginas 7 (129 a 125) y 24 (276 a 266). En el segundo documento, por ejemplo, los números de pin pueden quedar separados de sus señales. Ninguna de las 116 coincidencias completas se pierde.

Las 27 páginas que retrocedieron en la revisión anterior mejoran. Veinte igualan o superan su valor inicial. Siguen por debajo `vme-wren.pdf` páginas 9, 12, 13, 26, 33 y 42 y `demoboard-prelim-v1-0-3.pdf` página 1. Para verificarlo se cruzan los dos CSV de lectura por `sha256` y `page`. El valor inicial es `before_lcs_words` del [CSV previo](fidelidad/lectura.csv). Su `after_lcs_words` coincide con `before_lcs_words` del [actual](planos/lectura.csv). La comparación con un único lector es orientativa, especialmente en circuitos sin orden lineal.

## Trazos y zoom

Antes de construir un contorno continuo se comprueba si queda entero al mismo lado de la región, con espacio para el grosor transformado, las puntas, los ingletes y un píxel de margen. Las curvas usan sus puntos ya aplanados. Los remates se aplican a los extremos abiertos. Los vértices interiores usan la unión indicada en el PDF, incluso en los trazados cerrados. Los discos reutilizan una circunferencia de 32 vértices.

En líneas horizontales aisladas con ejes alineados, sin discontinuidades y con composición y recorte sencillos, se integra el grosor de la línea en cada subfila. Así se conserva la tinta de una línea de 0,1 px que caiga entre dos muestras. Para remates redondos pequeños se usa la anchura media de cada sección de elipse. Los grandes conservan el contorno. Las pruebas incluyen recorte fraccional, escala desigual, cizalla, puntos repetidos, extremos abiertos, uniones y trazos que entran desde fuera de la región.

Se midieron **siete zonas** en seis páginas de esquemas y un formulario. Cada zona de 255 × 193 px se dibujó de una vez y en cuatro teselas contiguas con cortes a 127 y 96 px. Las 21 combinaciones coinciden píxel a píxel en las tres repeticiones. Se alternó el orden de los binarios y se promedió la mediana de cada caso. Menos tiempo es mejor.

| Lado mayor proyectado | Región anterior | Región actual | Cuatro teselas antes | Cuatro teselas ahora |
| ---: | ---: | ---: | ---: | ---: |
| 448 px | 78,51 ms | 29,97 ms | 287,73 ms | 59,05 ms |
| 1.792 px | 77,25 ms | 16,68 ms | 292,62 ms | 48,06 ms |
| 7.168 px | 76,01 ms | 14,73 ms | 301,20 ms | 43,20 ms |
| Media | 77,26 ms | 20,46 ms | 293,85 ms | 50,10 ms |

El reloj empieza con el documento abierto y la geometría consultada. Se crea un renderizador para la región y otro para las cuatro teselas consecutivas. El tiempo de las teselas incluye la comparación. Se excluyen el arranque, la escritura del PPM y el cálculo de las referencias. No se mide la interfaz gráfica. Hay variabilidad entre ejecuciones.

### Error de imagen

Se compara el error absoluto medio de los canales RGB de 0 a 255. Para cada región se generó con `pdftoppm` la misma zona ampliada y se promediaron los bloques hasta el tamaño de salida. El CSV conserva también el percentil 99 de las diferencias. Los cuatro empates a 16× incluyen el formulario. En las otras 17 vistas el error disminuye.

| Promedio de 21 vistas | Anterior | Actual |
| --- | ---: | ---: |
| Referencia 4× | 1,370 | 1,575 |
| Referencia 8× | 1,700 | 1,407 |
| Referencia 16× | 1,621 | 1,281 |

**La referencia a 4× empeora.** La cuadrícula de cuatro subfilas del rasterizador anterior coincide en frecuencia con ese muestreo. Con las referencias más densas la cobertura integrada obtiene menor error medio. La comparación directa a 448 px de las 285 páginas completas pasa de 6,245 a 6,225. A esa escala mejoran 113 páginas, 145 se mantienen y 27 empeoran, con un aumento máximo de 0,062. En las ocho páginas completas con tres escalas, el error medio a 8× baja de 1,821 a 1,534 y a 4× sube de 1,860 a 1,954.

## Repetir las mediciones

Se necesitan Bash, Poppler, Python con NumPy y Pillow y las rutas de los documentos en `pdfs.txt`, una por línea, en el orden de los CSV. Para la referencia de tiempos se compiló [el mismo ejemplo](../examples/vector_zoom.rs) con el código de la revisión previa. Guardar ese binario como `$ZOOM_ANTERIOR` y el extractor previo como `$TEXTO_ANTERIOR`. Los directorios y los CSV de salida deben estar libres.

```bash
cargo build --release --locked --no-default-features --features codecs,arena \
  --bin centollo-arena --example text_pages --example vector_zoom
mapfile -t pdfs < pdfs.txt
python3 -B checks/ordinary.py target/release/centollo-arena resultados "${pdfs[@]}" \
  --text-binary target/release/examples/text_pages
python3 -B checks/fidelity.py "$TEXTO_ANTERIOR" resultados "${pdfs[@]}" \
  --sample vme-wren.pdf@1 --sample vme-wren.pdf@3 --sample vme-wren.pdf@13 \
  --sample default-testpage.pdf@1 --sample form_english.pdf@1 --sample form_russian.pdf@1 \
  --sample libtasn1.pdf@8 --sample manual.pdf@8
python3 -B checks/vector_zoom.py "$ZOOM_ANTERIOR" target/release/examples/vector_zoom \
  zoom.csv "${pdfs[@]}" --count 3
```

`pages.csv` y `fidelity.csv` son respectivamente `documentos.csv` y `lectura.csv` en esta carpeta. El [control de zoom](../checks/vector_zoom.py) rechaza regiones inestables o diferencias entre una región nueva y sus teselas. Es posible comprobar solo la consistencia de las teselas pasando dos veces el mismo ejecutable. En ese caso los tiempos no constituyen una comparación entre versiones.

En Linux se comprobaron cinco perfiles con consumidores externos, formato, documentación y Clippy. Pasaron 83 pruebas del perfil `codecs,arena` y 484 del espacio de trabajo predeterminado. Son conjuntos que se solapan. La prueba de 2.816 MiB pasó por separado. Con Rust 1.95.0 se comprobaron las 57 pruebas de integración nativas y las 13 del rasterizador.
