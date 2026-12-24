"""Casos complementarios para el evaluador de ISO 32000-2.

Se registran con las mismas funciones, comparadores y márgenes que el banco
original. Los valores esperados se construyen antes de ejecutar el motor.
"""
import struct
from pathlib import Path

from escenas import ICC, descriptor, forma
from modelo import N, S
from pruebas import D, adjunto, anota, datos, distinto, igual
from pruebas_2 import T, estructura
import firmas  # noqa: F401  añade los casos de 12.7.5.5 y 12.8


def relacionados():
    d = D()
    nombres = []
    for nombre, contenido in [("plano.C", b"cian"), ("plano.K", b"negro")]:
        nombres.extend([nombre, d.add(S({"Type": N("EmbeddedFile")}, contenido))])
    spec = adjunto(d, nombre="plano.eps", RF={"F": d.add(nombres)})
    d.cat["Names"] = {"EmbeddedFiles": {"Names": ["plano", spec]}}
    return d


datos("RF conserva pares, nombres y flujos", "7.11.4.2", relacionados(),
      relacionados={"plano": [["F", "plano.C", 4], ["F", "plano.K", 5]]})


def externa(d):
    # Fuente externa con métricas de dos clases. El mapa a GID de una fuente
    # incrustada daría .notdef para todos los códigos de este documento.
    fd = descriptor(d, FontName=N("Helvetica"), Ascent=830, Descent=-190,
                    Style={"Panose": bytes(range(1, 13))},
                    FD={"Proportional": d.add({"Ascent": 720}),
                        "Hanzi": {"Descent": -215}})
    child = {"Type": N("Font"), "Subtype": N("CIDFontType2"), "BaseFont": N("Helvetica"),
             "CIDSystemInfo": {"Registry": "Adobe", "Ordering": "GB1", "Supplement": 4},
             "FontDescriptor": d.add(fd), "CIDToGIDMap": d.add(S({}, bytes(65536)))}
    return {"Type": N("Font"), "Subtype": N("Type0"), "BaseFont": N("Helvetica"),
            "Encoding": N("UniGB-UCS2-H"), "DescendantFonts": [d.add(child)]}


def simple(d):
    return {"Type": N("Font"), "Subtype": N("TrueType"), "BaseFont": N("Helvetica"),
            "FontDescriptor": d.add(descriptor(d, FontName=N("Helvetica"))),
            "FirstChar": 65, "LastChar": 90, "Widths": [1000] * 26, "Encoding": N("WinAnsiEncoding")}


datos("Style conserva los doce bytes de Panose", "9.8.3.2", T(externa, b"<0041> Tj"),
      fuentes_cid=[{"panose": list(range(1, 13))}])
datos("FD combina métricas comunes y excepciones de cada clase", "9.8.3.3",
      T(externa, b"<0041> Tj"), fuentes_cid=[{"clases": {
          "Proportional": {"Ascent": 720, "Descent": -190},
          "Hanzi": {"Ascent": 830, "Descent": -215}}}])
igual("TrueType externa con CMap predefinido y CIDToGIDMap ajeno", "9.7.4.2",
      T(externa, b"<00410057> Tj"), T(simple, b"(AW) Tj"))
distinto("TrueType externa distingue caracteres con CMap predefinido", "9.7.4.2",
         T(externa, b"<00410057> Tj"), T(externa, b"<00570041> Tj"))


def referencia():
    d = estructura(("Annot", {}))
    anota(d, {"Subtype": N("Text"), "Contents": "Primera"},
          {"Subtype": N("Text"), "Contents": "Segunda"})
    obj = d.page["Annots"][1]
    el = next(o for o in d.o if isinstance(o, dict) and o.get("S") == N("Annot"))
    el["K"] = [0, {"Type": N("OBJR"), "Obj": obj, "Pg": d.pageref}]
    return d, [int(d.pageref), int(obj), 0]


documento, esperado = referencia()
datos("OBJR apunta a la segunda anotación y a su página", "14.7.5.3",
      documento, objetos={"Annot": [esperado]})
datos("R y revisiones independientes de atributos con cero implícito", "14.7.6.3",
      estructura(("P", {"R": 7, "A": [{"O": N("Layout"), "SpaceAfter": 4}, 2,
                                       {"O": N("List")}, {"O": N("PrintField")}, 6]})),
      revisiones={"Document": [0, []], "P": [7, [2, 0, 6]]})


def perfil_con_dos_propositos():
    """Dos tablas ICC v2 CMYK → Lab de salida constante, blanco y negro."""
    p = bytearray((Path(ICC) / "default_cmyk.icc").read_bytes())
    # Duplicar las tablas evita cambiar el tag compartido por los tres intentos.
    for i in range(132, 132 + 12 * int.from_bytes(p[128:132], "big"), 12):
        tag = bytes(p[i:i + 4])
        if tag not in (b"A2B0", b"A2B1"):
            continue
        matriz = struct.pack(">9i", 65536, 0, 0, 0, 65536, 0, 0, 0, 65536)
        rampa = struct.pack(">HH", 0, 65535)
        lab = struct.pack(">HHH", 65280 if tag == b"A2B0" else 0, 32768, 32768)
        tabla = (b"mft2" + bytes(4) + bytes([4, 3, 2, 0]) + matriz +
                 struct.pack(">HH", 2, 2) + rampa * 4 + lab * 16 + rampa * 3)
        p[i + 4:i + 12] = struct.pack(">II", len(p), len(tabla))
        p += tabla + bytes(-len(tabla) % 4)
    p[:4] = struct.pack(">I", len(p))
    p[84:100] = bytes(16)
    return bytes(p)


def grupo(antes, despues=b""):
    d = D(antes + b" /G Do")
    profile = d.add(S({"N": 4}, perfil_con_dos_propositos()))
    recursos = {"ColorSpace": {"P": [N("ICCBased"), profile]},
                "ExtGState": {"R": {"RI": N("RelativeColorimetric")}}}
    contenido = b"/P cs 0.1 0.2 0.3 0.4 scn " + despues + b" 10 10 60 60 re f"
    form = forma(contenido, Group={"S": N("Transparency"), "I": True, "CS": N("DeviceRGB")},
                 Resources=recursos)
    d.res["XObject"] = {"G": d.add(form)}
    return d


def gris(valor):
    # La misma geometría de grupo aísla el color de la interpolación del borde.
    d = D(b"/G Do")
    form = forma(valor + b" g 10 10 60 60 re f",
                 Group={"S": N("Transparency"), "I": True, "CS": N("DeviceRGB")})
    d.res["XObject"] = {"G": d.add(form)}
    return d


negro = gris(b"0")
blanco = gris(b"1")
distinto("Los propósitos ICC del grupo producen resultados distintos", "11.7.5.3",
         grupo(b"/Perceptual ri"), grupo(b"/RelativeColorimetric ri"))
igual("Grupo RGB convierte ICC con el propósito heredado de Do", "11.7.5.3",
      grupo(b"/Perceptual ri"), blanco)
igual("Grupo RGB usa ri al pintar aunque cambie tras scn", "11.7.5.3",
      grupo(b"/Perceptual ri", b"/RelativeColorimetric ri"), negro)
igual("Grupo RGB aplica RI de ExtGState en la conversión", "11.7.5.3",
      grupo(b"/Perceptual ri", b"/R gs"), negro)
igual("Grupo RGB restaura el propósito al salir de q y Q", "11.7.5.3",
      grupo(b"/Perceptual ri", b"q /R gs Q"), blanco)
