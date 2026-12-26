# Centollo PDF 1.8.0 experimental frente a ISO 32000-2:2020

El 26 de diciembre de 2026 se ejecutaron las seis baterías de `evaluar_todo.py` en CPU. Las dos ejecuciones usaron la misma sonda, compilada con `codecs` y `verification`, sin GPU.

| Medida | Banco original | Con las pruebas complementarias |
| --- | ---: | ---: |
| Apartados del motor con todas sus pruebas superadas | 373/379 | 379/379 |
| Obligaciones individuales comprobadas | 122/123 | 123/123 |
| Pruebas que comprueban un resultado | 3.820 | 3.878 |
| Pruebas de tolerancia | 3.226 | 3.226 |
| Fallos | 0 | 0 |

El porcentaje se refiere a los apartados que el evaluador asigna al motor. La norma contiene también requisitos para visores, autores y sistemas de impresión. Una prueba de tolerancia comprueba que el documento se admite y deja sin medir el efecto de la función. El resultado local no constituye una certificación ISO.

El evaluador considera opcional validar firmas digitales. Por eso los casos de 12.8 no cambian el recuento de apartados, salvo 12.8.1, que ya se contaba por la lectura de sus datos.

## Repetir la evaluación

Desde la raíz del proyecto, con Python 3.11 o posterior, Cargo y sus dependencias en caché, ejecuta el comando siguiente.

```sh
python3 -B checks/iso/run.py
```

El guion espera el evaluador en `../pdf-rust/iso/evaluar` y los recursos de `../pdf-arena`. Admite `--evaluador RUTA` y `--salida RUTA`. Requiere los recursos de la instalación local del evaluador, incluidos Arlington, el texto de la norma, Pillow, Poppler, Ghostscript y sus perfiles ICC. El documento ISO y sus cachés permanecen fuera del repositorio.

La sonda de `main.rs` y `consultas.rs` traduce al protocolo del evaluador los datos que devuelven las API de Centollo. El programa compila el código de este árbol de trabajo y crea una copia temporal del banco. Primero ejecuta todas las pruebas originales. A continuación incorpora `adicionales.py` y `firmas.py` a la copia, enlaza la obligación individual que estaba sin prueba y vuelve a ejecutar las seis baterías. Conserva los márgenes de comparación, los patrones de dibujo y los criterios del evaluador.

Al terminar comprueba que se han conservado los nombres, los apartados y los veredictos de todos los casos originales. La ejecución falla si queda un apartado u obligación pendiente en el banco ampliado. Los informes, el detalle de pruebas y los resultados en JSON quedan en `plan/centollo-<versión>/mediciones/iso/{original,ampliada}/`. El guion toma la versión de `Cargo.toml`.

## Las doce pruebas complementarias de lectura y dibujo

| Apartado | Qué se verifica | Casos |
| --- | --- | ---: |
| 7.11.4.2 | Pares de nombres y flujos de archivos relacionados en RF | 1 |
| 9.7.4.2 | Selección de glifos de una TrueType externa mediante un CMap predefinido, ignorando los índices de otra fuente | 2 |
| 9.8.3.2 | Los doce bytes de clasificación de Panose | 1 |
| 9.8.3.3 | Excepciones de métricas por clase y valores heredados | 1 |
| 11.7.5.3 | Conversión ICC de objetos en un grupo RGB, con cambios de propósito, estado gráfico y restauración | 5 |
| 14.7.5.3 | Página y objeto de una referencia OBJR a una anotación | 1 |
| 14.7.6.3 | Revisión del elemento y revisiones independientes o implícitas de sus atributos | 1 |

El apartado 9.7.4.2 ya tenía pruebas. La obligación individual `9.7.4.2#b146c9` carecía de una prueba asignada. Los otros seis apartados solo tenían pruebas de tolerancia o carecían de casos. Las pruebas de 11.7.5.3 usan dos tablas de conversión ICC con salidas conocidas y comparan el color con un grupo de idéntica geometría. Quedan fuera de esas pruebas otras combinaciones de perfiles y la compensación del punto negro.

El generador genérico de tolerancia deja una entrada `FontMultipleMaster` sin construir. El propio evaluador la excluye de sus totales en ambas ejecuciones. La prueba específica de una instancia Multiple Master incrustada comprueba el dibujo del apartado 9.6.2.3.

## Las 46 pruebas de firma

[`firmas.py`](firmas.py) crea los mensajes con OpenSSL y compone los archivos con el escritor del evaluador. Centollo solo interviene como verificador. La autoridad de prueba es la de [`checks/validation.py`](../validation.py) y se genera en cada ejecución. Requiere OpenSSL 3.4 o posterior. Un caso puede contar en varios apartados.

| Apartado | Qué se verifica |
| --- | --- |
| 12.7.5.5 | Firmas que no se ven, apariencia, campo vacío, bloqueo de campos (`Lock`) y condiciones (`SV`) |
| 12.8.1 | Integridad, byte sin firmar y dos firmas con su propia revisión |
| 12.8.2.2 | Los tres permisos de `DocMDP` y su valor inicial frente a rellenar, anotar, cambiar el contenido, añadir `DSS` y sellar |
| 12.8.2.4 | `FieldMDP` con `All`, `Include` y `Exclude` |
| 12.8.3.2, 12.8.3.3.1 | Formatos antiguos con PKCS#1 y PKCS#7 |
| 12.8.3.4 | Firma PAdES, certificado suplantado, cadena incompleta y revocación |
| 12.8.4.3 | CRL y certificado intermedio tomados del `DSS` |
| 12.8.5 | Sello de tiempo del documento, íntegro, alterado y posterior a una firma |
| 12.8.6 | Documento cerrado por su autor |

Las variantes que no cubre este banco, como OCSP, la validación en una fecha pasada o la renovación de sellos, se prueban en [`tests/verification.rs`](../../tests/verification.rs) y [`checks/validation.py`](../validation.py).
