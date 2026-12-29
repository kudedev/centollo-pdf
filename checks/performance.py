"""Juzga el rendimiento de una candidata contra el ruido medido.

Lee informes de variants.py: el de la candidata (la base contra la candidata) y
uno o más de ruido (la base contra una copia de sí misma). La tolerancia de
cada sesión es la mayor diferencia que da el ruido con el mismo número de
bloques que la candidata, probando todas las combinaciones de bloques de todos
los informes de ruido, con un margen. Solo avisa de lo que empeora más que esa
tolerancia. Una mejora se anota y se acepta.

La mediana sola engaña en las sesiones cortas con varios hilos: sus tiempos
saltan entre dos valores, también en la base contra su copia, y la mediana de
seis observaciones cae en uno u otro por azar. Por eso una diferencia solo
cuenta si además las observaciones de la candidata son peores que las de la
base en una prueba de rangos (Mann-Whitney exacta, una cola, p < 0,01).

Un aviso en una sesión no decide nada: con 96 comparaciones por medición,
alguna sale por azar. Se repite esa sesión con más bloques y solo cuenta si
vuelve a salir en la misma medida.

Un informe solo se juzga si está entero. Tiene que ser de los dos binarios que
se indican, con las mismas sesiones que el ruido, todos sus bloques, dos
observaciones por variante y bloque, y ninguna con error ni con carga ajena.
Una repetición tiene que ser de los binarios del aviso y traer todas sus
sesiones. Si algo falta no hay veredicto: la salida es 2.

Salida: 0 superado, 1 regresión, 2 no se puede juzgar y 3 solo avisos por
sesión, que hay que repetir.

Uso: performance.py --base BINARIO --candidate BINARIO [--flags AVISOS.json | --confirm AVISOS.json]
                    MEDICIÓN.json RUIDO.json [RUIDO.json ...]
  --flags    guarda los avisos por sesión para poder repetirlos
  --confirm  la medición es una repetición: solo cuentan los avisos de AVISOS.json"""
import argparse
from itertools import combinations
import json
from pathlib import Path
from statistics import median

import bench

METRICS = (("total_s", "motor"), ("cpu_s", "CPU"), ("real_s", "reloj"))
FLOOR = 1.   # % mínimo de tolerancia, por si el ruido medido sale casi nulo
MARGIN = 1.5  # el ruido entre dos mediciones es mayor que dentro de una sola
MIB = 2.     # margen de memoria añadido al ruido
ALPHA = .01  # probabilidad de que una diferencia así salga por azar
PASSES = 2   # variants.py recorre las variantes de ida y de vuelta en cada bloque
SHOWN = 4


class Invalid(ValueError):
    """El informe no sirve para juzgar."""


def title(key):
    document, page, cpus = key
    return f"{document}@{page} · CPU {cpus}"


def some(keys):
    """Unas pocas sesiones de una lista, para un mensaje."""
    names = sorted(title(k) for k in keys)
    return "; ".join(names[:SHOWN]) + (f" y {len(names) - SHOWN} más" if len(names) > SHOWN else "")


