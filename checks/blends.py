"""Contrasta tres modos de fusión en una cuadrícula RGB con Poppler y Ghostscript."""
from pathlib import Path
import subprocess
import sys
import tempfile

import numpy as np
from PIL import Image

MODES = ("SoftLight", "ColorDodge", "ColorBurn")


def grid(path):
    resources = " ".join(f"/M{i} << /BM /{mode} >>" for i, mode in enumerate(MODES))
    marks = []
    for i, mode in enumerate(MODES):
        for x in range(16):
            for y in range(16):
                rect = f"{(16*i + x)*4} {y*4} 4 4 re f"
                a, b = x / 15, y / 15
                marks.append(f"q {a:.6f} 0 {1-a:.6f} rg {rect} /M{i} gs "
                             f"{b:.6f} 0 {1-b:.6f} rg {rect} Q")
    ops = "\n".join(marks)
    objects = ["<< /Type /Catalog /Pages 2 0 R >>",
               "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
               "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 192 64] "
               f"/Resources << /ExtGState << {resources} >> >> /Contents 4 0 R >>",
               f"<< /Length {len(ops)} >>\nstream\n{ops}\nendstream"]
    data = "%PDF-1.7\n"
    xref = "xref\n0 5\n0000000000 65535 f \n"
    for n, obj in enumerate(objects, 1):
        xref += f"{len(data):010d} 00000 n \n"
        data += f"{n} 0 obj\n{obj}\nendobj\n"
    data += f"{xref}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{len(data)}\n%%EOF\n"
    path.write_bytes(data.encode("ascii"))


def check(binary, folder):
    pdf = folder / "modes.pdf"
    grid(pdf)
    subprocess.run([binary, pdf, "192", folder / "result", "1"], check=True)
    subprocess.run(["pdftoppm", "-singlefile", "-r", "72", pdf, folder / "poppler"], check=True)
    subprocess.run(["gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw", "-r72",
                    "-sOutputFile=" + str(folder / "gs.ppm"), pdf], check=True)

    def cells(stem):
        with Image.open(folder / (stem + ".ppm")) as img:
            if img.size != (192, 64):
                raise ValueError(stem)
            return np.asarray(img, dtype=np.int16)[2::4, 2::4]

    actual = cells("result_p1")
    refs = {name: cells(name) for name in ("gs", "poppler")}
    for i, mode in enumerate(MODES):
        region = np.s_[:, 16*i:16*(i+1)]
        errors = {name: np.abs(actual[region]-img[region]) for name, img in refs.items()}
        for name, delta in errors.items():
            print(name, mode, "máximo", delta.max(), "media", round(delta.mean(), 4))
        # En las combinaciones negro/blanco de Dodge y Burn los lectores
        # pueden elegir valores opuestos. Verificar de forma independiente
        # que Ghostscript coincide en toda la cuadrícula, también ahí.
        if errors["gs"].max() > 2:
            raise ValueError(f"Ghostscript y Centollo difieren en {mode}")
        extremes = {"ColorDodge": {(0, 0, 0), (15, 15, 2)},
                    "ColorBurn": {(0, 0, 2), (15, 15, 0)}}
        for cell in map(tuple, np.argwhere(errors["poppler"] > 2)):
            if cell not in extremes.get(mode, ()) or errors["poppler"][cell] != 255:
                raise ValueError(f"Poppler y Centollo difieren en {mode} {cell}")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        check(Path(sys.argv[1]).resolve(), Path(work))
