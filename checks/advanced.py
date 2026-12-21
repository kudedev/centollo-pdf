"""Contrasta contenido, compresión y OCR con QPDF, Poppler y Ghostscript."""
import argparse
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zlib

import pikepdf as q
from PIL import Image, ImageDraw, ImageFont

ASSETS = Path(__file__).resolve().parents[1] / "assets" / "liberation"


def run(*cmd):
    result = subprocess.run(cmd, capture_output=True, timeout=300)
    if result.returncode:
        raise RuntimeError(f"{cmd[0]} ({result.returncode}) {result.stderr.decode(errors='replace')}")
    return result.stdout


def scan(path, copies):
    # Dos XObjects con identificadores distintos aunque se repitan los bytes.
    image = Image.new("RGB", (1480, 1920), "white")
    canvas = ImageDraw.Draw(image)
    navy = (23, 45, 70)
    orange = (231, 82, 27)

    def label(y, text, size, color=navy, weight="Regular"):
        font = ImageFont.truetype(str(ASSETS / f"LiberationSans-{weight}.ttf"), size)
        canvas.text((110, y), text, font=font, fill=color)

    canvas.rectangle((0, 0, 1480, 330), fill=navy)
    canvas.rectangle((0, 330, 1480, 342), fill=orange)
    label(66, "CENTOLLO     /     ARCHIVO", 36, (255, 195, 135), "Bold")
    label(154, "Informe de lectura", 92, "white", "Bold")
    label(470, "Documentos digitalizados", 66, navy, "Bold")
    label(610, "Una página escaneada contiene una imagen.", 50)
    label(702, "El reconocimiento permite buscar palabras", 50)
    label(794, "y seleccionar el texto de cada línea.", 50)
    canvas.line((110, 982, 1370, 982), fill=(195, 210, 218), width=4)
    label(1080, "Ficha de archivo", 60, navy, "Bold")
    label(1220, "Referencia 2026", 48)
    label(1310, "Idioma español", 48)
    label(1400, "Archivo digital", 48)
    canvas.line((110, 1700, 1370, 1700), fill=orange, width=5)
    label(1755, "Lectura de documentos PDF", 39)

    with q.new() as doc:
        raw = image.tobytes()
        for i in range(copies):
            page = doc.add_blank_page(page_size=(592, 768))
            data = zlib.compress(raw, 1) if i == 2 else raw
            obj = doc.make_stream(data)
            obj.update(q.Dictionary(Type=q.Name.XObject, Subtype=q.Name.Image, Width=image.width,
                                    Height=image.height, ColorSpace=q.Name.DeviceRGB, BitsPerComponent=8))
            if i == 2:
                obj.Filter = q.Name.FlateDecode
            page.Resources = q.Dictionary(XObject=q.Dictionary(Scan=obj))
            page.Contents = doc.make_stream(b"q 592 0 0 768 0 0 cm /Scan Do Q\n")
        doc.docinfo["/Producer"] = "Prueba de archivo"
        doc.save(path, compress_streams=False, stream_decode_level=q.StreamDecodeLevel.none)


def pixels(folder, source, reader):
    with tempfile.TemporaryDirectory(dir=folder) as temp:
        dest = Path(temp)
        if reader == "Poppler":
            run("pdftoppm", "-r", "96", source, dest / "p")
        else:
            run("gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw", "-r96",
                f"-sOutputFile={dest}/p-%d.ppm", source)
        result = []
        for p in sorted(dest.glob("*.ppm")):
            with Image.open(p) as im:
                result.append((im.size, im.tobytes()))
        assert result
        return result


def compare(folder, source, outputs):
    for reader in ["Poppler", "Ghostscript"]:
        expected = pixels(folder, source, reader)
        for out in outputs:
            assert pixels(folder, out, reader) == expected, (reader, out.name)


