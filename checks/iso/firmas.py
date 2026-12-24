"""Casos de firma para el evaluador de ISO 32000-2, apartados 12.7.5.5 y 12.8.

run.py prepara la autoridad de prueba y deja su carpeta en la variable FIRMAS.
OpenSSL crea los mensajes y el escritor del evaluador compone los archivos, de
modo que el motor solo interviene como verificador.
"""
import hashlib
import os
import re
import subprocess
from pathlib import Path

from modelo import N, R, S, ser
from pruebas import D, ap, datos, formulario, igual

CA = Path(os.environ["FIRMAS"])
HUECO = 8000
RANGO = [0] + [1111111111] * 3
IMPORTE, NOMBRE, FIRMA, SEGUNDA = range(4)


# ---------------------------------------------------------------- mensajes

def openssl(*orden, entrada=b""):
    return subprocess.run(["openssl", *map(str, orden)], input=entrada, capture_output=True,
                          check=True).stdout


def cms(datos, *extra, clave="rsa", intermedio=True):
    if intermedio:
        extra += ("-certfile", CA / "emisor.pem")
    return openssl("cms", "-sign", "-binary", "-outform", "DER", "-md", "sha256",
                   "-signer", CA / f"{clave}.pem", "-inkey", CA / f"{clave}.key", *extra,
                   entrada=datos)


def cades(datos, **k):
    return cms(datos, "-cades", **k)


def pkcs1(datos):
    valor = openssl("dgst", "-sha1", "-sign", CA / "rsa.key", entrada=datos)
    return b"\x04\x82" + len(valor).to_bytes(2, "big") + valor


def sello(datos):
    peticion = openssl("ts", "-query", "-sha256", "-cert", entrada=datos)
    return openssl("ts", "-reply", "-config", CA / "openssl.cnf", "-section", "t", "-token_out",
                   "-queryfile", "/dev/stdin", "-inkey", CA / "sello.key",
                   "-signer", CA / "sello.pem", "-chain", CA / "cadena.pem", entrada=peticion)


def suplantado(datos):
    """El mensaje lleva otro certificado del mismo firmante, con la misma clave y número."""
    otro = openssl("req", "-new", "-x509", "-utf8", "-config", CA / "openssl.cnf",
                   "-key", CA / "rsa.key", "-subj", "/C=ES/O=Centollo/CN=Prueba rsa",
                   "-extensions", "persona", "-sha256", "-not_before", "20260101000000Z",
                   "-not_after", "20450101000000Z", "-CA", CA / "emisor.pem",
                   "-CAkey", CA / "emisor.key", "-set_serial", "0x21", "-outform", "DER")
    propio, mensaje = (CA / "rsa.der").read_bytes(), cades(datos)
    assert len(otro) == len(propio) and mensaje.count(propio) == 1
    return mensaje.replace(propio, otro)


# ---------------------------------------------------------------- archivos

def valor(tipo="Sig", formato="ETSI.CAdES.detached", **k):
    return {"Type": N(tipo), "Filter": N("Adobe.PPKLite"), "SubFilter": N(formato),
            "ByteRange": RANGO, "Contents": bytes(HUECO), **k}


def sella(pdf, mensaje=cades, hueco=0):
    """Fija el ByteRange y escribe el mensaje. `hueco` son bytes que deja sin firmar."""
    a = pdf.index(ser(bytes(HUECO)))
    fin = a + 2 * HUECO + 2
    b = fin + hueco
    marca = ser(RANGO)
    rango = b"[0 %d %d %d" % (a, b, len(pdf) - b)
    pdf = pdf.replace(marca, rango.ljust(len(marca) - 1) + b"]")
    relleno = mensaje(pdf[:a] + pdf[b:]).hex().encode().ljust(2 * HUECO, b"0")
    assert len(relleno) == 2 * HUECO
    return pdf[:a + 1] + relleno + pdf[fin - 1:]


