"""Compara documentos locales y registra medidas por página, sin redistribuirlos."""
import argparse
from collections import Counter
import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess
import unicodedata

import numpy as np
from PIL import Image


def normalize(text):
    return "".join(unicodedata.normalize("NFC", text).split())


def compare(args, path, output, writer):
    output.mkdir()
    with path.open("rb") as src:
        sha = hashlib.file_digest(src, "sha256").hexdigest()
    info = subprocess.check_output(["pdfinfo", path], env={**os.environ, "LC_ALL": "C"})
    count = int(next(line.split()[1] for line in info.splitlines() if line.startswith(b"Pages:")))
    pages = list(map(str, range(1, count + 1)))
    cmd = [args.binary.resolve(), path, "448", output / "ours", *pages]
    result = subprocess.run(cmd, stdout=subprocess.PIPE, timeout=300)
    messages = [json.loads(v) for v in result.stdout.splitlines()]
    if result.returncode not in (0, 1) or len(messages) < 2:
        raise ValueError(f"No se completó el dibujo de {path}")
    errors = {r["n"]: r.get("error", "") for r in messages if "n" in r}
    if not messages[1].get("error") and len(errors) != count:
        raise ValueError(f"Recuento distinto en {path}")
    subprocess.run(["pdftoppm", "-cropbox", "-scale-to", "448", path, output / "ref"],
                   check=True, timeout=300)
    refs = {int(p.stem.split("-")[-1]): p for p in output.glob("ref-*.ppm")}
    texts = output / "texts"
    if args.text_binary:
        extracted = subprocess.run([args.text_binary.resolve(), path, texts], timeout=300)
        if extracted.returncode not in (0, 1):
            raise ValueError(f"Error del extractor en {path}")
        ref = subprocess.check_output(["pdftotext", "-enc", "UTF-8", path, "-"], timeout=300)
        ref = ref.decode().split("\f")
    for n in range(1, count + 1):
        err = errors.get(n, messages[1].get("error"))
        metrics = ["", "", "", ""]
        if not err:
            with Image.open(output / f"ours_p{n}.ppm") as src, Image.open(refs[n]) as dst:
                w, h = min(src.width, dst.width), min(src.height, dst.height)
                crop = (0, 0, w, h)
                delta = np.abs(np.asarray(src.crop(crop), dtype=np.int16) - np.asarray(dst.crop(crop)))
                metrics = [src.width - dst.width, src.height - dst.height,
                           round(float(delta.mean()), 5), int(np.percentile(delta, 99, method="higher"))]
        text = ["", "", "", ""]
        if args.text_binary:
            file = texts / f"{n}.txt"
            expected = normalize(ref[n - 1])
            actual = normalize(file.read_text(encoding="utf-8")) if file.exists() else ""
            common = sum((Counter(expected) & Counter(actual)).values())
            text = [len(expected), len(actual), common, int(actual == expected)] if file.exists() else [
                len(expected), "", "", ""]
        writer.writerow([path.name, sha, n, err, *metrics, *text])
    print(path.name, count, sum(bool(v) for v in errors.values()) if errors else count, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("pdfs", type=Path, nargs="+")
    parser.add_argument("--text-binary", type=Path)
    options = parser.parse_args()
    options.output.mkdir()
    with (options.output / "pages.csv").open("x", encoding="utf-8", newline="") as stream:
        table = csv.writer(stream, lineterminator="\n")
        table.writerow(["source", "sha256", "page", "render_error", "delta_width", "delta_height",
                        "mae_overlap", "p99", "reference_chars", "chars", "common_chars", "text_equal"])
        for i, pdf in enumerate(options.pdfs):
            compare(options, pdf.resolve(), options.output / str(i), table)
