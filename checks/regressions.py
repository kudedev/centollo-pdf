"""Detecta regresiones por sesión en dos series de medianas de Arena."""
import argparse
import csv
import math
from pathlib import Path


def read(path, version):
    with path.open(encoding="utf-8") as file:
        rows = [r for r in csv.DictReader(file) if r["version"] == version]
    result = {(r["prueba"], r["pagina"]): r for r in rows}
    if not result or len(rows) != len(result):
        raise ValueError(f"{path} sin medidas únicas para {version}")
    return result


def compare(before, after, tolerance):
    if before.keys() != after.keys():
        raise ValueError("Las sesiones no coinciden")
    for key, base in before.items():
        new = after[key]
        for field in ("real_s", "dibujo_s", "cpu_s", "rss_mib"):
            a, b = float(base[field]), float(new[field])
            if not all(math.isfinite(x) and x >= 0 for x in (a, b)):
                raise ValueError(f"Medida inválida de {field} en {key}")
            if b > a * (1 + tolerance / 100):
                delta = f"+{(b / a - 1) * 100:.2f} %" if a else "nuevo coste"
                yield f"{key[0]} p. {key[1]} · {field} · {a:g} → {b:g} · {delta}"
        if new["imagenes_distintas"] != "1":
            yield f"{key[0]} p. {key[1]} · píxeles inestables"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--before", default="Actual")
    parser.add_argument("--after", default="Actual")
    parser.add_argument("--percent", default=5.0, type=float)
    args = parser.parse_args()
    if not math.isfinite(args.percent) or args.percent < 0:
        parser.error("Se requiere una tolerancia finita no negativa")
    issues = list(compare(read(args.baseline, args.before),
                          read(args.candidate, args.after), args.percent))
    for issue in issues:
        print(issue)
    print(f"{len(issues)} avisos con tolerancia del {args.percent:g} %")
    return int(bool(issues))


if __name__ == "__main__":
    raise SystemExit(main())
