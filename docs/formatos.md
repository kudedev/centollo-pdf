# Formatos y límites de Centollo PDF

[Inicio](../README.md) · [Opciones de compilación](API.md#elegir-una-compilación) · [Rendimiento y memoria](rendimiento.md)

Centollo lee y rasteriza PDF sobre un fondo blanco. Cada imagen de salida contiene tres canales RGB de 8 bits. Para abrir documentos con compresión, fuentes incrustadas o imágenes especiales, selecciona los códecs correspondientes al compilar.

## Alcance actual

| Área | Funciona en las pruebas | Límites conocidos |
| --- | --- | --- |
| Estructura | Tablas clásicas, flujos de referencias, `Prev`, `ObjStm`, herencia e índice progresivo | La recuperación manual solo corrige desviaciones pequeñas de `startxref` con una única tabla clásica. `Encrypt` da `Unsupported` |
| Dibujo | Curvas, rellenos, trazos, guiones, recortes y formularios. Lista acotada para reutilizar instrucciones a distintas escalas | La lista se descarta al superar su presupuesto o encontrar una imagen en línea. El índice de cajas cubre rellenos simples y las imágenes se descartan por sus esquinas. Los trazos y grupos aún se recorren. Los trazados extremadamente densos usan estimaciones de cobertura |
| Imágenes | Flate por ventanas, ASCIIHex, ASCII85, LZW, RunLength, predictores, paletas, máscaras, transparencia y reducción | Hay variantes de predictores, imágenes en línea y combinaciones de filtros pendientes. JBIG2 requiere más muestras |
| Texto | TrueType, Type 1, CFF, Type 3, CID `Identity-H` y `Identity-V` con `W2` y `DW2`, `ToUnicode`, `ActualText`, relleno, trazo, recorte y lectura por posición | Quedan variantes de Type 3, mapas CJK, escritura vertical y diseños complejos. La sustitución por Noto Sans cambia métricas y apariencia |
| Color y composición | Gray, RGB, CMYK aproximado, Indexed en imágenes y vectores, Lab, Separation y DeviceN de hasta dos tintas en vectores, funciones 0 lineal, 2, 3 y 4, perfiles ICC en imágenes, sombreados 1–7, patrones de mosaico coloreado y de sombreado, grupos aislados, grupos no aislados de composición normal sin calado, grupos vacíos, máscaras y sobreimpresión de negro CMYK con K al 100 % en trazos y rellenos | Faltan gestión ICC completa, sobreimpresión de otras tintas, grupos con calado que pintan marcas, variantes de mallas, patrones sin color o con estado gráfico propio y varios modos de composición |
| Interacción | Etiquetas, destinos, marcadores, capas y apariencias normales de anotaciones y widgets | Sin regeneración de campos, escritura ni edición |

## Geometría y color

Las matrices singulares y las que tienen un determinante fuera del rango finito de doble precisión carecen de inversa. Una transformación de imagen sin inversa se omite. Los puntos no finitos de un trazado dan un error de geometría.

Las mallas de Coons y tensoriales admiten RGB directo con coordenadas de 16 bits, componentes y banderas de 8 bits. La subdivisión comparte resolución entre parches contiguos y se limita a 128 divisiones por lado. El orden de los puntos sigue [PDF Reference, segunda edición, pp. 239–242](https://printtechnologies.org/standards/files/pdfrefman_v1-3.pdf#page=256). Los vectores Lab admiten punto negro nulo y se adaptan desde el blanco del documento a D65 para obtener sRGB mediante Bradford, según las [conversiones de referencia de CSS Color 4](https://www.w3.org/TR/2026/CRD-css-color-4-20261201/).

Estas capacidades dependen del documento y del perfil. Conviene validar visualmente los formatos de interés. [Componentes y avisos](../vendor/README.md).
