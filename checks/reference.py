"""Referencia completa de un equipo en una sola orden.

Compila los controles y la candidata desde sus commits, genera las rondas de PDF
Arena, mide cada variante y empaqueta los resultados sin rutas personales. Se
puede interrumpir. Al repetir la orden continúa por el primer paso sin terminar.

    python3 -B checks/reference.py --arena ../pdf-arena --output ../referencia

Necesita Git, Rust, Python 3.11 con NumPy y unos 16 GB libres. No modifica este
repositorio ni el de PDF Arena, y no envía nada."""
import argparse
import datetime
import importlib.util
import io
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import time

import bench

ROOT = Path(__file__).resolve().parents[1]
ARENA = "955b16f"
# Nombre, revisión, características añadidas y entorno.
VARIANTS = [
    ("A", "3847bec", "", {}),
    ("A1", "108d93f", "", {}),
    ("B", "HEAD", "", {}),
    # Un solo ejecutable con tres modos. C mide el coste de enlazar la GPU, D
    # usa cualquier dispositivo compatible y E es lo que recibe quien lo instala.
    ("C", "HEAD", "gpu", {"CENTOLLO_GPU": "cpu"}),
    ("D", "HEAD", "gpu", {"CENTOLLO_GPU": "gpu"}),
    ("E", "HEAD", "gpu", {"CENTOLLO_GPU": "auto"}),
]
PAIRS = ["A:A1", "A1:B", "B:C", "C:D", "C:E", "A1:E"]
PAGES = ["babel", "oraculo", "firmamento", "enigma", "guiones", "ovillo", "cebolla", "pergamino@500",
         "helipuerto", "abismo", "malla", "infinito", "fractal", "gigapixel"]
# A 1984 px, Enigma, Firmamento y Oráculo superan el presupuesto de cálculo.
DENSE = ["abismo", "cebolla", "fractal", "ovillo", "helipuerto", "malla", "pergamino@500"]
WINDOWS = sys.platform == "win32"


def say(text):
    print(f"[{datetime.datetime.now():%H:%M:%S}] {text}", flush=True)


def git(folder, *args):
    return subprocess.run(["git", "-C", folder, *args], capture_output=True, text=True, check=True).stdout.strip()


