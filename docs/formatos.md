# Formatos y límites de Centollo PDF

[Inicio](../README.md) · [Opciones de compilación](API.md#elegir-una-compilación) · [Rendimiento y memoria](rendimiento.md)

Centollo lee PDF y permite guardar copias con cambios. El rasterizador dibuja sobre un fondo blanco. Cada imagen de salida contiene tres canales RGB de 8 bits. Para abrir documentos con compresión, fuentes incrustadas o imágenes especiales, selecciona los códecs correspondientes al compilar.

## Alcance actual

| Área | Funciona en las pruebas | Límites conocidos |
| --- | --- | --- |
| Estructura | Tablas clásicas, flujos de referencias, `Prev` y [cierres vacíos](API.md#abrir-una-instantánea-y-corregir-un-desplazamiento), `ObjStm`, herencia e índice progresivo. Una referencia puede sustituir a cualquier valor de un diccionario o vector | La [recuperación controlada](compatibilidad-1.1.md) cubre el cierre ausente y desviaciones pequeñas de `startxref` con tabla clásica única |
| Protección | Con `passwords`, apertura con contraseña de usuario o propietario, lectura de permisos y de cadenas y flujos protegidos. Lectura de R4 y R6, de filtros `Crypt` con nombre y de adjuntos con su propio filtro (`EFF`). Creación de copias R6 con `write` | Sin certificados. Los adjuntos requieren permisos |
| Dibujo | Curvas, rellenos, trazos, guiones, recortes y formularios. Lista acotada para reutilizar instrucciones a distintas escalas | La lista se descarta al superar su presupuesto o encontrar una imagen en línea. El índice de cajas cubre rellenos simples y las imágenes se descartan por sus esquinas. Los trazos y grupos aún se recorren. Los trazados extremadamente densos usan estimaciones de cobertura |
| Imágenes | Flate por ventanas, ASCIIHex, ASCII85, LZW, RunLength, predictores, paletas, máscaras con resolución propia, rangos de color a cualquier profundidad, transparencia y reducción. Las imágenes en línea admiten paletas, espacios de los recursos y `Length`. JPEG 2000 aporta color, profundidad y opacidad si el PDF no los indica | Los flujos guardados en archivos externos (`F`) se rechazan. Hay variantes de predictores y combinaciones de filtros pendientes. JBIG2 requiere más muestras |
| Texto | TrueType, Type 1, CFF, Type 3, todas las codificaciones simples de la norma, CID con `W2` y `DW2`, [mapas predefinidos e incrustados](#mapas-de-caracteres), `ToUnicode`, `ActualText`, lectura bidireccional aproximada, relleno, trazo, recorte y lectura por posición | Quedan diseños complejos de escritura vertical. Los sustitutos latinos pueden cambiar métricas y apariencia. Symbol y ZapfDingbats sin incrustar usan DejaVu Sans |
| Color y composición | Gray, RGB, CMYK, CalGray, CalRGB, Lab, ICC, Separation y DeviceN de hasta 32 componentes en trazados, imágenes, paletas y sombreados. Funciones 0 (lineal y cúbica), 2, 3 y 4, sombreados 1–7, patrones de mosaico y sombreado en rellenos, trazos, texto y máscaras, calado y fondo de grupos no aislados compatibles, máscaras anidadas, planchas de tintas directas en trazados, 16 modos de fusión y simulación de sobreimpresión de proceso | [Límites de composición y tintas](compatibilidad-1.1.md#lectura), ICC completo. Una celda de mosaico se dibuja con un máximo de 1600 píxeles por lado |
| Interacción | Etiquetas, destinos, marcadores, capas y apariencias normales de anotaciones y widgets. Una caja de apariencia vacía o un enlace con `Border []` conservan el destino sin dibujar un borde. Sin `AP`, los enlaces, formas, líneas, trazos a mano, marcas de texto, textos libres, sellos y adjuntos se dibujan a partir de sus propias claves. El resto no deja marca y nunca impide dibujar la página | Sin ejecución de acciones. Sin efecto de nube (`BE`) ni texto con formato (`RC`) |
| [AcroForm](formularios.md) | Creación y edición de campos raíz. [Consulta, previsualización y guardado](API.md#formularios-acroform) de casillas, botones de opción, texto latino de una o varias líneas y listas o desplegables simples | Sin edición de contraseñas. La [firma digital y su comprobación](firmas.md) tienen su propia vía. Las apariencias generadas son aproximadas |
| [Datos XFA](formularios.md#datos-xfa) | XML XDP o paquetes, lectura de valores, copia sincronizada con controles estáticos de texto compatibles y exportación A4 para plantillas de flujo vertical | Sin ejecución de lógica, cálculos ni maquetación XFA general |
| [Adjuntos](formularios.md#archivos-adjuntos) | Índice EmbeddedFiles, extracción en memoria y edición del catálogo | Sin archivos externos ni edición de relaciones AF o anotaciones FileAttachment |
| [Escritura](escritura.md) | Copias completas e incrementales, anotaciones, giro, imágenes RGB y RGBA, valores y apariencias de controles | Destino nuevo. Sin modificación de originales cifrados o reparados, sin sustitución arbitraria de contenido ni borrado seguro |
| [Escritura avanzada](escritura-avanzada.md) | Propiedades Info y XMP, contenido vectorial, enlaces HTTP, HTTPS e internos, capas de texto OCR | XMP en UTF-8 sin DTD. Texto visible latino de una línea. Reconocimiento externo |
| [Optimización](escritura-avanzada.md#reducir-el-tamaño) | Flate sin pérdida, recursos compartidos, flujos de objetos y tabla comprimida | Requiere `write` y `flate`. El tamaño final puede aumentar |
| [Organización](paginas.md) | Inserción, selección, combinación, giro y recorte. Copia completa con marcadores, enlaces, numeración y campos compatibles | Se rechazan árboles de accesibilidad, importación de capas opcionales y formularios con recursos homónimos incompatibles |
| [Edición](edicion.md) | Imágenes directas y en línea compatibles, texto horizontal sencillo y anotaciones independientes | Selección por aparición en el contenido de página. Los elementos internos de formularios XObject, las fuentes sin correspondencia fiable y los recortes complejos quedan fuera |

## Color y fuentes de sustitución

Con `icc`, los colores DeviceCMYK de trazos, rellenos, paletas, imágenes, sombreados de función y espacios alternativos de tintas se convierten con CGATS001Compat. Los espacios ICCBased utilizan su propio perfil de gris, RGB o CMYK, con un máximo de 8 MiB decodificados por perfil. El intérprete conserva la última transformación vectorial durante el dibujo. Sin `icc`, DeviceCMYK usa una aproximación. La simulación de impresión sigue siendo parcial, en particular para las tintas planas, las mallas y la sobreimpresión. La sobreimpresión que no se puede simular en RGB se ignora, como pide ISO 32000-2 (8.6.7).

Con `fonts`, el motor da prioridad a la fuente incrustada y respeta los anchos explícitos del PDF. Si falta el programa de fuente, usa Liberation Sans para Helvetica y Arial, Serif para Times y Mono para Courier. Las tres familias se incluyen en el binario. El perfil `habitual` incluye solo las variantes regulares. El perfil `codecs` incluye además `font-styles` para reconocer Bold, Italic y Oblique, también combinados y con etiquetas de subconjunto. Los [avisos de los recursos](../vendor/README.md#recursos) se distribuyen junto con el código.

Con `cjk`, Droid Sans Fallback aporta glifos cuando falta una fuente incrustada y la sustitución latina carece del carácter. La cobertura de las fuentes de sustitución es parcial. El mapa de caracteres por sí solo no garantiza que exista un glifo, que tenga la variante regional correcta o que se componga una palabra árabe sin fuente incrustada.

Con `arabic`, cuando falta la fuente y el mapa `ToUnicode` identifica un tramo árabe horizontal, el motor utiliza Noto Sans Arabic y HarfRust. Parte de códigos en orden visual dentro de una cadena, reconstruye la secuencia lógica por grafemas y compone las formas contextuales. El ancho total del tramo respeta los avances indicados por el PDF. Las fuentes incrustadas siguen sus propios glifos. La composición no atraviesa cadenas distintas de un operador `TJ` ni espacios explícitos entre caracteres. Las sustituciones con varios caracteres en un solo código, las variantes regionales y los documentos que ya entregan texto lógico pueden requerir otro tratamiento.

## Mapas de caracteres

Con `cjk` se incluyen todos los CMap predefinidos de la tabla 116 de ISO 32000-2, en horizontal y en vertical. Son los de GB, Big5, Shift-JIS, EUC, UHC y Unicode. Se expanden en memoria la primera vez que se usan.

Un CMap incrustado puede tener códigos de uno a cuatro bytes, rangos `notdef` y partir de otro mediante `UseCMap`. Un código sin CID, fuera de los rangos o sin glifo en la fuente se dibuja con el que indica la norma (9.7.6.3) y no impide ver la página. Se rechazan las cadenas cortadas a mitad de un código, los prefijos ambiguos y los intervalos solapados.

Para extraer el texto se usa primero `ToUnicode`. Si falta, se usa la colección de caracteres de la fuente: Adobe-GB1, CNS1, Japan1, Korea1 o KR (9.10.2).

## Geometría y color

Las funciones de tabla con `Order 3` usan un spline de Catmull-Rom, que la norma deja a elección del lector y es el de Ghostscript. La opacidad del `ExtGState` de un patrón de sombreado se aplica al pintarlo (11.6.7), aunque otros lectores la ignoran.

Las matrices singulares y las que tienen un determinante fuera del rango finito de doble precisión carecen de inversa. Una transformación de imagen sin inversa se omite. Los puntos no finitos de un trazado dan un error de geometría.

Un rectángulo puede dar dos esquinas opuestas cualesquiera (7.9.5). Un grupo mucho mayor que la página se dibuja solo en la parte visible, sin perder resolución. Uno vacío no pinta nada.

Las mallas admiten todas las precisiones de la norma, cualquier espacio de color y una función de color. Cada sombreado interpola en su propio espacio y convierte después el resultado. La subdivisión comparte resolución entre parches contiguos y se limita a 128 divisiones por lado. En un parche plegado queda encima el punto con mayor *v* y, a igualdad, con mayor *u*. El orden de los puntos sigue [PDF Reference, segunda edición, pp. 239–242](https://printtechnologies.org/standards/files/pdfrefman_v1-3.pdf#page=256). Los colores CalGray, CalRGB y Lab se adaptan desde el blanco del documento a D65 para obtener sRGB mediante Bradford, según las [conversiones de referencia de CSS Color 4](https://www.w3.org/TR/2026/CRD-css-color-4-20261201/).

Estas capacidades dependen del documento y del perfil. Conviene validar visualmente los formatos de interés. [Componentes y avisos](../vendor/README.md).
