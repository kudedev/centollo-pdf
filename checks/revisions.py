"""Verifica dos revisiones sucesivas con pikepdf, Poppler y Ghostscript."""
from pathlib import Path
import subprocess
import sys
import tempfile

import pikepdf as q
from PIL import Image


def original(path, revision):
    doc = q.Pdf.new()
    page = doc.add_blank_page(page_size=(200, 150))
    page.Contents = doc.make_stream(b"0 1 0 rg 0 0 200 16 re f")
    field = doc.make_indirect(q.Dictionary(
        Type=q.Name.Annot, Subtype=q.Name.Widget, FT=q.Name.Tx, F=4,
        T="Comentario", Ff=33558528, Rect=[10, 72, 152, 140], P=page.obj,
    ))
    page.Annots = [field]
    doc.Root.AcroForm = q.Dictionary(Fields=[field])
    doc.Root.Lang = "es-ES"
    doc.docinfo.Title = "Revisión protegida"
    doc.attachments["test.txt"] = b"Adjunto de prueba"
    with doc.open_outline() as outline:
        outline.root.append(q.OutlineItem("Inicio", 0))
    allow = q.Permissions(modify_annotation=False, modify_form=True, modify_other=False)
    protection = q.Encryption(owner="owner-demo", user="reader-demo", R=revision, allow=allow, aes=True)
    mode = q.ObjectStreamMode.generate if revision == 6 else q.ObjectStreamMode.disable
    doc.save(path, encryption=protection, object_stream_mode=mode)


def run(*cmd):
    subprocess.run(cmd, check=True, timeout=60)


def check(probe, work, revision):
    src, dst = work / "original.pdf", work / "revision.pdf"
    original(src, revision)
    run(probe, src, dst)
    assert dst.read_bytes().startswith(src.read_bytes())
    for password in ("reader-demo", "owner-demo"):
        with q.open(src, password=password) as before, q.open(
            dst, password=password, attempt_recovery=False
        ) as after:
            assert after.is_encrypted and after.encryption.R == revision
            assert after.allow == before.allow and not after.check_pdf_syntax()
            assert bytes(after.trailer.ID[0]) == bytes(before.trailer.ID[0])
            assert str(after.Root.Lang) == "es-ES" and str(after.docinfo.Title) == "Revisión protegida"
            assert str(after.Root.Outlines.First.Title) == "Inicio"
            assert after.attachments["test.txt"].get_file().read_bytes() == b"Adjunto de prueba"
            field, note = after.pages[0].Annots
            assert field.objgen == after.Root.AcroForm.Fields[0].objgen
            assert str(field.V) == "Uno <&>\nDos" and "<br/>" in str(field.RV)
            assert str(note.Contents) == "Nota privada"
    run("pdftoppm", "-upw", "reader-demo", "-singlefile", "-r", "144", dst, work / "poppler")
    run("gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sPDFPassword=reader-demo",
        "-sDEVICE=ppmraw", "-r144", f"-sOutputFile={work / 'gs.ppm'}", dst)
    for reader in ("poppler", "gs"):
        with Image.open(work / f"{reader}.ppm") as image:
            assert image.size == (400, 300) and image.getpixel((200, 280)) == (0, 255, 0)
            assert image.getpixel((8, 280)) == (255, 255, 255), reader
            assert image.getpixel((28, 280)) == (0, 255, 0), reader
            pixels = list(zip(*[channel.tobytes() for channel in image.crop((20, 20, 304, 156)).split()]))
            assert any(r > 200 and b < 60 for r, _, b in pixels), reader
            assert any(b > 200 and r < 60 for r, _, b in pixels), reader
            assert image.crop((40, 185, 180, 230)).convert("L").getextrema()[0] < 50, reader
    print(f"R{revision} OK, dos revisiones, formulario, anotación, texto, índice y adjunto")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        for version in (4, 6):
            check(Path(sys.argv[1]).resolve(), Path(work), version)
