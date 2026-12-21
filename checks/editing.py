"""Verifica ediciones de contenido con QPDF, Poppler y Ghostscript en un PDF sintético."""
import argparse
from pathlib import Path
import subprocess
import tempfile

import pikepdf as q
from PIL import Image, ImageChops, ImageDraw


def fixture(path, packed):
    with q.Pdf.new() as pdf:
        pdf.docinfo.Title = "Centollo | Edición de objetos"
        font = pdf.make_indirect(q.Dictionary(Type=q.Name.Font, Subtype=q.Name.Type1,
                                               BaseFont=q.Name("/Helvetica-Bold"),
                                               Encoding=q.Name.WinAnsiEncoding))
        picture = pdf.make_stream(bytes([242, 98, 36, 255, 164, 47]))
        picture.update(q.Dictionary(Type=q.Name.XObject, Subtype=q.Name.Image, Width=2, Height=1,
                                    ColorSpace=q.Name.DeviceRGB, BitsPerComponent=8))
        resources = pdf.make_indirect(q.Dictionary(Font=q.Dictionary(B=font),
                                                   XObject=q.Dictionary(Photo=picture)))
        content = pdf.make_stream(b"""
            0.96 0.97 0.99 rg 0 0 420 228 re f
            0.08 0.13 0.22 rg 0 178 420 50 re f
            1 g BT /B 23 Tf 24 195 Td (Borrador) Tj ET
            1 g 22 32 180 128 re f 218 32 180 128 re f
            q 80 0 0 40 72 88 cm /Photo Do Q
            q 80 0 0 40 268 88 cm /Photo Do Q
            0.21 0.27 0.39 rg BT /B 11 Tf 60 49 Td (Primera imagen) Tj ET
            BT /B 11 Tf 250 49 Td (Segunda imagen) Tj ET
        """)
        for _ in range(2):
            page = pdf.add_blank_page(page_size=(420, 228))
            page.Resources = resources
            page.Contents = content
            note = q.Dictionary(Type=q.Name.Annot, Subtype=q.Name.Text, Rect=[364, 192, 382, 210],
                                Contents="Revisar", P=page.obj, T="Centollo", F=4)
            page.Annots = [pdf.make_indirect(note)]
        mode = q.ObjectStreamMode.generate if packed else q.ObjectStreamMode.disable
        pdf.save(path, object_stream_mode=mode)


def render(path, reader, page):
    out = path.with_suffix(".ppm")
    if reader == "poppler":
        command = ["pdftoppm", "-r", "72", "-f", str(page), "-l", str(page),
                   "-singlefile", path, out.with_suffix("")]
    else:
        command = ["gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw", "-r72",
                   f"-dFirstPage={page}", f"-dLastPage={page}", f"-sOutputFile={out}", path]
    result = subprocess.run(command, capture_output=True, check=True, timeout=30)
    assert not result.stderr and not result.stdout, (command, result.stderr, result.stdout)
    with Image.open(out) as image:
        pixels = image.copy()
    out.unlink()
    return pixels