def sessions(report, label):
    """Observaciones de cada sesión por variante y bloque. Exige el informe entero."""
    try:
        names = [v["name"] for v in report["variants"]]
        hashes = [v["sha256"] for v in report["variants"]]
        blocks, observations = report["blocks"], report["observations"]
        different = {(c["document"], c["page"], c["cpus"]) for c in report["cases"] if not c["identical"]}
        cases = {(c["document"], c["page"], c["cpus"]) for c in report["cases"]}
    except (KeyError, TypeError):
        raise Invalid(f"{label} no es un informe de variants.py") from None
    if len(names) != 2 or names[0] == names[1]:
        raise Invalid(f"{label} no compara dos variantes")
    if not isinstance(blocks, int) or blocks < 1:
        raise Invalid(f"{label} no dice cuántos bloques tiene")
    if not observations:
        raise Invalid(f"{label} no tiene observaciones")
    rows, frames, busy = {}, set(), set()
    for o in observations:
        try:
            key = (o["document"], o["page"], o["cpus"])
            if "error" in o:
                raise Invalid(f"{label}: observación con error en {title(key)}: {o['error']}")
            frames.add((o["corpus"], o["side"]))
            if any(not isinstance(o[field], (int, float)) or o[field] <= 0
                   for field in ("total_s", "cpu_s", "real_s", "rss_mib")):
                raise Invalid(f"{label}: observación sin medidas en {title(key)}")
            if o["variant"] not in names or o["block"] not in range(blocks):
                raise Invalid(f"{label}: observación de otra variante u otro bloque en {title(key)}")
        except (KeyError, TypeError):
            raise Invalid(f"{label} tiene una observación incompleta") from None
        if o.get("idle") is not None and o["idle"] < bench.REST:
            busy.add(key)
        rows.setdefault(key, {n: {b: [] for b in range(blocks)} for n in names})[o["variant"]][o["block"]].append(o)
    if len(frames) != 1:
        raise Invalid(f"{label} mezcla corpus o tamaños")
    short = [key for key, found in rows.items()
             if any(len(found[n][b]) != PASSES for n in names for b in range(blocks))]
    if short:
        raise Invalid(f"{label}: faltan o sobran observaciones en {len(short)} sesiones: {some(short)}")
    if cases != rows.keys():
        raise Invalid(f"{label}: los casos no son los de las observaciones: {some(cases ^ rows.keys())}")
    if busy:
        raise Invalid(f"{label}: observaciones con carga ajena en {len(busy)} sesiones: {some(busy)}")
    return dict(names=names, hashes=hashes, blocks=blocks, rows=rows, different=different, frame=frames.pop())


def gain(rows, names, blocks, field):
    """Mejora en % de la segunda variante sobre la primera, con estos bloques."""
    a = median(o[field] for b in blocks for o in rows[names[0]][b])
    b = median(o[field] for b in blocks for o in rows[names[1]][b])
    return 100 * (1 - b / a), a, b


def chance(low, high):
    """Probabilidad de que `high` quede tan por encima de `low` solo por azar.

    Prueba de Mann-Whitney exacta de una cola, con rangos medios en los empates."""
    pooled = sorted(low + high)
    # Rangos medios multiplicados por dos, para contar con enteros.
    rank = {}
    for value in set(pooled):
        first = pooled.index(value)
        rank[value] = 2 * first + pooled.count(value) + 1
    ranks = [rank[v] for v in pooled]
    observed = sum(rank[v] for v in high)
    # ways[k][s]: subconjuntos de k observaciones cuyos rangos suman s.
    ways = [dict() for _ in range(len(high) + 1)]
    ways[0][0] = 1
    for r in ranks:
        for k in range(len(high) - 1, -1, -1):
            for total, count in ways[k].items():
                ways[k + 1][total + r] = ways[k + 1].get(total + r, 0) + count
    counts = ways[len(high)]
    return sum(c for total, c in counts.items() if total >= observed) / sum(counts.values())


def samples(rows, name, blocks, field):
    return [o[field] for b in blocks for o in rows[name][b]]


def memory(rows, name, blocks):
    """Memoria máxima típica de una sesión. La mediana, y no el máximo: con
    varios hilos una sola observación se va 20 MiB arriba en cualquier binario."""
    return median(samples(rows, name, blocks, "rss_mib"))


def flagged(candidate, blocks, flags):
    """Lo que --flags guarda de una medición con avisos."""
    base, other = candidate["hashes"]
    return dict(base=base, candidate=other, blocks=blocks, flags=[list(f) for f in flags],
                sessions=sorted({f"{document}@{page}" for document, page, *_ in flags}))


