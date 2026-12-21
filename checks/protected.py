"""Regenera los dos PDF sintéticos de tests/data con pikepdf 10.18.5 y claves públicas de prueba."""
from pathlib import Path
import pikepdf as pdf

ROOT = Path(__file__).resolve().parents[1] / "tests" / "data"


def create(revision, reader, allow_copy, compressed):
    doc = pdf.Pdf.new()
    page = doc.add_blank_page(page_size=(128, 96))
    doc.docinfo.Title = "Prueba de Centollo"
    font = pdf.Dictionary(Type=pdf.Name.Font, Subtype=pdf.Name.Type1, BaseFont=pdf.Name.Helvetica)
    image = doc.make_stream(bytes([0, 0, 255]), Type=pdf.Name.XObject, Subtype=pdf.Name.Image,
                            Width=1, Height=1, ColorSpace=pdf.Name.DeviceRGB, BitsPerComponent=8)
    page.Resources = pdf.Dictionary(Font=pdf.Dictionary(F=font), XObject=pdf.Dictionary(I=image))
    page.Contents = doc.make_stream(b"1 0 0 rg 0 0 64 48 re f q 64 0 0 48 64 0 cm /I Do Q "
                                    b"0 g BT /F 12 Tf 5 70 Td (Centollo) Tj ET")
    doc.attachments["test.txt"] = b"Centollo PDF test"
    access = pdf.Permissions(extract=allow_copy, modify_other=False, print_highres=False)
    enc = pdf.Encryption(owner="propietario-demo", user=reader, R=revision, allow=access, aes=True)
    mode = pdf.ObjectStreamMode.generate if compressed else pdf.ObjectStreamMode.disable
    doc.save(ROOT / f"standard-r{revision}.pdf", encryption=enc, object_stream_mode=mode)


if __name__ == "__main__":
    create(4, "", True, False)
    create(6, "lector-demo", False, True)
