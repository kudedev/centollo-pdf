"""Alterna los dos motores en Linux. Requiere el entorno Python de PDF Arena."""
import argparse
import csv
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SEEDS = (836952754, 612009284, 419875306)
TARGETS = {"ovillo": 1, "guiones": .1, "cebolla": .1, "babel": 1,
           "oraculo": .05, "firmamento": .02, "enigma": .0001}


def runs():
    for index in range(1, 6):
        for role in (("new", "old") if index % 2 == 0 else ("old", "new")):
            yield SEEDS[0], role, str(index)
    for seed in SEEDS[1:]:
        for role in ("new", "old"):
            yield seed, role, "1"
    for role in ("old", "new"):
        yield SEEDS[0], role, "ten"


def rows(folder, seed, role, run):
    with (folder / "errores.csv").open() as file:
        mae = {(r[0], int(r[1])): float(r[2]) for r in list(csv.reader(file))[1:]}
    events = [json.loads(line) for line in (folder / "resultados.jsonl").read_text().splitlines()]
    if len(events) != 15 or set(mae) != ({(name,1) for name in TARGETS} | {("babel",2)}):
        raise ValueError(f"Faltan resultados en {folder}")
    samples = set()
    for event in events:
        name, page = event["pdf"], event["paginas"][0]
        if (event["estado"] != "ok" or event["semilla"] != seed
                or event["motor"]["nombre"] != "centollo-pdf"
                or len(event["paginas"]) != 1 or (name, page) in samples):
            raise ValueError(f"Sesión inesperada en {folder}: {event}")
        samples.add((name, page))
        start, draw = event["pasos"]
        image = folder / "medidas" / f"centollo_{name}_p{page}.ppm"
        error = mae.get((name, page))
        yield dict(seed=seed, engine=role, run=run, pdf=name, page=page,
                   open_s=start["s"], draw_s=draw["s"], process_s=event["real"],
                   cpu_s=event["cpu"], rss_mib=event["rss_mb"],
                   mae="" if error is None else error,
                   sha256=hashlib.sha256(image.read_bytes()).hexdigest())


def corpus_hashes(directory):
    for seed in SEEDS:
        folder = directory / str(seed) / "out"
        pdfs = sorted(folder.glob("singularidad_*.pdf"))
        refs = sorted((folder / "medidas").glob("referencia_*.ppm"))
        if len(pdfs) != 12 or len(refs) != 8:
            raise ValueError(f"Corpus incompleto para {seed}")
        for path in pdfs + refs:
            with path.open("rb") as stream:
                yield (seed, path.name, path.stat().st_size,
                       hashlib.file_digest(stream, "sha256").hexdigest())


def collect(args):
    contents = []
    failed = []
    images = {}
    for seed, role, run in runs():
        folder = args.output / f"d-{seed}-{role}-{run}"
        if not args.collect_only and not (args.resume and (folder / "errores.csv").exists()):
            command = [sys.executable, ROOT / "arena/medir.py", "--arena", args.arena,
                       "--pdfs", args.corpus / str(seed) / "out", "--binario",
                       args.baseline if role == "old" else args.native, "--salida", folder]
            if run == "ten":
                import os
                cpus = sorted(os.sched_getaffinity(0))
                if len(cpus) < 10:
                    raise RuntimeError("La pasada limitada necesita 10 CPU lógicas")
                command = ["taskset", "--cpu-list", ",".join(map(str, cpus[:10])), *command]
            subprocess.run(command, check=True)
        data = list(rows(folder, seed, role, run))
        for r in data:
            if role == "new":
                key = (seed, r["pdf"], r["page"])
                if images.setdefault(key, r["sha256"]) != r["sha256"]:
                    failed.append((seed, run, r["pdf"], r["page"], "huella"))
            if role == "new" and (r["rss_mib"] > 400 or
                                  (r["pdf"] in TARGETS and
                                   (r["mae"] == "" or r["mae"] > TARGETS[r["pdf"]]))):
                failed.append((seed, run, r["pdf"], r["page"]))
        contents.extend(data)
        print(seed, role, run, "wall", round(sum(r["process_s"] for r in data), 3),
              "cpu", round(sum(r["cpu_s"] for r in data), 3),
              "rss", max(r["rss_mib"] for r in data))
    with (args.output / "sessions.csv").open("x", encoding="utf-8", newline="") as file:
        writer = csv.DictWriter(file, fieldnames=contents[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(contents)
    for role in ("old", "new"):
        principal = [r for r in contents if r["seed"] == SEEDS[0]
                     and r["engine"] == role and r["run"] != "ten"]
        for key in ("draw_s", "cpu_s", "process_s"):
            total = sum(statistics.median(r[key] for r in principal
                                          if r["pdf"] == name and r["page"] == page)
                        for name, page in {(r["pdf"], r["page"]) for r in principal})
            print(role, key, round(total, 5))
    if failed:
        raise SystemExit(f"Revisar memoria o fidelidad en {failed}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena", type=Path)
    parser.add_argument("--corpus", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--native", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--collect-only", action="store_true")
    parser.add_argument("--resume", action="store_true", help="Conservar tandas completas de los mismos binarios")
    options = parser.parse_args()
    if not options.collect_only:
        if not all((options.arena, options.corpus, options.baseline, options.native)):
            parser.error("Se requieren --arena, --corpus, --baseline y --native")
        if options.output.exists() and not options.resume:
            parser.error("Usa una carpeta nueva o --resume")
        options.output.mkdir(exist_ok=True)
        signature = {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in (
            ("native", options.native), ("baseline", options.baseline),
            ("generator", options.arena / "generar.py"), ("arena", options.arena / "medir/arena.py"))}
        corpus = list(corpus_hashes(options.corpus))
        path = options.output / "corpus.csv"
        header = ("seed", "name", "bytes", "sha256")
        if options.resume:
            with path.open(newline="") as file:
                if list(csv.reader(file)) != [list(map(str, r)) for r in [header, *corpus]]:
                    parser.error("Ha cambiado el corpus desde el inicio de la medición")
        else:
            with path.open("x", encoding="utf-8", newline="") as file:
                csv.writer(file, lineterminator="\n").writerows([header, *corpus])
        manifest = options.output / "inputs.json"
        if options.resume:
            if signature != json.loads(manifest.read_text()):
                parser.error("Han cambiado las entradas de la comparación")
            for seed, role, run in runs():
                folder = options.output / f"d-{seed}-{role}-{run}"
                if folder.exists() and not (folder / "errores.csv").exists():
                    import time
                    folder.rename(folder.with_name(folder.name + f"-incomplete-{time.time_ns()}"))
        else:
            manifest.write_text(json.dumps(signature, indent=2) + "\n")
    collect(options)