def judge(candidate, noises, known=None):
    """Veredicto de una medición entera, o de una repetición si `known` trae
    los avisos de la medición que se repite."""
    names, measured, used = candidate["names"], candidate["rows"], candidate["blocks"]
    quiet = []
    for index, noise in enumerate(noises, 1):
        label = f"El ruido {index}"
        if set(noise["hashes"]) != {candidate["hashes"][0]}:
            raise Invalid(f"{label} no compara la base de la candidata consigo misma")
        if noise["frame"] != candidate["frame"]:
            raise Invalid(f"{label} es de otro corpus u otro tamaño")
        missing = measured.keys() - noise["rows"].keys()
        if missing:
            raise Invalid(f"{label} no tiene sesiones de la candidata: {some(missing)}")
        absent = noise["rows"].keys() - measured.keys()
        if absent and known is None:
            raise Invalid(f"A la medición le faltan {len(absent)} sesiones del ruido {index}: {some(absent)}")
        quiet.append((noise["names"], noise["rows"],
                      list(combinations(range(noise["blocks"]), min(used, noise["blocks"])))))
    if candidate["hashes"][0] == candidate["hashes"][1]:
        raise Invalid("La medición compara la base consigo misma")
    if known is not None:
        if (known["base"], known["candidate"]) != tuple(candidate["hashes"]):
            raise Invalid("La repetición no es de los binarios del aviso")
        if not known["flags"]:
            raise Invalid("No hay avisos que repetir")
        if used < known["blocks"]:
            raise Invalid(f"La repetición tiene {used} bloques y la medición del aviso, {known['blocks']}")
        wanted = {(document, page, cpus) for document, page, cpus, _ in known["flags"]}
        if wanted - measured.keys():
            raise Invalid(f"La repetición no trae sesiones con aviso: {some(wanted - measured.keys())}")
        known = {tuple(flag) for flag in known["flags"]}

    def limit(key, field):
        return max(FLOOR, MARGIN * max(abs(gain(still[key], calm, s, field)[0])
                                       for calm, still, subsets in quiet for s in subsets))

    lines = [f"Base {names[0]} y candidata {names[1]}, {used} bloques. Tolerancia: {MARGIN} veces el mayor ruido de"
             f" {sum(len(n[2]) for n in quiet)} combinaciones de bloques en {len(quiet)} mediciones, y al menos {FLOOR} %",
             f"{'sesión':<18}{'CPU':<18}{'base ms':>9}{'cand. ms':>9}"
             + "".join(f"{t:>8} %{'± ruido':>8}" for _, t in METRICS) + f"{'RSS MiB':>9}"]
    hard = [f"{title(key)} · imágenes distintas" for key in sorted(candidate["different"])]
    flags, texts, better, loose, sums = [], {}, [], [], {}
    for key, rows in measured.items():
        document, page, cpus = key
        line = f"{document + '@' + str(page):<18}{cpus:<18}"
        for field, metric in METRICS:
            value, a, b = gain(rows, names, range(used), field)
            allowed = limit(key, field)
            if field == "total_s":
                line += f"{a * 1e3:9.1f}{b * 1e3:9.1f}"
                total_a, total_b = sums.get(cpus, (0, 0))
                sums[cpus] = total_a + a, total_b + b
            line += f"{value:+8.1f}  {allowed:8.1f}"
            base, cand = (samples(rows, n, range(used), field) for n in names)
            slower, faster = chance(base, cand), chance(cand, base)
            text = (f"{title(key)} · {metric} · {value:+.1f} % con tolerancia de ±{allowed:.1f} %"
                    f" y p = {min(slower, faster):.4f}")
            if value < -allowed and slower < ALPHA:
                flags.append((document, page, cpus, metric))
                texts[flags[-1]] = text
            elif value > allowed and faster < ALPHA:
                better.append(text)
            elif abs(value) > allowed:
                loose.append(text)
        before, after = memory(rows, names[0], range(used)), memory(rows, names[1], range(used))
        drift = max(abs(memory(still[key], calm[0], s) - memory(still[key], calm[1], s))
                    for calm, still, subsets in quiet for s in subsets)
        line += f"{after - before:+9.1f}"
        allowed = MARGIN * drift + MIB
        if after - before > allowed:
            more = chance(*(samples(rows, n, range(used), "rss_mib") for n in names))
            text = (f"{title(key)} · memoria · {before:.1f} → {after:.1f} MiB"
                    f" con tolerancia de {allowed:.1f} y p = {more:.4f}")
            if more < ALPHA:
                flags.append((document, page, cpus, "memoria"))
                texts[flags[-1]] = text
            else:
                loose.append(text)
        lines.append(line)
    # La suma solo se juzga con todas las sesiones: en una repetición no está.
    for cpus, (a, b) in sums.items() if known is None else ():
        value, allowed = 100 * (1 - b / a), FLOOR
        for calm, still, subsets in quiet:
            for s in subsets:
                pairs = [gain(still[key], calm, s, "total_s")[1:] for key in measured if key[2] == cpus]
                allowed = max(allowed, MARGIN * abs(100 * (1 - sum(y for _, y in pairs) / sum(x for x, _ in pairs))))
        lines.append(f"{'suma de medianas':<18}{cpus:<18}{a * 1e3:9.1f}{b * 1e3:9.1f}{value:+8.1f}  {allowed:8.1f}")
        text = f"suma de las sesiones · CPU {cpus} · motor · {value:+.1f} % con tolerancia de ±{allowed:.1f} %"
        if value < -allowed:
            hard.append(text)
        elif value > allowed:
            better.append(text)
    lines += ["Fuera de la tolerancia pero dentro del azar: " + text for text in loose]
    lines += ["Mejora: " + text for text in better]
    found = flags
    if known is not None:
        lines += ["Aviso nuevo en la repetición, sin confirmar: " + texts[flag] for flag in flags if flag not in known]
        flags = [flag for flag in flags if flag in known]
    lines += ["Regresión mayor que el ruido: " + text for text in hard]
    word = "Regresión confirmada" if known is not None else "Aviso por sesión, a repetir"
    lines += [f"{word}: {texts[flag]}" for flag in flags]
    if known is not None:
        lines.append(f"{len(flags)} avisos confirmados de {len(known)}, {len(hard)} regresiones más y {len(better)} mejoras"
                     f" en {len(measured)} sesiones")
    else:
        lines.append(f"{len(hard)} regresiones, {len(flags)} avisos por sesión y {len(better)} mejoras"
                     f" en {len(measured)} sesiones")
    # 1: hay algo que decide ya. 3: solo avisos por sesión, que hay que repetir.
    code = 1 if hard or (known is not None and flags) else 3 if flags else 0
    return dict(code=code, lines=lines, hard=hard, flags=flags, found=found, better=better, loose=loose)


