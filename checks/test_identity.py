"""El comparador de identidad debe avisar de cada clase de diferencia y callar
sin ninguna. Primero con informes simulados y después de extremo a extremo, con
motores de prueba saboteados."""
import copy
import os
from pathlib import Path
import stat
import sys
import tempfile
import textwrap
import unittest

from identity import compare, identifier, measure, revision, saved, survey

MANIFEST = dict(side=1000, timeout=90, documents=[
    dict(file="a.pdf", sha256="a", count=2, pages=[1, 2], text=True),
    dict(file="b.pdf", sha256="b", count=1, pages=[1], text=False)])
LONG = "Presupuesto agotado (rasterizado) en una página con un mensaje de más de cincuenta caracteres"


def run(**fields):
    return dict(status=0, expired=False, stderr="", real_s=.1, rss_mib=30.) | fields


def report():
    """Informe de run sobre MANIFEST: una página dibujada, una con error y un
    documento sin texto."""
    drawn = dict(pt=[595., 842.], px=[707, 1000], sha256="imagen")
    first = dict(
        arena=run(status=1, open=dict(paginas=2), pages={"1": drawn, "2": dict(error=LONG)},
                  other=[dict(paso="motor", nombre="centollo-pdf")], extra=[]),
        text={mode: run(pages={"1": "texto", "2": "otro"}) for mode in ("raw", "reading")})
    second = dict(arena=run(open=dict(paginas=1), pages={"1": drawn | dict(sha256="otra")},
                            other=[dict(paso="motor", nombre="centollo-pdf")], extra=[]))
    return dict(manifest=identifier(MANIFEST), threads=1, cases={"a.pdf": first, "b.pdf": second})


