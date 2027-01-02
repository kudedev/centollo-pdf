"""Comprueba que dos compilaciones del motor dan la misma salida.

`run` recorre un manifiesto de PDF con centollo-arena y con el ejemplo
text_pages y guarda un informe: la huella de cada imagen y de cada texto, los
eventos sin tiempos, los mensajes de error y los códigos de salida. `compare`
enfrenta dos informes del mismo manifiesto. Una página que falta o sobra, un
plazo agotado en cualquiera de los dos y un informe que no cubre el manifiesto
son fallos, nunca un «igual». Tampoco lo es un proceso que termina mal, aunque
los dos terminen igual de mal: un PDF dañado da un error que el programa
cuenta y sale con 0 o 1, y cualquier otra cosa es una terminación anormal.
`manifest` crea el manifiesto con una compilación de referencia. Los tiempos no se comparan aquí: para eso están variants.py y
regressions.py.

Con `--probe`, `run` recorre además el ejemplo identity_probe, que entra por
donde los otros dos no pasan: el lector secuencial de texto, con la posición
de cada carácter, y la edición, con las consultas de estructura, la
serialización de objetos y las copias guardadas de un juego fijo de cambios,
una incremental y otra completa. De una copia guardada se compara todo menos
el identificador de la revisión, que es aleatorio."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from fnmatch import fnmatch
import hashlib
import json
from pathlib import Path
import queue
import re
import shutil
import tempfile

import bench

LABELS = ("la base", "la candidata")
# Órdenes de text_pages: en orden de flujo y en orden de lectura.
MODES = dict(raw=["--raw"], reading=[])
# Modo de identity_probe: todas las páginas con un solo TextReader.
READER = "reader"
# Lo que deja identity_probe al editar un documento que consigue abrir.
QUERIES, EDITS = "consultas.txt", "ediciones.txt"
# Final de un PDF guardado por el motor, con la posición de su tabla de referencias.
END = re.compile(rb"startxref\n(\d+)\n%%EOF\n\Z")
# Un valor suelto como lo escribe el motor: referencia, número, palabra, nombre,
# cadena literal de caracteres imprimibles o cadena hexadecimal.
PRINTABLE = rb"[ -'*-\[\]-~]"
ATOM = re.compile(rb"\d+ \d+ R|-?\d+(?:\.\d+)?|true|false|null"
                  rb"|/(?:#[0-9A-F]{2}|[^\x00-\x20\x7f-\xff#()<>\[\]{}/%])*"
                  rb"|\(" + PRINTABLE + rb"*\)|<[0-9A-F]*>")
# El valor de /ID tras guardar: el identificador del archivo y el de la
# revisión, que son 16 bytes al azar en cada guardado.
PAIR = re.compile(rb"\[(?:<[0-9A-F]*>|\(" + PRINTABLE + rb"*\)) (<[0-9A-F]{32}>|\(" + PRINTABLE + rb"{16}\)) \]")
# Niveles de diccionarios y arrays que se siguen dentro del tráiler.
DEPTH = 64
# Una posición, una longitud o una cuenta: un entero sin signo de veinte cifras
# como mucho, que son las de 2^64. Con más no es de ningún archivo, y pasadas
# unas miles `int` no lo convierte.
WHOLE = re.compile(rb"\d{1,20}")
# Una tabla de referencias como la escribe el motor: subsecciones con su primer
# número y su cuenta, y una fila de veinte bytes por objeto.
SECTION = re.compile(rb"\d{1,20} (\d{1,20})\n")
ROWS = re.compile(rb"(?:\d{10} \d{5} [nf] \n)*")
# El principio y el final del objeto de un flujo de referencias.
HEAD = re.compile(rb"\d{1,20} 0 obj\n")
OPEN, CLOSE = b"\nstream\n", b"\nendstream\nendobj\n"
SHOWN = 240
# Códigos con los que salen centollo-arena y text_pages cuando funcionan: 0, o
# 1 si el PDF o alguna de sus páginas dio un error.
NORMAL = (0, 1)


def identifier(manifest):
    """Huella del manifiesto. Los informes de manifiestos distintos no se comparan."""
    return hashlib.sha256(json.dumps(manifest, sort_keys=True).encode()).hexdigest()


def events(text):
    """Separa la apertura, las páginas y lo demás, sin tiempos ni versión."""
    opened, pages, other = None, {}, []
    for line in text.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            event = None
        if not isinstance(event, dict):
            other.append(line)
            continue
        event.pop("s", None)
        step = event.pop("paso", None)
        if step == "abrir" and opened is None:
            opened = event
        elif step == "pagina" and isinstance(event.get("n"), int) and str(event["n"]) not in pages:
            pages[str(event.pop("n"))] = event
        else:
            if step == "motor":
                event.pop("version", None)
            other.append(dict(paso=step) | event)
    return opened, pages, other


def measures(run):
    return dict(status=run["status"], expired=run["expired"], stderr=run["stderr"],
                real_s=round(run["real_s"], 3), rss_mib=round(run["rss_mib"], 1))


def draw(command, pdf, doc, side, timeout, folder):
    """Dibuja las páginas del manifiesto en un proceso de centollo-arena."""
    prefix = Path(folder) / "p"
    run = bench.execute([*command, pdf, side, prefix, *doc["pages"]], timeout)
    opened, pages, other = events(run["stdout"])
    for n in doc["pages"]:
        image = Path(f"{prefix}_p{n}.ppm")
        if image.is_file():
            pages.setdefault(str(n), {})["sha256"] = bench.digest(image)
            image.unlink()
    extra = sorted(p.name for p in Path(folder).iterdir())
    return measures(run) | dict(open=opened, pages=pages, other=other, extra=extra)


def extract(command, pdf, mode, timeout, folder):
    """Extrae el texto de todas las páginas en un proceso de text_pages, o de
    identity_probe en el modo del lector secuencial."""
    out = Path(folder) / mode
    run = bench.execute([*command, pdf, out, *MODES.get(mode, [])], timeout)
    pages = {}
    if out.is_dir():
        for file in out.iterdir():
            pages[file.stem if file.suffix == ".txt" else file.name] = bench.digest(file)
        shutil.rmtree(out)
    return measures(run) | dict(pages=pages)


def after(data, pos, depth=0):
    """Posición que sigue a un valor escrito por el motor, o None si no lo es."""
    if data.startswith(b"<<", pos):
        found = keys(data, pos, depth)
        return found and found[1]
    if not data.startswith(b"[", pos):
        atom = ATOM.match(data, pos)
        return atom and atom.end()
    if depth >= DEPTH:
        return None
    pos += 1
    while not data.startswith(b"]", pos):
        pos = after(data, pos, depth + 1)
        if pos is None or not data.startswith(b" ", pos):
            return None
        pos += 1
    return pos + 1


def keys(data, pos, depth=0):
    """Las claves de un diccionario escrito por el motor, cada una con el
    intervalo de su valor, y la posición que sigue al diccionario. None si no
    es uno. Lo que hay dentro de un valor no cuenta: ni las claves de un
    diccionario anidado ni el texto de una cadena."""
    if not data.startswith(b"<<", pos) or depth >= DEPTH:
        return None
    pos += 2
    found = []
    while data.startswith(b" /", pos):
        key = ATOM.match(data, pos + 1)
        stop = after(data, key.end() + 1, depth + 1) if data.startswith(b" ", key.end()) else None
        if stop is None:
            return None
        found.append((key.group(), key.end() + 1, stop))
        pos = stop
    return (found, pos + 3) if data.startswith(b" >>", pos) else None


def rows(data, pos):
    """Posición que sigue a las subsecciones de una tabla de referencias
    escrita por el motor, o None si alguna no tiene las filas que dice."""
    while True:
        head = SECTION.match(data, pos)
        if not head:
            return pos
        count = int(head.group(1))
        pos = head.end() + 20 * count
        if count > len(data) or not ROWS.fullmatch(data, head.end(), pos):
            return None


def trailer(data):
    """Las claves del tráiler de la última revisión de un PDF guardado por el
    motor, que es un diccionario suelto tras su tabla de referencias o el de
    un flujo de referencias. None si el final del archivo no tiene esa forma:
    `startxref` tiene que apuntar a una tabla bien formada, o a un flujo de
    tipo /XRef, y lo que empieza ahí tiene que acabar justo donde empieza
    `startxref`. Así no pasa por tráiler otro objeto con un flujo, ni la tabla
    o el flujo de una revisión anterior. Si lleva /Prev, es una posición
    anterior a la de esta revisión."""
    end = END.search(data, max(0, len(data) - 64))
    if not end:
        return None
    start = int(end.group(1))
    if data.startswith(b"xref\n", start):
        first = rows(data, start + 5)
        found = keys(data, first + 8) if first is not None and data.startswith(b"trailer\n", first) else None
        closed = found and found[1] + 1 == end.start() and data.startswith(b"\n", found[1])
        values = {key: data[a:b] for key, a, b in found[0]} if closed else {}
    else:
        head = HEAD.match(data, start)
        found = keys(data, head.end()) if head else None
        values = {key: data[a:b] for key, a, b in found[0]} if found else {}
        length = values.get(b"/Length", b"")
        stop = found[1] + len(OPEN) + int(length) if found and WHOLE.fullmatch(length) else -1
        closed = (found and values.get(b"/Type") == b"/XRef" and data.startswith(OPEN, found[1])
                  and data.startswith(CLOSE, stop) and stop + len(CLOSE) == end.start())
    if not closed or len(values) != len(found[0]):
        return None
    previous = values.get(b"/Prev")
    if previous is not None and not (WHOLE.fullmatch(previous) and int(previous) < start):
        return None
    return found[0]


def revision(data):
    """Intervalo que ocupa el identificador de la revisión en un PDF guardado
    por el motor, o None si no lo lleva. Es el segundo elemento de la clave
    /ID del propio tráiler de la última revisión, y nada más: un /ID de un
    diccionario anidado en el tráiler, el de otro objeto, el del tráiler de
    una revisión anterior y el mismo texto dentro de una cadena sí se comparan."""
    ids = [span for key, *span in trailer(data) or [] if key == b"/ID"]
    pair = PAIR.fullmatch(data, *ids[0]) if len(ids) == 1 else None
    return pair and pair.span(1)


def saved(path):
    """Huella de una copia guardada, sin el identificador de la revisión."""
    data = Path(path).read_bytes()
    span = revision(data)
    parts = [data[:span[0]], b"<revision>", data[span[1]:]] if span else [data]
    digest = hashlib.sha256()
    for part in parts:
        digest.update(part)
    return dict(sha256=digest.hexdigest(), revision=bool(span))


def edit(command, pdf, doc, timeout, folder):
    """Consulta y edita un documento en un proceso de identity_probe."""
    out = Path(folder) / "edits"
    run = bench.execute([*command, pdf, out, *doc["pages"]], timeout)
    files = {}
    if out.is_dir():
        for file in sorted(out.iterdir()):
            files[file.name] = saved(file) if file.suffix == ".pdf" else dict(sha256=bench.digest(file))
        shutil.rmtree(out)
    return measures(run) | dict(files=files)


def document(doc, corpus, arena, text, side, timeout, cpus, probe=None):
    """Resultado de un PDF. Toma un grupo de CPU libre mientras trabaja."""
    pdf = Path(corpus) / doc["file"]
    if not pdf.is_file() or bench.digest(pdf) != doc["sha256"]:
        return dict(error="El PDF no es el del manifiesto")
    taken = cpus.get()
    prefix = ["taskset", "-c", taken] if taken else []
    try:
        with tempfile.TemporaryDirectory(prefix="centollo-identity-") as folder:
            result = dict(arena=draw([*prefix, arena], pdf, doc, doc.get("side", side), timeout, folder))
            if doc.get("text"):
                result["text"] = {m: extract([*prefix, text], pdf, m, timeout, folder) for m in MODES}
                if probe:
                    result["text"][READER] = extract([*prefix, probe, "reader"], pdf, READER, timeout, folder)
            if probe:
                result["edits"] = edit([*prefix, probe, "edits"], pdf, doc, timeout, folder)
            return result
    finally:
        cpus.put(taken)


def groups(cpus, jobs):
    """Un grupo de CPU por proceso simultáneo. Todos del mismo tamaño, porque
    el motor usa tantos hilos como CPU tenga permitidas."""
    if not cpus:
        return [None] * jobs, None
    sizes = {len(bench.cpu_list(c)) for c in cpus}
    if len(sizes) != 1 or 0 in sizes:
        raise ValueError("Los grupos de CPU deben tener el mismo tamaño")
    return list(cpus), sizes.pop()


def measure(manifest, corpus, arena, text, cpus=None, jobs=1, progress=None, probe=None):
    """Informe de una compilación sobre el manifiesto. Con `probe`, también el
    lector secuencial y la edición."""
    free = queue.Queue()
    sets, threads = groups(cpus, jobs)
    for item in sets:
        free.put(item)
    side, timeout = manifest["side"], manifest["timeout"]

    def one(doc):
        result = document(doc, corpus, arena, text, side, timeout, free, probe)
        if progress:
            progress(doc["file"], result)
        return doc["file"], result

    with ThreadPoolExecutor(len(sets)) as pool:
        cases = dict(pool.map(one, manifest["documents"]))
    binaries = dict(arena=bench.digest(arena), text=bench.digest(text))
    if probe:
        binaries["probe"] = bench.digest(probe)
    return dict(manifest=identifier(manifest), threads=threads, environment=bench.environment(),
                binaries=binaries, probe=bool(probe), cases=cases)


def brief(value):
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False, sort_keys=True)
    text = " ".join(text.split())
    return text if len(text) <= SHOWN else text[:SHOWN] + "…"


def both(found):
    return " y en ".join(found)


def abnormal(run):
    """Por qué un proceso no terminó como termina ante un PDF dañado: lo mató
    una señal, salió con un código que no es de los suyos o dejó un pánico.
    None si terminó bien. El plazo agotado se avisa aparte."""
    status = run["status"]
    if run["expired"]:
        return None
    if status not in NORMAL:
        return f"señal {-status}" if status < 0 else f"código {status}"
    return "pánico" if "panicked at" in run["stderr"] else None


def process(name, a, b, explained):
    """Plazo, terminación, código de salida y mensajes de un proceso en los dos
    informes. `explained` dice si el programa contó el error de un código 1.
    El aviso enseña los mensajes abreviados, pero la comparación es completa."""
    late = [label for label, run in zip(LABELS, (a, b)) if run["expired"]]
    if late:
        yield f"{name} · plazo agotado en {both(late)}"
    # Dos procesos que terminan igual de mal no son un «igual».
    broken = {}
    for label, run in zip(LABELS, (a, b)):
        reason = abnormal(run)
        if reason is None and run["status"] == 1 and not run["expired"] and not explained(run):
            reason = "código 1 sin error que lo explique"
        if reason:
            broken.setdefault(reason, []).append(label)
    for reason, found in broken.items():
        yield f"{name} · terminación anormal ({reason}) en {both(found)}"
    if a["status"] != b["status"] and not broken:
        yield f"{name} · código de salida · {a['status']} → {b['status']}"
    if a["stderr"] != b["stderr"]:
        yield f"{name} · mensajes · {brief(a['stderr'])} → {brief(b['stderr'])}"


def record(run, n):
    """Lo que dio una página. Si el documento no se abrió, su error vale para todas."""
    if run["open"] and "error" in run["open"]:
        return dict(error=run["open"]["error"])
    return run["pages"].get(n)


def failed(run):
    """Si centollo-arena contó un error: al abrir el documento o en una página."""
    return bool(run["open"] and "error" in run["open"]) or any("error" in page for page in run["pages"].values())


def drawing(name, doc, a, b):
    """Avisos del dibujo de un documento y páginas que se pudieron comparar."""
    issues, compared = list(process(f"{name} · dibujo", a, b, failed)), 0
    for field, title in (("open", "apertura"), ("other", "otros eventos"), ("extra", "archivos de más")):
        if a[field] != b[field]:
            issues.append(f"{name} · {title} · {brief(a[field])} → {brief(b[field])}")
    wanted = [str(n) for n in doc["pages"]]
    for label, run in zip(LABELS, (a, b)):
        for n in sorted(set(run["pages"]) - set(wanted)):
            issues.append(f"{name} p. {n} · sobra en {label}")
    for n in wanted:
        found = record(a, n), record(b, n)
        missing = [label for label, r in zip(LABELS, found) if r is None]
        if missing:
            issues.append(f"{name} p. {n} · falta en {both(missing)}")
            continue
        blank = [label for label, r in zip(LABELS, found) if "error" not in r and not ("sha256" in r and "px" in r)]
        if blank:
            issues.append(f"{name} p. {n} · sin imagen ni error en {both(blank)}")
            continue
        compared += 1
        x, y = found
        if "error" in x or "error" in y:
            if x != y:
                issues.append(f"{name} p. {n} · error · {brief(x.get('error', 'dibujada'))}"
                              f" → {brief(y.get('error', 'dibujada'))}")
        elif x["sha256"] != y["sha256"]:
            issues.append(f"{name} p. {n} · píxeles distintos")
        elif x != y:
            issues.append(f"{name} p. {n} · medidas · {brief(x)} → {brief(y)}")
    return issues, compared


def refused(run):
    """Si text_pages contó un error: lo deja en la última línea de sus mensajes."""
    lines = run["stderr"].splitlines()
    return bool(lines) and lines[-1].startswith("Error: ")


def reading(name, doc, a, b, modes=tuple(MODES)):
    """Avisos del texto de un documento y páginas que se pudieron comparar."""
    issues, compared = [], 0
    for mode in modes:
        title = f"{name} · texto {mode}"
        x, y = a.get(mode), b.get(mode)
        missing = [label for label, run in zip(LABELS, (x, y)) if run is None]
        if missing:
            issues.append(f"{title} · falta en {both(missing)}")
            continue
        issues.extend(process(title, x, y, refused))
        for label, run in zip(LABELS, (x, y)):
            failed = sum(line.startswith("Página ") for line in run["stderr"].splitlines())
            if run["expired"]:
                continue
            # La lectura es más estricta que el dibujo: puede rechazar el documento entero.
            if not run["pages"] and not failed:
                if not (run["status"] and run["stderr"]):
                    issues.append(f"{title} · sin texto ni error en {label}")
            elif len(run["pages"]) + failed != doc["count"]:
                issues.append(f"{title} · {len(run['pages'])} textos y {failed} errores"
                              f" para {doc['count']} páginas en {label}")
        for n in sorted(set(x["pages"]) | set(y["pages"]), key=lambda n: (len(n), n)):
            absent = [label for label, run in zip(LABELS, (x, y)) if n not in run["pages"]]
            if absent:
                issues.append(f"{title} p. {n} · falta en {both(absent)}")
                continue
            compared += 1
            if x["pages"][n] != y["pages"][n]:
                issues.append(f"{title} p. {n} · texto distinto")
    return issues, compared


def editing(name, a, b):
    """Avisos de la edición de un documento y archivos que se pudieron comparar:
    las consultas, lo serializado y cada copia guardada."""
    title = f"{name} · edición"
    missing = [label for label, run in zip(LABELS, (a, b)) if run is None]
    if missing:
        return [f"{title} · falta en {both(missing)}"], 0
    issues, compared = list(process(title, a, b, refused)), 0
    empty, partial = [], []
    for label, run in zip(LABELS, (a, b)):
        if run["expired"]:
            continue
        # La sonda deja siempre sus dos registros, salvo que no abra el documento.
        if not run["files"]:
            if not (run["status"] and run["stderr"]):
                empty.append(label)
        elif not {QUERIES, EDITS} <= set(run["files"]):
            partial.append(label)
    if empty:
        issues.append(f"{title} · sin salida ni error en {both(empty)}")
    if partial:
        issues.append(f"{title} · salida incompleta en {both(partial)}")
    for file in sorted(set(a["files"]) | set(b["files"])):
        absent = [label for label, run in zip(LABELS, (a, b)) if file not in run["files"]]
        if absent:
            issues.append(f"{title} · {file} · falta en {both(absent)}")
            continue
        compared += 1
        if a["files"][file] != b["files"][file]:
            issues.append(f"{title} · {file} · distinto")
    return issues, compared


def compare(manifest, base, candidate):
    """Devuelve los avisos entre dos informes y lo que se llegó a comparar."""
    for label, report in zip(LABELS, (base, candidate)):
        if report.get("manifest") != identifier(manifest):
            raise ValueError(f"El informe de {label} es de otro manifiesto")
        if not report.get("cases"):
            raise ValueError(f"El informe de {label} está vacío")
    if base.get("threads") != candidate.get("threads"):
        raise ValueError("Los informes se midieron con distinto número de hilos")
    probed = bool(base.get("probe"))
    if probed != bool(candidate.get("probe")):
        raise ValueError("Solo uno de los informes se midió con la sonda")
    modes = (*MODES, READER) if probed else tuple(MODES)
    names = [doc["file"] for doc in manifest["documents"]]
    issues, pages, texts, edits = [], 0, 0, 0
    for label, report in zip(LABELS, (base, candidate)):
        issues.extend(f"{name} · sobra en {label}" for name in sorted(set(report["cases"]) - set(names)))
    for doc in manifest["documents"]:
        name = doc["file"]
        found = base["cases"].get(name), candidate["cases"].get(name)
        missing = [label for label, case in zip(LABELS, found) if case is None]
        if missing:
            issues.append(f"{name} · falta en {both(missing)}")
            continue
        failed = [f"{label}: {case['error']}" for label, case in zip(LABELS, found) if "error" in case]
        if failed:
            issues.append(f"{name} · {'; '.join(failed)}")
            continue
        a, b = found
        found, count = drawing(name, doc, a["arena"], b["arena"])
        issues.extend(found)
        pages += count
        if doc.get("text"):
            found, count = reading(name, doc, a.get("text", {}), b.get("text", {}), modes)
            issues.extend(found)
            texts += count
        if probed:
            found, count = editing(name, a.get("edits"), b.get("edits"))
            issues.extend(found)
            edits += count
    expected = sum(len(doc["pages"]) for doc in manifest["documents"])
    if pages != expected:
        issues.append(f"Se compararon {pages} de las {expected} páginas del manifiesto")
    return issues, dict(documents=len(names), pages=pages, texts=texts, edits=edits)


def spread(count, wanted):
    """Todas las páginas, o unas pocas repartidas con la primera y la última.
    Un documento que no se abre conserva la primera, para comparar su error."""
    if count <= 1 or wanted == 1:
        return [1]
    if not wanted or wanted >= count:
        return list(range(1, count + 1))
    return sorted({1 + round(i * (count - 1) / (wanted - 1)) for i in range(wanted)})


def survey(corpus, arena, select, side, timeout, pages, text_limit, jobs=1):
    """Manifiesto de los PDF elegidos. El número de páginas lo da la compilación
    de referencia. Los documentos largos quedan sin texto, porque text_pages
    extrae todas las páginas."""
    corpus = Path(corpus)
    names = sorted(p.relative_to(corpus).as_posix() for p in corpus.rglob("*.pdf"))
    names = [n for n in names if any(fnmatch(n, pattern) for pattern in select)]
    if not names:
        raise ValueError("Ningún PDF coincide con la selección")

    def one(name):
        with tempfile.TemporaryDirectory(prefix="centollo-identity-") as folder:
            run = bench.execute([arena, corpus / name, side, Path(folder) / "p", 1], timeout)
        opened = events(run["stdout"])[0] or {}
        count = opened.get("paginas", 0)
        return dict(file=name, sha256=bench.digest(corpus / name), count=count,
                    pages=spread(count, pages), text=0 < count <= text_limit)

    with ThreadPoolExecutor(jobs) as pool:
        return dict(side=side, timeout=timeout, documents=list(pool.map(one, names)))


def load(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def save(path, data):
    """Guarda un informe o un manifiesto. El manifiesto lleva un documento por
    línea, para que sus cambios se lean en Git."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if "documents" in data:
        head = json.dumps({k: v for k, v in data.items() if k != "documents"}, ensure_ascii=False)
        lines = ",\n".join(" " + json.dumps(doc, ensure_ascii=False) for doc in data["documents"])
        text = f'{head[:-1]}, "documents": [\n{lines}\n]}}\n'
    else:
        text = json.dumps(data, indent=1, ensure_ascii=False) + "\n"
    path.write_text(text, encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("manifest", help="Crea el manifiesto de un corpus")
    make.add_argument("--select", nargs="+", default=["*"], metavar="PATRÓN",
                      help="Rutas dentro del corpus, como internet/*.pdf")
    make.add_argument("--side", type=int, default=1000)
    make.add_argument("--timeout", type=float, default=90)
    make.add_argument("--pages", type=int, default=0, help="Páginas por documento. Sin indicarlo, todas")
    make.add_argument("--text-limit", type=int, default=1000,
                      help="Páginas a partir de las cuales no se extrae el texto")
    make.add_argument("--jobs", type=int, default=1)
    run = commands.add_parser("run", help="Mide una compilación y guarda su informe")
    run.add_argument("--text", required=True, type=Path, help="Ejemplo text_pages de la misma compilación")
    run.add_argument("--probe", type=Path,
                     help="Ejemplo identity_probe de la misma compilación: añade el lector secuencial y la edición")
    run.add_argument("--manifest", required=True, type=Path)
    run.add_argument("--cpus", nargs="+", metavar="CPU",
                     help="Un grupo de CPU por proceso simultáneo, como 0,2 4,6. Solo en Linux")
    run.add_argument("--jobs", type=int, default=1, help="Procesos simultáneos si no se indica --cpus")
    for command in (make, run):
        command.add_argument("--arena", required=True, type=Path, help="Binario centollo-arena")
        command.add_argument("--corpus", required=True, type=Path)
        command.add_argument("--output", required=True, type=Path)
    check = commands.add_parser("compare", help="Compara dos informes del mismo manifiesto")
    check.add_argument("manifest", type=Path)
    check.add_argument("baseline", type=Path)
    check.add_argument("candidate", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "manifest":
            manifest = survey(args.corpus, args.arena, args.select, args.side, args.timeout,
                              args.pages, args.text_limit, args.jobs)
            save(args.output, manifest)
            print(f"{len(manifest['documents'])} documentos y"
                  f" {sum(len(d['pages']) for d in manifest['documents'])} páginas")
            return 0
        if args.command == "run":
            report = measure(load(args.manifest), args.corpus, args.arena, args.text, args.cpus, args.jobs,
                             probe=args.probe)
            save(args.output, report)
            late = sum(run["expired"] for case in report["cases"].values() if "arena" in case
                       for run in (case["arena"], *case.get("text", {}).values(), *filter(None, [case.get("edits")])))
            print(f"{len(report['cases'])} documentos medidos, {late} plazos agotados")
            return 0
        issues, done = compare(load(args.manifest), load(args.baseline), load(args.candidate))
    except ValueError as error:
        print(f"No se puede comparar: {error}")
        return 2
    for issue in issues:
        print(issue)
    edited = f", {done['texts']} textos y {done['edits']} archivos de edición" if done["edits"] else \
        f" y {done['texts']} textos"
    print(f"{len(issues)} avisos en {done['documents']} documentos, {done['pages']} páginas{edited}")
    return int(bool(issues))


if __name__ == "__main__":
    raise SystemExit(main())