def load(path, label):
    try:
        return json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise Invalid(f"{label} no se puede leer: {error}") from None


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--base", required=True, type=Path, help="Binario de la base que se midió")
    parser.add_argument("--candidate", required=True, type=Path, help="Binario de la candidata que se midió")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--flags", type=Path)
    mode.add_argument("--confirm", type=Path)
    parser.add_argument("measurement", type=Path)
    parser.add_argument("noise", nargs="+", type=Path)
    args = parser.parse_args(arguments)
    try:
        candidate = sessions(load(args.measurement, "La medición"), "La medición")
        for label, binary, measured in zip(("la base", "la candidata"), (args.base, args.candidate), candidate["hashes"]):
            if not binary.is_file() or bench.digest(binary) != measured:
                raise Invalid(f"La medición no es de {label} indicada: {binary}")
        noises = [sessions(load(path, f"El ruido {path.name}"), f"El ruido {path.name}") for path in args.noise]
        known = None
        if args.confirm:
            known = load(args.confirm, "La lista de avisos")
            if not isinstance(known, dict) or not {"base", "candidate", "blocks", "flags"} <= known.keys():
                raise Invalid("La lista de avisos no es de performance.py")
        result = judge(candidate, noises, known)
    except Invalid as error:
        print(f"No se puede juzgar: {error}")
        return 2
    print("\n".join(result["lines"]))
    if args.flags:
        args.flags.write_text(json.dumps(flagged(candidate, candidate["blocks"], result["found"])), encoding="utf-8")
    return result["code"]


if __name__ == "__main__":
    raise SystemExit(main())
