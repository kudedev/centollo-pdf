# Formatos y límites de Centollo PDF

[Inicio](../README.md) · [Opciones de compilación](API.md#elegir-una-compilación) · [Rendimiento y memoria](rendimiento.md)

Centollo lee PDF y permite guardar copias con cambios. El rasterizador dibuja sobre un fondo blanco. Cada imagen de salida contiene tres canales RGB de 8 bits. Para abrir documentos con compresión, fuentes incrustadas o imágenes especiales, selecciona los códecs correspondientes al compilar.

## Alcance actual

| Área | Funciona en las pruebas | Límites conocidos |
| --- | --- | --- |
| Estructura | Tablas clásicas, flujos de referencias, `Prev` y [cierres vacíos](API.md#abrir-una-instantánea-y-corregir-un-desplazamiento), `ObjStm`, herencia e índice progresivo | La [recuperación controlada](compatibilidad-1.1.md) cubre el cierre ausente y desviaciones pequeñas de `startxref` con tabla clásica única |
| Protección | Con `passwords`, apertura con contraseña de usuario o propietario, lectura de permisos y de cadenas y flujos protegidos. Lectura de R4 y R6 y creación de copias R6 con `write` | Sin certificados ni filtros `Crypt` explícitos. Los adjuntos requieren permisos y el mismo filtro de cifrado que los flujos normales |
| Dibujo | Curvas, rellenos, trazos, guiones, recortes y formularios. Lista acotada para reutilizar instrucciones a distintas escalas | La lista se descarta al superar su presupuesto o encontrar una imagen en línea. El índice de cajas cubre rellenos simples y las imágenes se descartan por sus esquinas. Los trazos y grupos aún se recorren. Los trazados extremadamente densos usan estimaciones de cobertura |
| Imágenes | Flate por ventanas, ASCIIHex, ASCII85, LZW, RunLength, predictores, paletas, máscaras, transparencia y reducción | Hay variantes de predictores, imágenes en línea y combinaciones de filtros pendientes. JBIG2 requiere más muestras |
| Texto | TrueType, Type 1, CFF, Type 3, `MacRomanEncoding`, CID `Identity-H` y `Identity-V` con `W2` y `DW2`, `ToUnicode`, `ActualText`, mapas Unicode CJK, lectura bidireccional aproximada, relleno, trazo, recorte y lectura por posición | Quedan variantes de Type 3, mapas CJK, escritura vertical y diseños complejos. Los sustitutos latinos pueden cambiar métricas y apariencia. Symbol y ZapfDingbats sin incrustar usan DejaVu Sans |
| Color y composición | Gray, RGB, CMYK, Indexed, Lab, ICC, Separation y DeviceN vectorial de hasta ocho componentes, funciones 0 lineal, 2, 3 y 4, sombreados 1–7, patrones de mosaico y sombreado, calado y fondo de grupos no aislados compatibles, máscaras anidadas, planchas de tintas directas en trazados, 16 modos de fusión y simulación de sobreimpresión de proceso | [Límites de composición y tintas](compatibilidad-1.1.md#lectura), ICC completo, variantes de mallas y patrones con estado gráfico propio |
| Interacción | Etiquetas, destinos, marcadores, capas y apariencias normales de anotaciones y widgets. Una caja de apariencia vacía o un enlace con `Border []` conservan el destino sin dibujar un borde | Sin ejecución de acciones |
| [AcroForm](formularios.md) | Creación y edición de campos raíz. [Consulta, previsualización y guardado](API.md#formularios-acroform) de casillas, botones de opción, texto latino de una o varias líneas y listas o desplegables simples | Sin firma ni edición de contraseñas. Las apariencias generadas son aproximadas |
| [Datos XFA](formularios.md#datos-xfa) | XML XDP o paquetes, lectura de valores, copia sincronizada con controles estáticos de texto compatibles y exportación A4 para plantillas de flujo vertical | Sin ejecución de lógica, cálculos ni maquetación XFA general |
| [Adjuntos](formularios.md#archivos-adjuntos) | Índice EmbeddedFiles, extracción en memoria y edición del catálogo | Sin archivos externos ni edición de relaciones AF o anotaciones FileAttachment |
| [Escritura](escritura.md) | Copias completas e incrementales, anotaciones, giro, imágenes RGB y RGBA, valores y apariencias de controles | Destino nuevo. Sin modificación de originales cifrados o reparados, sin sustitución arbitraria de contenido ni borrado seguro |
| [Escritura avanzada](escritura-avanzada.md) | Propiedades Info y XMP, contenido vectorial, enlaces HTTP, HTTPS e internos, capas de texto OCR | XMP en UTF-8 sin DTD. Texto visible latino de una línea. Reconocimiento externo |
| [Optimización](escritura-avanzada.md#reducir-el-tamaño) | Flate sin pérdida, recursos compartidos, flujos de objetos y tabla comprimida | Requiere `write` y `flate`. El tamaño final puede aumentar |
| [Organización](paginas.md) | Inserción, selección, combinación, giro y recorte. Copia completa con marcadores, enlaces, numeración y campos compatibles | Se rechazan árboles de accesibilidad, importación de capas opcionales y formularios con recursos homónimos incompatibles |
| [Edición](edicion.md) | Imágenes directas y en línea compatibles, texto horizontal sencillo y anotaciones independientes | Selección por aparición en el contenido de página. Los elementos internos de formularios XObject, las fuentes sin correspondencia fiable y los recortes complejos quedan fuera |

## Color y fuentes de sustitución

Con `icc`, los colores DeviceCMYK de trazos, rellenos, paletas, imágenes, sombreados de función y espacios alternativos de tintas se convierten con CGATS001Compat. Los espacios ICCBased utilizan su propio perfil de gris, RGB o CMYK, con un máximo de 8 MiB decodificados por perfil. El intérprete conserva la última transformación vectorial durante el dibujo. Sin `icc`, DeviceCMYK usa una aproximación. La simulación de impresión sigue siendo parcial, en particular para las tintas planas, las mallas y la sobreimpresión.

Con `fonts`, el motor da prioridad a la fuente incrustada y respeta los anchos explícitos del PDF. Si falta el programa de fuente, usa Liberation Sans para Helvetica y Arial, Serif para Times y Mono para Courier. Las tres familias se incluyen en el binario. El perfil `habitual` incluye solo las variantes regulares. El perfil `codecs` incluye además `font-styles` para reconocer Bold, Italic y Oblique, también combinados y con etiquetas de subconjunto. Los [avisos de los recursos](../vendor/README.md#recursos) se distribuyen junto con el código.

Con `cjk` se incluyen `UniGB`, `UniCNS`, `UniJIS` y `UniKS` en UCS2 y UTF16, tanto `H` como `V`. Cada mapa se expande en memoria la primera vez que se usa. Los anchos y desplazamientos verticales usan el CID del mapa y `ToUnicode` tiene prioridad para extraer el texto. Droid Sans Fallback aporta glifos cuando falta una fuente incrustada y la sustitución latina carece del carácter. La cobertura de las fuentes de sustitución es parcial. El mapa de caracteres por sí solo no garantiza que exista un glifo, que tenga la variante regional correcta o que se componga una palabra árabe sin fuente incrustada.

Con `arabic`, cuando falta la fuente y el mapa `ToUnicode` identifica un tramo árabe horizontal, el motor utiliza Noto Sans Arabic y HarfRust. Parte de códigos en orden visual dentro de una cadena, reconstruye la secuencia lógica por grafemas y compone las formas contextuales. El ancho total del tramo respeta los avances indicados por el PDF. Las fuentes incrustadas siguen sus propios glifos. La composición no atraviesa cadenas distintas de un operador `TJ` ni espacios explícitos entre caracteres. Las sustituciones con varios caracteres en un solo código, las variantes regionales y los documentos que ya entregan texto lógico pueden requerir otro tratamiento.

## Geometría y color

Las matrices singulares y las que tienen un determinante fuera del rango finito de doble precisión carecen de inversa. Una transformación de imagen sin inversa se omite. Los puntos no finitos de un trazado dan un error de geometría.

Las mallas de Coons y tensoriales admiten RGB directo con coordenadas de 16 bits, componentes y banderas de 8 bits. La subdivisión comparte resolución entre parches contiguos y se limita a 128 divisiones por lado. El orden de los puntos sigue [PDF Reference, segunda edición, pp. 239–242](https://printtechnologies.org/standards/files/pdfrefman_v1-3.pdf#page=256). Los vectores Lab admiten punto negro nulo y se adaptan desde el blanco del documento a D65 para obtener sRGB mediante Bradford, según las [conversiones de referencia de CSS Color 4](https://www.w3.org/TR/2026/CRD-css-color-4-20261201/).

Estas capacidades dependen del documento y del perfil. Conviene validar visualmente los formatos de interés. [Componentes y avisos](../vendor/README.md).
