# Firmar documentos y comprobar firmas

[Inicio](../README.md) · [API](API.md) · [Guardar copias](escritura.md) · [Informe de conformidad](conformidad-firmas.md) · Ejemplos para [firmar](../examples/sign_pdf.rs) y [comprobar](../examples/validate_pdf.rs)

| Opción | Funciones |
| --- | --- |
| `signatures`, incluida en `codecs` | Firma PAdES B-B, visible o invisible, de una o varias personas |
| `verification`, siempre aparte | Comprobación de firmas, cadenas y revocación. Sellos de tiempo y conservación, hasta PAdES B-LTA |

El motor nunca recibe la clave privada ni se conecta a la red. La firma la calcula el almacén que tiene la clave, como el de Android, una tarjeta o un servicio remoto. Las consultas a autoridades las hace la aplicación con las peticiones que prepara el motor.

## Firmar

```rust
use centollo_pdf::{Document, Error, write::SignatureOptions};
use std::time::SystemTime;

fn firmar(
    original: &Document,
    cadena: &[Vec<u8>],
    clave: impl Fn(&[u8]) -> Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let opciones = SignatureOptions {
        position: Some((1, [40., 700., 200., 60.])),
        reason: Some("Aprobado".into()),
        ..Default::default()
    };
    let pendiente = original.prepare_signature_with(cadena, SystemTime::now(), &opciones)?;
    let valor = clave(pendiente.to_sign());
    pendiente.finish(&valor)
}
```

1. `check_signable_with(opciones)` devuelve el motivo si el documento no admite la firma. Permite avisar antes de pedir el certificado.
2. `prepare_signature_with(cadena, hora, opciones)` recibe certificados X.509 en DER, primero el del firmante. Añade una revisión con el hueco de la firma e incorpora los campos de formulario editados en la vista.
3. La clave firma los bytes de `to_sign()` con SHA-256. Las claves RSA usan PKCS#1 v1.5 y las de curva elíptica devuelven ECDSA en DER.
4. `finish(valor)` incrusta la firma, relee la copia y devuelve sus bytes. Solo comprueba la forma del valor. **Quien tiene la clave debe comprobarlo con la clave pública del certificado.**

`check_signable()` y `prepare_signature(cadena, hora)` hacen lo mismo con las opciones iniciales.

| Campo de `SignatureOptions` | Uso |
| --- | --- |
| `field` | Nombre del campo que se firma. Si no existe, se crea. `empty_signature_fields()` enumera los que reserva el documento |
| `position` | Página y caja `[izquierda, arriba, ancho, alto]` de una firma visible nueva, en puntos de la vista. Sin ella, la firma nueva es invisible |
| `text`, `image` | Contenido de la firma visible. Sin ninguno de los dos se escriben el titular y la fecha. Con ambos, la imagen ocupa el tercio izquierdo |
| `reason`, `location`, `contact` | Datos que declara el firmante |
| `timestamp` | Reserva sitio para un sello de tiempo |

El texto usa Liberation Sans, incluida en el archivo, y se ajusta a la caja entre 4 y 12 puntos. Admite escritura latina, griega y cirílica. Requiere la opción `fonts`.

### Datos del certificado

`Certificate::from_der(bytes)` lee el titular, su número de identidad, la organización, el emisor y el periodo de validez. `qualified()` indica si el emisor lo declara cualificado para firma electrónica. `obstacle(hora)` devuelve el motivo por el que no puede firmar: caducado, aún sin validez, sin uso de firma o con una clave RSA de menos de 2048 bits o una curva de menos de 256. La preparación rechaza los certificados con alguno de esos motivos.

Son datos que declara el emisor. La confianza y la revocación se comprueban con `verification`.

### Documentos admitidos

| Documento | Resultado |
| --- | --- |
| Sin campos de firma | Se añade un campo, visible si se indica una posición |
| Con un campo de firma vacío | Se firma ese campo. Si tiene una caja visible, recibe apariencia |
| Con varios campos vacíos | Hay que elegir uno con `field`, porque cada uno corresponde a una persona |
| Ya firmado | Se añade otra firma. Las anteriores conservan sus bytes |
| Certificado por su autor | Se firma si sus permisos lo admiten. Una firma visible nueva requiere un campo ya reservado |
| Cerrado por una firma (`P` 1) o con el campo bloqueado | Se rechaza |
| Con condiciones en el campo (`SV`) o derechos de uso (`UR3`) | Se rechaza |
| Cifrado, reparado o con XFA | Se rechaza |

Si el campo tiene un bloqueo (`Lock`), la firma lo incorpora como `FieldMDP` y desde entonces los campos indicados quedan cerrados. Centollo no crea firmas de certificación.

## Comprobar firmas

La aplicación decide en qué raíces confía. Sin raíces, ninguna firma resulta válida.

```rust
use centollo_pdf::{
    Document, Error,
    write::verify::{Report, Trust},
};

fn comprobar(
    documento: &Document,
    raices: &[Vec<u8>],
    consultar: impl Fn(&str, &[u8], Option<&str>) -> Option<Vec<u8>>,
) -> Result<Vec<Report>, Error> {
    let mut confianza = Trust::new(raices)?;
    loop {
        let peticiones = documento.validation_requests(&confianza)?;
        if peticiones.is_empty() {
            return documento.verify_signatures(&confianza);
        }
        for p in &peticiones {
            match consultar(&p.url, &p.body, p.content_type()) {
                // Una respuesta que no se entiende cuenta como fallida.
                Some(respuesta) => drop(confianza.answer(p, &respuesta)),
                None => confianza.skip(p),
            }
        }
    }
}
```

