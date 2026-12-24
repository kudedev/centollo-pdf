#!/usr/bin/env python3
"""Ejecuta el banco local ISO 32000-2 dos veces sin escribir en su directorio."""
import argparse
import collections
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE.parent))
import validation  # noqa: E402  la autoridad de prueba

VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
SUITES = ("dibujo", "comprobado", "tolerancia", "cmaps", "referencias", "equivalencias")
PENDING = "9.7.4.2#b146c9\tmotor\t"
PATTERN = "^TrueType externa (con CMap predefinido|distingue caracteres con CMap predefinido)"


def prepare(src, work):
    base = work / "pdf-rust" / "iso"
    base.mkdir(parents=True)
    (work / "pdf-arena").symlink_to(src.parents[2] / "pdf-arena", target_is_directory=True)
    for name in ("arlington", "ISO_32000-2_sponsored_EC3.pdf"):
        (base / name).symlink_to(src.parent / name)
    suite = base / "evaluar"
    shutil.copytree(src, suite, ignore=shutil.ignore_patterns(
        "target", "salida", "__pycache__", "motores", ".git"))
    motor = suite / "motores" / "centollo"
    motor.mkdir(parents=True)
    # La sonda se recompila contra este árbol.
    build = ROOT / "target" / "iso-sonda"
    build.mkdir(parents=True, exist_ok=True)
    manifest = (src / "motores/centollo/Cargo.toml").read_text()
    manifest, changes = re.subn(r'(?m)^(centollo-pdf\s*=\s*\{\s*path\s*=\s*)"[^"]+"',
                                lambda m: m[1] + json.dumps(str(ROOT)), manifest)
    if changes != 1:
        raise RuntimeError("No se reconoce la dependencia de Centollo de la sonda")
    # Las pruebas de firma necesitan además el verificador.
    if manifest.count('features = ["codecs"]') != 1:
        raise RuntimeError("No se reconoce el perfil de la sonda")
    (build / "Cargo.toml").write_text(
        manifest.replace('features = ["codecs"]', 'features = ["codecs", "verification"]'))
    shutil.copyfile(ROOT / "Cargo.lock", build / "Cargo.lock")
    (build / "src").mkdir(exist_ok=True)
    for file in HERE.glob("*.rs"):
        shutil.copyfile(file, build / "src" / file.name)
    subprocess.run(["cargo", "build", "--release", "--offline", "--target-dir", "target"],
                   cwd=build, check=True)
    config = json.loads((src / "motores/centollo/motor.json").read_text())
    config.update(sonda=str(build / "target/release/sonda"), version=f"echo {VERSION}")
    (motor / "motor.json").write_text(json.dumps(config))
    return suite


def extend(suite):
    # Solo se añaden casos a la copia. Los comparadores y los veredictos no se tocan.
    for name in ("adicionales.py", "firmas.py"):
        shutil.copyfile(HERE / name, suite / name)
    with (suite / "pruebas_2.py").open("a") as f:
        f.write("\nimport adicionales\n")
    path = suite / "obligaciones.tsv"
    rows = path.read_text().splitlines(keepends=True)
    if rows.count(PENDING + "\n") != 1:
        raise RuntimeError("Revisar el enlace de la obligación de TrueType en el banco local")
    rows[rows.index(PENDING + "\n")] = PENDING + PATTERN + "\n"
    path.write_text("".join(rows))


def run(suite, dest):
    subprocess.run([sys.executable, "-B", "evaluar_todo.py", "centollo"], cwd=suite, check=True)
    raw = suite / "salida" / "centollo"
    dest.mkdir(parents=True, exist_ok=True)
    files = [f"{s}.jsonl" for s in SUITES] + ["resumen.md", "apartados.md", "dibujo.md"]
    for name in files:
        if not (raw / name).stat().st_size:
            raise RuntimeError(f"El evaluador no ha generado {name}")
        shutil.copyfile(raw / name, dest / name)
    if (raw / "casos").exists():
        shutil.copytree(raw / "casos", dest / "casos", dirs_exist_ok=True)
    # Usar el propio desglose del evaluador y comprobar también las obligaciones individuales.
    code = """
import json, resumen_norma as r
from motor import Motor
res, rows, duties = r.calcula(Motor("centollo"))
print(json.dumps({
    "apartados": {x["num"]:x["estado"] for x in rows if x["quien"] in r.PROPIOS and x["estado"]!="nada"},
    "obligaciones": {x["id"]:x["estado"] for x in duties if x["quien"] in r.PROPIOS},
    "pruebas": sorted((p, a, v) for p, a, v, _ in res),
}, ensure_ascii=False))
"""
    data = subprocess.check_output([sys.executable, "-B", "-c", code], cwd=suite, text=True)
    result = json.loads(data.splitlines()[-1])
    (dest / "resultado.json").write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    return result


def verify(original, extended):
    def cases(result):
        return collections.Counter((p, tuple(a), v) for p, a, v in result["pruebas"])
    if cases(original) - cases(extended):
        raise RuntimeError("Ha desaparecido o cambiado una prueba original")
    for group in ("apartados", "obligaciones"):
        values = extended[group]
        if not values or values.keys() != original[group].keys():
            raise RuntimeError(f"Cambio de cobertura en {group}")
        failed = [key for key, v in values.items() if v != "pasa"]
        print(f"{group.capitalize()} {len(values)-len(failed)}/{len(values)}")
        if failed:
            raise RuntimeError(f"Pendientes en {group} {failed}")
    if any(v not in ("pasa", "tolera") for _, _, v in extended["pruebas"]):
        raise RuntimeError("El banco ampliado tiene pruebas fallidas")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evaluador", type=Path, default=ROOT.parent / "pdf-rust/iso/evaluar")
    parser.add_argument("--salida", type=Path, default=ROOT / f"plan/centollo-{VERSION}/mediciones/iso")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="centollo-iso-") as tmp:
        suite = prepare(args.evaluador.resolve(), Path(tmp))
        print("Banco original", flush=True)
        original = run(suite, args.salida / "original")
        (suite / "salida").rename(suite / "salida-original")
        extend(suite)
        authority = Path(tmp) / "autoridad"
        authority.mkdir()
        validation.Authority(authority).server.shutdown()
        os.environ.update(FIRMAS=str(authority), RAIZ=str(authority / "raiz.der"))
        print("Banco ampliado", flush=True)
        extended = run(suite, args.salida / "ampliada")
        verify(original, extended)


if __name__ == "__main__":
    main()
