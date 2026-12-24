# Informe de conformidad de las firmas

[Inicio](../README.md) · [Firmar y comprobar](firmas.md) · [Pruebas de verificación](../tests/verification.rs) · [Contraste externo](../checks/validation.py) · [Banco ISO 32000-2](../checks/iso/README.md)

Evaluación propia de Centollo PDF 1.5.0 con las opciones `codecs` y `verification`, realizada el 24 de diciembre de 2026 en Linux x86-64. **No es una certificación.** Ningún organismo acreditado ha revisado el motor y las pruebas usan autoridades de certificación creadas para la ocasión.

## Resultado

| Norma | Alcance comprobado | Resultado |
| --- | --- | --- |
| ETSI EN 319 142-1, niveles de PAdES | Escritura y comprobación de B-B, B-T, B-LT y B-LTA | Los archivos de cada nivel superan OpenSSL, Poppler y pyHanko, con las salvedades de más abajo |
| ETSI EN 319 102-1, validación de firmas | Formato, integridad, cadena, revocación y validación en el pasado | Mismo veredicto que pyHanko en todos los casos comparados |
| ISO 32000-2, 12.7.5.5 y 12.8 | Campos, permisos, bloqueos, formatos, `DSS` y sellos | 46 casos propios superados |
| RFC 5280, RFC 6960 y RFC 3161 | Cadenas, CRL, OCSP y sellos de tiempo | Pruebas propias con una autoridad en memoria y contraste con OpenSSL |

Queda pendiente abrir los archivos en Adobe Acrobat, Foxit y AutoFirma.

## Equivalencia de los veredictos

| Centollo | ETSI EN 319 102-1 |
| --- | --- |
| `Valid` | TOTAL-PASSED |
| `Invalid` | TOTAL-FAILED |
| `Unknown` | INDETERMINATE |

| Motivo | Subindicación más próxima |
| --- | --- |
| `Format` | FORMAT_FAILURE |
| `Altered` | HASH_FAILURE |
| `Signature` | SIG_CRYPTO_FAILURE |
| `Untrusted` | NO_CERTIFICATE_CHAIN_FOUND |
| `Purpose`, `Constraint` | CHAIN_CONSTRAINTS_FAILURE |
| `Expired` | EXPIRED u OUT_OF_BOUNDS_NO_POE |
| `Revoked` | REVOKED o REVOKED_NO_POE |
| `Revocation` | TRY_LATER |
| `Weak` | CRYPTO_CONSTRAINTS_FAILURE_NO_POE |
| `Forbidden`, `Modified` | Sin equivalente. Dependen de los permisos de ISO 32000-2 |

## Contraste con otros programas

[`checks/validation.py`](../checks/validation.py) levanta en el propio equipo una autoridad con sellado de tiempo, OCSP y CRL. Se usó con OpenSSL 3.5.5, Poppler 26.01.0 y pyHanko 0.38.2.

| Escenario | Qué se comprueba |
| --- | --- |
| Centollo firma con RSA, P-256 y P-384 hasta B-LTA | Los tres programas aceptan la firma en cada nivel. pyHanko valida además el nivel B-LTA hoy y simulando diez años más |
| pyHanko firma con RSA, RSA-PSS, P-256 y P-384 hasta B-LTA | Centollo reconoce el nivel y detecta un byte cambiado |
| Certificación del autor con los tres permisos | Centollo añade otra firma cuando se permite y la rechaza cuando el documento está cerrado |
| Cuatro personas firman por turnos con los dos programas | Todas las firmas siguen siendo válidas en ambos |
| Campo bloqueado y certificado revocado | Ninguno de los dos programas da la firma por válida |
| Renovación de una firma ajena | El archivo sigue siendo válido en pyHanko |
| Seis cambios posteriores a la firma | Los dos programas coinciden en cuáles la invalidan |