class SimulatedTests(unittest.TestCase):
    def changed(self, change, both=False):
        """Avisos al cambiar la candidata, o los dos informes."""
        base, candidate = report(), report()
        change(candidate["cases"])
        if both:
            change(base["cases"])
        return compare(MANIFEST, base, candidate)[0]

    def one(self, change, text, both=False):
        found = self.changed(change, both)
        self.assertEqual(len(found), 1, found)
        self.assertIn(text, found[0])

    def test_equal_reports(self):
        issues, done = compare(MANIFEST, report(), report())
        self.assertEqual(issues, [])
        self.assertEqual(done, dict(documents=2, pages=3, texts=4, edits=0))
        # Los tiempos y la memoria no cuentan.
        self.assertEqual(self.changed(lambda c: c["a.pdf"]["arena"].update(real_s=9., rss_mib=900.)), [])

    def test_missing_page(self):
        found = self.changed(lambda c: c["a.pdf"]["arena"]["pages"].pop("1"))
        self.assertIn("a.pdf p. 1 · falta en la candidata", found)
        self.assertIn("Se compararon 2 de las 3 páginas del manifiesto", found)
        # Que falte en los dos informes tampoco es un «igual».
        found = self.changed(lambda c: c["a.pdf"]["arena"]["pages"].pop("1"), both=True)
        self.assertIn("a.pdf p. 1 · falta en la base y en la candidata", found)

    def test_extra_page(self):
        self.one(lambda c: c["a.pdf"]["arena"]["pages"].update({"9": dict(error="x")}), "p. 9 · sobra en la candidata")
        self.one(lambda c: c["a.pdf"]["arena"]["extra"].append("p_p9.ppm"), "archivos de más")
        self.one(lambda c: c.update({"c.pdf": c["b.pdf"]}), "c.pdf · sobra en la candidata")

    def test_missing_document(self):
        found = self.changed(lambda c: c.pop("b.pdf"))
        self.assertEqual(found, ["b.pdf · falta en la candidata", "Se compararon 2 de las 3 páginas del manifiesto"])
        found = self.changed(lambda c: c.update({"b.pdf": dict(error="El PDF no es el del manifiesto")}))
        self.assertEqual(found[0], "b.pdf · la candidata: El PDF no es el del manifiesto")

    def test_timeout(self):
        def late(cases):
            cases["b.pdf"]["arena"].update(expired=True, status=-9, open=None, pages={})
        found = self.changed(late)
        self.assertIn("b.pdf · dibujo · plazo agotado en la candidata", found)
        self.assertIn("b.pdf p. 1 · falta en la candidata", found)
        # Agotado en los dos, los informes coinciden, pero no demuestran nada.
        found = self.changed(late, both=True)
        self.assertIn("b.pdf · dibujo · plazo agotado en la base y en la candidata", found)
        self.one(lambda c: c["a.pdf"]["text"]["raw"].update(expired=True), "texto raw · plazo agotado")

    def test_pixels(self):
        self.one(lambda c: c["a.pdf"]["arena"]["pages"]["1"].update(sha256="x"), "a.pdf p. 1 · píxeles distintos")
        self.one(lambda c: c["a.pdf"]["arena"]["pages"]["1"].update(px=[706, 1000]), "a.pdf p. 1 · medidas")
        # Un evento de página sin imagen no es una página dibujada.
        self.assertIn("b.pdf p. 1 · sin imagen ni error en la candidata",
                      self.changed(lambda c: c["b.pdf"]["arena"]["pages"]["1"].pop("sha256")))
        self.assertIn("b.pdf p. 1 · sin imagen ni error en la base y en la candidata",
                      self.changed(lambda c: c["b.pdf"]["arena"]["pages"]["1"].pop("sha256"), both=True))

    def test_error_message(self):
        # Los mensajes se comparan enteros, también lo que pasa del carácter 50.
        self.assertGreater(len(LONG), 50)
        self.one(lambda c: c["a.pdf"]["arena"]["pages"]["2"].update(error=LONG + "."), "a.pdf p. 2 · error")
        # La página que daba error ahora se dibuja, y el proceso sale con 0.
        found = self.changed(lambda c: (c["a.pdf"]["arena"]["pages"].update({"2": c["b.pdf"]["arena"]["pages"]["1"]}),
                                        c["a.pdf"]["arena"].update(status=0)))
        self.assertEqual(len(found), 2, found)
        self.assertEqual(found[0], "a.pdf · dibujo · código de salida · 1 → 0")
        self.assertIn("a.pdf p. 2 · error", found[1])
        self.one(lambda c: c["b.pdf"]["arena"].update(stderr="thread panicked"), "b.pdf · dibujo · mensajes")
        found = self.changed(lambda c: c["b.pdf"]["arena"].update(open=dict(error="PDF incorrecto (cabecera)")))
        self.assertEqual(len(found), 2, found)
        self.assertIn("b.pdf · apertura", found[0])
        self.assertEqual(found[1], "b.pdf p. 1 · error · dibujada → PDF incorrecto (cabecera)")

    def test_exit_status(self):
        self.one(lambda c: c["a.pdf"]["arena"].update(status=0), "a.pdf · dibujo · código de salida · 1 → 0")
        self.one(lambda c: c["b.pdf"]["arena"].update(status=-11),
                 "b.pdf · dibujo · terminación anormal (señal 11) en la candidata")
        self.one(lambda c: c["a.pdf"]["text"]["reading"].update(status=101),
                 "a.pdf · texto reading · terminación anormal (código 101) en la candidata")

    def test_equal_failures_are_not_equal_results(self):
        panic = "thread 'main' panicked at src/native/text.rs:1:1:"
        for change, text in (
                (lambda c: c["b.pdf"]["arena"].update(status=-9), "b.pdf · dibujo · terminación anormal (señal 9)"),
                (lambda c: c["b.pdf"]["arena"].update(status=3), "b.pdf · dibujo · terminación anormal (código 3)"),
                (lambda c: c["b.pdf"]["arena"].update(stderr=panic), "b.pdf · dibujo · terminación anormal (pánico)"),
                (lambda c: c["b.pdf"]["arena"].update(status=1),
                 "b.pdf · dibujo · terminación anormal (código 1 sin error que lo explique)"),
                (lambda c: c["a.pdf"]["text"]["raw"].update(status=101, stderr=panic),
                 "a.pdf · texto raw · terminación anormal (código 101)"),
                (lambda c: c["a.pdf"]["text"]["raw"].update(status=1),
                 "a.pdf · texto raw · terminación anormal (código 1 sin error que lo explique)")):
            self.one(change, text + " en la base y en la candidata", both=True)
        # El error de un PDF dañado, igual en los dos, sí es un resultado: a.pdf
        # sale con 1 por su página 2 y text_pages cuenta el suyo.
        def damaged(cases):
            cases["a.pdf"]["text"]["raw"].update(status=1, pages={}, stderr='Error: Pdf("startxref")\n')
        self.assertEqual(self.changed(damaged, both=True), [])

    def test_text(self):
        self.one(lambda c: c["a.pdf"]["text"]["raw"]["pages"].update({"2": "x"}), "texto raw p. 2 · texto distinto")
        found = self.changed(lambda c: c["a.pdf"]["text"]["reading"]["pages"].pop("2"))
        self.assertIn("a.pdf · texto reading p. 2 · falta en la candidata", found)
        self.assertEqual(self.changed(lambda c: c["a.pdf"].pop("text")),
                         [f"a.pdf · texto {mode} · falta en la candidata" for mode in ("raw", "reading")])
        # Un texto que falta en los dos deja el documento sin cubrir.
        found = self.changed(lambda c: c["a.pdf"]["text"]["raw"]["pages"].pop("2"), both=True)
        self.assertEqual(len(found), 2, found)
        self.assertIn("1 textos y 0 errores para 2 páginas", found[0])
        # Un error por página cuenta como página tratada, y debe coincidir.
        def refused(cases):
            cases["a.pdf"]["text"]["raw"].update(status=1, pages={"1": "texto"},
                                                 stderr='Página 2 — error\nError: "Extracción incompleta"\n')
        self.assertEqual(self.changed(refused, both=True), [])
        self.assertEqual(len(self.changed(refused)), 3)
        # Ni texto ni error no es un resultado.
        self.assertIn("a.pdf · texto raw · sin texto ni error en la candidata",
                      self.changed(lambda c: c["a.pdf"]["text"]["raw"].update(pages={})))

    def test_reports_that_cannot_be_compared(self):
        for change in (lambda r: r.update(cases={}), lambda r: r.update(manifest="otro"),
                       lambda r: r.update(threads=8), lambda r: r.pop("cases")):
            candidate = report()
            change(candidate)
            with self.assertRaises(ValueError):
                compare(MANIFEST, report(), candidate)
        other = copy.deepcopy(MANIFEST)
        other["documents"][0]["pages"] = [1]
        with self.assertRaises(ValueError):
            compare(other, report(), report())


