"""Barrido de semillas de las funciones que dependen de detectar ciclos.

Genera cada PDF con PDF Arena, lo dibuja en un proceso nuevo y compara los RGB
con las huellas de control. Una semilla que supere el triple de la mediana de su
grupo se repite en reposo y se da por lenta si el salto se reproduce."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import queue
import shutil
import statistics
import subprocess
import sys
import tempfile

import bench

ROOT = Path(__file__).resolve().parents[1]
CONTROLS = ROOT / "checks/sweep.json"


def generate(arena, jobs, folder, workers=4):
    """El generador lleva un registro junto a su código. Una copia por hilo
    evita que dos procesos lo escriban a la vez y no toca la de PDF Arena."""
    copies = queue.Queue()
    for i in range(workers):
        copy = folder / f"generator-{i}"
        shutil.copytree(arena / "fuentes", copy / "fuentes")
        shutil.copy(arena / "generar.py", copy)
        copies.put(copy)

    def run(job):
        name, seed = job
        out = folder / f"{name}-{seed}"
        copy = copies.get()
        try:
            subprocess.run([sys.executable, "-B", copy / "generar.py", name, "--semilla",
                            str(seed), "--out", out], check=True, capture_output=True)
        finally:
            copies.put(copy)
        return out / f"singularidad_{name}.pdf"

    with ThreadPoolExecutor(workers) as pool:
        return dict(zip(jobs, pool.map(run, jobs)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena", type=Path, required=True,
                        help="Clon de PDF Arena. Solo se lee. Python necesita NumPy")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/centollo-arena")
    parser.add_argument("--documents", nargs="+", default=["oraculo", "firmamento"])
    parser.add_argument("--first", type=int, default=1001)
    parser.add_argument("--count", type=int, default=40)
    parser.add_argument("--side", type=int, default=992)
    parser.add_argument("--timeout", type=float, default=90)
    parser.add_argument("--cpus", help="CPU lógicas en Linux, por ejemplo 0-11")
    parser.add_argument("--env", action="append", default=[], metavar="CLAVE=VALOR")
    parser.add_argument("--controls", type=Path, default=CONTROLS)
    parser.add_argument("--write-controls", action="store_true",
                        help="Guardar las huellas de este binario como control")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    env = dict(v.split("=", 1) for v in args.env)
    cpus = bench.cpu_list(args.cpus)
    seeds = range(args.first, args.first + args.count)
    controls = {} if args.write_controls else json.loads(args.controls.read_text())["sha256"]
    records, issues = [], []
    with tempfile.TemporaryDirectory(prefix="centollo-sweep-") as directory:
        folder = Path(directory)
        jobs = [(name, seed) for name in args.documents for seed in seeds]
        paths = generate(args.arena, jobs, folder)

        def measure(name, seed):
            free = bench.rest()
            return dict(document=name, seed=seed, side=args.side, idle=free) | bench.session(
                args.binary, paths[name, seed], args.side, 1, folder, args.timeout, cpus, env)

        for name in args.documents:
            group = [measure(name, seed) for seed in seeds]
            valid = [r["draw_s"] for r in group if "error" not in r]
            median = statistics.median(valid) if valid else 0
            slow = []
            for r in group:
                key = f"{name}-{r['seed']}-{args.side}"
                if "error" in r:
                    issues.append(f"{key}: {r['error']}")
                elif not args.write_controls and controls.get(key) != r["sha256"]:
                    issues.append(f"{key}: imagen distinta del control")
                if r.get("draw_s", args.timeout) > 3 * median:
                    again = [measure(name, r["seed"]) for _ in range(3)]
                    r["repeated_s"] = [v.get("draw_s", args.timeout) for v in again]
                    if statistics.median(r["repeated_s"]) > 3 * median:
                        slow.append(r["seed"])
            issues.extend(f"{name}-{seed}: supera el triple de la mediana" for seed in slow)
            records.extend(group)
            print(json.dumps(dict(document=name, valid=len(valid), median_ms=round(median * 1e3, 1),
                                  max_ms=round(max(valid, default=0) * 1e3, 1), slow=slow)), flush=True)
    if args.output:
        args.output.write_text(json.dumps(dict(
            binary=bench.digest(args.binary), environment=bench.environment(), cpus=args.cpus,
            env=env, records=records), indent=1) + "\n")
    if args.write_controls:
        if issues:
            raise SystemExit("\n".join(issues))
        args.controls.write_text(json.dumps(dict(
            binary=bench.digest(args.binary),
            sha256={f"{r['document']}-{r['seed']}-{r['side']}": r["sha256"] for r in records}),
            indent=1) + "\n")
    for issue in issues:
        print(issue)
    print(f"{len(records)} páginas, {len(issues)} incidencias")
    return int(bool(issues))


if __name__ == "__main__":
    raise SystemExit(main())
