"""El juicio de rendimiento debe decidir solo sobre mediciones enteras: avisar
de cada clase de regresión, callar sin ninguna y negarse a juzgar un informe
vacío, incompleto, de otros binarios o con carga ajena."""
import contextlib
import copy
import hashlib
import io
from itertools import combinations
import json
from pathlib import Path
import random
import tempfile
import unittest

import performance
from performance import Invalid, chance, flagged, judge, sessions

# Una sesión larga y una corta: la corta puede empeorar sin mover la suma.
SECONDS = dict(larga=10., corta=.1)
CPUS = ("4", "0,2,4,6")


def report(blocks=3, hashes=("a", "b"), seed=1, slow=None, memory=None, documents=SECONDS):
    """Informe de variants.py: la base contra la candidata, o contra su copia."""
    rng = random.Random(seed)
    names = ["base", "cand"]
    cases, observations = [], []
    for document in documents:
        for cpus in CPUS:
            case = dict(corpus="arena", document=document, page=1, side=1008, cpus=cpus)
            cases.append(case | dict(identical=True))
            for block in range(blocks):
                for name in (*names, *names[::-1]):
                    other = name == "cand"
                    time = SECONDS[document] * rng.uniform(.998, 1.002) * ((slow or {}).get(document, 1) if other else 1)
                    observations.append(case | dict(
                        variant=name, block=block, idle=.99, sha256="imagen", total_s=time, cpu_s=time * len(cpus),
                        real_s=time + .01, rss_mib=100 + rng.uniform(-.5, .5) + (memory or {}).get(document, 0) * other))
    return dict(blocks=blocks, variants=[dict(name=n, sha256=h, env={}) for n, h in zip(names, hashes)],
                cases=cases, observations=observations)


def noises():
    return [sessions(report(5, ("a", "a"), seed=2), "ruido"), sessions(report(3, ("a", "a"), seed=3), "ruido")]


def verdict(measurement, known=None):
    return judge(sessions(measurement, "medición"), noises(), known)


def without(data, keep):
    """El informe con solo las observaciones que cumplen `keep`, y sus casos."""
    data = copy.deepcopy(data)
    data["observations"] = [o for o in data["observations"] if keep(o)]
    left = {(o["document"], o["cpus"]) for o in data["observations"]}
    data["cases"] = [c for c in data["cases"] if (c["document"], c["cpus"]) in left]
    return data


class JudgementTests(unittest.TestCase):
    def test_equal_binaries_pass(self):
        result = verdict(report())
        self.assertEqual((result["code"], result["hard"], result["flags"]), (0, [], []))
        self.assertIn("0 regresiones, 0 avisos por sesión y 0 mejoras en 4 sesiones", result["lines"])

    def test_general_regression(self):
        result = verdict(report(slow=dict(larga=1.02, corta=1.02)))
        self.assertEqual(result["code"], 1)
        self.assertEqual(len(result["hard"]), 2, result["hard"])
        self.assertIn("suma de las sesiones · CPU 4 · motor · -2.", result["hard"][0])

    def test_improvement_is_accepted(self):
        result = verdict(report(slow=dict(larga=.97)))
        self.assertEqual((result["code"], result["hard"], result["flags"]), (0, [], []))
        self.assertTrue(any("suma de las sesiones" in text for text in result["better"]))

    def test_one_session_is_flagged_then_repeated(self):
        measurement = sessions(report(slow=dict(corta=1.05)), "medición")
        result = judge(measurement, noises())
        self.assertEqual((result["code"], result["hard"]), (3, []))
        self.assertEqual({flag[0] for flag in result["flags"]}, {"corta"})
        known = flagged(measurement, measurement["blocks"], result["found"])
        self.assertEqual(known["sessions"], ["corta@1"])
        # Vuelve a salir en la misma medida: es una regresión.
        again = verdict(report(5, seed=4, slow=dict(corta=1.05), documents=["corta"]), known)
        self.assertEqual(again["code"], 1)
        self.assertEqual(len(again["flags"]), len(known["flags"]))
        self.assertIn("Regresión confirmada", "\n".join(again["lines"]))
        # No vuelve a salir: era azar.
        again = verdict(report(5, seed=4, documents=["corta"]), known)
        self.assertEqual((again["code"], again["flags"]), (0, []))
        # Sale en otra medida: se anota, pero no confirma el aviso.
        again = verdict(report(5, seed=4, memory=dict(corta=20), documents=["corta"]), known)
        self.assertEqual((again["code"], again["flags"]), (0, []))
        self.assertIn("Aviso nuevo en la repetición", "\n".join(again["lines"]))

    def test_memory(self):
        result = verdict(report(memory=dict(larga=20)))
        self.assertEqual(result["code"], 3)
        self.assertEqual({flag[3] for flag in result["flags"]}, {"memoria"})

    def test_different_images(self):
        data = report()
        data["cases"][0]["identical"] = False
        result = verdict(data)
        self.assertEqual((result["code"], result["hard"]), (1, ["larga@1 · CPU 4 · imágenes distintas"]))

    def test_rules_are_the_documented_ones(self):
        # Cambiarlas obliga a juzgar otra vez las mediciones guardadas con las dos versiones.
        self.assertEqual((performance.FLOOR, performance.MARGIN, performance.MIB, performance.ALPHA), (1., 1.5, 2., .01))

    def test_exact_rank_test(self):
        rng = random.Random(7)
        for _ in range(60):
            low = [rng.randrange(6) for _ in range(rng.randrange(1, 5))]
            high = [rng.randrange(6) for _ in range(rng.randrange(1, 5))]
            pooled = low + high
            # Estadístico U con medio punto por empate, enumerando los repartos.
            score = lambda above, below: sum((a > b) + .5 * (a == b) for a in above for b in below)
            splits = [(tuple(pooled[i] for i in chosen), tuple(v for i, v in enumerate(pooled) if i not in chosen))
                      for chosen in combinations(range(len(pooled)), len(high))]
            expected = sum(score(above, below) >= score(high, low) for above, below in splits) / len(splits)
            self.assertAlmostEqual(chance(low, high), expected)
        self.assertAlmostEqual(chance([1, 2, 3, 4, 5, 6], [7, 8, 9, 10, 11, 12]), 1 / 924)


