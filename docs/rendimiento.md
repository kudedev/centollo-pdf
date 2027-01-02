# Rendimiento y memoria

El perfil `release` de este espacio de trabajo usa ThinLTO y una unidad de generación de código. Este ajuste aumenta el tiempo de compilación. Conserva las instrucciones estándar de cada plataforma. Al integrar la biblioteca se aplica el perfil del proyecto consumidor.

Las [mediciones de la rama 2.2](../arena/optimizacion-2.2.md) comparan los tiempos y la memoria con 2.1.0 y distinguen los tres PDF de Gigapixel.

## JPEG y JPEG 2000

Al activar `jpeg` y `simd`, `zune-jpeg` puede usar sus rutas x86 y NEON. El perfil `jpeg` aislado conserva la ruta escalar. Las imágenes se reducen por área a medida que las entrega el códec, con cualquier número de bits, paleta, perfil ICC o transformación de color. Las sumas se redondean una vez y las franjas se reparten entre un máximo de dieciséis hilos, que también convierten el color de su parte.

En JPEG 2000 el contexto de Centollo recibe el cupo de la vista, hasta doce hilos incluido el llamador. El contexto de la biblioteca por defecto usa un hilo. Cada componente de cada tesela utiliza un solo grupo de trabajadores para todas sus subbandas. Para repartir el trabajo hacen falta al menos dos tareas y 32.768 coeficientes por puesto. Las subbandas de un único recinto se dividen en filas completas y se procesan primero las franjas más grandes. Los recintos múltiples se decodifican en el hilo principal. Cada trabajador reutiliza su estado de decodificación y escribe en una zona exclusiva del búfer de salida. El control de cancelación se mantiene por bloque. La reconstrucción de la imagen sigue el orden original. Todas las fases comparten el cupo existente.

El [ensayo de códecs](../arena/lectura-1.0.md) mide imágenes individuales y páginas PDF. En procesadores con muchos núcleos, reducir la latencia puede aumentar la CPU acumulada. Para equipos con un presupuesto de CPU reducido se puede limitar `Options::threads`.

[Inicio](../README.md) · [Guía de la API](API.md) · [Formatos y límites](formatos.md) · [Uso de la GPU](gpu.md) · [Resultados de PDF Arena](../arena/lectura-1.0.md)

## Apertura y límites de memoria

`Document::open` conserva una instantánea privada. `from_bytes` toma posesión del vector. Se puede consultar su tamaño con `source_len()` y leer un intervalo de esa misma revisión con `read_at(offset, &mut bytes)`. El intervalo debe caber entero. No se debe cambiar el archivo durante la apertura. Con `mapped` y a partir de 32 MiB se intenta usar un mapa privado en Linux o macOS. El camino portable conserva una copia completa. El tamaño de la instantánea, la memoria residente y las copias retenidas por los consumidores son costes diferentes.

