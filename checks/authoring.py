"""Verifica el formulario y los adjuntos con QPDF, Poppler y Ghostscript."""
import argparse
from pathlib import Path
import subprocess
import tempfile

import pikepdf as q
from PIL import Image, ImageChops


def run(*args, success=True):
    process = subprocess.run(args, capture_output=True, timeout=90)
    if (process.returncode == 0) != success:
        raise RuntimeError(f"{args[0]} ({process.returncode}) {process.stderr!r}")
    return process.stdout


def render(doc, reader, folder):
    prefix = folder / "pagina"
    image = prefix.with_suffix(".png")
    if reader == "Poppler":
        run("pdftoppm", "-r", "144", "-singlefile", "-png", doc, prefix)
    else:
        run("gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=png16m", "-r144",
            f"-sOutputFile={image}", doc)
    with Image.open(image) as result:
        return result.convert("RGB")


def inspect(path, filled):
    with q.open(path, attempt_recovery=False) as doc:
        assert not doc.check_pdf_syntax()
        assert len(doc.pages) == 1
        ac = doc.Root.AcroForm
        fields = {str(f.T): f for f in ac.Fields}
        assert set(fields) == {"Nombre", "Idioma", "Tema", "Modalidad", "Material"}
        assert fields["Nombre"].MaxLen == 48 and fields["Nombre"].Ff & 2
        assert str(fields["Nombre"].TU) == "Nombre y apellidos"
        assert str(fields["Nombre"].V) == ("María Pérez" if filled else "")
        assert str(fields["Idioma"].V) == ("en" if filled else "es")
        assert fields["Idioma"].Ff & (1 << 17)
        assert str(fields["Tema"].V) == ("forms" if filled else "pages")
        for key in ("Tema", "Idioma"):
            field = fields[key]
            assert field.Opt[field.I[0]][0] == field.V
        group = fields["Modalidad"]
        assert group.V == (q.Name("/web") if filled else q.Name("/sala"))
        assert [str(c.AS) for c in group.Kids] == (["/Off", "/web"] if filled else ["/sala", "/Off"])
        assert all(w.Parent.objgen == group.objgen for w in group.Kids)
        checkbox = fields["Material"]
        assert str(checkbox.AS) == str(checkbox.V) == ("/Yes" if filled else "/Off")
        widgets = [a for a in doc.pages[0].Annots if a.Subtype == q.Name.Widget]
        assert len(widgets) == 6 and all("/N" in w.AP for w in widgets)
        assert all(w.P.objgen == doc.pages[0].objgen for w in widgets)
        assert str(ac.DA).split()[0] in ac.DR.Font
        assert list(doc.attachments) == ["guía.txt"]
        spec = doc.attachments["guía.txt"]
        assert spec.description == "Programa del taller"
        data = spec.get_file().read_bytes()
        assert b"Formularios" in data
        return data


def verify(binary, folder):
    original, filled, plus, replaced, removed, compressed = [
        folder / (name + ".pdf") for name in ("formulario", "relleno", "otro", "nuevo", "sin", "comprimido")]
    run(binary, "demo", original)
    before = original.read_bytes()
    run(binary, "fill", original, filled)
    assert original.read_bytes() == before and filled.read_bytes().startswith(before)
    data = inspect(original, False)
    assert inspect(filled, True) == data
    print("OK QPDF, cinco campos y seis controles con apariencias y valores coherentes")

    # Volver a escribir la plantilla con referencias y archivos comprimidos.
    with q.open(original) as doc:
        doc.save(compressed, object_stream_mode=q.ObjectStreamMode.generate, compress_streams=True)
    again = folder / "relleno2.pdf"
    run(binary, "fill", compressed, again)
    assert inspect(again, True) == data
    payload = folder / "prueba.bin"
    payload.write_bytes(bytes(range(256)) * 300)
    run(binary, "attach", again, plus, payload)
    run(binary, "replace", plus, replaced, "guía.txt", payload)
    run(binary, "remove", replaced, removed, "prueba.bin")
    for n, (doc, expected) in enumerate(((again, data), (plus, data), (replaced, payload.read_bytes()),
                                          (removed, payload.read_bytes()))):
        with q.open(doc, attempt_recovery=False) as pdf:
            assert not pdf.check_pdf_syntax()
            assert pdf.attachments["guía.txt"].get_file().read_bytes() == expected
            if doc in (plus, replaced):
                assert pdf.attachments["prueba.bin"].get_file().read_bytes() == payload.read_bytes()
            else:
                assert list(pdf.attachments) == ["guía.txt"]
        out = folder / f"archivo{n}"
        run(binary, "extract", doc, "guía.txt", out)
        assert out.read_bytes() == expected
        run(binary, "extract", doc, "guía.txt", out, success=False)
        external = folder / f"poppler{n}"
        run("pdfdetach", "-savefile", "guía.txt", "-o", external, doc)
        assert external.read_bytes() == expected
    assert data not in removed.read_bytes()
    print("OK adjuntos con nombres Unicode, archivos binarios y extracción idéntica con pdfdetach")

    for reader in ("Poppler", "Ghostscript"):
        first = render(original, reader, folder)
        second = render(filled, reader, folder)
        assert second.size == first.size == (880, 990)
        diff = ImageChops.difference(first, second)
        for rect in ((170, 109, 412, 135), (170, 163, 412, 189), (170, 242, 412, 326),
                     (170, 366, 188, 384), (298, 366, 316, 384), (28, 395, 46, 413)):
            box = tuple(2 * v for v in rect)
            assert diff.crop(box).getbbox(), (reader, rect)
            diff.paste((0, 0, 0), box)
        assert not diff.getbbox(), (reader, diff.getbbox())
        assert render(removed, reader, folder).tobytes() == second.tobytes()
        print(f"OK {reader}, cambios visibles limitados a los seis controles a 144 ppp")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        verify(args.binary.resolve(), Path(work))
