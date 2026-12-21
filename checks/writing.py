"""Verificación externa opcional del ejemplo save_copy con QPDF, Poppler y Ghostscript."""
from pathlib import Path
import subprocess
import sys
import tempfile

import pikepdf as q
from PIL import Image


def fixture(path, packed):
    with q.Pdf.new() as pdf:
        page = pdf.add_blank_page(page_size=(220, 160))
        pdf.docinfo.Title = "Copia de prueba"
        page.Contents = pdf.make_stream(b"0 0 0.9 rg 192 12 10 10 re f\n")
        font = pdf.make_indirect(q.Dictionary(Type=q.Name.Font, Subtype=q.Name.Type1,
                                               BaseFont=q.Name.Helvetica))
        fields = q.Array()
        for y, params in [
            (128, dict(FT=q.Name.Btn, T="Activo", V=q.Name.Off, AS=q.Name.Off)),
            (92, dict(FT=q.Name.Tx, T="Nombre", V="Ana")),
            (54, dict(FT=q.Name.Ch, T="Color", Ff=131072, V="g", I=[0],
                      Opt=[["g", "Verde"], ["b", "Azul"]])),
        ]:
            width = 20 if params["FT"] == q.Name.Btn else 88
            fields.append(pdf.make_indirect(q.Dictionary(
                Type=q.Name.Annot, Subtype=q.Name.Widget, F=4, Rect=[112, y, 112 + width, y + 20],
                P=page.obj, **params)))
        page.Annots = fields
        resources = q.Dictionary(Font=q.Dictionary(Helv=font))
        pdf.Root.AcroForm = pdf.make_indirect(q.Dictionary(
            Fields=fields, DA="/Helv 12 Tf 0 g", DR=resources, NeedAppearances=True))
        mode = q.ObjectStreamMode.generate if packed else q.ObjectStreamMode.disable
        pdf.save(path, object_stream_mode=mode)


def render(path):
    prefix = path.parent / "poppler"
    gs = path.parent / "gs.ppm"
    for cmd, output in [
        (["pdftoppm", "-r", "72", "-singlefile", path, prefix], prefix.with_suffix(".ppm")),
        (["gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw", "-r72",
          f"-sOutputFile={gs}", path], gs),
    ]:
        result = subprocess.run(cmd, check=True, capture_output=True)
        assert not result.stderr and not result.stdout, (result.stderr + result.stdout)[:420]
        with Image.open(output) as image:
            assert image.size == (220, 160)
            for x, y, expected in [
                (20, 40, (255, 0, 0)), (40, 40, (255, 255, 255)),
                (20, 60, (127, 255, 127)), (40, 60, (0, 0, 255)),
                (196, 142, (0, 0, 230)), (30, 14, (255, 190, 0)), (30, 90, (255, 190, 0)),
            ]:
                actual = image.getpixel((x, y))
                assert max(abs(a - b) for a, b in zip(actual, expected)) < 5, (
                    path, cmd[0], x, y, actual)
            for box in [(112, 12, 132, 32), (112, 48, 200, 68), (112, 86, 200, 106),
                        (10, 110, 100, 132)]:
                assert image.crop(box).convert("L").getextrema()[0] < 160, (path, cmd[0], box)


def check(exe, directory, packed):
    source = directory / "source.pdf"
    fixture(source, packed)
    original = source.read_bytes()
    with q.Pdf.open(source, attempt_recovery=False) as pdf:
        file_id = bytes(pdf.trailer.ID[0])
        revision = bytes(pdf.trailer.ID[1])
    for step, mode in enumerate(["incremental", "incremental", "full"]):
        output = directory / f"step-{step}.pdf"
        value = f"José ({step})"
        args = ["--demo", "--choice", "2", "b", "--check", "0"] if not step else []
        subprocess.run([exe, source, output, mode, *args, "--text", "1", value], check=True)
        assert source.read_bytes() == original
        with q.Pdf.open(output, attempt_recovery=False) as pdf:
            warnings = pdf.check_pdf_syntax()
            assert not warnings, warnings
            assert bytes(pdf.trailer.ID[0]) == file_id
            assert bytes(pdf.trailer.ID[1]) != revision
            revision = bytes(pdf.trailer.ID[1])
            assert (pdf.trailer.get("/Type") == q.Name.XRef) == (packed and mode == "incremental")
            assert pdf.docinfo.Title == "Copia de prueba"
            assert ("/Prev" in pdf.trailer) == (mode == "incremental")
            if mode == "incremental":
                assert output.read_bytes().startswith(original)
            fields = pdf.Root.AcroForm.Fields
            assert len(fields) == 3 and all("/N" in f.AP for f in fields)
            assert fields[0].V == fields[0].AS != q.Name.Off
            assert str(fields[1].V) == value
            assert str(fields[2].V) == "b" and list(fields[2].I) == [1]
            annotations = pdf.pages[0].Annots
            assert len(annotations) == 7
            assert str(annotations[4].Contents) == "Revisión (1) 文"
        render(output)
        source = output
        original = output.read_bytes()