def verify(binary, folder, recognize):
    source, small, ocr, demo, template, result = [
        folder / (f + ".pdf") for f in ("escaneado", "optimizado", "buscable", "vectorial", "plantilla", "formulario")]
    scan(source, 3)
    skipped = folder / "omitido.pdf"
    run(binary, source, skipped, "--only-smaller")
    assert skipped.stat().st_size < source.stat().st_size
    run(binary, source, small, "--verify", "--set", "Title", "Prueba de archivo", "--set", "Author", "María Pérez")
    assert small.stat().st_size * 3 < source.stat().st_size
    with q.open(small, attempt_recovery=False) as doc:
        assert not doc.check_pdf_syntax()
        assert len(doc.pages) == 3
        assert len({p.Resources.XObject.Scan.objgen for p in doc.pages}) == 1
        assert str(doc.docinfo["/Author"]) == "María Pérez"
        assert str(doc.docinfo["/Producer"]) == "Prueba de archivo"
        with doc.open_metadata(set_pikepdf_as_editor=False) as meta:
            assert meta["dc:title"] == "Prueba de archivo" and meta["dc:creator"] == ["María Pérez"]
    print(f"Escaneado, {source.stat().st_size} a {small.stat().st_size} bytes", flush=True)
    outputs = [small]
    if recognize:
        run(binary, small, ocr, "--recognize", "1", "spa", "--verify")
        with q.open(ocr, attempt_recovery=False) as doc:
            assert not doc.check_pdf_syntax()
        text = run("pdftotext", "-f", "1", "-l", "1", "-layout", ocr, "-").decode()
        for phrase in ("Informe de lectura", "Referencia 2026", "Idioma español"):
            assert phrase in " ".join(text.split()), text
        assert not run("pdftotext", "-f", "2", "-l", "3", ocr, "-").strip()
        boxes = ET.fromstring(run("pdftotext", "-f", "1", "-l", "1", "-bbox", ocr, "-"))
        title = next(n for n in boxes.iter() if n.tag.endswith("word") and n.text == "Informe")
        # La caja de selección debe seguir la tinta de la palabra en el escaneo.
        for key, expected in zip(("xMin", "yMin", "xMax", "yMax"), (46, 68, 178, 96)):
            assert abs(float(title.attrib[key]) - expected) < 6, title.attrib
        outputs.append(ocr)
        print(f"OCR español, {len(text.split())} palabras extraídas por Poppler", flush=True)
    compare(folder, source, outputs)
    print("OK píxeles idénticos en Poppler y Ghostscript", flush=True)

    run(binary, "--demo", demo)
    assert "Escritura nativa de PDF" in run("pdftotext", demo, "-").decode()
    with q.open(demo, attempt_recovery=False) as doc:
        assert not doc.check_pdf_syntax()
        link = doc.pages[0].Annots[0]
        assert link.Subtype == q.Name.Link and link.Dest[0].objgen == doc.pages[0].objgen
    run(binary.with_name("form_package" + binary.suffix), "demo", template)
    run(binary, template, result, "--set", "Subject", "Inscripción", "--verify")
    with q.open(result, attempt_recovery=False) as doc, q.open(template) as base:
        assert not doc.check_pdf_syntax()
        assert [f.T for f in doc.Root.AcroForm.Fields] == [f.T for f in base.Root.AcroForm.Fields]
        assert doc.attachments["guía.txt"].get_file().read_bytes() == base.attachments["guía.txt"].get_file().read_bytes()
    compare(folder, template, [result])
    print("OK texto, enlaces, formularios y adjuntos")


def corpus(binary, paths):
    """Una ruta local por línea. Los resultados solo identifican la posición."""
    totals = [0, 0, 0]
    pages = smaller = accepted = excluded = 0
    print("id páginas original completa optimizada")
    for idx, source in enumerate(paths, 1):
        try:
            pdf = q.open(source, attempt_recovery=False)
        except q.PdfError:
            with q.open(source):
                excluded += 1
            print(idx, "requiere reparación", flush=True)
            continue
        with pdf:
            if pdf.is_encrypted:
                excluded += 1
                print(idx, "cifrado", flush=True)
                continue
            count = len(pdf.pages)
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            full = folder / "completa.pdf"
            out = folder / "optimizada.pdf"
            run(binary, source, full, "--full")
            run(binary, source, out)
            with q.open(out, attempt_recovery=False) as copy:
                assert not copy.check_pdf_syntax() and len(copy.pages) == count, idx
            assert run("pdftotext", "-layout", source, "-") == run("pdftotext", "-layout", out, "-"), idx
            for doc, prefix in ((source, "a"), (out, "b")):
                run("pdftoppm", "-scale-to", "448", doc, folder / prefix)
            a, b = [sorted(folder.glob(f"{prefix}-*.ppm")) for prefix in ("a", "b")]
            assert len(a) == len(b) == count, idx
            for n, (left, right) in enumerate(zip(a, b), 1):
                assert left.read_bytes() == right.read_bytes(), (idx, n)
            sizes = [p.stat().st_size for p in (source, full, out)]
            totals = [v + size for v, size in zip(totals, sizes)]
            pages += count
            accepted += 1
            smaller += sizes[2] < sizes[0]
            print(idx, count, *sizes, flush=True)
    print(f"{accepted} documentos, {pages} páginas idénticas, {excluded} excluidos, {smaller} reducidos")
    print("Bytes", *totals)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--recognize", action="store_true", help="Usar Tesseract con el modelo spa instalado")
    parser.add_argument("--corpus", type=Path, help="Fichero UTF-8 con rutas locales")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        verify(args.binary.resolve(), Path(work), args.recognize)
    if args.corpus:
        rows = args.corpus.read_text(encoding="utf-8").splitlines()
        corpus(args.binary.resolve(), [Path(line).resolve() for line in rows if line])