class IncompleteTests(unittest.TestCase):
    def refused(self, data, text, known=None):
        with self.assertRaises(Invalid) as caught:
            verdict(data, known)
        self.assertIn(text, str(caught.exception))

    def changed(self, change):
        data = report()
        change(data)
        return data

    def test_empty_report(self):
        self.refused(without(report(), lambda o: False), "no tiene observaciones")
        self.refused({}, "no es un informe de variants.py")

    def test_missing_sessions(self):
        self.refused(without(report(), lambda o: o["document"] != "corta"), "le faltan 2 sesiones")
        self.refused(without(report(), lambda o: (o["document"], o["cpus"]) != ("corta", "4")),
                     "le faltan 1 sesiones del ruido 1: corta@1 · CPU 4")

    def test_missing_observation(self):
        data = report()
        first = data["observations"][0]
        self.refused(without(data, lambda o: o != first), "faltan o sobran observaciones en 1 sesiones: larga@1 · CPU 4")
        # Un bloque entero de menos tampoco pasa por una medición con menos bloques.
        self.refused(without(report(), lambda o: o["block"] != 2), "faltan o sobran observaciones en 4 sesiones")

    def test_repeated_observation(self):
        self.refused(self.changed(lambda d: d["observations"].append(d["observations"][0])), "faltan o sobran")

    def test_observation_with_error(self):
        def failed(data):
            for field in ("total_s", "sha256"):
                del data["observations"][3][field]
            data["observations"][3]["error"] = "plazo de 90 s"
        self.refused(self.changed(failed), "observación con error en larga@1 · CPU 4: plazo de 90 s")
        self.refused(self.changed(lambda d: d["observations"][3].pop("rss_mib")), "observación incompleta")
        self.refused(self.changed(lambda d: d["observations"][3].update(cpu_s=0)), "observación sin medidas")

    def test_busy_machine(self):
        self.refused(self.changed(lambda d: d["observations"][5].update(idle=.5)),
                     "carga ajena en 1 sesiones: larga@1 · CPU 4")
        # Sin lectura de la carga, como en un sistema que no la ofrece, no hay nada que objetar.
        self.assertEqual(verdict(self.changed(lambda d: d["observations"][5].update(idle=None)))["code"], 0)

    def test_other_shapes(self):
        self.refused(self.changed(lambda d: d["variants"].append(dict(name="otra", sha256="c"))), "no compara dos variantes")
        self.refused(self.changed(lambda d: d["observations"][0].update(side=992)), "mezcla corpus o tamaños")
        self.refused(self.changed(lambda d: d["observations"][0].update(block=3)), "otro bloque")
        self.refused(self.changed(lambda d: d["cases"].pop()), "los casos no son los de las observaciones")
        self.refused(report(hashes=("a", "a")), "compara la base consigo misma")

    def test_noise_of_another_measurement(self):
        candidate = sessions(report(), "medición")
        for noise, text in ((report(5, ("a", "b")), "no compara la base de la candidata consigo misma"),
                            (report(5, ("c", "c")), "no compara la base de la candidata consigo misma"),
                            (without(report(5, ("a", "a")), lambda o: o["document"] != "corta"), "no tiene sesiones"),
                            (report(5, ("a", "a")) | dict(observations=[
                                o | dict(side=992) for o in report(5, ("a", "a"))["observations"]]), "otro tamaño")):
            with self.assertRaises(Invalid) as caught:
                judge(candidate, [sessions(noise, "ruido")])
            self.assertIn(text, str(caught.exception))

    def test_repetition_that_does_not_cover_the_flags(self):
        measurement = sessions(report(slow=dict(corta=1.05)), "medición")
        known = flagged(measurement, 3, judge(measurement, noises())["found"])
        slow = dict(slow=dict(corta=1.05))
        # Sin la sesión del aviso, o solo con uno de sus dos grupos de CPU.
        self.refused(report(5, documents=["larga"]), "no trae sesiones con aviso: corta@1 · CPU 0,2,4,6; corta@1 · CPU 4", known)
        self.refused(without(report(5, documents=["corta"], **slow), lambda o: o["cpus"] == "4"), "no trae sesiones", known)
        self.refused(report(5, ("a", "c"), documents=["corta"], **slow), "no es de los binarios del aviso", known)
        self.refused(report(2, documents=["corta"], **slow), "tiene 2 bloques y la medición del aviso, 3", known)
        self.refused(report(5, documents=["corta"]), "No hay avisos que repetir", known | dict(flags=[]))


class CommandTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.hashes = []
        for name in ("base", "cand", "otra"):
            (self.folder / name).write_bytes(name.encode())
            self.hashes.append(hashlib.sha256(name.encode()).hexdigest())

    def save(self, name, data):
        path = self.folder / name
        path.write_text(json.dumps(data), encoding="utf-8")
        return path

    def run_tool(self, measurement, *options, candidate="cand"):
        base = self.hashes[0]
        noise = [self.save("ruido-a", report(5, (base, base), seed=2)), self.save("ruido-b", report(3, (base, base), seed=3))]
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = performance.main(["--base", str(self.folder / "base"), "--candidate", str(self.folder / candidate),
                                     *map(str, options), str(measurement), *map(str, noise)])
        return code, output.getvalue()

    def test_whole_measurement(self):
        code, text = self.run_tool(self.save("medición", report(hashes=self.hashes[:2])))
        self.assertEqual(code, 0, text)
        self.assertIn("0 regresiones, 0 avisos por sesión", text)

    def test_report_of_other_binaries(self):
        # El informe que quedó en disco de una candidata anterior no vale para esta.
        old = self.save("medición", report(hashes=self.hashes[:2]))
        code, text = self.run_tool(old, candidate="otra")
        self.assertEqual((code, text), (2, f"No se puede juzgar: La medición no es de la candidata indicada: {self.folder / 'otra'}\n"))
        (self.folder / "otra").unlink()
        self.assertEqual(self.run_tool(old, candidate="otra")[0], 2)

    def test_missing_or_broken_files(self):
        self.assertEqual(self.run_tool(self.folder / "no-existe")[0], 2)
        broken = self.folder / "a-medias"
        broken.write_text('{"blocks": 3, "variants": [', encoding="utf-8")
        code, text = self.run_tool(broken)
        self.assertEqual(code, 2)
        self.assertIn("No se puede juzgar: La medición no se puede leer", text)
        self.assertEqual(self.run_tool(self.save("vacío", without(report(hashes=self.hashes[:2]), lambda o: False)))[0], 2)

    def test_flags_are_saved_and_confirmed(self):
        hashes, flags = self.hashes[:2], self.folder / "avisos"
        code, _ = self.run_tool(self.save("medición", report(hashes=hashes, slow=dict(corta=1.05))), "--flags", flags)
        self.assertEqual(code, 3)
        saved = json.loads(flags.read_text(encoding="utf-8"))
        self.assertEqual((saved["base"], saved["candidate"], saved["blocks"], saved["sessions"]), (*hashes, 3, ["corta@1"]))
        again = dict(blocks=5, hashes=hashes, seed=4, documents=["corta"])
        self.assertEqual(self.run_tool(self.save("otra-vez", report(slow=dict(corta=1.05), **again)), "--confirm", flags)[0], 1)
        self.assertEqual(self.run_tool(self.save("otra-vez", report(**again)), "--confirm", flags)[0], 0)
        self.assertEqual(self.run_tool(self.save("otra-vez", report(**again | dict(documents=["larga"]))), "--confirm", flags)[0], 2)
        # Una lista de avisos con otro formato tampoco sirve.
        flags.write_text("[]", encoding="utf-8")
        self.assertEqual(self.run_tool(self.save("otra-vez", report(**again)), "--confirm", flags)[0], 2)


if __name__ == "__main__":
    unittest.main()