def revision(pdf, objetos):
    """Añade una revisión con los objetos indicados por su número."""
    cola = pdf[pdf.rindex(b"trailer"):]
    previa, total, raiz = (int(re.search(p, cola)[1])
                           for p in (rb"startxref\n(\d+)", rb"/Size (\d+)", rb"/Root (\d+)"))
    tabla = b""
    for n, v in sorted(objetos.items()):
        tabla += b"%d 1\n%010d 00000 n \n" % (n, len(pdf))
        pdf += b"%d 0 obj\n" % n + ser(v) + b"\nendobj\n"
    cola = ser({"Size": max(total, max(objetos) + 1), "Root": R(raiz), "Prev": previa})
    return pdf + b"xref\n" + tabla + b"trailer\n" + cola + b"\nstartxref\n%d\n%%%%EOF\n" % len(pdf)


def documento(v=None, permiso=None, dss=None, **campo):
    """Dos campos de texto, el campo firmado con `v` y otro de firma vacío."""
    d = D()
    if permiso is not None:
        v = {**(v or valor()), "Reference": [transforma("DocMDP", **permiso)]}
        d.cat["Perms"] = {"DocMDP": R(len(d.o) + 1)}
    campo["V"] = d.add(v or valor())
    campo = {k: d.add(x) if k in ("Lock", "SV") else x for k, x in campo.items()}
    formulario(d, {"FT": N("Tx"), "T": "importe", "V": "10"}, {"FT": N("Tx"), "T": "nombre"},
               {"FT": N("Sig"), "T": "firma", **campo}, {"FT": N("Sig"), "T": "segunda"})
    if dss:
        d.cat["DSS"] = d.add(almacen(d.add, *dss))
    return d


def transforma(metodo, **parametros):
    return {"Type": N("SigRef"), "TransformMethod": N(metodo),
            "TransformParams": {"Type": N("TransformParams"), "V": N("1.2"), **parametros}}


def almacen(alta, *archivos):
    clase = {".crl": "CRLs", ".der": "Certs"}
    out = {"Type": N("DSS")}
    for archivo in archivos:
        out.setdefault(clase[archivo[-4:]], []).append(alta(S({}, (CA / archivo).read_bytes())))
    return out


def objeto(d, ref):
    return d.o[ref - 1]


def campo(d, i, **k):
    ref = d.page["Annots"][i]
    return {ref: {**objeto(d, ref), **k}}


def comenta(d):
    nota = R(len(d.o) + 1)
    return {d.pageref: {**d.page, "Annots": d.page["Annots"] + [nota]},
            nota: {"Type": N("Annot"), "Subtype": N("Text"), "Rect": [1, 1, 9, 9], "Contents": "Nota"}}


def pinta(d):
    return {d.page["Contents"]: S({}, b"1 0 0 rg 0 0 100 100 re f")}


def conserva(d):
    nuevos = {}

    def alta(v):
        nuevos[R(len(d.o) + 1 + len(nuevos))] = v
        return max(nuevos)

    return {**nuevos, d.root: {**d.cat, "DSS": alta(almacen(alta, "raiz.crl", "emisor.crl"))}, **nuevos}


def rellena(d):
    return campo(d, IMPORTE, V="99")


def firma_de_nuevo(d, v=None):
    n = R(len(d.o) + 1)
    return {n: v or valor(), **campo(d, SEGUNDA, V=n)}


# ---------------------------------------------------------------- casos

def prueba(nombre, apartado, pdf, *esperadas, **mas):
    """Cada esperada es el veredicto o un diccionario con lo que debe constar."""
    datos(nombre, apartado, pdf, comprobadas=[
        e if isinstance(e, dict) else {"veredicto": e} for e in esperadas], **mas)


def despues(nombre, apartado, d, cambio, *esperadas, mensaje=cades, **mas):
    prueba(nombre, apartado, revision(sella(d.bytes(), mensaje), cambio(d)), *esperadas, **mas)


def invalida(v):
    return v.startswith("Invalid") or f"da {v}, que no es una firma falsa"


def admitida(v):
    return not v.startswith("Invalid") and "Unsupported" not in v or f"da {v} con un formato admitido"


# Campos de firma
APARIENCIA = {"Rect": [20, 20, 80, 80]}
igual("firma con NoView: no se ve", "12.7.5.5",
      (lambda d: formulario(d, {"FT": N("Sig"), "T": "firma", "F": 32, "AP": {"N": ap(d)}}))(D()), D())