def probed():
    """El informe de `report` medido además con la sonda: el lector secuencial
    donde hay texto y la edición en los dos documentos."""
    data = report() | dict(probe=True)
    data["cases"]["a.pdf"]["text"]["reader"] = run(pages={"1": "posiciones", "2": "otras"})
    for name in data["cases"]:
        files = {"consultas.txt": dict(sha256="consultas"), "ediciones.txt": dict(sha256="registro"),
                 "objetos.bin": dict(sha256="objetos"),
                 "marcas-incremental.pdf": dict(sha256="añadida", revision=True),
                 "marcas-completo.pdf": dict(sha256="entera", revision=True)}
        data["cases"][name]["edits"] = run(files=files)
    return data


class ProbeTests(unittest.TestCase):
    def changed(self, change, both=False):
        base, candidate = probed(), probed()
        change(candidate["cases"])
        if both:
            change(base["cases"])
        return compare(MANIFEST, base, candidate)[0]

    def one(self, change, text, both=False):
        found = self.changed(change, both)
        self.assertEqual(len(found), 1, found)
        self.assertIn(text, found[0])

    def test_equal_reports(self):
        issues, done = compare(MANIFEST, probed(), probed())
        self.assertEqual(issues, [])
        # Tres modos de texto por página y cinco archivos de edición por documento.
        self.assertEqual(done, dict(documents=2, pages=3, texts=6, edits=10))

    def test_only_one_report_with_the_probe(self):
        for pair in ((report(), probed()), (probed(), report())):
            with self.assertRaises(ValueError):
                compare(MANIFEST, *pair)

    def test_reader(self):
        self.one(lambda c: c["a.pdf"]["text"]["reader"]["pages"].update({"2": "x"}),
                 "a.pdf · texto reader p. 2 · texto distinto")
        self.one(lambda c: c["a.pdf"]["text"].pop("reader"), "a.pdf · texto reader · falta en la candidata")
        self.one(lambda c: c["a.pdf"]["text"]["reader"].update(status=101),
                 "a.pdf · texto reader · terminación anormal (código 101) en la candidata")
        # El permiso de copia: el lector rechaza el documento entero, y debe hacerlo igual.
        def restricted(cases):
            cases["a.pdf"]["text"]["reader"].update(status=1, pages={}, stderr="Error: CopyRestricted\n")
        self.assertEqual(self.changed(restricted, both=True), [])
        found = self.changed(restricted)
        self.assertIn("a.pdf · texto reader · código de salida · 0 → 1", found)
        self.assertIn("a.pdf · texto reader p. 1 · falta en la candidata", found)

    def test_saved_copy(self):
        for file in ("marcas-incremental.pdf", "marcas-completo.pdf", "objetos.bin", "consultas.txt"):
            self.one(lambda c: c["b.pdf"]["edits"]["files"][file].update(sha256="x"),
                     f"b.pdf · edición · {file} · distinto")
        # Una copia que deja de llevar el identificador de la revisión tampoco es igual.
        self.one(lambda c: c["b.pdf"]["edits"]["files"]["marcas-completo.pdf"].update(revision=False),
                 "b.pdf · edición · marcas-completo.pdf · distinto")

    def test_missing_or_extra_copy(self):
        self.one(lambda c: c["a.pdf"]["edits"]["files"].pop("marcas-completo.pdf"),
                 "a.pdf · edición · marcas-completo.pdf · falta en la candidata")
        self.one(lambda c: c["a.pdf"]["edits"]["files"].update({"objetos-completo.pdf": dict(sha256="x")}),
                 "a.pdf · edición · objetos-completo.pdf · falta en la base")
        self.one(lambda c: c["b.pdf"].pop("edits"), "b.pdf · edición · falta en la candidata")
        self.one(lambda c: c["b.pdf"].pop("edits"), "b.pdf · edición · falta en la base y en la candidata", both=True)

    def test_incomplete_output(self):
        found = self.changed(lambda c: c["b.pdf"]["edits"]["files"].pop("ediciones.txt"))
        self.assertIn("b.pdf · edición · salida incompleta en la candidata", found)
        self.one(lambda c: c["b.pdf"]["edits"]["files"].pop("ediciones.txt"),
                 "b.pdf · edición · salida incompleta en la base y en la candidata", both=True)
        self.assertIn("b.pdf · edición · sin salida ni error en la candidata",
                      self.changed(lambda c: c["b.pdf"]["edits"].update(files={})))
        # Un documento que la sonda no abre, igual en los dos, sí es un resultado.
        def closed(cases):
            cases["b.pdf"]["edits"].update(status=1, files={}, stderr="Error: Password\n")
        self.assertEqual(self.changed(closed, both=True), [])

    def test_exit_status(self):
        self.one(lambda c: c["b.pdf"]["edits"].update(status=-11),
                 "b.pdf · edición · terminación anormal (señal 11) en la candidata")
        self.one(lambda c: c["b.pdf"]["edits"].update(expired=True), "b.pdf · edición · plazo agotado en la candidata")
        self.one(lambda c: c["b.pdf"]["edits"].update(stderr="aviso"), "b.pdf · edición · mensajes")
        panic = "thread 'main' panicked at checks/identity_probe.rs:1:1:"
        self.one(lambda c: c["b.pdf"]["edits"].update(status=101, stderr=panic),
                 "b.pdf · edición · terminación anormal (código 101) en la base y en la candidata", both=True)


