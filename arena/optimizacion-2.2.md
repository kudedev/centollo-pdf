# Experimentos de rendimiento para la rama 2.2

## Clasificación de operadores de dibujo

Se conserva el intérprete de `02cc528`. En una copia se probó a clasificar una
sola vez los 70 nombres de operador de `draw/operators.rs`. El despachador
usaba una enumeración para seleccionar la familia y le entregaba los bytes
originales. Se comparó con una segunda compilación del mismo árbol, en la
misma ruta y sin esta modificación.

Se midieron las 15 sesiones históricas sin Gigapixel a 1.008 px. Las imágenes
coincidieron. El ensayo usó cinco bloques alternados por sesión y una
calibración previa del mismo ejecutable contra una copia.

| Suma de medianas del motor | Actual | Prototipo | Ahorro de tiempo |
|---|---:|---:|---:|
| Un núcleo | 13.601,3 ms | 13.635,2 ms | −0,2 % |
| Ocho núcleos | 2.431,2 ms | 2.429,2 ms | +0,1 % |

Ambas diferencias quedan dentro del margen del 1 %. Abismo con un núcleo
tardó un 2,2 % más en el primer ensayo y un 1,7 % más al repetirlo
(2.314,7 frente a 2.354,6 ms, p = 0,0002). Esa regresión descarta el
prototipo. La comparación mide el efecto de cambiar el ejecutable completo
y no permite atribuirlo a una instrucción concreta.
