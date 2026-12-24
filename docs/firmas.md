# Firmar documentos

[Inicio](../README.md) · [API](API.md) · [Guardar copias](escritura.md) · [Ejemplo en Rust](../examples/sign_pdf.rs) · [Pruebas](../tests/signatures.rs) · [Verificación externa](../checks/signatures.py)

Con `signatures`, incluida en `codecs`, Centollo escribe firmas digitales PAdES B-B según [ETSI EN 319 142-1](https://www.etsi.org/deliver/etsi_en/319100_319199/31914201/01.02.01_60/en_31914201v010201p.pdf). La firma se hace en dos pasos para usar claves que no salen de su almacén, como las de Android, una tarjeta o un servicio remoto. El motor nunca recibe la clave.

```rust
use centollo_pdf::{Document, Error};
use std::time::SystemTime;

fn firmar(
    original: &Document,
    cadena: &[Vec<u8>],
    clave: impl Fn(&[u8]) -> Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let pendiente = original.prepare_signature(cadena, SystemTime::now())?;
    let valor = clave(pendiente.to_sign());
    pendiente.finish(&valor)
}
```

1. `check_signable()` devuelve el motivo si el documento no admite una firma. Permite avisar antes de pedir el certificado.
2. `prepare_signature(cadena, hora)` recibe certificados X.509 en DER, primero el del firmante. Añade una revisión con el hueco de la firma e incorpora los campos de formulario editados en la vista.
3. La clave firma los bytes de `to_sign()` con SHA-256. Las claves RSA usan PKCS#1 v1.5 y las de curva elíptica devuelven ECDSA en DER.
4. `finish(valor)` incrusta la firma, relee la copia y devuelve sus bytes. Comprueba la forma del valor. **Quien tiene la clave debe comprobarlo con la clave pública del certificado.**

El [ejemplo](../examples/sign_pdf.rs) firma con OpenSSL:

```sh
cargo run --release --locked --example sign_pdf -- entrada.pdf firmado.pdf clave.pem certificado.der emisor.der
```

## Datos del certificado

`Certificate::from_der(bytes)` lee el titular, su número de identidad, la organización, el emisor y el periodo de validez. `qualified()` indica si el emisor lo declara cualificado para firma electrónica. `obstacle(hora)` devuelve el motivo por el que no puede firmar: caducado, aún sin validez, sin uso de firma o con una clave RSA de menos de 2048 bits o una curva de menos de 256. `prepare_signature` rechaza los certificados con alguno de esos motivos.

**Centollo no comprueba la confianza ni la revocación del certificado.** Los datos anteriores son los que declara el emisor.

## Documentos admitidos

| Documento | Resultado |
| --- | --- |
| Sin campos de firma | Se añade un campo invisible en la primera página |
| Con un campo de firma vacío | Se firma ese campo, sin generar una apariencia |
| Con varios campos de firma vacíos | Se rechaza, porque cada uno corresponde a una persona |
| Ya firmado, con `Perms` o con condiciones de firma (`Lock`, `SV`) | Se rechaza |
| Cifrado, reparado o con XFA | Se rechaza |

Los bytes originales se conservan y la firma cubre el archivo completo salvo su propio valor. La hora es la del equipo y consta en UTC. Quedan pendientes la firma visible, la cofirma, los sellos de tiempo y la información de validación a largo plazo.

## Verificación

[`checks/signatures.py`](../checks/signatures.py) crea una autoridad de prueba con el perfil que publica la FNMT para sus certificados de ciudadano. Firma cada documento con RSA de 2048 bits y con P-256 y contrasta el resultado con OpenSSL, Poppler y pyHanko. También comprueba que OpenSSL rechaza el contenido alterado.

```sh
python3 -B checks/signatures.py documento.pdf otro.pdf
```

Requiere OpenSSL 3.4 o posterior, `pdfsig`, `pdftoppm` y pyHanko.
