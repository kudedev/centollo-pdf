"""Compara variantes del adaptador en bloques alternados.

Cada bloque recorre las variantes en un orden y en el contrario (C E E C), con un
proceso nuevo por observación y el equipo en reposo. Guarda todas las
observaciones, exige que las imágenes coincidan y calcula la mejora de cada
pareja, también al quitar cualquiera de los bloques. Sin --pair, compara cada
variante con la primera. Una caída a la CPU no es una aceleración, así que
anota las muestras que calculó la GPU en cada pasada."""
import argparse
import json
from pathlib import Path
from statistics import median
import tempfile

import bench


def variant(text):
    name, _, rest = text.partition("=")
    binary, *env = rest.split(",")
    if not name or not Path(binary).is_file():
        raise argparse.ArgumentTypeError(f"Falta el binario de {name or text}")
    return dict(name=name, binary=binary, env=dict(v.split("=", 1) for v in env))


def corpus(text):
    name, separator, folder = text.partition("=")
    return (name, Path(folder)) if separator else (Path(text).name, Path(text))


def gain(base, other):
    return round(100 * (1 - median(other) / median(base)), 2)


def pair(text):
    base, separator, other = text.partition(":")
    if not (base and separator and other):
        raise argparse.ArgumentTypeError(f"Se esperaba BASE:VARIANTE en {text}")
    return base, other