def classic(first, second, body=b"1 0 obj\n<< /Type /Catalog >>\nendobj\n"):
    """Un PDF como los que guarda el motor con tabla de referencias."""
    data = b"%PDF-1.7\n" + body
    start = len(data)
    return (data + b"xref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer\n<< /ID [" + first + b" "
            + second + b" ] /Root 1 0 R /Size 2 >>\nstartxref\n" + str(start).encode() + b"\n%%EOF\n")


def stream(first, second):
    """Y con flujo de referencias, donde el tráiler es el diccionario del flujo."""
    data = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n"
    start = len(data)
    return (data + b"2 0 obj\n<< /ID [" + first + b" " + second + b" ] /Length 7 /Root 1 0 R /Size 3 /Type /XRef"
            b" /W [1 4 2 ] >>\nstream\n\x01\x00\x00\x00\x09\x00\x00\nendstream\nendobj\nstartxref\n"
            + str(start).encode() + b"\n%%EOF\n")


class SavedCopyTests(unittest.TestCase):
    FILE, ONE, OTHER = b"<AABB>", b"<00112233445566778899AABBCCDDEEFF>", b"<FFEEDDCCBBAA99887766554433221100>"

    def digest(self, data):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "copia.pdf"
            path.write_bytes(data)
            return saved(path)

    def test_only_the_revision_identifier_is_ignored(self):
        for make in (classic, stream):
            one, other = make(self.FILE, self.ONE), make(self.FILE, self.OTHER)
            self.assertNotEqual(one, other)
            self.assertEqual(one[slice(*revision(one))], self.ONE)
            self.assertEqual(self.digest(one), self.digest(other))
            self.assertTrue(self.digest(one)["revision"])
            # El identificador del archivo no es aleatorio: sí se compara.
            self.assertNotEqual(self.digest(one), self.digest(make(b"<AABC>", self.ONE)))
            # Y cualquier otro byte, también dentro del tráiler.
            self.assertNotEqual(self.digest(one), self.digest(one.replace(b"/Root 1 0 R", b"/Root 1 1 R")))
            self.assertNotEqual(self.digest(one), self.digest(one.replace(b"/Catalog", b"/Catalo")))

    def test_literal_identifiers(self):
        # Dieciséis bytes imprimibles se escriben como literal, y ocupan otra longitud.
        literal = classic(b"(archivo)", b"(0123456789abcdef)")
        self.assertEqual(literal[slice(*revision(literal))], b"(0123456789abcdef)")
        self.assertEqual(self.digest(literal), self.digest(classic(b"(archivo)", self.ONE)))

    def test_nothing_is_ignored_without_a_revision_identifier(self):
        plain = b"%PDF-1.7\n1 0 obj\n<< >>\nendobj\nxref\n0 1\n0000000000 65535 f \ntrailer\n<< /Root 1 0 R >>\n" \
                b"startxref\n28\n%%EOF\n"
        self.assertIsNone(revision(plain))
        self.assertFalse(self.digest(plain)["revision"])
        # Un identificador con otra forma no lo ha escrito el motor al guardar.
        for second in (b"<0011>", b"<00112233445566778899aabbccddeeff>", b"(corto)"):
            self.assertIsNone(revision(classic(self.FILE, second)), second)
        # Ni un final que no es el de un PDF guardado por el motor.
        self.assertIsNone(revision(classic(self.FILE, self.ONE) + b"\n"))
        self.assertIsNone(revision(b""))

    def test_identifiers_outside_the_last_trailer_are_compared(self):
        # La misma cadena dentro de un objeto, o en el tráiler de una revisión anterior.
        inside = b"1 0 obj\n<< /ID [<AABB> %s ] /Type /Catalog >>\nendobj\n"
        one = classic(self.FILE, self.ONE, inside % self.ONE)
        other = classic(self.FILE, self.ONE, inside % self.OTHER)
        self.assertEqual(one[slice(*revision(one))], self.ONE)
        self.assertGreater(revision(one)[0], one.index(b"trailer"))
        self.assertNotEqual(self.digest(one), self.digest(other))


