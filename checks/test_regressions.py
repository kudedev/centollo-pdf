"""El detector debe avisar de cada clase de regresión y callar sin ninguna."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

from regressions import compare, read

ENVIRONMENT = dict(system="Linux", cpu="Prueba")


def report():
    """Informe de variants.py con una variante de CPU y otra de GPU."""
    case = dict(corpus="1", document="enigma", page=1, side=992, cpus="0-7")
    plain = dict(valid=2, errors=[], median_ms=1000., process_ms=1010., cpu_ms=8000., rss_mib=60.)
    gpu = dict(device="Tarjeta", share=[.9, .8], failures=0, fallback=[])
    summary = dict(C=plain, E=plain | dict(median_ms=200., gpu_mib=30., gpu=gpu))
    observations = [case | dict(variant=v, sha256="a") for v in "CCEE"]
    return dict(environment=ENVIRONMENT, cases=[case | dict(summary=summary)], observations=observations)


class RegressionTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def issues(self, before, after, first=None, second=None, percent=5):
        files = []
        for name, value in (("antes", before), ("después", after)):
            path = self.folder / name
            path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")
            files.append(path)
        (_, a), (_, b) = read(files[0], first), read(files[1], second)
        return list(compare(a, b, percent))

    def changed(self, change):
        data = copy.deepcopy(report())
        change(data["cases"][0]["summary"]["E"], data["observations"])
        return self.issues(report(), data)

    def test_equal_series(self):
        self.assertEqual(self.issues(report(), report()), [])
        # Una variante contra otra de la misma serie.
        self.assertEqual(self.issues(report(), report(), "C", "E"), [])
        # Una medida que desaparece no es una mejora.
        self.assertIn("sin medida", self.issues(report(), report(), "E", "C")[1])

    def test_slower_or_larger(self):
        for field in ("median_ms", "process_ms", "cpu_ms", "rss_mib", "gpu_mib"):
            with self.subTest(field):
                def grow(factor):
                    return self.changed(lambda s, _: s.update({field: s[field] * factor}))
                self.assertEqual(grow(1.04), [])
                found = grow(1.06)
                self.assertEqual(len(found), 1)
                self.assertIn(field, found[0])

    def test_memory_of_a_new_device(self):
        def grow(mib):
            data = report()
            data["cases"][0]["summary"]["E"]["rss_mib"] = 60 + mib
            return self.issues(report(), data, "C", "E")
        self.assertEqual(grow(256), [])
        self.assertIn("rss_mib", grow(257)[0])

    def test_pixels(self):
        def all_changed(_, rows):
            for row in rows[2:]:
                row["sha256"] = "b"
        self.assertIn("píxeles distintos", self.changed(all_changed)[0])
        self.assertIn("píxeles inestables", self.changed(lambda _, rows: rows[3].update(sha256="b"))[0])

    def test_device(self):
        def cpu(s, _):
            s["gpu"] = dict(device=None, share=[0, 0], failures=0, fallback=["Lost"])
        self.assertEqual(self.changed(cpu), ["1 · enigma p. 1 · 992 px · CPU 0-7 · E · vuelve a la CPU · Lost"])
        other = self.changed(lambda s, _: s["gpu"].update(device="Otra"))
        self.assertIn("Tarjeta → Otra", other[0])
        self.assertIn("fallos", self.changed(lambda s, _: s["gpu"].update(failures=2))[0])

    def test_new_errors(self):
        def fail(s, _):
            s.clear()
            s.update(valid=0, errors=["plazo de 90 s"])
        self.assertEqual(len(self.changed(fail)), 1)

    def test_missing_cases_are_not_silent(self):
        empty = report() | dict(cases=[])
        with self.assertRaises(ValueError):
            self.issues(report(), empty)
        with self.assertRaises(ValueError):
            self.issues(report(), report(), "C", "Z")

    def test_viewer_percentiles(self):
        def series(slow, count=200):
            lines = ["modo,vuelta,documento,medida,valor"]
            for i in range(count):
                lines += [f"cpu,{i},a,gesto_ms,20", f"auto,{i},a,gesto_ms,{slow if i % 10 == 0 else 10}"]
            return "\n".join(lines)
        self.assertEqual(self.issues(series(10), series(10)), [])
        # Una de cada diez no cambia la mediana, pero sí el percentil 95.
        found = self.issues(series(10), series(90))
        self.assertEqual(len(found), 1)
        self.assertIn("auto · a · gesto_ms · p95", found[0])
        self.assertEqual(self.issues(series(10, 50), series(90, 50)), [])
        self.assertEqual(self.issues(series(10), series(10), "cpu", "auto"), [])

    def test_arena_sessions(self):
        head = "version,prueba,pagina,real_s,dibujo_s,cpu_s,rss_mib,imagenes_distintas\n"
        before, after = head + "Actual,malla,1,1,1,1,50,1\n", head + "Nueva,malla,1,1.2,1,1,50,2\n"
        found = self.issues(before, after, None, "Nueva")
        self.assertEqual(len(found), 2)
        self.assertIn("malla · p. 1 · real_s", found[0])


if __name__ == "__main__":
    unittest.main()
