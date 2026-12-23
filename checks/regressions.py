"""Detecta regresiones entre dos series medidas con el mismo método.

Admite las medianas por sesión de Arena (CSV), los informes de variants.py (JSON)
y el guion de uso del visor (CSV con modo, documento y medida). Los tiempos, la
CPU y la memoria tienen tolerancia. Al estrenar la GPU, la memoria del proceso
puede crecer hasta un límite fijo. Los píxeles, los errores nuevos, el cambio de
dispositivo y la vuelta a la CPU se avisan siempre. --before y --after eligen la
versión, la variante o el modo, para comparar también dentro de una serie."""
import argparse
import csv
import json
import math
from pathlib import Path
from statistics import median, quantiles

# Con menos repeticiones, el percentil 95 es la peor de ellas.
GESTURES = 100
# Lo que puede ocupar en el proceso un dispositivo que antes no se usaba.
DEVICE_MIB = 256
ARENA = ("real_s", "dibujo_s", "cpu_s", "rss_mib")
# La memoria de la GPU solo consta si se midió aparte.
VARIANT = ("median_ms", "process_ms", "cpu_ms", "rss_mib", "gpu_mib")


def sessions(rows, version, path):
    """Medianas de Arena. Una fila por sesión y versión."""
    version = version or "Actual"
    rows = [r for r in rows if r["version"] == version]
    result = {(r["prueba"], f"p. {r['pagina']}"): dict(
        numbers={k: r[k] for k in ARENA}, unstable=r["imagenes_distintas"] != "1") for r in rows}
    if not result or len(rows) != len(result):
        raise ValueError(f"{path} sin medidas únicas para {version}")
    return result


def gestures(rows, mode):
    """Guion del visor. Mediana de cada medida y p95 si hay repeticiones."""
    groups = {}
    for r in rows:
        if mode in (None, r["modo"]):
            key = (*(() if mode else (r["modo"],)), r["documento"], r["medida"])
            groups.setdefault(key, []).append(float(r["valor"]))
    result = {}
    for key, values in groups.items():
        numbers = dict(p50=median(values))
        if len(values) >= GESTURES:
            numbers["p95"] = quantiles(values, n=20)[-1]
        result[key] = dict(numbers=numbers)
    return result


def variants(data, name):
    """Informe de variants.py. Las imágenes salen de cada observación."""
    images = {}
    fields = ("corpus", "document", "page", "side", "cpus")
    for o in data["observations"]:
        if "sha256" in o:
            images.setdefault((*(o[k] for k in fields), o["variant"]), set()).add(o["sha256"])
    result = {}
    for case in data["cases"]:
        place = tuple(case[k] for k in fields)
        for variant, s in case["summary"].items():
            if name not in (None, variant):
                continue
            corpus, document, page, side, cpus = place
            key = (corpus, f"{document} p. {page}", f"{side} px", f"CPU {cpus or 'todas'}")
            gpu = s.get("gpu", {})
            used = bool(gpu) and median(gpu["share"]) > 0
            result[key if name else (*key, variant)] = dict(
                numbers={k: s[k] for k in VARIANT if k in s}, images=images.get((*place, variant), set()),
                errors=s["errors"], failures=gpu.get("failures", 0),
                device=gpu.get("device") if used else None, fallback=", ".join(gpu.get("fallback", [])))
    return result


def read(path, name=None):
    """Devuelve el entorno, si consta, y las medidas por caso."""
    text = path.read_text(encoding="utf-8")
    if text.lstrip().startswith("{"):
        data = json.loads(text)
        environment, result = data.get("environment", {}), variants(data, name)
    else:
        rows = list(csv.DictReader(text.splitlines()))
        viewer = bool(rows) and "medida" in rows[0]
        environment, result = {}, gestures(rows, name) if viewer else sessions(rows, name, path)
    if not result:
        raise ValueError(f"{path} sin medidas para {name or 'ninguna variante'}")
    return environment, result


def compare(before, after, tolerance):
    if before.keys() != after.keys():
        raise ValueError("Las sesiones no coinciden")
    for key, base in before.items():
        new, name = after[key], " · ".join(map(str, key))
        if new.get("errors") and not base.get("errors"):
            yield f"{name} · error · {'; '.join(new['errors'])}"
            continue
        for field, value in base["numbers"].items():
            if field not in new["numbers"]:
                yield f"{name} · {field} · sin medida"
                continue
            a, b = float(value), float(new["numbers"][field])
            if not all(math.isfinite(x) and x >= 0 for x in (a, b)):
                raise ValueError(f"Medida inválida de {field} en {name}")
            limit = a * (1 + tolerance / 100)
            if field == "rss_mib" and new.get("device") and not base.get("device"):
                limit = a + DEVICE_MIB
            if b > limit:
                delta = f"+{(b / a - 1) * 100:.2f} %" if a else "nuevo coste"
                yield f"{name} · {field} · {a:g} → {b:g} · {delta}"
        images = new.get("images", set())
        if new.get("unstable") or len(images) > 1:
            yield f"{name} · píxeles inestables"
        elif base.get("images") and images != base["images"]:
            yield f"{name} · píxeles distintos"
        old, device = base.get("device"), new.get("device")
        if old and not device:
            yield f"{name} · vuelve a la CPU · {new['fallback'] or 'sin motivo'}"
        elif old and old != device:
            yield f"{name} · cambia de dispositivo · {old} → {device}"
        if new.get("failures", 0) > base.get("failures", 0):
            yield f"{name} · fallos de la GPU · {base['failures']} → {new['failures']}"


def describe(environment):
    fields = ("system", "release", "machine", "cpu", "rustc")
    return " · ".join(str(environment[k]) for k in fields if environment.get(k)) or "sin registrar"


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--before", metavar="NOMBRE")
    parser.add_argument("--after", metavar="NOMBRE")
    parser.add_argument("--percent", default=5.0, type=float)
    args = parser.parse_args()
    if not math.isfinite(args.percent) or args.percent < 0:
        parser.error("Se requiere una tolerancia finita no negativa")
    (old, before), (new, after) = read(args.baseline, args.before), read(args.candidate, args.after)
    if old or new:
        print(f"Entorno: {describe(old)}")
        if describe(new) != describe(old):
            print(f"Entorno distinto en la candidata: {describe(new)}. Los tiempos no son comparables")
    issues = list(compare(before, after, args.percent))
    for issue in issues:
        print(issue)
    print(f"{len(issues)} avisos en {len(before)} casos con tolerancia del {args.percent:g} %")
    return int(bool(issues))


if __name__ == "__main__":
    raise SystemExit(main())
