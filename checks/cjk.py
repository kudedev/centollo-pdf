"""Empaqueta los CMap de Adobe y la fuente de sustitución sin depender del sistema al dibujar."""
import argparse
from collections import defaultdict
from pathlib import Path
import struct
import zlib

OUT = Path(__file__).resolve().parents[1] / "assets/cjk"
MAPS = {"GB": "GB1", "CNS": "CNS1", "JIS": "Japan1", "KS": "Korea1"}
# Los demás CMap de la tabla 116 de ISO 32000-2. Van en un solo archivo, con el
# original del que parten antes que los derivados.
LEGACY = {
    "GB1": "GB-EUC GBpc-EUC GBK-EUC GBKp-EUC GBK2K",
    "CNS1": "B5pc HKscs-B5 ETen-B5 ETenms-B5 CNS-EUC",
    "Japan1": "83pv-RKSJ 90ms-RKSJ 90msp-RKSJ 90pv-RKSJ Add-RKSJ EUC Ext-RKSJ UniJIS-UCS2-HW",
    "Korea1": "KSC-EUC KSCms-UHC KSCms-UHC-HW KSCpc-EUC",
}
# Solo tiene versión horizontal.
HORIZONTAL = {"83pv-RKSJ"}


def source(path, notices):
    lines = path.read_text(encoding="latin-1").splitlines()
    license_text = [s[12:].strip() for s in lines if s.startswith("%%Copyright:")]
    assert "Adobe" in license_text[1] and "DAMAGE" in license_text[-2]
    notices["\n".join(license_text[1:-1])].append(path.name)
    return lines


def ranges(path, notices):
    lines = source(path, notices)
    mode = ""
    result = []
    remaining = 0
    for line in lines:
        words = line.split()
        if len(words) == 2 and words[1] in ("begincidchar", "begincidrange"):
            assert remaining == 0
            remaining, mode = int(words[0]), words[1]
        elif remaining:
            lo, *rest, number = words
            assert len(rest) == int(mode == "begincidrange")
            first = int(lo.strip("<>"), 16)
            last = int(rest[0].strip("<>"), 16) if rest else first
            result.append((first, last - first, int(number)))
            remaining -= 1
    assert result and remaining == 0
    result.sort()
    assert all(a[0]+a[1] < b[0] for a,b in zip(result, result[1:]))
    assert all(v + n <= 65535 for _, n, v in result)
    return b"".join(struct.pack(">IHH", *r) for r in result)


def section(lines, name):
    """Filas de una sección CMap. Un código es (bytes, valor)."""
    out, active = [], False
    for line in lines:
        words = line.split()
        if words[-1:] == [f"begin{name}"]:
            active = True
        elif words[:1] == [f"end{name}"]:
            active = False
        elif active:
            out.append([bytes.fromhex(w[1:-1]) if w[0] == "<" else int(w) for w in words])
    return out


def legacy(path, notices):
    """Nombre, original, espacios, rangos sin glifo y filas por longitud de código."""
    lines = source(path, notices)
    parent = next((s.split()[0][1:] for s in lines if s.endswith(" usecmap")), "")
    out = b"".join(bytes([len(s)]) + s.encode() for s in (path.name, parent))
    for name in ("codespacerange", "notdefrange"):
        rows = section(lines, name)
        out += bytes([len(rows)])
        for first, last, *cid in rows:
            assert len(first) == len(last)
            out += bytes([len(first)]) + first.ljust(4, b"\0") + last.ljust(4, b"\0")
            out += struct.pack(">H", *cid) if cid else b""
    rows = [[] for _ in range(4)]
    for first, *last, cid in section(lines, "cidchar") + section(lines, "cidrange"):
        a, b = (int.from_bytes(v, "big") for v in (first, last[0] if last else first))
        rows[len(first) - 1].append((a, b - a, cid))
    for part in map(sorted, rows):
        assert all(a[0] + a[1] < b[0] for a, b in zip(part, part[1:]))
        out += struct.pack(">I", len(part)) + b"".join(struct.pack(">IHH", *r) for r in part)
    return out


def unicode(path, notices):
    """Texto de cada CID, uno por línea, según la correspondencia de Adobe."""
    lines = source(path, notices)
    table = {}
    active = ""
    for line in lines:
        words = line.split()
        if len(words) == 2 and words[1] in ("beginbfchar", "beginbfrange"):
            active = words[1]
        elif words and words[0].startswith("end"):
            active = ""
        elif active:
            code, *last, value = words
            first = int(code[1:-1], 16)
            value = bytes.fromhex(value[1:-1])
            for i in range((int(last[0][1:-1], 16) if last else first) - first + 1):
                raw = (int.from_bytes(value, "big") + i).to_bytes(len(value), "big")
                table[first + i] = raw.decode("utf-16-be")
    # Un CID sin carácter se marca con U+FFFD en el original y aquí queda vacío.
    text = [table.get(i, "").replace("\ufffd", "") for i in range(max(table) + 1)]
    return "\n".join("" if min(s, default="\0") < " " else s for s in text).encode()


def pack(maps, font):
    notices = defaultdict(list)
    OUT.mkdir(exist_ok=True, parents=True)
    for name, folder in MAPS.items():
        for encoding in ("UCS2", "UTF16"):
            base = f"Uni{name}-{encoding}"
            h, v = (ranges(maps / f"Adobe-{folder}" / f"{base}-{axis}", notices)
                    for axis in ("H", "V"))
            data = struct.pack(">I", len(h)) + h + v
            (OUT / f"{base}.z").write_bytes(zlib.compress(data, 9))
    rest = [legacy(maps / f"Adobe-{folder}" / name, notices)
            for folder, names in LEGACY.items()
            for name in [f"{base}-{axis}" for base in names.split() for axis in "HV"
                         if axis == "H" or base not in HORIZONTAL]
            + (["H", "V"] if folder == "Japan1" else [])]
    (OUT / "predefined.z").write_bytes(zlib.compress(b"".join(rest), 9))
    for folder in (*MAPS.values(), "KR"):
        data = unicode(maps / f"Adobe-{folder}" / f"Adobe-{folder}-UCS2", notices)
        (OUT / f"{folder}.z").write_bytes(zlib.compress(data, 9))
    notes = ["\n".join(names) + "\n\n" + text for text, names in notices.items()]
    (OUT / "ADOBE.txt").write_text("\n\n".join(notes) + "\n", encoding="utf-8")
    (OUT / "DroidSansFallbackFull.ttf.z").write_bytes(zlib.compress(font.read_bytes(), 9))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("maps", type=Path)
    parser.add_argument("font", type=Path)
    args = parser.parse_args()
    pack(args.maps, args.font)