`Options::default()` admite hasta 2.816 MiB, un millón de páginas, seis millones de objetos y 4.096 px de lado de salida por superficie. Establece hasta 32 puestos de trabajo según el equipo, cuatro muestras verticales y 32 MiB para las cachés principales de cada renderizador. El control de admisión comparte hasta 32 puestos por proceso. El límite de 256 MiB por superficie y el recuento de bytes descomprimidos son controles parciales. El [presupuesto compartido](API.md#presupuesto-compartido) es opcional.

Con `MemoryBudget`, la apertura reserva el tamaño del archivo o la capacidad del vector, 16 bytes por objeto permitido, 24 por página permitida y 64 MiB para los flujos de objetos. Es una estimación a partir de los límites configurados. Los clones del documento comparten la reserva hasta que se destruye el último. Cada renderizador reserva su cuota de caché al empezar a usarla. La devuelve al vaciarla o destruirse. Cada dibujo activo reserva su límite de superficie. Las capas temporales y retenidas y el sombreado reutilizado añaden reservas propias. La suma de reservas se limita de forma atómica.

El RSS puede quedar por debajo o por encima del contador. Pueden quedar fuera los búferes temporales de códecs, las estructuras auxiliares, los píxeles retenidos por la aplicación y el coste del asignador. En Linux se conservan los huecos de los archivos dispersos si el sistema de archivos informa de sus extensiones. Un PDF denso sigue necesitando la instantánea completa.

En Linux el motor fija el tamaño de la copia privada antes de rellenarla. Hasta 16 trabajadores leen por posición y escriben en regiones disjuntas de la copia, en ventanas de hasta 4 MiB. Si la lectura directa falla, se vuelve a copiar el tramo desde su inicio por la vía ordinaria. Al cerrar todas las ventanas se sellan las escrituras y se obtiene el mapa de solo lectura. El documento abierto permanece disponible si después se modifica o trunca el archivo original.

Al abrir tablas de referencias completas con filas de siete o nueve bytes, el motor puede construir el índice a medida que llegan los bloques Flate. Entre dos bloques conserva como máximo una fila incompleta. Si falla la verificación del flujo, elimina las filas provisionales antes de probar la ruta habitual. Las actualizaciones parciales conservan la precedencia de las revisiones posteriores.

El árbol de páginas agrupa los atributos heredados consecutivos. Para ciertos saltos en el primer octavo del documento intenta resolver un prefijo con un límite de visitas y de cargas de bloques. Cuando los objetos están muy dispersos o la página es lejana, construye el índice compacto. Sigue comprobando la estructura del árbol y los ciclos.

## Precarga y caché

Cada renderizador mantiene su caché local. Cuando dos renderizadores de la misma revisión y configuración de capas piden la misma página, escala y región, uno dibuja y el otro puede reutilizar la superficie. El índice común conserva hasta 1.024 referencias débiles y los trabajos pendientes. Los píxeles dejan de ocupar memoria cuando desaparece su último propietario. `Stats::shared_hits` cuenta estas reutilizaciones y `cache_hits` las locales.

`renderer.prefetch_motion(&request, velocidad)` anticipa una tesela para unos 120 ms de movimiento vertical en píxeles por segundo. Un valor positivo avanza y uno negativo retrocede. La predicción se limita a tres filas y respeta el presupuesto de la vista. Es síncrona y está pensada para un trabajador ocioso. La cancelación es cooperativa. Al esperar otra imagen o un puesto de trabajo se revisa la generación cada 4 ms como máximo entre esperas, además de las notificaciones de finalización.

Los límites individuales de caché y superficie se mantienen al usar el presupuesto compartido. La memoria ocupada por el archivo, los índices, las vistas simultáneas y las imágenes que retiene el consumidor se debe considerar por separado. El máximo de RSS de una prueba no constituye un límite de memoria para otras entradas.

En un momento de inactividad se puede llamar a `renderer.prefetch_neighbor(&request, Direction::Forward)` o usar `Direction::Backward`. Es una operación síncrona y opcional. Anticipa como máximo una tesela cuando queda espacio para sus píxeles. `trim_cache(bytes)` reduce las cachés del renderizador, incluidas las imágenes y los puntos de reanudación. Los búferes clonados por el consumidor y el índice compartido del documento tienen vidas independientes.

La primera reducción de una imagen RGB de 8 bits con Flate puede conservar un índice una vez verificados la longitud y el flujo. Al ampliar una zona de hasta media altura se pueden descomprimir bandas a partir de esos puntos. Quedan fuera las imágenes con máscaras y las ampliaciones que necesitan interpolación bilineal. El índice ocupa como máximo la mitad del presupuesto de imágenes y sólo se conserva el último. `stats().window_hits` cuenta los dibujos con este método. `stats().culled` cuenta imágenes y rellenos omitidos por sus límites.

## Cobertura y composición

Los rellenos opacos y las rayas horizontales seguidos esperan en una cola y se pintan juntos. Cada hilo recorre la cola en orden y solo pinta su banda de filas. También admite rellenos en modo `Multiply` sobre papel opaco, sin máscara, transferencia, calado ni fondo de grupo. La cola se vacía cuando se junta trabajo suficiente o cuando otra operación necesita leer la superficie.

Para contornos cerrados continuos con uniones en inglete, el rasterizador puede construir los dos bordes del trazo en sentidos opuestos. Así evita generar un rectángulo y una unión por segmento en letras y curvas largas. En segmentos muy cortos conserva el vértice interior. Si el trazado invierte el sentido o tiene un patrón de guiones, utiliza la construcción general.

En los rellenos opacos de trazados densos, el rasterizador puede combinar piezas finas con curvas, polígonos y huecos. Primero calcula las vueltas de los contornos que quedan al extraer las piezas. Solo une sus máscaras si ha comprobado que esas vueltas no pueden anular las de las piezas. Los rectángulos compactados conservan su sentido de giro.

El barrido ordinario admite hasta cuatro millones de cruces simultáneos y dieciséis millones en total. Elige las franjas según los cruces con las subfilas visibles, incluso cuando hay pocos segmentos muy largos. Libera los cruces de cada franja antes de pasar a la siguiente.

Si se supera el presupuesto de ordenación, una vía alternativa suma el signo de las aristas en una rejilla por franjas. La suma acumulada permite aplicar las reglas de relleno no nula y par-impar. La cobertura horizontal es aproximada, con entre 32 y 256 muestras por píxel según la superficie visible. El espacio auxiliar para los contadores se limita a 64 MiB compartidos entre los hilos y se descuenta del espacio disponible tras reservar los píxeles y las aristas. Antes de pintar se comprueba que las visitas a aristas, cruces y muestras no superen en conjunto los 4.000 millones. El intérprete puede cancelar el relleno entre franjas.

El rasterizador de trazos finos densos recorre las fronteras de píxel e integra el ancho sobre cada tramo. La acumulación de solapes continúa siendo aproximada. Cada hilo acumula una parte de los trazos en su propia superficie. Después las superficies se suman en un orden fijo y se mezclan por franjas, así que el número de hilos no cambia el resultado. Los trazos simples fuera de la vista se descartan con margen para el ancho transformado, las uniones y los extremos. Cuando los límites son inciertos se conserva el dibujo.

En los trazos con guiones mucho menores que un píxel, la fracción de tinta determina la opacidad. Si varios trazos consecutivos tienen el mismo contorno, color y opacidad, el rasterizador calcula su cobertura una sola vez. Para las muestras contiguas con el mismo fondo, repite la mezcla sobre una de ellas hasta completar las copias o hasta que el color deje de cambiar. Así conserva el redondeo de cada paso y el orden de las marcas.

La página se compone como un grupo aislado. Si un relleno opaco ya cubre toda la zona visible, cualquier mezcla da el mismo resultado con o sin aislamiento, y el motor sigue sin guardar opacidades. En los demás casos dibuja lo mismo sobre papel blanco y sobre papel negro. La diferencia entre los dos da la opacidad exacta, y ambos usan las rutas rápidas de una superficie opaca. Si no hay memoria para las dos superficies, se guarda la opacidad de cada muestra.

Un grupo de transparencia solo copia lo que tiene debajo si su contenido usa algún modo de fusión distinto de Normal o la sobreimpresión en modo 1. Los grupos grandes o ampliados se dibujan en los píxeles de la página, por franjas si no caben enteros. Los pequeños o repetidos se dibujan una vez en una capa propia.

Si las columnas del grupo se proyectan sobre columnas consecutivas del padre sin giro y el fondo se puede leer directamente, se copia cada fila de una vez. La transformación sigue eligiendo la subfila exacta. Los píxeles de opacidad cero conservan los canales de color a cero al generar la salida RGBA.

Una imagen o una capa sin giro puede aportar la misma muestra a varias filas. El motor calcula qué filas de la página alcanza la imagen a partir de los centros de las subfilas. Si coinciden la muestra y el recorte, puede compartir los colores antes de componerlos sobre cada fondo. Las máscaras sin giro también reutilizan los índices de columnas. Con giro se conserva la transformación completa.

En superficies opacas de cuatro muestras, cada tramo de imagen puede intercalarse entre los rellenos de su fila. Se guarda la posición en el orden de pintura y se descuenta el almacenamiento del presupuesto de intervalos. Si el muestreo no cabe o el recorte tiene varios intervalos por subfila, el motor compone sobre la superficie completa. Un formulario con tramos de imagen queda fuera de la caché de rellenos planos.

En mallas de triángulos, cada vértice conserva los límites de muestreo. Las máscaras alineadas con los píxeles pueden mantener el tamaño exacto de la rejilla. Se puede reutilizar la última superficie de una malla antes de recortarla o mezclarla cuando coinciden la referencia, la matriz y las dimensiones. La caché se limita al dibujo en curso.

Las mallas de Coons y tensoriales (tipos 6 y 7) usan una resolución común para que coincidan las aristas compartidas. Todos los parches se validan y cuentan para el límite de cuatro millones de celdas, incluso fuera del recorte. El motor calcula una sola vez las bases de Bernstein y descarta los parches y las celdas cuya caja no alcanza ningún centro de muestra.

El índice temporal de parches visibles puede ocupar hasta 8 MiB del espacio disponible. Si no cabe, el motor vuelve a leer los parches en serie. Cuando hay trabajo suficiente, distribuye las filas en hasta doce franjas según la posición de los parches y los hilos disponibles. Cada franja conserva el orden del PDF y las coordenadas originales. Los parches que cruzan los cortes pueden añadir como máximo un 25 % de trabajo de subdivisión sobre los visibles, siempre dentro del límite de cuatro millones de celdas.

Al reducir imágenes de ocho bits con celdas de hasta dos filas y dos columnas, el motor puede promediar directamente las muestras grises o RGB. En imágenes indexadas consulta la paleta antes de promediar. Dos paletas con la misma referencia ICC pueden reutilizar el perfil durante el dibujo y mantienen sus propias tablas de colores.

Una celda de patrón girada se muestrea con la posición guardada como fracción del período, sin dividir en cada muestra. En el nivel exterior cada píxel toma ocho muestras por subfila, a alturas alternas. Los patrones anidados usan la misma densidad en todos los niveles.

Un grupo de transparencia que solo coloca otros grupos girados se monta sobre la cuadrícula de la página, con varias muestras por píxel y sus modos de mezcla. Los interiores se dibujan una vez en texturas que se reutilizan. Cualquier otro contenido sigue el camino general.

Las series largas de marcas diminutas y opacas del mismo color se reúnen en una máscara de muestras. El color se aplica una vez, así que el coste no depende de cuántas veces se tape el mismo píxel.

En los degradados se preparan los intervalos del parámetro que dan un solo color de salida. Los intervalos con dos colores o con un corte de la función se evalúan en cada píxel, y el resultado no cambia.

Las rejillas de tipo 5 con vértices de 16 bits, color de 8 y al menos 1 MiB de datos se recorren según se descomprimen. Cada píxel guarda el número de la última cara que lo cubre y el color se calcula al final. El orden en que terminan los hilos no influye en la imagen.

## Paralelismo

Durante el dibujo de teselas, las vistas activas del proceso se reparten los trabajadores disponibles hasta el máximo de cada documento. El motor revisa el reparto entre teselas y libera la participación de la vista al terminar o cancelar. Una vista que vuelve a estar sola puede utilizar el cupo completo. El dibujo de una página completa sigue solicitando el límite del documento.

El intérprete divide las series largas de segmentos, rellenos y etiquetas sencillas en hasta diez fragmentos. Puede usar hasta doce al detectar posibles recortes. Basta con que haya un segundo puesto libre. En una serie de recortes, cada fragmento se limita a 96 KiB de texto, porque sus puntos se conservan hasta aplicar el lote y ocupan mucho más. Procesa el primero en el hilo que hace la petición. El resto usa un grupo que crece según la demanda y se reutiliza dentro del mismo flujo. Cada trabajador recibe un rango del bloque compartido de entrada y devuelve su resultado en el orden de los operadores originales. Se descuenta el grupo del cupo de las llamadas anidadas. Operaciones como pintar una imagen o ejecutar otro flujo pueden recuperar el cupo completo. Al terminar el flujo se cierran los canales y se espera a cada trabajador.

Los rellenos que ya están completos al llegar a un operador no admitido se aprovechan, y el intérprete sigue desde ese punto. Cuando un fragmento se detiene, los posteriores dejan de analizarse. Mientras los intentos no aprovechen el trabajo de otro hilo, la distancia hasta el siguiente se duplica.

Una serie de rellenos de un solo contorno con cientos de puntos se calcula en hasta tres hilos mientras el intérprete sigue leyendo. Los rellenos sueltos se dibujan al momento, porque calcularlos aparte cuesta más. El motor recuerda de una página a otra si había series. Los resultados se aplican en su orden antes de cualquier operador que toque la superficie. Esos tres hilos se conservan dormidos entre páginas y también cuentan para el cupo. Se sueltan antes de una imagen, un formulario, un sombreado o una máscara, y antes de la salida final si esta puede usar sus puestos. Una página que los suelta a menudo espera cada vez más rellenos seguidos para volver a crearlos.

En los flujos de contenido con Flate sin parámetros, el productor puede reutilizar los bloques de 1 MiB devueltos por el intérprete. Con ocho puestos o más, entre 2 MiB y 1 GiB de datos comprimidos y espacio suficiente, reparte la expansión en hasta ocho puestos. Los que descomprimen y los que dibujan comparten el cupo de la página: cada uno ocupa su puesto solo mientras trabaja. El límite de superficie debe admitir 100 MiB y, si hay presupuesto compartido, se reserva esa cantidad durante la operación. Sin espacio o con menos puestos sigue disponible la expansión secuencial. El motor enlaza los segmentos en orden, verifica los límites de bytes y comprueba la suma de control. Si no puede confirmar una frontera, vuelve a leer el flujo completo de forma secuencial y evita entregar dos veces los bloques completos ya interpretados. Esta vía puede reducir la latencia a costa de más CPU y memoria.

Al admitir un grupo se validan todos sus operadores y el recorte de entrada. Los rellenos se aplican en orden. Una cadena de recortes monótonos sobre fondos opacos se procesa en hasta 18 franjas. Cada una comunica a la siguiente la primera subfila visible para cada capa en lotes de 64. Cada canal admite cuatro lotes. La cobertura se especializa para cuatro y ocho muestras y conserva la ruta general para las demás configuraciones. Cuando una franja queda vacía, la siguiente completa los inicios pendientes. El motor espera la salida de todos los hilos de las franjas antes de volver a asignar sus puestos. Se conservan el inicio exacto del barrido y la sucesión de colores. Si el grupo no cumple estas condiciones se vuelve al intérprete secuencial. El contador `stats().geometry_batches` indica cuántos lotes se han utilizado.

Los segmentos interiores formados por bloques dinámicos de [DEFLATE](https://www.rfc-editor.org/rfc/rfc1951.html#section-3.2) se pueden leer en una sola pasada. Cada literal ocupa un identificador de 0 a 255. Las referencias externas propagan la posición en los 32 KiB de historial anterior. Las coincidencias cortas se copian juntas cuando todos sus símbolos ya existen en el historial. Las que reutilizan la salida del propio paso se expanden en orden. La última ventana se resuelve en orden y el resto se compacta en paralelo, en el mismo búfer. La variante para x86-64 comprueba AVX2 y BMI2 antes de ejecutarse. En los demás equipos se utiliza el mismo algoritmo portable. Si una tabla, una frontera o la capacidad disponible impiden terminar, se conserva la doble lectura con diccionarios sintéticos y zlib. Las tablas de referencias cruzadas de hasta 64 MiB omiten el intento de una pasada.

Cuando predominan las coincidencias en el árbol de Huffman, el lector prepara una tabla de 1.024 entradas. Cada prefijo de diez bits identifica un literal o, si caben ambos códigos, una longitud y el comienzo de la distancia. Los bits adicionales de la distancia se toman de la entrada comprimida. Las combinaciones más largas se leen con las tablas individuales. En bloques con muchos literales se mantiene el recorrido anterior.

La expansión simbólica y la doble lectura de respaldo usan el mismo espacio reservado. En imágenes grandes con hasta doce puestos y margen suficiente para la lectura anticipada, los símbolos pueden ocupar tres cuartas partes de esa reserva. Si hay que volver a los dos diccionarios sintéticos, cada resultado queda limitado a su propia mitad. Así se evitan lecturas repetidas de las franjas que se expanden más que la media. La [medición de Gigapixel](../arena/lectura-1.1.md) compara el tiempo, la memoria y las imágenes de salida.

En la primera reducción de imágenes RGB grandes, el motor reparte la expansión y la corrección del historial entre trabajadores. A partir de 256 MiB de datos descomprimidos y con al menos ocho puestos disponibles, los flujos de imagen indirectos pueden mantener hasta 22 segmentos en curso. A partir de 512 MiB de salida y con suficiente espacio y paralelismo, el límite sube a 27 segmentos. La reducción acumula cuatro filas RGB completas por pasada y trata aparte los extremos parciales de cada segmento. En x86-64 puede usar AVX2 tras comprobar su disponibilidad. La memoria de salida se mantiene dentro de la reserva de cada segmento. El hilo que hace la solicitud cuenta dentro del cupo. Este hilo verifica las fronteras y reconstruye el historial en orden mientras el resto trabaja en otros segmentos. Al cancelar, el motor deja de enviar trabajo y espera a que terminen las tareas iniciadas. La longitud y la suma de control se comprueban antes de publicar la imagen o los puntos de reanudación. Si falla la expansión especulativa se conserva la vía secuencial.

Con predictor PNG, estas imágenes se reducen directamente sobre los píxeles de la página. Una muestra que cae entre dos píxeles se reparte en dieciseisavos, así que no hace falta volver a muestrear el resultado. Cada hilo deshace el filtro de sus propias filas a partir de la primera que no depende de la anterior. Cuando falta un punto de corte, el coordinador continúa desde la última frontera verificada con los 32 KiB de historial. Si un bloque produce más bytes de los que caben en un segmento, lo entrega por ventanas. Antes de que el predictor modifique las filas se conservan el historial y la suma de control.

Con menos de cuatro puestos o cuando el muestreo inicial encuentra zonas sin cortes fiables, la reducción con predictor recorre las filas en orden sobre la misma cuadrícula. Con dos puestos disponibles, uno descomprime y otro restaura y reduce las filas. Intercambian dos búferes y conservan la última fila reconstruida. El consumo secuencial con un solo puesto usa la misma rutina. Los índices de DEFLATE se conservan para imágenes sin predictor. Las demás necesitarían también el estado del predictor para reanudar la lectura.

En el resto de las imágenes se mantienen los lotes de hasta 21 segmentos cuando el tamaño y los recursos permiten el paralelismo. Los índices de documentos con muchos objetos comprimidos pueden guardar pares de hijos y atributos directos de ramas dispersas. El recorrido sigue el orden de referencias del PDF y comprueba los ciclos.

Los rellenos vectoriales opacos con cuatro muestras se pueden resolver por filas. La mezcla de subfilas emplea hasta ocho puestos y, a partir de 2.097.152 píxeles, hasta dieciséis dentro del cupo de la vista. La primera reserva de píxeles cubre una imagen final, con espacio temporal para las subfilas de cada trabajador. El presupuesto se comprueba para la superficie completa. Si la página necesita composición, el búfer se amplía al materializar las muestras. Se conserva el orden de las marcas y se vuelve a la superficie completa cuando hace falta componer, integrar recortes sucesivos o superar el presupuesto de intervalos. Este presupuesto es de 16 MiB, o de un byte por muestra de la superficie si suma más, siempre dentro del límite de la superficie. La reducción final usa la misma media entera en ambos casos.

## Flujos de dibujo e índices grandes

Los formularios de primer nivel que superan 1 MiB de contenido codificado pueden repartir los rellenos y los trazos cortos. Mantienen su propio estado de trabajo y conservan la pila de objetos activos para detectar ciclos. El análisis de su geometría usa hasta dos puestos y limita los lotes a 6 MiB mientras el padre sigue abierto. Las cadenas de filtros que ya tienen todo el flujo en memoria pueden entregarlo en bloques de 1 o 4 MiB. El estado del recorte, los recursos y la matriz vuelven al padre al terminar.

Un trazo corto puede cruzar varios intervalos visibles en la misma subfila. El motor calcula sus intersecciones en orden. Los bloques de página con máscaras de marcas diminutas conservan los límites de agrupación de la máscara, que redondea una vez por serie.

Los presupuestos también se aplican al contenido repetido. Una referencia de `InkList` se cuenta cada vez que aparece antes de generar la apariencia. En formularios sencillos que repiten un único hijo se calcula una cota inferior de las operaciones, incluso si se llama al mismo objeto por varios nombres. En mosaicos que repiten una celda completa, la cota solo se propaga al volver a pintarla. Si el cálculo no basta para decidir, el intérprete sigue contando cada operación durante el dibujo.

Las series de segmentos poligonales y curvas cúbicas se dividen en fragmentos de análisis dentro de una ventana de hasta 1 MiB. Se usan como máximo diez trabajadores del cupo disponible. Los fragmentos deben terminar en operadores completos y pasar la validación antes de modificar el trazado. El hilo de dibujo conserva el orden de los operadores, los límites del trazado y la composición.

Los grupos de texto independientes pueden compartir la resolución de una fuente y el búfer para cadenas. Se admiten rótulos simples con `Tf`, `Td` o `Tm` y una cadena en `Tj` o `TJ`. Las cadenas con escapes, la extracción, el texto de tipo 3 y los cambios de composición requieren el intérprete general. Si el área de un glifo diminuto queda por debajo del umbral de redondeo de un canal opaco, se conserva su avance. En series largas, los hilos reutilizan los avances para las etiquetas de la misma fuente, tamaño y transformación lineal. Si una etiqueta cambia de escala o usa un glifo desconocido, se comprueba de nuevo su cobertura.

En los sombreados de tipo 4 con pasos cuadráticos repetidos se conservan las coordenadas en registros si las traslaciones son constantes. Un contador independiente se puede sumar al terminar si cada resultado intermedio es un entero exacto. Un ciclo se omite cuando ambas coordenadas coinciden bit a bit. Si del resultado solo se lee el contador, también se omiten los pasos de una órbita cuando se demuestra que ya no puede escapar: una bola alrededor del estado vuelve a caber en sí misma y ninguna condición del programa cambia de resultado dentro de ella. Para otros casos se conserva la evaluación por pasos.

Con `simd`, esas funciones se evalúan para muchas muestras a la vez con las mismas operaciones, y por tanto los mismos bits, que en serie. Los hilos toman cuadros de 64 × 16 píxeles de una cola común, porque un píxel puede costar un paso o miles. Un cuadro entero se pinta de una vez si la misma prueba demuestra que todos sus puntos dan el mismo resultado. El texto de un programa largo se lee entre varios hilos a partir de 256 KiB. Si no se puede cortar con seguridad o tiene algún error, se vuelve a leer en serie.

Para funciones de sombreado de tipo 4, el compilador reconoce series completas de pares de polinomios que alternan dos registros enteros. El evaluador SIMD conserva los restos con signo hasta la última operación. Solo se usa cuando se demuestran los límites de los operandos y de los resultados intermedios. Si la función contiene pasos incompatibles o el rango es demasiado amplio, se usa el evaluador anterior.

Las tablas completas de referencias cruzadas con anchos de columna `[1 4 2]` o `[1 6 2]` se leen por filas de tamaño fijo. Se conservan las comprobaciones de tipo, generación y posición. El lector general sigue resolviendo las tablas parciales y las revisiones incrementales.

El índice compacto de páginas reparte los flujos de objetos entre un máximo de 20 trabajadores a medida que quedan disponibles. Los posibles marcadores se dejan para la resolución ordinaria si más adelante se solicitan como páginas. Cuando varias ramas sucesivas tienen una hoja como primer hijo y conservan los mismos atributos, el lector recorre la cadena sin apilar y retirar cada pareja. Comprueba los objetos visitados y se detiene al llegar a la página solicitada o al cambiar la estructura. Los tramos largos se apuntan durante el recorrido. Después varios hilos copian sus hojas y comprueban que ningún objeto se repita, cada uno en su propia franja de números. Los saltos lejanos aún pueden exigir examinar todos los flujos de objetos.

El motor conserva las últimas funciones de tipo 4 ya analizadas, de modo que otra tesela del mismo sombreado empieza a calcular sin volver a leerlas. `program_hits()` cuenta esas reutilizaciones. Con la opción `gpu`, las que encadenan miles de restos enteros se reparten con la [GPU](gpu.md).

`Options::calculations` limita el coste de los sombreados de cada dibujo, que se cuenta como operaciones de la función por píxeles. Al superarlo se devuelve `Error::Limit`. El recuento es el mismo con y sin GPU.

## Reutilización entre páginas

Un renderizador puede reutilizar los rellenos opacos de un formulario vectorial en páginas distintas del mismo documento. La clave incluye la referencia PDF, la transformación, el color inicial, el tamaño de superficie y el recorte rectangular. Se reproducen las marcas en orden sobre el fondo actual. El texto, los trazos, las máscaras, las tintas externas y los formularios anidados se interpretan normalmente. La caché necesita cuatro muestras verticales y una superficie apta para el dibujo diferido.

Los formularios y las fuentes comparten una octava parte de `cache_bytes`, con un máximo de 8 MiB por renderizador. Los formularios tienen prioridad y admiten hasta 64 entradas. Con el espacio libre, el motor puede conservar hasta 24 fuentes indirectas. Primero guarda las utilizadas en la página actual y después las que todavía caben de páginas anteriores. Para aprovecharlas al pasar página, usa el mismo `Renderer` durante la lectura.

Las fuentes TrueType que apuntan al mismo objeto `FontFile2` pueden compartir los bytes descomprimidos mientras el programa siga disponible. Cada diccionario conserva su codificación, sus anchuras y su correspondencia de glifos. El cálculo de la cuota sigue contando el tamaño completo de cada fuente.

La clave de cada fuente es su referencia PDF completa dentro de la misma revisión. Dos páginas pueden usar `/F1` para tipos de letra diferentes. Para las fuentes simples y CID horizontales compatibles que caben en la cuota, se reutilizan el programa, la codificación, las métricas y los contornos. Si solo caben los contornos de una fuente simple, se conservan por separado. La posición, el tamaño y el color se aplican de nuevo en cada dibujo. Solo el texto diminuto que se representa mediante puntos necesita calcular el área y el centro de los glifos.

`stats().font_hits` cuenta las fuentes preparadas que se han reutilizado y `stats().form_hits` las reutilizaciones de formularios. El archivo opcional `CENTOLLO_REPORT` incluye el acumulado de `font_hits` tras cada página. `cached_list_bytes()` suma el coste estimado de las fuentes, las instrucciones y las marcas de formularios. Tanto `trim_cache(0)` como `clear()` descartan las entradas.

La reducción de imágenes RGB grandes reparte las filas de salida entre los trabajadores disponibles. Las sumas de celdas incompletas continúan en el siguiente lote. En la ruta con lecturas por posición, los intervalos comprimidos se pueden leer en paralelo y se comprueba que las fronteras de los bloques coincidan bit a bit antes de aceptar el resultado.

## Lectura interactiva en 1.9

Al terminar una página opaca de cuatro muestras, el rasterizador puede dibujar los contornos pendientes en la misma franja en la que calcula el RGB. Limita la altura y el número de franjas simultáneas según el espacio disponible. Si los contornos son muy altos y habría que recorrerlos demasiadas veces, primero resuelve la cola completa. En lectura secuencial se puede reutilizar el almacenamiento de una página que sale de la caché cuando tiene el mismo número de píxeles y ningún consumidor conserva la imagen.

El intérprete puede preparar hasta 16 imágenes JPEG de dispositivo sin máscaras en un mismo lote. Cada imagen ocupa entre 32.768 y 2.097.152 píxeles. La estimación de memoria del lote se limita al menor de 192 MiB y `surface_bytes`. Si falta cuota compartida o solo hay un puesto, las lee en serie. Los trabajadores solo decodifican. El hilo que interpreta la página aplica el recorte, pinta las imágenes en orden y contabiliza los bytes descomprimidos.

Los grupos de transparencia sin calado, con composición exterior normal y opaca y recursos propios, pueden prescindir de la capa temporal cuando sus colores y modos de mezcla lo permiten. En los demás casos se conserva la composición del grupo.

El texto de relleno ordinario admite una tabla temporal de hasta 512 contornos y un coste estimado de 1 MiB por dibujo. La clave distingue la fuente, el código, el carácter de sustitución y la parte lineal de la matriz. Cada uso aplica su desplazamiento. Con hasta cuatro muestras verticales se admite una desviación de la curva inferior a 0,0181 píxeles por eje. Los trazos y el texto usado como recorte mantienen la tolerancia geométrica habitual.

## Medir la lectura y el zoom

Con Rust y Python 3.11 o posterior, ejecuta desde la raíz del proyecto los siguientes comandos. El ensayo genera un documento sintético de 1.000 páginas y guarda los resultados de cada recorrido en una carpeta nueva.

```sh
cargo build --release --locked --example reading
python3 -B checks/reading.py target/release/examples/reading target/lectura
python3 -B checks/reading.py target/release/examples/reading target/lectura-doble --pair
```

Para comparar dos compilaciones o dos configuraciones se usa `checks/variants.py`. Alterna las variantes por bloques, exige imágenes iguales y guarda cada observación. `checks/regressions.py` avisa después de los tiempos, la memoria o los píxeles que empeoran.

```sh
python3 -B checks/variants.py --help
python3 -B checks/regressions.py antes.json después.json
```

Para comprobar que un cambio interno no altera el motor se comparan dos compilaciones de `centollo-arena` y del ejemplo `text_pages`: la base y la candidata. `checks/identity.py` exige los mismos píxeles, textos, errores y códigos de salida sobre un manifiesto de PDF. `checks/performance.py` decide si la velocidad o la memoria empeoran más que el ruido del equipo, que se mide una vez comparando la base con una copia de sí misma.

```sh
python3 -B checks/identity.py run --arena base/centollo-arena --text base/text_pages \
  --manifest checks/identity.json --corpus corpus --output base.json
python3 -B checks/identity.py run --arena cand/centollo-arena --text cand/text_pages \
  --manifest checks/identity.json --corpus corpus --output cand.json
python3 -B checks/identity.py compare checks/identity.json base.json cand.json

cp base/centollo-arena base/copia
python3 -B checks/variants.py --variant base=base/centollo-arena --variant copia=base/copia \
  --corpus corpus --documents enigma abismo --cpus 4 0-7 --blocks 5 --output ruido.json
python3 -B checks/variants.py --variant base=base/centollo-arena --variant cand=cand/centollo-arena \
  --corpus corpus --documents enigma abismo --cpus 4 0-7 --blocks 3 --output medición.json
python3 -B checks/performance.py --base base/centollo-arena --candidate cand/centollo-arena \
  --flags avisos.json medición.json ruido.json
```

`performance.py` sale con 0 si no hay regresión, con 1 si la hay, con 2 si el informe no está entero y con 3 si solo hay avisos en sesiones sueltas. En ese caso se repiten esas sesiones con más bloques y la repetición se juzga con `--confirm avisos.json`. El manifiesto `checks/identity.json` describe un corpus que no está en el repositorio, y `identity.py manifest` crea uno para cualquier carpeta de PDF. Las pruebas de los dos controles están en `checks/test_identity.py` y `checks/test_performance.py`.

En cada carpeta de `reading.py`, `summary.csv` recoge la mediana y el percentil 95 de la vista previa y el detalle. `requests.csv` conserva cada solicitud. Para comparar equipos, registra también la arquitectura, la versión de Rust, la configuración de compilación y el número de CPU disponibles.
