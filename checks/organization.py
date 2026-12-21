"""Contrasta páginas reorganizadas con QPDF, Poppler y Ghostscript."""
import argparse
from pathlib import Path
import subprocess
import tempfile

import pikepdf as q
from PIL import Image


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, timeout=300).stdout


def fixture(path, imported):
    with q.new() as pdf:
        font = pdf.make_indirect(q.Dictionary(Type=q.Name.Font, Subtype=q.Name.Type1,
                                               BaseFont=q.Name("/Helvetica-Bold"),
                                               Encoding=q.Name.WinAnsiEncoding))
        color = b"\x1c\x78\xb7" if imported else b"\xf1\x63\x2c"
        icon = pdf.make_stream(color)
        icon.update(q.Dictionary(Type=q.Name.XObject, Subtype=q.Name.Image, Width=1, Height=1,
                                 ColorSpace=q.Name.DeviceRGB, BitsPerComponent=8))
        resources = pdf.make_indirect(q.Dictionary(Font=q.Dictionary(B=font),
                                                   XObject=q.Dictionary(Bar=icon)))
        prefix = "B" if imported else "A"
        pdf.docinfo.Title = "Centollo | Documento " + prefix
        for n, title in enumerate(["Inicio", "Detalle"], 1):
            page = pdf.add_blank_page(page_size=(420, 230))
            page.Resources = resources
            page.Contents = pdf.make_stream(f"""
                0.96 0.97 0.99 rg 0 0 420 230 re f
                0.08 0.13 0.22 rg 0 170 420 60 re f
                q 420 0 0 5 0 165 cm /Bar Do Q
                1 g BT /B 22 Tf 24 193 Td (Documento {prefix}) Tj ET
                1 g 22 22 376 119 re f
                0.08 0.13 0.22 rg BT /B 30 Tf 42 86 Td ({title}) Tj ET
                0.30 0.38 0.52 rg BT /B 12 Tf 42 53 Td (Hoja {prefix}-{n}) Tj ET
                q 10 0 0 46 360 70 cm /Bar Do Q
            """.encode("ascii"))
        a, b = pdf.pages
        link = pdf.make_indirect(q.Dictionary(Type=q.Name.Annot, Subtype=q.Name.Link,
                                Rect=[35, 75, 171, 120], Border=[0, 0, 0], P=a.obj,
                                A=q.Dictionary(S=q.Name.GoTo, D="detalle")))
        widget = pdf.make_indirect(q.Dictionary(Type=q.Name.Annot, Subtype=q.Name.Widget,
                                  Rect=[320, 44, 342, 66], P=b.obj, FT=q.Name.Btn,
                                  T="Visto", F=4, V=q.Name.Off, AS=q.Name.Off))
        a.Annots = [link]
        b.Annots = [widget]
        pdf.Root.AcroForm = q.Dictionary(Fields=[widget], NeedAppearances=True)
        pdf.Root.PageLabels = q.Dictionary(Nums=[0, q.Dictionary(P=prefix + "-", S=q.Name.D)])
        pdf.Root.Names = q.Dictionary(Dests=q.Dictionary(Names=["detalle", [b.obj, q.Name.Fit]]))
        pdf.Root.OpenAction = [b.obj, q.Name.Fit]
        with pdf.open_outline() as outline:
            outline.root.append(q.OutlineItem("Inicio " + prefix, 0))
            outline.root.append(q.OutlineItem("Detalle " + prefix, 1))
        mode = q.ObjectStreamMode.generate if imported else q.ObjectStreamMode.disable
        pdf.save(path, object_stream_mode=mode)


def render(doc, directory, engine):
    prefix = directory / engine
    if engine == "gs":
        run("gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=ppmraw", "-r72", "-dUseCropBox",
            f"-sOutputFile={prefix}-%d.ppm", doc)
    else:
        run("pdftoppm", "-cropbox", "-r", "72", doc, prefix)
    result = []
    for path in sorted(directory.glob(engine + "-*.ppm")):
        with Image.open(path) as im:
            result.append(im.copy())
        path.unlink()
    return result