ARENA = """\
    #!/usr/bin/env python3
    # Motor de prueba: una imagen por página, con el PDF y el número de página.
    import json, os, pathlib, signal, sys, time
    pdf, side, prefix, *pages = sys.argv[1:]
    data = pathlib.Path(pdf).read_bytes()
    fault = os.environ.get("FAULT")
    print(json.dumps(dict(paso="motor", nombre="prueba", version=os.environ.get("VERSION", "1"))))
    print(json.dumps(dict(paso="abrir", s=time.time(), paginas=data[0])), flush=True)
    if fault == "slow":
        time.sleep(30)
    for n in map(int, pages):
        if n > data[0]:
            print(json.dumps(dict(paso="pagina", n=n, error="Página inexistente")))
            continue
        image = bytearray(b"P6\\n1 1\\n255\\n" + data[:3] + bytes([n]))
        if fault == "flip" and n == 2:
            image[-1] ^= 1
        if not (fault == "drop" and n == 2):
            pathlib.Path(f"{prefix}_p{n}.ppm").write_bytes(image)
        print(json.dumps(dict(paso="pagina", n=n, s=time.time(), pt=[1, 1], px=[1, 1])))
    if fault == "crash":
        sys.stdout.flush()
        os.kill(os.getpid(), signal.SIGKILL)
    if fault == "panic":
        sys.exit(101)
    sys.exit(int(any(int(n) > data[0] for n in pages)))
"""
TEXT = """\
    #!/usr/bin/env python3
    import os, pathlib, sys
    pdf, out = sys.argv[1:3]
    data = pathlib.Path(pdf).read_bytes()
    pathlib.Path(out).mkdir()
    for n in range(1, data[0] + 1):
        word = "otro" if os.environ.get("FAULT") == "word" and n == 1 else "texto"
        pathlib.Path(out, f"{n}.txt").write_text(f"{word} {n} {sys.argv[3:]}")
    if os.environ.get("FAULT") == "panic":
        print("thread 'main' panicked at src/lib.rs:1:1:", file=sys.stderr)
        sys.exit(101)
"""