igual("firma visible: se dibuja su apariencia", "12.7.5.5",
      (lambda d: formulario(d, {"FT": N("Sig"), "T": "firma", **APARIENCIA, "AP": {"N": ap(d)}}))(D()),
      (lambda d: formulario(d, {"FT": N("Btn"), "Ff": 65536, "T": "firma", **APARIENCIA,
                                "AP": {"N": ap(d)}}))(D()))
prueba("un campo de firma sin valor no es una firma", "12.7.5.5",
       formulario(D(), {"FT": N("Sig"), "T": "firma"}).bytes(), firmas=[],
       campos=[{"nombre": "firma", "tipo": "firma"}], admite_firma=True)
for accion, lista, cambia in (("All", None, True), ("Include", ["importe"], True),
                              ("Include", ["nombre"], False), ("Exclude", ["importe"], False),
                              ("Exclude", ["nombre"], True)):
    parametros = {"Action": N(accion), **({"Fields": lista} if lista else {})}
    titulo = f"{accion} {' '.join(lista or [])}".strip()
    esperado = "Invalid(Forbidden)" if cambia else "Valid"
    despues(f"Lock {titulo} y cambio de importe", "12.7.5.5",
            documento(Lock={"Type": N("SigFieldLock"), **parametros}), rellena, esperado)
    despues(f"FieldMDP {titulo} y cambio de importe", "12.8.2.4",
            documento(valor(Reference=[transforma("FieldMDP", **parametros)])), rellena, esperado)
despues("Lock con P 1 prohíbe rellenar otros campos", "12.7.5.5", documento(
    Lock={"Type": N("SigFieldLock"), "Action": N("Include"), "Fields": ["nombre"], "P": 1}),
    rellena, "Invalid(Forbidden)")
prueba("SV obligatorio que no se puede cumplir impide firmar", "12.7.5.5",
       (lambda d: formulario(d, {"FT": N("Sig"), "T": "firma", "SV": d.add(
           {"Type": N("SV"), "Ff": 1, "Filter": N("Otro.Manejador")})}))(D()).bytes(),
       admite_firma=False)

# Integridad y varias firmas
SENCILLA = sella(documento().bytes())
prueba("firma íntegra", "12.8.1 12.8.3.4.1", SENCILLA,
       {"campo": "firma", "clase": "Approval", "formato": "ETSI.CAdES.detached", "veredicto": "Valid",
        "cambios": "None"})
prueba("un byte firmado distinto invalida la firma", "12.8.1",
       SENCILLA.replace(b"/T (nombre)", b"/T (nombra)"), "Invalid(Altered)")
prueba("ByteRange que deja un byte sin firmar", "12.8.1",
       sella(documento().bytes(), hueco=2), invalida)
DOS = documento()
prueba("dos firmas de aprobación, cada una con su revisión", "12.8.1",
       sella(revision(sella(DOS.bytes()), firma_de_nuevo(DOS))),
       {"campo": "firma", "veredicto": "Valid", "cambios": "Forms"},
       {"campo": "segunda", "veredicto": "Valid", "cambios": "None"})

# Permisos del autor
for p, cambio, titulo, esperado in (
        (1, rellena, "rellenar", "Invalid(Forbidden)"), (1, conserva, "añadir DSS", "Valid"),
        (2, rellena, "rellenar", "Valid"), (2, comenta, "anotar", "Invalid(Forbidden)"),
        (3, rellena, "rellenar", "Valid"), (3, comenta, "anotar", "Valid"),
        (3, pinta, "cambiar el contenido", "Invalid(Forbidden)"),
        (None, rellena, "rellenar", "Valid"), (None, comenta, "anotar", "Invalid(Forbidden)")):
    despues(f"DocMDP {f'P {p}' if p else 'sin P'} y {titulo}", "12.8.2.2.1 12.8.2.2.2",
            documento(permiso={"P": p} if p else {}), cambio,
            {"clase": "Certification", "veredicto": esperado})
CERRADO = documento(permiso={"P": 1})
prueba("DocMDP P 1 en Perms impide modificar y volver a firmar", "12.8.6", sella(CERRADO.bytes()),
       "Valid", admite_firma=False, admite_cambios=False)
