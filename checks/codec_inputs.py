"""Genera PDF sintéticos y guarda los flujos para probar también el códec aislado."""
import argparse
import io
from pathlib import Path

import numpy as np
from PIL import Image, features


def pdf(data, w, h, kind, color, *, opacity=False):
    ops = f"q {w} 0 0 {h} 0 0 cm /Scan Do Q".encode()
    mask = "/SMaskInData 1 " if opacity else ""
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        (f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] "
         "/Resources << /XObject << /Scan 4 0 R >> >> /Contents 5 0 R >>").encode(),
        (f"<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /Device{color} "
         f"{mask}/BitsPerComponent 8 /Filter /{kind}Decode /Length {len(data)} >>\nstream\n").encode() + data + b"\nendstream",
        f"<< /Length {len(ops)} >>\nstream\n".encode() + ops + b"\nendstream",
    ]
    doc = bytearray(b"%PDF-1.7\n%\xe0\xe1\xe2\xe3\n")
    offsets = []
    for i, obj in enumerate(objects, 1):
        offsets.append(len(doc))
        doc.extend(f"{i} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(doc)
    doc.extend(b"xref\n0 6\n0000000000 65535 f \n")
    for start in offsets:
        doc.extend(f"{start:010} 00000 n \n".encode())
    doc.extend(f"trailer << /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    return doc


def opacity_pair(dest):
    """Un único flujo RGBA con dos formas de interpretar la opacidad en PDF."""
    w, h = 2049, 1537
    y, x = np.ogrid[:h, :w]
    samples = np.stack(np.broadcast_arrays(x // 8, y // 6, (x + y) // 12, (x ^ y) // 4), axis=2)
    buf = io.BytesIO()
    Image.fromarray(samples.astype("uint8")).save(buf, format="JPEG2000")
    data = buf.getvalue()
    (dest / "jpx_rgba.bin").write_bytes(data)
    for mode in (0, 1):
        image = pdf(data, w, h, "JPX", "RGB", opacity=bool(mode))
        (dest / f"jpx_rgba_{mode}.pdf").write_bytes(image)


def build(dest):
    dest.mkdir()
    print("Pillow", Image.__version__, "OpenJPEG", features.version("jpg_2000"))
    for name, w, h, gray, opts in [
        ("jpx_rgb", 2049, 1537, False, dict(mct=1)),
        ("jpx_gray", 2381, 1757, True, dict()),
        ("jpx_lossy", 2401, 1601, False, dict(irreversible=True, quality_mode="rates", quality_layers=[18, 9], mct=1)),
        ("jpx_tiles", 1807, 1361, False, dict(tile_size=(512, 512), progression="RLCP")),
        ("jpx_raw", 1391, 1033, True, dict(no_jp2=True, codeblock_size=(32, 32))),
        ("jpx_small", 101, 77, False, dict()),
        ("jpg_420", 3073, 2049, False, dict(quality=89, subsampling=2)),
        ("jpg_444", 2461, 1853, False, dict(quality=93, subsampling=0)),
        ("jpg_gray", 2381, 1757, True, dict(quality=86)),
        ("jpg_prog", 2049, 1537, False, dict(quality=90, progressive=True)),
    ]:
        y, x = np.ogrid[:h, :w]
        rng = np.random.default_rng(945)
        samples = np.stack([((x // 9 + y // 7) * 11 + x // 4) % 256, (x ^ y) % 256, ((x + y) // 8) % 256], axis=2)
        samples = np.clip(samples + rng.integers(-12, 13, size=samples.shape, dtype=np.int16), 0, 255).astype('uint8')
        im = Image.fromarray(samples)
        if gray:
            im = im.convert('L')
        jpx = name.startswith("jpx")
        buf = io.BytesIO()
        im.save(buf, format="JPEG2000" if jpx else "JPEG", **opts)
        blob = buf.getvalue()
        (dest / (name + ".bin")).write_bytes(blob)
        (dest / (name + ".pdf")).write_bytes(pdf(blob, w, h, "JPX" if jpx else "DCT", "Gray" if gray else "RGB"))
        print(name, len(blob), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dest", type=Path)
    parser.add_argument("--opacity", action="store_true", help="Genera solo el par JPEG 2000 con canal alfa")
    args = parser.parse_args()
    if args.opacity:
        args.dest.mkdir()
        opacity_pair(args.dest)
    else:
        build(args.dest)
