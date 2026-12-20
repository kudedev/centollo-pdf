"""Contrasta las vistas sin referencia matemática con dos implementaciones locales."""
import argparse
import csv
import hashlib
from pathlib import Path
import subprocess

from PIL import Image
import numpy as np


def difference(first, second):
    with Image.open(first) as a, Image.open(second) as b:
        if a.size != b.size or a.mode != b.mode or a.mode != "RGB":
            raise ValueError(f"Tamaño o color distinto en {first} y {second}")
        delta = np.abs(np.asarray(a, dtype=np.int16) - np.asarray(b, dtype=np.int16))
    return (np.count_nonzero(delta.max(axis=2)), round(float(delta.mean()), 8), int(delta.max()))


def compare(args):
    with (args.measurement / "sessions.csv").open() as stream:
        samples = [v for v in csv.DictReader(stream)
                   if v["engine"] == "new" and v["run"] == "1"
                   and v["seed"] == str(args.seed) and not v["mae"]]
    if len(samples) != 7:
        raise ValueError("Se esperaban siete vistas sin referencia")
    args.output.mkdir()
    with (args.output / "views.csv").open("x", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["pdf", "page", "against", "reference_sha256", "different_pixels", "mae", "max"])
        for sample in samples:
            name, page = sample["pdf"], sample["page"]
            file = f"centollo_{name}_p{page}.ppm"
            new = args.measurement / f"d-{args.seed}-new-1" / "medidas" / file
            if hashlib.sha256(new.read_bytes()).hexdigest() != sample["sha256"]:
                raise ValueError(f"Ha cambiado {file}")
            old = args.measurement / f"d-{args.seed}-old-1" / "medidas" / file
            prefix = args.output / name
            subprocess.run([args.reference.resolve(), args.folder / f"singularidad_{name}.pdf",
                            "1000", prefix, page], check=True, timeout=300)
            for label, path in (("previous", old), ("reference", args.output / f"{name}_p{page}.ppm")):
                sha = hashlib.sha256(path.read_bytes()).hexdigest()
                writer.writerow([name, page, label, sha, *difference(new, path)])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("measurement", type=Path)
    parser.add_argument("folder", type=Path, help="Carpeta out de la semilla elegida")
    parser.add_argument("reference", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--seed", type=int, default=836952754)
    compare(parser.parse_args())
