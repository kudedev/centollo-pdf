"""Ejecución y comparación de páginas en las pruebas externas de escritura."""
from pathlib import Path
import subprocess
import tempfile

from PIL import Image


def run(*cmd, timeout=300, success=True):
    """Devuelve la salida del proceso. Algunos casos esperan un rechazo explícito."""
    result = subprocess.run(cmd, capture_output=True, timeout=timeout)
    if (result.returncode == 0) != success or result.returncode < 0:
        raise RuntimeError(f"{cmd[0]} ({result.returncode}) {result.stderr.decode(errors='replace')}")
    return result.stdout


def render(doc, directory, engine, *, dpi=72, crop=False):
    """Dibuja todas las páginas sin mezclar los archivos de distintas ejecuciones."""
    with tempfile.TemporaryDirectory(dir=directory) as work:
        prefix = Path(work) / "p"
        if engine == "gs":
            options = ["-dUseCropBox"] if crop else []
            run("gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw", f"-r{dpi}",
                *options, f"-sOutputFile={prefix}-%d.ppm", doc)
        elif engine == "poppler":
            options = ["-cropbox"] if crop else []
            run("pdftoppm", *options, "-r", str(dpi), doc, prefix)
        else:
            raise ValueError(engine)
        pages = []
        for path in sorted(Path(work).glob("p-*.ppm"), key=lambda p: int(p.stem[2:])):
            with Image.open(path) as image:
                pages.append(image.copy())
        assert pages, (engine, doc)
        return pages


def compare(folder, source, outputs):
    """Contrasta las dimensiones y los píxeles de cada página en ambos lectores."""
    def pixels(doc, engine):
        return [(page.size, page.tobytes()) for page in render(doc, folder, engine, dpi=96)]

    for engine in ("poppler", "gs"):
        expected = pixels(source, engine)
        for out in outputs:
            assert pixels(out, engine) == expected, (engine, out.name)