PROBE = """\
    #!/usr/bin/env python3
    # Sonda de prueba: el lector deja un texto por página y la edición, sus dos
    # registros y una copia con un identificador de revisión distinto cada vez.
    import os, pathlib, sys, uuid
    command, pdf, out, *pages = sys.argv[1:]
    data = pathlib.Path(pdf).read_bytes()
    fault = os.environ.get("FAULT")
    out = pathlib.Path(out)
    out.mkdir()
    if command == "reader":
        for n in range(1, data[0] + 1):
            place = 7 if fault == "position" and n == 1 else 5
            (out / f"{n}.txt").write_text(f"posiciones {place} {n}")
    else:
        (out / "consultas.txt").write_text(f"páginas {data[0]} {pages}")
        (out / "ediciones.txt").write_text("marcas completo")
        body = b"%PDF-1.7\\n" + data + (b"!" if fault == "saved" else b"")
        file = b"<AABC>" if fault == "file" else b"<AABB>"
        (out / "marcas-completo.pdf").write_bytes(
            body + b"xref\\n0 1\\n0000000000 65535 f \\ntrailer\\n<< /ID [" + file + b" <"
            + uuid.uuid4().hex.upper().encode() + b"> ] /Size 1 >>\\nstartxref\\n" + str(len(body)).encode()
            + b"\\n%%EOF\\n")
    if fault == "panic":
        print("thread 'main' panicked at src/lib.rs:1:1:", file=sys.stderr)
        sys.exit(101)
"""