ABIERTO = documento(permiso={"P": 2})
prueba("DocMDP P 2 admite otra firma", "12.8.2.2.1 12.8.6",
       sella(revision(sella(ABIERTO.bytes()), firma_de_nuevo(ABIERTO))),
       {"clase": "Certification", "veredicto": "Valid"}, {"clase": "Approval", "veredicto": "Valid"})

# Formatos
prueba("adbe.pkcs7.detached", "12.8.3.3.1",
       sella(documento(valor(formato="adbe.pkcs7.detached")).bytes(), cms), "Valid")
RESUMEN = lambda datos: cms(hashlib.sha1(datos).digest(), "-nodetach")
for formato, apartado, mensaje, extra in (
        ("adbe.pkcs7.sha1", "12.8.3.3.1", RESUMEN, {}),
        ("adbe.x509.rsa_sha1", "12.8.3.2", pkcs1, {"Cert": (CA / "rsa.der").read_bytes()})):
    pdf = sella(documento(valor(formato=formato, **extra)).bytes(), mensaje)
    prueba(f"{formato}, obsoleto pero legible", apartado, pdf, admitida)
    prueba(f"{formato} detecta un cambio", apartado, pdf.replace(b"(nombre)", b"(nombra)"), invalida)
prueba("SV sin cumplir no invalida la firma", "12.8.3.4.4", sella(documento(
    SV={"Type": N("SV"), "Ff": 2, "SubFilter": [N("adbe.pkcs7.detached")]}).bytes()), "Valid")
prueba("el atributo signing-certificate-v2 señala otro certificado", "12.8.3.4.3 12.8.3.4.5",
       sella(documento().bytes(), suplantado), invalida)
prueba("sin el certificado intermedio no hay cadena", "12.8.3.4.5",
       sella(documento().bytes(), lambda x: cades(x, intermedio=False)), "Unknown(Untrusted)")

# Revocación y conservación
LISTAS = ("raiz.crl", "emisor.crl")
prueba("sin datos de revocación consta que falta comprobarla", "12.8.3.4.6", SENCILLA,
       {"veredicto": "Valid", "revocacion": False})
prueba("las CRL del DSS completan la revocación", "12.8.3.4.6 12.8.4.3",
       sella(documento(dss=LISTAS).bytes()), {"veredicto": "Valid", "revocacion": True})
prueba("una CRL del DSS revoca al firmante", "12.8.3.4.6 12.8.4.3",
       sella(documento(dss=LISTAS).bytes(), lambda x: cades(x, clave="revocada")),
       {"veredicto": lambda v: "Revoked" in v or f"da {v} con el certificado revocado"})
prueba("el DSS aporta el certificado intermedio", "12.8.4.3",
       sella(documento(dss=("emisor.der",)).bytes(), lambda x: cades(x, intermedio=False)), "Valid")
SELLO = lambda: valor("DocTimeStamp", "ETSI.RFC3161")
prueba("sello de tiempo del documento", "12.8.5.1 12.8.5.2", sella(documento(SELLO()).bytes(), sello),
       {"clase": "Timestamp", "formato": "ETSI.RFC3161", "veredicto": "Valid"})
prueba("el sello detecta un cambio", "12.8.5.1", sella(documento(SELLO()).bytes(), sello)
       .replace(b"(nombre)", b"(nombra)"), {"clase": "Timestamp", "veredicto": "Invalid(Altered)"})
prueba("un sello posterior demuestra la hora de la firma", "12.8.5.2 12.8.3.4.5",
       sella(revision(sella(DOS.bytes()), firma_de_nuevo(DOS, SELLO())), sello),
       {"clase": "Approval", "veredicto": "Valid", "hora": True}, {"clase": "Timestamp", "veredicto": "Valid"})
prueba("DocMDP P 1 admite un sello posterior", "12.8.2.2.1 12.8.5.1",
       sella(revision(sella(CERRADO.bytes()), firma_de_nuevo(CERRADO, SELLO())), sello),
       {"clase": "Certification", "veredicto": "Valid"}, {"clase": "Timestamp", "veredicto": "Valid"})
