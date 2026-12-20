"""Compara una región completa con cuatro teselas y referencias de Poppler a varias escalas."""
import argparse
import csv
from pathlib import Path
import statistics
import subprocess
import tempfile

import numpy as np

from fidelity import digest, read

# Centro en fracciones del lado mayor, para mantener el punto de interés.
CASES = (
    ("vme-wren.pdf", 3, .325, .27),
    ("vme-wren.pdf", 13, .52, .45),
    ("vme-wren.pdf", 17, .157, .20),
    ("vme-wren.pdf", 32, .42, .33),
    ("CM5_MINIMA_3.pdf", 2, .648, .336),
    ("demoboard-prelim-v1-0-3.pdf", 1, .56, .38),
    ("form_english.pdf", 1, .32, .35),
)
WIDTH, HEIGHT = 255, 193


def measure(binary, path, output, region):
    result = subprocess.check_output([binary.resolve(), path, output, *map(str, region)],
                                     text=True, timeout=300)
    single, tiles, pixels, delta = result.strip().split(",")
    return float(single), float(tiles), int(pixels), int(delta), read(output)


def reference(pdf, region, work, factor):
    n, side, x, y, w, h = region
    # Promedio por bloques de la región, sin rasterizar la página completa.
    subprocess.run(["pdftoppm", "-cropbox", "-singlefile", "-f", str(n), "-l", str(n),
                    "-scale-to", str(factor * side), "-x", str(factor * x), "-y", str(factor * y),
                    "-W", str(factor * w), "-H", str(factor * h), pdf, work / "ref"],
                   check=True, timeout=300)
    return read(work / "ref.ppm").reshape(h, factor, w, factor, 3).mean(axis=(1, 3))


def run(args, table):
    files = {f.name: f for f in args.pdfs}
    mismatches = 0
    for name, n, u, v in CASES:
        if name not in files:
            raise ValueError(f"Falta {name}")
        path = files[name]
        sha = digest(path)
        for side in (448, 1792, 7168):
            x = max(0, round(u * side) - WIDTH // 2)
            y = max(0, round(v * side) - HEIGHT // 2)
            region = n, side, x, y, WIDTH, HEIGHT
            with tempfile.TemporaryDirectory() as folder:
                work = Path(folder)
                refs = [reference(path, region, work, k) for k in (4, 8, 16)]
                results = {"before": [], "after": []}
                for i in range(args.count):
                    order = (("before", args.before), ("after", args.after))
                    for label, binary in order[::1 if i % 2 == 0 else -1]:
                        out = work / f"{label}{i}.ppm"
                        record = measure(binary, path, out, region)
                        if results[label] and not np.array_equal(record[4], results[label][0][4]):
                            raise ValueError(f"Región inestable en {name}, {n}, {side}")
                        results[label].append(record)
                for label, records in results.items():
                    errors = []
                    for ref in refs:
                        delta = np.abs(records[0][4] - ref)
                        errors.extend((round(float(delta.mean()), 6),
                                       round(float(np.percentile(delta, 99)), 3)))
                    one, four = [statistics.median(r[i] for r in records) for i in (0, 1)]
                    changed = max(r[2] for r in records)
                    if label == "after" and changed:
                        mismatches += 1
                    table.writerow([name, sha, *region, label, args.count, one, four, changed,
                                    max(r[3] for r in records), *errors])
    if mismatches:
        raise SystemExit(f"Hay {mismatches} vistas con diferencias entre región y teselas")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("pdfs", type=Path, nargs="+")
    parser.add_argument("--count", type=int, default=3)
    args = parser.parse_args()
    if args.count < 1:
        parser.error("--count debe ser positivo")
    with args.output.open("x", encoding="utf-8", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["source", "sha256", "page", "side", "x", "y", "width", "height",
                         "version", "runs", "region_ms", "tiles_ms", "different_pixels",
                         "max_delta", "mae_ref4", "p99_ref4", "mae_ref8", "p99_ref8",
                         "mae_ref16", "p99_ref16"])
        run(args, writer)
