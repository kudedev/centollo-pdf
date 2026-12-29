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

from identity import compare, identifier, measure, survey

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
        self.assertEqual(done, dict(documents=2, pages=3, texts=4))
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
        return measure(self.manifest, self.corpus, self.arena, self.text, jobs=2)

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
        self.assertEqual(done, dict(documents=2, pages=4, texts=8))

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

    def test_changed_corpus(self):
        expected = ["una.pdf · la candidata: El PDF no es el del manifiesto",
                    "Se compararon 3 de las 4 páginas del manifiesto"]
        (self.corpus / "una.pdf").write_bytes(bytes([1]) + b"otra")
        self.assertEqual(self.issues(None), expected)
        (self.corpus / "una.pdf").unlink()
        self.assertEqual(self.issues(None), expected)


if __name__ == "__main__":
    unittest.main()
