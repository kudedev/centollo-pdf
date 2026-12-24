"""Inventario del grafo resuelto con Cargo.lock. Se escribe CSV en la salida estándar."""
import csv
from collections import defaultdict
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TARGETS = ("x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin",
           "aarch64-linux-android", "aarch64-apple-ios")
PROFILES = ("minimal", "flate", "jpeg", "fonts", "font-styles", "cjk", "arabic", "write", "signatures", "verification", "passwords", "mapped", "ccitt", "jbig2", "jpeg2000", "icc",
            "brotli", "habitual", "codecs", "codecs,verification", "codecs,arena", "default", "offload", "gpu", "codecs,gpu",
            "codecs,arena,gpu")
OLD = {"hayro", "hayro-font", "hayro-syntax", "hayro-interpret", "vello", "image",
       "pdfium-render", "mupdf", "poppler"}


def packages(profile, target, edges):
    args = ["cargo", "tree", "--locked", "-p", "centollo-pdf", "--no-dedupe",
            "--prefix", "depth", "-e", edges, "--target", target, "--format", "{p} [{f}]"]
    if profile != "default":
        args += ["--no-default-features"]
        if profile != "minimal":
            args += ["--features", profile]
    text = subprocess.check_output(args, cwd=ROOT, text=True)
    records = defaultdict(set)
    direct = set()
    for line in text.splitlines():
        depth, name, version, features = re.fullmatch(
            r"(\d+)(\S+) v(\S+).* \[([^\]]*)\]", line).groups()
        if depth == "0":
            continue
        key = name, version
        records[key].update(filter(bool, features.split(",")))
        if depth == "1":
            direct.add(key)
    return records, direct


def inventory():
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["target", "profile", "direct", "normal", "extra_build", "extra_dev",
                     "duplicates", "direct_packages", "fallback_font_bytes"])
    fonts = ROOT / "assets/liberation"
    regular = sum(p.stat().st_size for p in fonts.glob("*-Regular.ttf"))
    styled = sum(p.stat().st_size for p in fonts.glob("*.ttf"))
    for target in TARGETS:
        for profile in PROFILES:
            normal, direct = packages(profile, target, "normal")
            build, _ = packages(profile, target, "normal,build")
            tests, _ = packages(profile, target, "normal,build,dev")
            names = {name for name, _ in tests}
            if (names & OLD or any(s.startswith("vello_") for s in names)):
                raise SystemExit(f"Componente inesperado en {target} para {profile}")
            kinds = {"default"} if profile == "default" else set(profile.split(","))
            if "gpu" not in kinds and any(name.startswith(("wgpu", "naga")) for name in names):
                raise SystemExit(f"El perfil {profile} enlaza la GPU en {target}")
            if profile == "minimal" and {n for n, _ in build} != {"centollo-syntax", "centollo-raster"}:
                raise SystemExit("El perfil mínimo ha incorporado dependencias")
            duplicates = []
            for name in sorted(names):
                versions = sorted(k for k in tests if k[0] == name)
                if len(versions) > 1:
                    for k in versions:
                        duplicates.append(f"{name}@{k[1]}[{','.join(sorted(tests[k]))}]")
            full = bool(kinds & {"codecs", "default"})
            font = styled if full or profile == "font-styles" else regular
            if full or profile == "cjk":
                font += (ROOT / "assets/cjk/DroidSansFallbackFull.ttf.z").stat().st_size
            if full or profile == "arabic":
                font += (ROOT / "assets/arabic/NotoSansArabic-Regular.ttf").stat().st_size
            writer.writerow([target, profile, len(direct), len(normal), len(build.keys()-normal.keys()),
                             len(tests.keys()-build.keys()), " ".join(duplicates),
                             " ".join(f"{n}@{v}" for n, v in sorted(direct)),
                             font if any(n == "skrifa" for n, _ in direct) else 0])


if __name__ == "__main__":
    inventory()