def failed_saves(exe, directory):
    """Fuerza fallos del sistema de archivos en un proceso hijo de Linux."""
    import errno
    import os
    import resource
    import signal

    def restrict_size():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (128, 128))

    src = directory / "input.pdf"
    fixture(src, False)
    original = src.read_bytes()
    target = directory / "dest"
    target.mkdir()

    def attempt(expected, before=None):
        result = subprocess.run([exe, src, target / "copy.pdf", "full", "--demo"],
                                preexec_fn=before, capture_output=True, timeout=30)
        assert result.returncode > 0 and f"code: {expected},".encode() in result.stderr, result
        assert src.read_bytes() == original and not list(target.iterdir())

    attempt(errno.EFBIG, restrict_size)
    print("OK límite de archivo")
    if os.geteuid() != 0:
        target.chmod(0o500)
        try:
            attempt(errno.EACCES)
        finally:
            target.chmod(0o700)
        print("OK directorio sin permiso de escritura")


def outline(pdf):
    """Geometría de cada página y referencias de las anotaciones, incluidos enlaces."""
    return [(list(p.mediabox), list(p.cropbox), p.get("/Rotate", 0),
             [(a.objgen, str(a.get("/Subtype"))) for a in p.get("/Annots", [])])
            for p in pdf.pages]


def compare_corpus(exe, paths):
    passed = pages = rejected = 0
    for i, path in enumerate(paths, 1):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            output = root / "copy.pdf"
            result = subprocess.run([exe, path, output, "full"], capture_output=True, timeout=300)
            if result.returncode:
                error = result.stderr.decode("utf-8", "replace").strip()
                if error not in ('Error: Unsupported("escritura de PDF cifrado")',
                                 'Error: Unsupported("escritura tras reparación")'):
                    raise RuntimeError(f"Documento {i}, {error}")
                assert not output.exists()
                print(i, "Excluido", error, flush=True)
                rejected += 1
                continue
            with q.Pdf.open(path) as src, q.Pdf.open(output, attempt_recovery=False) as dst:
                warnings = dst.check_pdf_syntax()
                assert not warnings, warnings[:1]
                assert outline(src) == outline(dst), i
                count = len(src.pages)
            texts = []
            for name, file in [("before", path), ("after", output)]:
                text = subprocess.run(["pdftotext", "-layout", file, "-"], check=True,
                                      capture_output=True, timeout=300)
                texts.append(text.stdout)
                subprocess.run(["pdftoppm", "-scale-to", "448", file, root / name],
                               check=True, capture_output=True, timeout=300)
            assert texts[0] == texts[1], i
            original = sorted(root.glob("before-*.ppm"))
            saved = sorted(root.glob("after-*.ppm"))
            assert len(original) == len(saved) == count, i
            for a, b in zip(original, saved):
                assert a.read_bytes() == b.read_bytes(), (i, a.name)
            print(i, "OK", count, flush=True)
            passed += 1
            pages += count
    print(f"{passed} documentos, {pages} páginas idénticas, {rejected} excluidos")


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--corpus", type=Path, help="Fichero UTF-8 con una ruta local por línea")
    args = parser.parse_args()
    binary = args.binary.resolve()
    for packed in [False, True]:
        with tempfile.TemporaryDirectory() as work:
            check(binary, Path(work), packed)
        print("OK", "objetos comprimidos" if packed else "tabla clásica")
    if sys.platform == "linux":
        with tempfile.TemporaryDirectory() as work:
            failed_saves(binary, Path(work))
    if args.corpus:
        paths = args.corpus.read_text(encoding="utf-8").splitlines()
        compare_corpus(binary, [Path(p).resolve() for p in paths if p])
