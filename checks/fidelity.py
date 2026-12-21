"""Mide el orden del texto por página y el efecto del muestreo en trazos finos."""
import argparse
from collections import Counter
import csv
import hashlib
from pathlib import Path
import subprocess
import tempfile
import unicodedata

import numpy as np
from PIL import Image


def lcs(a, b):
    """Longitud de la subsecuencia común más larga sobre caracteres o palabras."""
    if a == b:
        return len(a)
    if len(b) > len(a):
        a, b = b, a
    masks = {}
    for i, value in enumerate(b):
        masks[value] = masks.get(value, 0) | (1 << i)
    # Cada bit señala un incremento en la fila de programación dinámica.
    row = 0
    for value in a:
        union = row | masks.get(value, 0)
        row = union & ~(union - ((row << 1) | 1))
    return row.bit_count()


def metrics(ref, actual):
    expected = "".join(ref)
    text = "".join(actual)
    return (len(text), len(actual), int(text == expected), int(Counter(text) == Counter(expected)),
            lcs(expected, text), lcs(ref, actual), text.count("\ufffd"))


def words(text):
    return unicodedata.normalize("NFC", text).split()


def read(path):
    with Image.open(path) as im:
        return np.asarray(im, dtype=np.float32)


def compare_scale(pdf, n, image, target):
    ours = read(image)
    result = []
    for factor in (1, 4, 8):
        subprocess.run(["pdftoppm", "-scale-to", str(448 * factor), "-cropbox", "-f", str(n),
                        "-l", str(n), "-singlefile", pdf, target], check=True, timeout=300)
        ref = read(target.with_suffix(".ppm"))
        h = min(len(ours), len(ref) // factor)
        w = min(ours.shape[1], ref.shape[1] // factor)
        # Descartar sólo la fila o columna de borde que no se completa.
        mean = ref[:h * factor, :w * factor].reshape(h, factor, w, factor, 3).mean(axis=(1, 3))
        result.append(round(float(np.abs(mean - ours[:h, :w]).mean()), 5))
    return result


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def summary(path):
    with path.open(encoding="utf-8") as file:
        rows = [r for r in csv.DictReader(file) if r["before_chars"] and r["after_chars"]]
    print(f"{len(rows)} páginas con las dos extracciones")
    for mode in ("before", "after"):
        for field in ("exact", "same_counts", "replacements"):
            print(mode, field, sum(int(r[f"{mode}_{field}"]) for r in rows))
        for unit in ("chars", "words"):
            common = sum(int(r[f"{mode}_lcs_{unit}"]) for r in rows)
            total = sum(int(r[f"ref_{unit}"]) + int(r[f"{mode}_{unit}"]) for r in rows)
            if total:
                print(mode, unit, f"{200 * common / total:.2f} %")


def compare(args, temp, table):
    for i, pdf in enumerate(args.pdfs):
        sha = digest(pdf)
        folder = args.output / str(i)
        old = temp / str(i)
        run = subprocess.run([args.previous.resolve(), pdf, old], timeout=300)
        if run.returncode not in (0, 1):
            raise RuntimeError(f"No se completó el extractor anterior en {pdf}")
        data = subprocess.check_output(["pdftotext", "-enc", "UTF-8", pdf, "-"], timeout=300)
        pages = data.decode().split("\f")
        if pages.pop():
            raise ValueError(f"Falta final de página en {pdf}")
        for n, content in enumerate(pages, start=1):
            ref = words(content)
            row = [pdf.name, sha, n, sum(map(len, ref)), len(ref)]
            for root in (old, folder / "texts"):
                path = root / f"{n}.txt"
                if path.exists():
                    row.extend(metrics(ref, words(path.read_text(encoding="utf-8"))))
                else:
                    row.extend([""] * 7)
            if f"{pdf.name}@{n}" in args.sample:
                row.extend(compare_scale(pdf, n, folder / f"ours_p{n}.ppm", temp / "raster"))
            else:
                row.extend([""] * 3)
            table.writerow(row)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path, help="Ejecutable text_pages anterior")
    parser.add_argument("output", type=Path, help="Resultados de ordinary.py con el extractor actual")
    parser.add_argument("pdfs", type=Path, nargs="+", help="Los mismos PDF y en el mismo orden")
    parser.add_argument("--sample", action="append", default=[], help="archivo.pdf@página")
    options = parser.parse_args()
    with (options.output / "pages.csv").open(encoding="utf-8") as file:
        expected = list(dict.fromkeys(r["sha256"] for r in csv.DictReader(file)))
    if expected != [digest(p) for p in options.pdfs]:
        parser.error("Deben coincidir orden y huellas con ordinary.py")
    fields = ("chars", "words", "exact", "same_counts", "lcs_chars", "lcs_words", "replacements")
    with tempfile.TemporaryDirectory() as work, (options.output / "fidelity.csv").open(
            "x", encoding="utf-8", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(["source", "sha256", "page", "ref_chars", "ref_words",
                         *[f"{v}_{key}" for v in ("before", "after") for key in fields],
                         "mae_1x", "mae_4x", "mae_8x"])
        compare(options, Path(work), writer)
    summary(options.output / "fidelity.csv")
