"""Contrasta el muestreo con las altas y bajas de hilos en Linux mediante strace."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for key in ("manifest", "inputs", "binary", "output"):
    parser.add_argument(key, type=Path)
parser.add_argument("--cpus", type=int, default=10, help="CPU lógicas disponibles para el motor")
args = parser.parse_args()
manifest, inputs, binary, output = args.manifest, args.inputs, args.binary.resolve(), args.output
available = sorted(os.sched_getaffinity(0))
if not 1 <= args.cpus <= len(available):
    parser.error(f"Las CPU disponibles permiten seleccionar entre 1 y {len(available)}")
os.sched_setaffinity(0, available[:args.cpus])
with manifest.open() as f:
    sessions = list(csv.DictReader(f))
assert len(sessions) == 15
with output.open("x") as f:
    table = csv.writer(f, lineterminator="\n")
    table.writerow(["pdf", "pagina", "inicios", "fin", "maximo", "cpus"])
    for row in sessions:
        doc, page = row["pdf"], row["page"]
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            subprocess.run(["strace", "-ff", "-qq", "-ttt", "-e", "trace=clone,clone3,exit,exit_group",
                            "-o", root/"task", binary, inputs/f"singularidad_{doc}.pdf", "1000",
                            root/"render", page], check=True, stdout=subprocess.DEVNULL, timeout=180)
            assert hashlib.sha256((root/f"render_p{page}.ppm").read_bytes()).hexdigest() == row["sha256"]
            events = []
            children = set()
            tasks = list(root.glob("task.*"))
            for trace in tasks:
                for line in trace.read_text().splitlines():
                    if re.match(r"^\d+\.\d+ clone3?\(", line):
                        child = re.search(r"= (\d+)$", line)
                        if child:
                            children.add(int(child[1]))
                            events.append((float(line.split()[0]), 1))
                    if " exit(" in line:
                        events.append((float(line.split()[0]), -1))
            births = sum(step == 1 for _, step in events)
            deaths = len(events) - births
            assert len(tasks) == len(children)+1 and births == deaths == len(children), (doc, len(tasks), births, deaths)
            active = peak = 1
            # Intervalo desde que el padre pide la creación hasta que el hijo
            # pide salir. Los empates de microsegundo se cuentan por exceso.
            for _, step in sorted(events, key=lambda x: (x[0], -x[1])):
                active += step
                peak = max(active, peak)
                assert active >= 1
            assert active == 1
            table.writerow([doc, page, births, deaths, peak, len(os.sched_getaffinity(0))])
            f.flush()