def check(binary, work, packed):
    src = work / "original.pdf"
    edited = work / "editado.pdf"
    shared = work / "compartido.pdf"
    fixture(src, packed)
    original = src.read_bytes()
    rgba = work / "pixels.rgba"
    rgba.write_bytes(bytes([36, 102, 220, 255, 36, 102, 220, 128]))
    mode = "incremental" if packed else "full"
    subprocess.run([binary, src, "1", edited, mode, "--text", "0", "Revisado",
                    "--transform", "1", "12", "0", "0.8", "1", "90",
                    "--rgba", "1", "2", "1", rgba, "--note", "0", "Aprobado (1) ✓",
                    "--move-annotation", "0", "-24", "0"], check=True)
    subprocess.run([binary, src, "1", shared, mode, "--shared-rgba", "1", "2", "1", rgba],
                   check=True)
    assert src.read_bytes() == original
    for target in [edited, shared]:
        assert target.read_bytes().startswith(original) == packed
        with q.open(target, attempt_recovery=False) as doc:
            assert not doc.check_pdf_syntax()
            assert len(doc.pages) == 2 and doc.docinfo.Title == "Centollo | Edición de objetos"
            first, second = doc.pages
            if target == edited:
                assert first.Contents.objgen != second.Contents.objgen
                assert str(first.Annots[0].Contents) == "Aprobado (1) ✓"
                assert list(first.Annots[0].Rect) == [340, 192, 358, 210]
                assert str(second.Annots[0].Contents) == "Revisar"
            else:
                assert first.Contents.objgen == second.Contents.objgen
                assert "/SMask" in first.Resources.XObject.Photo
    for n, title in [(1, "Revisado"), (2, "Borrador")]:
        result = subprocess.run(["pdftotext", "-f", str(n), "-l", str(n), edited, "-"],
                                check=True, capture_output=True)
        assert title in result.stdout.decode("utf-8")
    for reader in ["poppler", "gs"]:
        before = render(src, reader, 1)
        after = render(edited, reader, 1)
        assert before.size == after.size == (420, 228)
        changes = ImageChops.difference(before, after)
        outside = changes.copy()
        for region in [(8, 8, 161, 41), (315, 0, 410, 48), (66, 81, 160, 159)]:
            if region[0] != 315:
                assert changes.crop(region).getbbox() is not None, (reader, region)
            ImageDraw.Draw(outside).rectangle(region, fill="black")
        assert outside.getbbox() is None, (reader, outside.getbbox())
        assert after.getpixel((85, 112)) == (255, 255, 255)
        assert after.getpixel((120, 106)) == (36, 102, 220)
        assert after.getpixel((120, 138))[0] in (145, 146)
        assert after.getpixel((280, 110)) == (242, 98, 36)
        assert render(src, reader, 2).tobytes() == render(edited, reader, 2).tobytes()
        for n in [1, 2]:
            both = render(shared, reader, n)
            assert both.getpixel((85, 112)) == both.getpixel((280, 110)) == (36, 102, 220)
    print("OK", mode, "QPDF, Poppler, Ghostscript")


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, timeout=180).stdout


def selected(binary, path, page):
    lines = run(binary, path, str(page)).splitlines()
    return [line.partition(b" ")[2] for line in lines if line[:1].isdigit()]


def pixels(path, page):
    return run("pdftoppm", "-scale-to", "448", "-singlefile", "-f", str(page), "-l", str(page), path)


def verify_corpus(binary, paths):
    """Prueba una eliminación por página sin escribir en el directorio de los originales."""
    from collections import Counter
    counts = Counter()
    for i, path in enumerate(paths, start=1):
        try:
            src = q.open(path, attempt_recovery=False)
        except q.PdfError:
            with q.open(path):
                print(i, "Excluido por recuperación")
            continue
        with src:
            if src.is_encrypted:
                print(i, "Excluido por cifrado")
                continue
            total = len(src.pages)
        counts["documentos"] += 1
        for n in range(1, total + 1):
            before = selected(binary, path, n)
            counts["páginas"] += 1
            images = [j for j, line in enumerate(before) if b"] Image {" in line]
            counts["imágenes"] += len(images)
            counts["fragmentos"] += len(before) - len(images)
            if not before:
                continue
            index = images[0] if images else 0
            mode = "full" if n % 2 == 0 else "incremental"
            with tempfile.TemporaryDirectory() as work:
                copy = Path(work) / "copy.pdf"
                run(binary, path, str(n), copy, mode, "--remove", str(index))
                with q.open(copy, attempt_recovery=False) as doc:
                    assert len(doc.pages) == total
                    assert not doc.check_pdf_syntax(), (i, n)
                del before[index]
                assert selected(binary, copy, n) == before, (i, n)
                counts[mode] += 1
                counts["imagen eliminada" if images else "texto eliminado"] += 1
                if pixels(path, n) == pixels(copy, n):
                    print(i, n, "Sin diferencia visible a 448 píxeles", flush=True)
                else:
                    counts["cambio visible"] += 1
                if total > 1:
                    other = n + 1 if n < total else n - 1
                    assert pixels(path, other) == pixels(copy, other), (i, n, other)
                    counts["vecina idéntica"] += 1
        print(i, "OK", total, flush=True)
    print(dict(counts))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--corpus", type=Path, help="Fichero UTF-8 con una ruta local por línea")
    args = parser.parse_args()
    for packed in [False, True]:
        with tempfile.TemporaryDirectory() as work:
            check(args.binary.resolve(), Path(work), packed)
    if args.corpus:
        paths = args.corpus.read_text(encoding="utf-8").splitlines()
        verify_corpus(args.binary.resolve(), [Path(p).resolve() for p in paths if p])