def summary(observations, names, blocks, pairs):
    """Tiempo total es abrir.s + pagina.s. La mejora es positiva si la segunda
    variante de la pareja tarda menos que la primera."""
    result, times = {}, {}
    for name in names:
        rows = [o for o in observations if o["variant"] == name]
        good = [o for o in rows if "error" not in o]
        times[name] = {k: [(o["block"], o[k]) for o in good] for k in ("total_s", "cpu_s", "real_s")}
        result[name] = dict(valid=len(good), errors=sorted({o["error"] for o in rows if "error" in o}))
        if good:
            total = [o["total_s"] for o in good]
            result[name] |= dict(
                median_ms=round(median(total) * 1e3, 2), min_ms=round(min(total) * 1e3, 2),
                max_ms=round(max(total) * 1e3, 2),
                process_ms=round(median(o["real_s"] for o in good) * 1e3, 2),
                cpu_ms=round(median(o["cpu_s"] for o in good) * 1e3, 1),
                rss_mib=round(max(o["rss_mib"] for o in good), 1))
            reports = [o["report"]["gpu"] for o in good if o.get("report", {}).get("gpu")]
            if any(g["candidates"] for g in reports):
                whole = [g["used"] + g["recovered"] + g["cpu"] for g in reports]
                result[name]["gpu"] = dict(
                    device=next((g["device"]["name"] for g in reports if g["device"]), None),
                    share=[round(g["used"] / max(w, 1), 3) for g, w in zip(reports, whole)],
                    failures=sum(g["failures"] for g in reports),
                    fallback=sorted({g["fallback"] for g in reports if g["fallback"]}))
    gains = []
    for base, name in pairs:
        if not times[name]["total_s"] or not times[base]["total_s"]:
            continue
        pick = lambda n, key, skip=None: [v for b, v in times[n][key] if b != skip]
        item = dict(base=base, variant=name) | {
            f"{key[:-2]}_gain": gain(pick(base, key), pick(name, key)) for key in ("total_s", "cpu_s", "real_s")}
        item["rss_mib"] = round(result[name]["rss_mib"] - result[base]["rss_mib"], 1)
        if blocks > 1:
            item["without_block"] = [
                gain(pick(base, "total_s", b), pick(name, "total_s", b)) for b in range(blocks)
                if pick(base, "total_s", b) and pick(name, "total_s", b)]
        gains.append(item)
    return result, gains


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--variant", action="append", type=variant, required=True,
                        metavar="NOMBRE=BINARIO[,CLAVE=VALOR]")
    parser.add_argument("--corpus", action="append", type=corpus, required=True,
                        metavar="[NOMBRE=]CARPETA", help="Carpeta con los singularidad_*.pdf")
    parser.add_argument("--documents", nargs="+", default=["enigma"], metavar="NOMBRE[@PÁGINA]")
    parser.add_argument("--sides", nargs="+", type=int, default=[992])
    parser.add_argument("--cpus", nargs="+", default=[""], help="CPU lógicas en Linux, como 0-7 0-11")
    parser.add_argument("--blocks", type=int, default=3)
    parser.add_argument("--pair", action="append", type=pair, metavar="BASE:VARIANTE", dest="pairs")
    parser.add_argument("--timeout", type=float, default=90)
    parser.add_argument("--allow-different", action="store_true",
                        help="No exigir la misma imagen en todas las variantes")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    names = [v["name"] for v in args.variant]
    pairs = args.pairs or [(names[0], n) for n in names[1:]]
    if missing := {n for p in pairs for n in p} - set(names):
        parser.error("Parejas con variantes que faltan: " + ", ".join(sorted(missing)))
    order = args.variant + args.variant[::-1]
    observations, cases, issues = [], [], []
    with tempfile.TemporaryDirectory(prefix="centollo-variants-") as folder:
        for label, directory in args.corpus:
            for item in args.documents:
                document, _, page = item.partition("@")
                pdf = directory / f"singularidad_{document}.pdf"
                for side in args.sides:
                    for cpus in args.cpus:
                        case = dict(corpus=label, document=document, page=int(page or 1),
                                    side=side, cpus=cpus)
                        rows = []
                        for block in range(args.blocks):
                            for v in order:
                                free = bench.rest()
                                row = bench.session(v["binary"], pdf, side, case["page"], folder,
                                                    args.timeout, bench.cpu_list(cpus), v["env"])
                                if "error" not in row:
                                    row["total_s"] = round(row["open_s"] + row["draw_s"], 6)
                                rows.append(dict(variant=v["name"], block=block, idle=free) | row)
                        images = {r["sha256"] for r in rows if "sha256" in r}
                        stats, gains = summary(rows, names, args.blocks, pairs)
                        case |= dict(identical=len(images) == 1, summary=stats, gains=gains)
                        name = f"{label} {document}@{case['page']} {side}px cpu {cpus or 'todas'}"
                        if len(images) > 1 and not args.allow_different:
                            issues.append(f"{name}: imágenes distintas")
                        issues.extend(f"{name} {n}: {e}" for n in names for e in stats[n]["errors"])
                        busy = [r["idle"] for r in rows if r["idle"] is not None
                                and r["idle"] < bench.REST]
                        if busy:
                            issues.append(f"{name}: {len(busy)} pasadas con carga ajena")
                        observations.extend(case_row(case, r) for r in rows)
                        cases.append(case)
                        print(f"{name} {'igual' if case['identical'] else 'DISTINTA'}")
                        for n in names:
                            s = stats[n]
                            if not s["valid"]:
                                print(f"  {n:<4} sin pasadas válidas")
                                continue
                            text = (f"  {n:<4} {s['median_ms']:9.1f} ms ({s['min_ms']:.1f}–{s['max_ms']:.1f})"
                                    f"  CPU {s['cpu_ms']:9.0f} ms  RSS {s['rss_mib']:5.0f} MiB")
                            if g := s.get("gpu"):
                                share = [f"{100 * v:.0f}" for v in g["share"]]
                                text += f"  GPU {'/'.join(share)} % {' '.join(g['fallback'])}"
                            print(text)
                        for g in gains:
                            print(f"  {g['base']}→{g['variant']}  mejora {g['total_gain']:+.1f} %"
                                  f" {g.get('without_block', '')}  CPU {g['cpu_gain']:+.1f} %"
                                  f"  reloj {g['real_gain']:+.1f} %  RSS {g['rss_mib']:+.0f} MiB", flush=True)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(dict(
            environment=bench.environment(), blocks=args.blocks,
            variants=[dict(name=v["name"], sha256=bench.digest(v["binary"]), env=v["env"])
                      for v in args.variant],
            cases=cases, observations=observations), indent=1, ensure_ascii=False) + "\n")
    print("\n".join(issues) if issues else "Sin incidencias")
    return int(bool(issues))


def case_row(case, row):
    keys = ("corpus", "document", "page", "side", "cpus")
    return {k: case[k] for k in keys} | row


if __name__ == "__main__":
    raise SystemExit(main())