def demo(binary, work):
    a, b, merged, single, cropped = [work / f"{n}.pdf" for n in
                                     ("original", "anexo", "combinado", "extraido", "recorte")]
    fixture(a, False)
    fixture(b, True)
    originals = [p.read_bytes() for p in (a, b)]
    # A2, A1, B1, B2, B2. El último control tiene que ser independiente.
    run(binary, a, merged, "--move", "2", "1", "--append", b, "--duplicate", "4")
    run(binary, merged, single, "--select", "3,2")
    run(binary, a, cropped, "--remove", "2", "--rotate", "1", "90",
        "--crop", "1", "10", "20", "210", "380", "--blank", "2", "100", "160")
    assert [p.read_bytes() for p in (a, b)] == originals
    for p in (merged, single, cropped):
        with q.open(p, attempt_recovery=False) as doc:
            assert not doc.check_pdf_syntax()
            assert "/Prev" not in doc.trailer
            assert len({p.objgen for p in doc.pages}) == len(doc.pages)
            if p == merged:
                assert len(doc.pages) == 5
                assert [p.label for p in doc.pages] == ["A-2", "A-1", "B-1", "B-2", "B-2"]
                assert doc.Root.OpenAction[0].objgen == doc.pages[0].objgen
                links = doc.Root.Names.Dests.Names
                names = {str(links[i]): links[i + 1][0].objgen for i in range(0, len(links), 2)}
                for start, end in [(1, 0), (2, 3)]:
                    name = str(doc.pages[start].Annots[0].A.D)
                    assert names[name] == doc.pages[end].objgen
                fields = doc.Root.AcroForm.Fields
                assert sorted(str(f.T) for f in fields) == ["Visto", "Visto_2", "Visto_3"]
                for i in (0, 3, 4):
                    assert doc.pages[i].Annots[0].P.objgen == doc.pages[i].objgen
                with doc.open_outline() as outline:
                    assert [item.destination[0].objgen for item in outline.root] == [
                        doc.pages[i].objgen for i in (1, 0, 2, 3)]
                assert doc.pages[2].Resources.XObject.Bar.objgen == doc.pages[4].Resources.XObject.Bar.objgen
            else:
                assert len(doc.pages) == 2 and "/AcroForm" not in doc.Root
                assert all(not p.get("/Annots") for p in doc.pages)
                assert "/OpenAction" not in doc.Root
    # Construir una referencia independiente en coordenadas PDF.
    reference_crop = work / "referencia.pdf"
    with q.open(a) as doc:
        page = doc.pages[0]
        page.Rotate = 90
        page.CropBox = [20, 10, 400, 220]
        del page.Annots
        doc.save(reference_crop)
    for engine in ("poppler", "gs"):
        first = render(a, work, engine)
        second = render(b, work, engine)
        expected = [first[1], first[0], second[0], second[1], second[1]]
        actual = render(merged, work, engine)
        assert len(actual) == 5
        for n, (image, reference) in enumerate(zip(actual, expected)):
            assert image.tobytes() == reference.tobytes(), (engine, n)
        subset = render(single, work, engine)
        assert [p.tobytes() for p in subset] == [p.tobytes() for p in (second[0], first[0])]
        rotated, blank = render(cropped, work, engine)
        reference = render(reference_crop, work, engine)[0]
        assert rotated.size == reference.size == (210, 380)
        assert rotated.tobytes() == reference.tobytes(), engine
        assert blank.size == (100, 160) and blank.getextrema() == ((255, 255),) * 3
    reference_crop.unlink()
    print("OK combinación, extracción, destinos, etiquetas, formularios, giro y recorte")


def verify_corpus(binary, paths):
    documents = pages = excluded = 0
    for i, source in enumerate(paths, 1):
        try:
            original = q.open(source, attempt_recovery=False)
        except q.PdfError:
            with q.open(source):
                excluded += 1
            continue
        with original:
            if original.is_encrypted:
                excluded += 1
                continue
            count = len(original.pages)
            labels = [p.label for p in original.pages] if "/PageLabels" in original.Root else []
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            result = folder / "out.pdf"
            order = ",".join(map(str, range(count, 0, -1)))
            run(binary, source, result, "--select", order)
            with q.open(result, attempt_recovery=False) as copy:
                assert not copy.check_pdf_syntax(), i
                assert len(copy.pages) == count
                if labels:
                    assert [p.label for p in copy.pages] == labels[::-1], i
            blank = folder / "base.pdf"
            imported = folder / "importado.pdf"
            with q.new() as base:
                base.add_blank_page()
                base.save(blank)
            run(binary, blank, imported, "--append", source, "--remove", "1")
            with q.open(imported, attempt_recovery=False) as copy:
                assert not copy.check_pdf_syntax(), i
                assert len(copy.pages) == count
                if labels:
                    assert [p.label for p in copy.pages] == labels, i
            texts = []
            for doc, prefix in ((source, "a"), (result, "b"), (imported, "c")):
                run("pdftoppm", "-scale-to", "448", doc, folder / prefix)
                texts.append(run("pdftotext", "-layout", doc, "-").split(b"\f")[:-1])
            before = sorted(folder.glob("a-*.ppm"))
            after = sorted(folder.glob("b-*.ppm"), reverse=True)
            copied = sorted(folder.glob("c-*.ppm"))
            assert len(before) == len(after) == len(copied) == count, i
            assert len(texts[0]) == count and texts[0] == texts[1][::-1] == texts[2], i
            for n, (left, right, clone) in enumerate(zip(before, after, copied), 1):
                assert left.read_bytes() == right.read_bytes() == clone.read_bytes(), (i, n)
        pages += count
        documents += 1
        print(i, "OK", count, flush=True)
    print(f"{documents} documentos, {pages} páginas idénticas tras invertir el orden e importar, {excluded} excluidos")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--corpus", type=Path, help="Fichero UTF-8 con una ruta local por línea")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        demo(args.binary.resolve(), Path(work))
    if args.corpus:
        paths = args.corpus.read_text(encoding="utf-8").splitlines()
        verify_corpus(args.binary.resolve(), [Path(p).resolve() for p in paths if p])
