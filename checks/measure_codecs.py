"""Mide el dibujo de la primera página de cada PDF en Linux y verifica todos los píxeles."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def render(exe, image, work, side):
    with tempfile.TemporaryFile() as logs:
        start = time.monotonic_ns()
        with subprocess.Popen([exe, image, str(side), work / "x", "1"], stdout=logs) as child:
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            elapsed = (time.monotonic_ns() - start) / 1e6
        logs.seek(0)
        row = json.loads(logs.read().splitlines()[-1])
    if child.returncode or row.get("n") != 1:
        raise RuntimeError((image, exe, row))
    result = work / "x_p1.ppm"
    with result.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    result.unlink()
    return [row["s"] * 1000, elapsed, (usage.ru_utime + usage.ru_stime) * 1000,
            usage.ru_maxrss / 1024, digest]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("bins", nargs="+", type=Path)
    parser.add_argument("--rounds", type=int, default=6, choices=range(1, 31))
    parser.add_argument("--side", type=int, default=1000, choices=range(1, 4097), metavar="N")
    args = parser.parse_args()
    binaries = [p.resolve() for p in args.bins]
    if len({p.name for p in binaries}) != len(binaries):
        parser.error("Cada binario debe tener un nombre distinto")
    images = sorted(args.inputs.glob("*.pdf"))
    if not images:
        parser.error("La carpeta de entrada no contiene PDF")
    with tempfile.TemporaryDirectory() as work, args.output.open("x", encoding="utf-8") as file:
        table = csv.writer(file, lineterminator="\n")
        table.writerow(["archivo", "lado", "ronda", "orden", "version", "dibujo_ms",
                        "proceso_ms", "cpu_ms", "rss_mib", "huella"])
        for image in images:
            first = None
            times = {exe: [] for exe in binaries}
            for i in range(args.rounds):
                cycle, k = divmod(i, len(binaries))
                order = binaries[k:] + binaries[:k]
                if len(order) > 2 and cycle % 2:
                    order.reverse()
                for j, exe in enumerate(order):
                    row = render(exe, image, Path(work), args.side)
                    first = first or row[-1]
                    if row[-1] != first:
                        raise ValueError(f"{exe} cambia los píxeles de {image}")
                    table.writerow([image.name, args.side, i + 1, j + 1, exe.name, *row])
                    times[exe].append(row[0])
            file.flush()
            print(image.name, *(f"{e.name} {statistics.median(v):.3f} ms"
                                for e, v in times.items()), flush=True)


if __name__ == "__main__":
    main()