class Reference:
    def __init__(self, args):
        self.args = args
        self.out = args.output.resolve()
        self.work = self.out / "trabajo"
        self.results = self.out / "resultados"
        self.logs = self.out / "registro"
        for folder in (self.work, self.results, self.logs):
            folder.mkdir(parents=True, exist_ok=True)
        self.notes = []

    def step(self, name, command, product, cwd=ROOT, env=None):
        """Ejecuta un paso si falta su resultado. Un control que termina con
        incidencias también deja datos, así que se anota y se continúa."""
        if product.exists():
            say(f"{name}: ya estaba")
            return True
        say(name)
        start = time.monotonic()
        log = self.logs / f"{name.replace(' ', '-')}.txt"
        with open(log, "w", encoding="utf-8") as stream:
            code = subprocess.run(list(map(str, command)), cwd=cwd, stdout=stream, stderr=subprocess.STDOUT,
                                  env={**os.environ, "PYTHONUTF8": "1", **(env or {})}).returncode
        lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
        if code:
            self.notes.append(f"{name}: terminó con código {code}. " + " | ".join(lines[-3:]))
        say(f"{name}: {time.monotonic() - start:.0f} s" + (f", código {code}" if code else ""))
        return product.exists()

    def binary(self, revision, features):
        """Compila un commit con el perfil que instala PDF Arena."""
        commit = git(ROOT, "rev-parse", "--short=7", revision)
        name = f"{commit}{'-' + features.replace(',', '-') if features else ''}{'.exe' if WINDOWS else ''}"
        exe = self.work / "bin" / name
        if exe.exists():
            return commit, exe
        source = self.work / "fuentes" / commit
        if not source.exists():
            package = self.work / f"{commit}.tar"
            git(ROOT, "archive", "--format=tar", "-o", package, commit)
            partial = source.with_suffix(".parcial")
            shutil.rmtree(partial, ignore_errors=True)
            with tarfile.open(package) as archive:
                archive.extractall(partial, filter="data")
            partial.rename(source)
            package.unlink()
        # Cargo identifica igual dos copias del mismo proyecto. Con una carpeta
        # común daría por compilado el segundo commit con el código del primero.
        target = self.work / "compilacion" / name
        built = target / "release" / f"centollo-arena{'.exe' if WINDOWS else ''}"
        built.unlink(missing_ok=True)
        command = ["cargo", "build", "--release", "--locked", "--bin", "centollo-arena"]
        if features:
            command += ["--features", features]
        if not self.step(f"compilar {name}", command, built, source, {"CARGO_TARGET_DIR": str(target)}):
            raise SystemExit(f"No se pudo compilar {commit}. Revisa {self.logs}")
        exe.parent.mkdir(exist_ok=True)
        shutil.copy2(built, exe)
        return commit, exe

    def corpus(self, seed):
        """Genera una ronda en una copia de Arena, con la respuesta calculada de
        las páginas que comprueba la interactividad."""
        arena = self.work / "corpus" / str(seed)
        if not arena.exists():
            shutil.copytree(self.args.arena, arena, ignore=shutil.ignore_patterns(
                ".git", "out", "lectores", "lectores-asan", "node_modules", "__pycache__"))
        documents = ["oraculo", "enigma", "pergamino", "abismo"] if self.args.quick else ["todos"]
        for document in documents:
            if not self.step(f"generar {document} {seed}",
                             [sys.executable, "-B", "-c", GENERATE, document, str(seed)], arena / f"listo-{document}",
                             arena):
                raise SystemExit(f"No se pudo generar la ronda {seed}. Revisa {self.logs}")
        if not WINDOWS:
            self.step(f"calcular pergamino {seed}",
                      [sys.executable, "-B", "medir/referencia.py", "pergamino"],
                      arena / f"out/medidas/referencias/{seed}/referencia_pergamino_p12.ppm", arena)
        return arena / "out"

    def run(self):
        args, quick = self.args, self.args.quick
        blocks = "1" if quick else "3"
        binaries, table = {}, []
        for name, revision, features, env in VARIANTS:
            commit, exe = self.binary(revision, features)
            binaries[name] = exe
            sha256 = bench.digest(exe)
            if any(v["sha256"] == sha256 and v["commit"] != commit for v in table):
                raise SystemExit(f"{name} coincide con el binario de otro commit. Borra {self.work} y repite.")
            table.append(dict(name=name, commit=commit, features=features, env=env, sha256=sha256))
        variants = []
        for name, _, _, env in VARIANTS:
            variants += ["--variant", ",".join([f"{name}={binaries[name]}", *(f"{k}={v}" for k, v in env.items())])]
        folders = {seed: self.corpus(seed) for seed in args.seeds}
        python = [sys.executable, "-B"]
        cpus = ["--cpus", args.cpus] if args.cpus else []
        candidate = VARIANTS[-1]

        def compare(name, pages, sides, corpora, blocks=blocks):
            product = self.results / f"{name}.json"
            self.step(name, [*python, ROOT / "checks/variants.py", *variants,
                             *(v for p in PAIRS for v in ("--pair", p)),
                             *(v for s in corpora for v in ("--corpus", f"{s}={folders[s]}")),
                             "--documents", *pages, "--sides", *map(str, sides), *cpus,
                             "--blocks", blocks, "--output", product], product)

        if quick:
            compare("paginas-992", ["oraculo", "enigma", "pergamino@500"], [992], args.seeds[:1])
        else:
            sweep = self.results / "barrido.json"
            self.step("barrido", [*python, ROOT / "checks/sweep.py", "--arena", args.arena, "--binary",
                                  binaries[candidate[0]], *cpus, "--output", sweep,
                                  *(f"--env={k}={v}" for k, v in candidate[3].items())], sweep)
            for seed in args.seeds:
                compare(f"paginas-992-{seed}", PAGES, [992], [seed])
            compare("paginas-1984", DENSE, [1984], args.seeds[:1])
            compare("helipuerto", ["helipuerto"], [992, 1008, 1025, 1050], args.seeds[:1])
        if not WINDOWS:
            seed = args.seeds[0]
            folder = self.work / "interactividad"
            product = folder / "interactividad.json"
            if not product.exists():
                shutil.rmtree(folder, ignore_errors=True)
            if self.step("interactividad",
                         [*python, ROOT / "arena/interactividad.py", "--arena", self.work / "corpus" / str(seed),
                          "--pdfs", folders[seed], *variants, *cpus, "--passes", "1" if quick else "5",
                          "--output", folder], product):
                shutil.copy(product, self.results / "interactividad.json")
        self.finish(table)

    def finish(self, table):
        arena = git(self.args.arena, "rev-parse", "--short=7", "HEAD") if (self.args.arena / ".git").exists() else ""
        if arena and arena != ARENA:
            self.notes.append(f"PDF Arena está en {arena}. Los controles se fijaron con {ARENA}.")
        environment = bench.environment()
        (self.results / "equipo.json").write_text(json.dumps(dict(
            date=f"{datetime.date.today()}", environment=environment, arena=arena, seeds=self.args.seeds,
            cpus=self.args.cpus, quick=self.args.quick, variants=table,
            notes=[self.clean(n) for n in self.notes]), indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        summary = []
        for log in sorted(self.logs.glob("*.txt")):
            if not log.name.startswith(("compilar", "generar", "calcular")):
                summary += [f"== {log.stem}", *log.read_text(encoding="utf-8", errors="replace").splitlines(), ""]
        text = self.clean("\n".join(summary))
        (self.results / "resumen.txt").write_text(text + "\n", encoding="utf-8")
        package = self.out / (f"centollo-referencia-{platform.system().lower()}-{platform.machine().lower()}"
                              f"-{datetime.date.today()}.tar.gz")
        with tarfile.open(package, "w:gz") as archive:
            for path in sorted(self.results.iterdir()):
                content = self.clean(path.read_text(encoding="utf-8")).encode()
                info = tarfile.TarInfo(f"referencia/{path.name}")
                info.size, info.mtime = len(content), int(path.stat().st_mtime)
                archive.addfile(info, io.BytesIO(content))
        print(text)
        for note in self.notes:
            say(f"Revisar: {self.clean(note)}")
        say(f"Resultados en {package}")
        say(f"La carpeta {self.work} ya se puede borrar.")

    def clean(self, text):
        """Quita las rutas del equipo y el nombre de usuario de los textos."""
        for path, label in ((self.work, "trabajo"), (self.out, "salida"), (ROOT, "centollo"),
                            (self.args.arena, "arena"), (Path.home(), "~")):
            text = text.replace(str(path), label).replace(str(path).replace("\\", "\\\\"), label)
        return text


# Escribe el testigo solo si el generador terminó bien.
GENERATE = """import subprocess, sys
name, seed = sys.argv[1:]
subprocess.run([sys.executable, "-B", "generar.py", name, "--semilla", seed], check=True)
open(f"listo-{name}", "w").close()"""


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--arena", type=Path, required=True, help=f"Clon de PDF Arena, mejor en {ARENA}")
    parser.add_argument("--output", type=Path, required=True, help="Carpeta de trabajo y resultados")
    parser.add_argument("--seeds", nargs="+", type=int, default=[143375437, 636937252])
    parser.add_argument("--cpus", default="", help="CPU lógicas en Linux, como 0-11")
    parser.add_argument("--quick", action="store_true", help="Ensayo corto para comprobar la orden")
    args = parser.parse_args()
    args.arena = args.arena.resolve()
    if not (args.arena / "generar.py").is_file():
        parser.error("La carpeta de PDF Arena no contiene generar.py.")
    missing = [n for n in ("git", "cargo") if not shutil.which(n)]
    if importlib.util.find_spec("numpy") is None:
        missing.append("NumPy en este Python")
    if missing:
        parser.error("Falta " + ", ".join(missing))
    args.output.mkdir(parents=True, exist_ok=True)
    if shutil.disk_usage(args.output).free < (5 if args.quick else 16) * 2**30:
        parser.error("No hay espacio suficiente en el disco de --output.")
    if git(ROOT, "status", "--porcelain"):
        say("Hay cambios sin guardar en un commit. La candidata es HEAD y no los incluye.")
    awake = subprocess.Popen(["caffeinate", "-ims", "-w", str(os.getpid())]) if sys.platform == "darwin" else None
    try:
        Reference(args).run()
    finally:
        if awake:
            awake.terminate()


if __name__ == "__main__":
    main()
