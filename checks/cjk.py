"""Empaqueta los CMap de Adobe y la fuente de sustitución sin depender del sistema al dibujar."""
import argparse
from collections import defaultdict
from pathlib import Path
import struct
import zlib

OUT = Path(__file__).resolve().parents[1] / "assets/cjk"
MAPS = {"GB": "GB1", "CNS": "CNS1", "JIS": "Japan1", "KS": "Korea1"}


def ranges(path, notices):
    lines = path.read_text(encoding="latin-1").splitlines()
    license_text = [s[12:].strip() for s in lines if s.startswith("%%Copyright:")]
    assert "Adobe" in license_text[1] and "DAMAGE" in license_text[-2]
    notices["\n".join(license_text[1:-1])].append(path.name)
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
    notes = ["\n".join(names) + "\n\n" + text for text, names in notices.items()]
    (OUT / "ADOBE.txt").write_text("\n\n".join(notes) + "\n", encoding="utf-8")
    (OUT / "DroidSansFallbackFull.ttf.z").write_bytes(zlib.compress(font.read_bytes(), 9))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("maps", type=Path)
    parser.add_argument("font", type=Path)
    args = parser.parse_args()
    pack(args.maps, args.font)
