"""Mide la lectura de mil páginas sintéticas. Usa una carpeta nueva por pasada."""
import argparse
import csv
import hashlib
import math
from pathlib import Path
import subprocess
from collections import defaultdict


def sample(path):
    # Escalas y coordenadas se verifican en otras pruebas. Aquí el canal rojo
    # identifica la página, también al cambiar de escala con una caché caliente.
    with path.open("xb") as file:
        offsets = []

        def obj(content):
            offsets.append(file.tell())
            file.write(f"{len(offsets)} 0 obj\n".encode() + content + b"\nendobj\n")

        file.write(b"%PDF-1.7\n")
        obj(b"<</Type/Catalog/Pages 2 0 R>>")
        kids = " ".join(f"{i * 2 + 4} 0 R" for i in range(1000))
        obj(f"<</Type/Pages/MediaBox[0 0 1280 900]/Count 1000/Kids[{kids}]>>".encode())
        paint = b"q 1280 0 0 900 0 0 cm /I Do Q"
        obj(f"<</Length {len(paint)}>>\nstream\n".encode() + paint + b"\nendstream")
        for page in range(1, 1001):
            obj((f"<</Type/Page/Parent 2 0 R/Contents 3 0 R/Resources"
                 f"<</XObject<</I {page*2+3} 0 R>>>>>>").encode())
            pixels = bytearray(320 * 225 * 3)
            pixels[0::3] = bytes([page % 251]) * (320 * 225)
            pixels[1::3] = bytes((x+page) % 256 for x in range(320)) * 225
            pixels[2::3] = b"".join(bytes([(y + page // 251) % 256]) * 320 for y in range(225))
            obj((f"<</Type/XObject/Subtype/Image/Width 320/Height 225/ColorSpace/DeviceRGB"
                 f"/BitsPerComponent 8/Length {len(pixels)}>>\nstream\n").encode()
                + pixels + b"\nendstream")
        start = file.tell()
        size = len(offsets) + 1
        file.write(f"xref\n0 {size}\n0000000000 65535 f \n".encode())
        for offset in offsets:
            file.write(f"{offset:010d} 00000 n \n".encode())
        file.write(f"trailer\n<</Root 1 0 R/Size {size}>>\nstartxref\n{start}\n%%EOF\n".encode())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pair", action="store_true", help="Dos sesiones con el mismo documento")
    args = parser.parse_args()
    args.output.mkdir()
    pdf = args.output / "reading.pdf"
    sample(pdf)
    with pdf.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    print(digest, flush=True)
    (args.output / "reading.sha256").write_text(f"{digest}  {pdf.name}\n")
    output = args.output / "requests.csv"
    with output.open("x", encoding="utf-8") as file:
        file.write("kind,tile,page,zoom,first_us,preview_us,detail_us,tile_hits,image_hits,pixel_bytes,image_bytes\n")
        file.flush()
        cases = [("pair", 512)] if args.pair else (
            [("open", 512)] * 100 + [("round", 512)] +
            [("sweep", size) for size in (256, 512, 1024)])
        with (args.output / "memory.txt").open("x") as memory:
            for case, side in cases:
                subprocess.run([args.binary.resolve(), pdf, case, str(side)],
                               check=True, stdout=file, stderr=memory, timeout=600)
    groups = defaultdict(list)
    with output.open() as file:
        for record in csv.DictReader(file):
            groups[record["kind"], record["tile"]].append(record)
    expected = ({("paired_adjacent", "512"): 3998, ("paired_jump", "512"): 200,
                 ("paired_zoom", "512"): 800, ("cancel", "512"): 200,
                 ("replacement", "512"): 200} if args.pair else
                {("open", "512"): 100, ("adjacent", "512"): 1999,
                 **{(kind, side): count for side in ("256", "512", "1024")
                    for kind, count in (("jump", 100), ("zoom", 400))}})
    if {key: len(rows) for key, rows in groups.items()} != expected:
        raise ValueError("Recorrido incompleto")
    with (args.output / "summary.csv").open("x", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["case", "tile", "count", "preview_p50_ms", "preview_p95_ms",
                         "detail_p50_ms", "detail_p95_ms", "tile_hits", "image_hits"])
        for (case, side), rows in groups.items():
            values = []
            for key in ("preview_us", "detail_us"):
                ordered = sorted(int(r[key]) for r in rows)
                values += [ordered[math.ceil(q * len(rows)) - 1] / 1000 for q in (0.50, 0.95)]
            values += [sum(int(r[key]) for r in rows) for key in ("tile_hits", "image_hits")]
            writer.writerow([case, side, len(rows), *values])


if __name__ == "__main__":
    main()