`validation_requests` devuelve lo que falta: el certificado de un emisor, una respuesta OCSP o una CRL. **Las direcciones proceden del PDF y de sus certificados, así que pueden venir de alguien malintencionado.** Son siempre HTTP o HTTPS. La aplicación debe limitar el tamaño y el tiempo de cada respuesta y evitar las direcciones de la red interna.

`verify_signatures` devuelve un `Report` por cada firma o sello del documento.

| Campo | Contenido |
| --- | --- |
| `verdict` | `Valid`, `Invalid(motivo)` si hay una prueba en contra o `Unknown(motivo)` si faltan datos |
| `kind` | Aprobación, certificación del autor o sello de tiempo del documento |
| `signer`, `chain` | Certificado del firmante y cadena hasta la raíz |
| `declared`, `proven` | Hora que escribió el firmante y hora demostrada por un sello de confianza |
| `changes` | Qué se añadió después de firmar: nada, datos de validación, formularios, anotaciones u otra cosa |
| `level` | Nivel PAdES que alcanza con lo que guarda el propio PDF |
| `revocation_checked` | Hay datos vigentes de revocación de toda la cadena |

Una firma válida protege la revisión que firmó. **La aplicación debe mostrar `changes`**, porque una firma sin restricciones sigue siendo válida si después se añaden anotaciones o se rellenan campos. Los cambios de contenido, páginas o acciones impiden el resultado `Valid`.

`Trust::revocation` ajusta la exigencia. `Required`, el valor inicial, no da por válida una firma sin datos de revocación. `IfAvailable` la admite y lo deja indicado. `Ignored` solo comprueba la cadena y nunca indica la revocación como comprobada. `Trust::at` cambia la hora de la comprobación.

## Sellos de tiempo y conservación

| Nivel | Qué añade | Cómo se obtiene |
| --- | --- | --- |
| B-B | Firma con el certificado | `finish(valor)` |
| B-T | Sello que demuestra cuándo existía | `timestamp: true` y `timestamp(valor)` |
| B-LT | Certificados y datos de revocación dentro del PDF | `add_validation(confianza)` |
| B-LTA | Sello del documento que protege esos datos | `prepare_timestamp()` |

```rust
use centollo_pdf::{
    Document, Error,
    write::{PendingSignature, verify::Trust},
};

/// `sellar` envía la petición a la autoridad como `application/timestamp-query`.
fn conservar(
    pendiente: PendingSignature,
    valor: &[u8],
    confianza: &Trust,
    sellar: impl Fn(&[u8]) -> Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let sello = pendiente.timestamp(valor)?;
    let respuesta = sellar(sello.request());
    let mut documento = Document::from_bytes(sello.finish(&respuesta)?)?;
    if let Some(copia) = documento.add_validation(confianza)? {
        documento = Document::from_bytes(copia)?;
    }
    let sello = documento.prepare_timestamp()?;
    let respuesta = sellar(sello.request());
    sello.finish(&respuesta)
}
```

- `timestamp(valor)` comprueba el valor con la clave pública antes de pedir el sello. Si no hay red, `without()` guarda la firma sin él.
- `add_validation` necesita una `Trust` con las respuestas ya incorporadas, como en el apartado anterior. Devuelve un error si ninguna firma se puede validar por completo.
- Un sello caduca con el certificado de su autoridad. Antes de esa fecha hay que repetir `add_validation` y `prepare_timestamp`. Sirve también para documentos que firmó otro programa.

## Probar desde la línea de órdenes

Los ejemplos usan `openssl` para la clave y `curl` para la red.

```sh
cargo build --release --locked --features verification --examples
target/release/examples/sign_pdf --caja 1,40,700,200,60 --sello http://sello.ejemplo entrada.pdf firmado.pdf clave.pem certificado.der emisor.der
target/release/examples/validate_pdf completar firmado.pdf conservado.pdf http://sello.ejemplo raiz.der
target/release/examples/validate_pdf consultar conservado.pdf raiz.der
```

`verificar` comprueba sin red y `consultar` pide antes lo que falta.

## Límites

- Se firma con RSA, P-256 y P-384. Se comprueban además RSA-PSS y firmas antiguas con SHA-1, que nunca pasan de `Unknown(Weak)`. Las curvas P-521, Brainpool y EdDSA dan `Unknown(Unsupported)`.
- Los certificados con restricciones de nombres o condiciones de política dan `Unknown(Constraint)`.
- No se consultan las listas de confianza europeas. `qualified()` recoge lo que declara el certificado.
- El almacén de validación (`DSS`) se escribe sin el índice opcional `VRI`.
- Un PDF cifrado se puede comprobar, pero no firmar. Si tiene cambios posteriores a la firma, no se comparan.
- Los cambios en la estructura de accesibilidad cuentan como cambios de contenido. También las revisiones que no todos los programas leen igual, por ejemplo con una tabla de referencias híbrida, claves duplicadas o un cierre incorrecto.
- Si la revisión firmada tiene objetos dañados en uso y el documento cambió después, no se compara y el resultado es `Unknown(Modified)`.

Las pruebas y los programas con los que se ha contrastado constan en el [informe de conformidad](conformidad-firmas.md).
