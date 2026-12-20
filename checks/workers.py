"""Muestreo Linux independiente de los tiempos de Arena. Comprueba los PPM de la ronda limitada."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def sample(binary, folder, prefix, row):
    name = row["pdf"]
    page = row["page"]
    pdf = folder / f"singularidad_{name}.pdf"
    with subprocess.Popen([binary, pdf, "1000", prefix, page], stdout=subprocess.DEVNULL) as child:
        task = Path("/proc") / str(child.pid) / "task"
        peak = active = samples = 0
        start = time.monotonic()
        while child.poll() is None:
            if time.monotonic() - start > 300:
                child.kill()
                raise TimeoutError(name)
            try:
                threads = list(task.iterdir())
            except (FileNotFoundError, ProcessLookupError):
                break
            running = 0
            for thread in threads:
                try:
                    state = (thread / "stat").read_bytes().rsplit(b") ", 1)[1][:1]
                    running += state == b"R"
                except (FileNotFoundError, ProcessLookupError):
                    continue
            peak = max(peak, len(threads))
            active = max(active, running)
            samples += 1
            time.sleep(.005)
        if child.wait() != 0:
            raise RuntimeError(f"No se pudo dibujar {name}, página {page}")
    ppm = prefix.with_name(f"{prefix.name}_p{page}.ppm")
    digest = hashlib.sha256(ppm.read_bytes()).hexdigest()
    if digest != row["sha256"]:
        raise ValueError(f"Ha cambiado {name}, página {page}")
    return name, page, samples, peak, active


def run(args):
    with args.sessions.open() as file:
        rows = csv.DictReader(file)
        if "run" in (rows.fieldnames or ()):
            group = [r for r in rows if r["engine"] == "new" and r["run"] == "ten"]
        else:
            group = list(rows)
    if len(group) != 15:
        raise ValueError("Se necesita la ronda de diez CPU")
    available = sorted(os.sched_getaffinity(0))
    if len(available) < 10:
        raise RuntimeError("Se necesitan al menos diez CPU lógicas")
    os.sched_setaffinity(0, available[:10])
    with tempfile.TemporaryDirectory() as work, args.output.open("x", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["pdf", "page", "samples", "peak_threads", "peak_runnable"])
        for row in group:
            writer.writerow(sample(args.binary.resolve(), args.folder, Path(work) / "ppm", row))
            file.flush()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("folder", type=Path, help="Carpeta out de la semilla 836952754")
    parser.add_argument("output", type=Path)
    parser.add_argument("--sessions", type=Path, default=ROOT / "arena/nativo/imagenes.csv",
                        help="Huellas de imagen o sessions.csv de checks/measure.py")
    run(parser.parse_args())