[`checks/signatures.py`](../checks/signatures.py) comprueba aparte la estructura B-B con un perfil como el de los certificados de ciudadano de la FNMT. Exige que el mensaje esté en DER, que contenga solo los atributos que admite PAdES y que los bytes originales no cambien.

### Salvedades

- `pdfsig`, de Poppler, no interpreta los sellos de tiempo del documento, tampoco los de pyHanko. En los archivos B-LTA solo se tiene en cuenta su veredicto sobre las firmas.
- pyHanko 0.38.2 no valida en el pasado una CRL firmada por una autoridad intermedia, tampoco en archivos propios. El nivel B-LTA de un firmante sin OCSP se contrasta con OpenSSL y con la validación ordinaria de pyHanko, sin la simulación a diez años.

## Resistencia a archivos manipulados

Las [pruebas de verificación](../tests/verification.rs) crean archivos y mensajes alterados y exigen que ninguno resulte válido.

- `ByteRange` que deja fuera algo más que el valor de la firma, o que no empieza en el principio del archivo.
- Contenido sustituido en una revisión posterior, también cuando el objeto nuevo solo se alcanza por una referencia que antes no llevaba a nada o que pedía otra generación.
- Objetos con doble uso: contenido o recursos de la página que figuran además como campo de formulario, nota o dato de validación.
- Revisiones añadidas que cada lector puede interpretar de forma distinta: tablas híbridas o con filas repetidas, claves duplicadas, objetos que ninguna tabla cita, cierres que no siguen la norma o un `Size` que oculta o destapa objetos.
- Revisiones firmadas con objetos dañados o claves duplicadas en uso. No se comparan y el resultado es `Unknown(Modified)`.
- Anotaciones reordenadas para que una tape a otra.
- Firmas o dibujos que se presentan como sellos de tiempo para entrar en un documento cerrado.
- Campos bloqueados que cambian a través de su campo superior, de sus indicadores o de los recursos comunes del formulario.
- Mensaje dañado en cualquiera de sus partes o con el certificado de otra persona.
- Revocaciones conocidas por una lista anticuada o posterior a la caducidad del certificado.
- Respuestas OCSP de quien no está autorizado, CRL parciales y sellos de tiempo que responden a otra petición.
- Cadenas con autoridades que no lo son, longitud excedida, usos indebidos o extensiones críticas desconocidas.
- Archivos pequeños pensados para agotar la memoria o el tiempo del programa.

Además, durante el desarrollo se alteraron al azar 1,7 millones de veces dos documentos cerrados cuya historia contiene otro texto. Se tomó una muestra de 8.000 de las variantes que el motor daba por válidas. Poppler, Ghostscript, MuPDF, PDFium y pyHanko mostraron el texto firmado en todas las que pudieron abrir. Esta comprobación no forma parte del repositorio.

## Fuera del alcance

- Listas de confianza europeas y cualificación legal de la firma según eIDAS.
- Creación de firmas de certificación, políticas de firma y perfiles PAdES E-BES y E-EPES.
- Curvas distintas de P-256 y P-384, certificados con restricciones de nombres o de política e índice `VRI`.
- Firma de documentos cifrados o con XFA.

## Repetir la evaluación

Se necesita OpenSSL 3.4 o posterior, Poppler, `curl` y las dependencias de Python fijadas en `checks/signatures.txt`.

```sh
python3 -m venv entorno
entorno/bin/pip install --require-hashes -r checks/signatures.txt
cargo test --release --locked --no-default-features --features codecs,verification --test signatures --test verification
entorno/bin/python -B checks/signatures.py vendor/tests/pdfs/*/*.pdf
entorno/bin/python -B checks/validation.py --informe firmas.json vendor/tests/pdfs/*/*.pdf
```

El trabajo «Firmas con OpenSSL, Poppler y pyHanko» de GitHub Actions ejecuta los dos contrastes en cada cambio y guarda el resultado en JSON. El [banco ISO](../checks/iso/README.md) necesita además el evaluador local.
