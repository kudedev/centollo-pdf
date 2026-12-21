"""Compara tres páginas propias con dos lectores externos. Solo para pruebas."""
import argparse
import csv
import hashlib
from pathlib import Path
import subprocess

import cairo
import numpy as np
from PIL import Image


TEXT = ("Centollo 123", "España, acción. ¿Qué tal?", "Αθήνα 日本語")


def sample(pdf):
    surface = cairo.PDFSurface(str(pdf), 320, 192)
    surface.set_metadata(cairo.PDF_METADATA_CREATE_DATE, "2026-12-20T00:00:00Z")
    context = cairo.Context(surface)
    context.select_font_face("DejaVu Sans")
    context.set_font_size(20)
    for text in TEXT:
        context.move_to(16, 52)
        context.select_font_face("DejaVu Sans")
        if "日本語" in text:
            context.show_text("Αθήνα ")
            context.select_font_face("Noto Sans CJK JP")
            context.show_text("日本語")
        else:
            context.show_text(text)
        context.show_page()
    surface.finish()


def run(binary, output):
    output.mkdir()
    pdf = output / "text.pdf"
    sample(pdf)
    digest = hashlib.sha256(pdf.read_bytes()).hexdigest()
    print("Cairo", cairo.cairo_version_string(), digest)
    subprocess.run([binary, pdf, "320", output / "centollo", "1", "2", "3"], check=True)
    subprocess.run(["pdftoppm", "-r", "72", pdf, output / "poppler"], check=True)
    subprocess.run(["gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw",
                    "-dTextAlphaBits=4", "-dGraphicsAlphaBits=4", "-r72",
                    "-sOutputFile=" + str(output / "gs-%d.ppm"), pdf], check=True)

    def pixels(name):
        with Image.open(output / name) as img:
            if img.size != (320, 192) or img.mode != "RGB":
                raise ValueError(f"Dimensiones o color incorrectos en {name}")
            return np.asarray(img, dtype=np.int16)

    with (output / "errors.csv").open("x", encoding="utf-8", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["pdf_sha256", "page", "reader", "mae", "p99", "different_pixels", "pixels"])
        for page in range(1, len(TEXT) + 1):
            actual = pixels(f"centollo_p{page}.ppm")
            if actual.min() == 255:
                raise ValueError(f"Página vacía {page}")
            for reader in ("poppler", "gs"):
                diff = np.abs(actual - pixels(f"{reader}-{page}.ppm"))
                affected = (diff.max(axis=2) > 0).sum()
                writer.writerow([digest, page, reader, float(diff.mean()),
                                 int(np.percentile(diff, 99, method="higher")), affected,
                                 diff.shape[0] * diff.shape[1]])
                detail = Image.fromarray(diff.astype(np.uint8))
                detail.save(output / f"diff-{reader}-{page}.png")
                detail.crop((8, 24, 312, 64)).resize((1216, 160), Image.Resampling.NEAREST).save(
                    output / f"detail-{reader}-{page}.png")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    run(args.binary.resolve(), args.output.resolve())
