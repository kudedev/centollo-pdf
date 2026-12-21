"""Valida las muestras de cada arquitectura y compara los bytes RGB con el control."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

CASES = ("type4", "layers", "text", "photos", "flate")


def read(path):
    report = json.loads((path / "report.json").read_text(encoding="utf-8"))
    if [case["name"] for case in report["cases"]] != list(CASES):
        raise ValueError(f"{path}: faltan casos o hay duplicados")
    images = {}
    for case in report["cases"]:
        name = case["name"]
        samples = case["samples_us"]
        if len(samples) != 5 or sorted(samples)[2] != case["median_us"]:
            raise ValueError(f"{path}: medición incompleta de {name}")
        full = (path / f"{name}.rgb").read_bytes()
        tile = (path / f"{name}-tile.rgb").read_bytes()
        if len(full) != 512 * 256 * 3 or len(tile) != 233 * 121 * 3:
            raise ValueError(f"{path}: dimensiones incorrectas de {name}")
        if full == full[:3] * (512 * 256):
            raise ValueError(f"{path}: imagen uniforme de {name}")
        region = b"".join(full[(y*512+95)*3:(y*512+328)*3] for y in range(53, 174))
        if tile != region:
            raise ValueError(f"{path}: la tesela de {name} difiere de la página")
        images[name] = full
        images[name + "-tile"] = tile
    return report, images


def source_id(path, report):
    if path.name not in ("default", "off"):
        return path.name
    runner = path.parent.name
    expected = {
        "rgb-ubuntu-24.04": ("linux", "x86_64"),
        "rgb-ubuntu-24.04-arm": ("linux", "aarch64"),
        "rgb-windows-2025": ("windows", "x86_64"),
        "rgb-macos-15": ("macos", "aarch64"),
        "rgb-macos-15-intel": ("macos", "x86_64"),
        "rgb-android": ("android", "x86_64"),
        "rgb-ios-simulator": ("ios", "aarch64"),
    }
    if runner in expected and (report["os"], report["arch"]) != expected[runner]:
        raise ValueError(f"{path}: plataforma inesperada")
    if (path.name == "off") != (report["simd"] == "off"):
        raise ValueError(f"{path}: configuración SIMD inesperada")
    return f"{runner}/{path.name}"


def compare(paths):
    base, reference = read(paths[0])
    rows = []
    errors = []
    for path in paths:
        data, images = read(path)
        if data["version"] != base["version"]:
            raise ValueError(f"{path}: versión diferente de la referencia")
        identifier = source_id(path, data)
        if any(row["id"] == identifier for row in rows):
            raise ValueError(f"{identifier}: resultado duplicado")
        for key, raw in images.items():
            ref = reference[key]
            if raw != ref:
                diff = [abs(a - b) for a, b in zip(raw, ref)]
                errors.append(f"{identifier}/{key}: MAE {sum(diff)/len(diff):.6f}, máximo {max(diff)}")
        rows.append({**data, "id": identifier,
                     "sha256": {k: hashlib.sha256(v).hexdigest() for k, v in images.items()}})
    if errors:
        raise ValueError("\n".join(errors))
    return rows


def run(binary, directory):
    subprocess.run([binary.resolve(), directory.resolve()], check=True, timeout=180)
    report, _ = read(directory)
    report["probe_bytes"] = binary.stat().st_size
    if sys.platform == "darwin":
        # En macOS ru_maxrss se expresa en bytes. El único hijo es la sonda.
        import resource
        report["peak_kib"] = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss // 1024
    (directory / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    record = subs.add_parser("run")
    record.add_argument("binary", type=Path)
    record.add_argument("directory", type=Path)
    check = subs.add_parser("compare")
    check.add_argument("reference", type=Path)
    check.add_argument("others", nargs="+", type=Path)
    check.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if args.action == "run":
        run(args.binary, args.directory)
        return
    rows = compare([args.reference, *args.others])
    args.out.write_text(json.dumps(rows, indent=2), encoding="utf-8")
    print("Las diez imágenes RGB coinciden en todos los entornos.")
    print("Medianas de apertura y dibujo en µs para tipo 4, capas, texto, fotos y Flate, en ese orden.\n")
    print("Entorno | SO | CPU | SIMD | Pico KiB | Ejecutable en bytes | Medianas en µs")
    print("---|---|---|---|---:|---:|---")
    for row in rows:
        times = ", ".join(str(item["median_us"]) for item in row["cases"])
        level = row["simd"].split("(")[0]
        print(row["id"], row["os"], row["arch"], level, row["peak_kib"] or "—",
              row.get("probe_bytes", "—"), times, sep=" | ")


if __name__ == "__main__":
    main()