@unittest.skipIf(sys.platform == "win32", "Los motores de prueba son guiones con intérprete")
class EndToEndTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.environ.pop, "FAULT", None)
        self.addCleanup(os.environ.pop, "VERSION", None)
        self.folder = Path(folder.name)
        self.corpus = self.folder / "corpus"
        self.corpus.mkdir()
        # El primer byte es el número de páginas.
        (self.corpus / "tres.pdf").write_bytes(bytes([3]) + b"tres")
        (self.corpus / "una.pdf").write_bytes(bytes([1]) + b"una")
        self.arena, self.text = (self.tool(name, code) for name, code in (("arena", ARENA), ("text", TEXT)))
        self.probe = None
        self.manifest = survey(self.corpus, self.arena, ["*"], 1000, 2, 0, 100)
        self.base = self.measure()

    def tool(self, name, code):
        path = self.folder / name
        path.write_text(textwrap.dedent(code), encoding="utf-8")
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        return path

    def measure(self, fault=None):
        os.environ.pop("FAULT", None)
        if fault:
            os.environ["FAULT"] = fault
        return measure(self.manifest, self.corpus, self.arena, self.text, jobs=2, probe=self.probe)

    def issues(self, fault):
        return compare(self.manifest, self.base, self.measure(fault))[0]

    def test_manifest(self):
        self.assertEqual([(d["file"], d["count"], d["pages"], d["text"]) for d in self.manifest["documents"]],
                         [("tres.pdf", 3, [1, 2, 3], True), ("una.pdf", 1, [1], True)])

    def test_same_engine(self):
        # Otra versión del mismo motor da la misma salida.
        os.environ["VERSION"] = "2"
        issues, done = compare(self.manifest, self.base, self.measure())
        self.assertEqual(issues, [])
        self.assertEqual(done, dict(documents=2, pages=4, texts=8, edits=0))

    def test_deleted_image(self):
        self.assertEqual(self.issues("drop"), ["tres.pdf p. 2 · sin imagen ni error en la candidata",
                                               "Se compararon 3 de las 4 páginas del manifiesto"])

    def test_changed_byte(self):
        self.assertEqual(self.issues("flip"), ["tres.pdf p. 2 · píxeles distintos"])

    def test_slower_than_the_limit(self):
        found = self.issues("slow")
        self.assertIn("tres.pdf · dibujo · plazo agotado en la candidata", found)
        self.assertIn("una.pdf · dibujo · plazo agotado en la candidata", found)
        self.assertIn("Se compararon 0 de las 4 páginas del manifiesto", found)

    def test_abnormal_exit(self):
        self.assertEqual(self.issues("crash"), [f"{name} · dibujo · terminación anormal (señal 9) en la candidata"
                                                for name in ("tres.pdf", "una.pdf")])

    def test_same_abnormal_exit_in_both(self):
        # Dos motores que mueren igual después de dibujar no demuestran nada.
        self.base = self.measure("crash")
        self.assertEqual(self.issues("crash"), [
            f"{name} · dibujo · terminación anormal (señal 9) en la base y en la candidata"
            for name in ("tres.pdf", "una.pdf")])
        # Ni dos extractores con el mismo fallo interno, aunque dejen todos los textos.
        self.base = self.measure("panic")
        self.assertEqual(self.issues("panic"), [
            f"{name} · {part} · terminación anormal (código 101) en la base y en la candidata"
            for name in ("tres.pdf", "una.pdf") for part in ("dibujo", "texto raw", "texto reading")])

    def test_changed_text(self):
        self.assertEqual(self.issues("word"), [f"{name} · texto {mode} p. 1 · texto distinto"
                                               for name in ("tres.pdf", "una.pdf") for mode in ("raw", "reading")])

    def with_probe(self):
        self.probe = self.tool("probe", PROBE)
        self.base = self.measure()

    def test_same_engine_with_the_probe(self):
        # Dos medidas del mismo motor: cada copia lleva otro identificador de revisión.
        self.with_probe()
        issues, done = compare(self.manifest, self.base, self.measure())
        self.assertEqual(issues, [])
        self.assertEqual(done, dict(documents=2, pages=4, texts=12, edits=6))
        copies = [case["edits"]["files"]["marcas-completo.pdf"] for case in self.base["cases"].values()]
        self.assertTrue(all(copy["revision"] for copy in copies))

    def test_changed_position(self):
        self.with_probe()
        self.assertEqual(self.issues("position"), [f"{name} · texto reader p. 1 · texto distinto"
                                                   for name in ("tres.pdf", "una.pdf")])

    def test_changed_saved_copy(self):
        self.with_probe()
        for fault in ("saved", "file"):
            self.assertEqual(self.issues(fault), [f"{name} · edición · marcas-completo.pdf · distinto"
                                                  for name in ("tres.pdf", "una.pdf")])

    def test_probe_with_the_same_abnormal_exit_in_both(self):
        self.with_probe()
        self.base = self.measure("panic")
        self.assertEqual(self.issues("panic"), [
            f"{name} · {part} · terminación anormal (código 101) en la base y en la candidata"
            for name in ("tres.pdf", "una.pdf")
            for part in ("dibujo", "texto raw", "texto reading", "texto reader", "edición")])

    def test_report_without_the_probe(self):
        plain = self.base
        self.with_probe()
        with self.assertRaises(ValueError):
            compare(self.manifest, plain, self.base)

    def test_changed_corpus(self):
        expected = ["una.pdf · la candidata: El PDF no es el del manifiesto",
                    "Se compararon 3 de las 4 páginas del manifiesto"]
        (self.corpus / "una.pdf").write_bytes(bytes([1]) + b"otra")
        self.assertEqual(self.issues(None), expected)
        (self.corpus / "una.pdf").unlink()
        self.assertEqual(self.issues(None), expected)


if __name__ == "__main__":
    unittest.main()
