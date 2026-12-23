#!/usr/bin/env python3
"""Ejecuta la interactividad de PDF Arena con centollo-arena.

Usa las funciones de medida, fidelidad y puntuación del propio PDF Arena, sin
escribir en su carpeta. Con varias variantes alterna el orden en cada pasada."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
from statistics import median
import sys

RAIZ = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(RAIZ / "checks"))
import bench  # noqa: E402
import variants  # noqa: E402


def preparar(arena_dir, pdfs, salida):
    """Carga los módulos de Arena y redirige sus rutas a la carpeta de salida."""
    sys.path.insert(0, str(arena_dir / "medir"))
    import arena
    import interactividad
    especificacion = importlib.util.spec_from_file_location("lanzador", RAIZ / "arena/medir.py")
    lanzador = importlib.util.module_from_spec(especificacion)
    especificacion.loader.exec_module(lanzador)
    if sys.platform.startswith("linux"):
        lanzador.configurar_linux(arena)
    salida.mkdir(parents=True, exist_ok=True)
    lanzador.usar_ronda(arena, pdfs, salida / "medidas", "referencia_pergamino*.ppm")
    interactividad.PERGAMINO = str(pdfs / "singularidad_pergamino.pdf")
    interactividad.ABISMO = str(pdfs / "singularidad_abismo.pdf")
    return arena, interactividad


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--arena", type=Path, required=True, help="Clon de PDF Arena")
    parser.add_argument("--pdfs", type=Path, required=True,
                        help="Carpeta out generada, con los PDF, rondas.json y medidas")
    parser.add_argument("--variant", action="append", type=variants.variant, required=True,
                        metavar="NOMBRE=BINARIO[,CLAVE=VALOR]")
    parser.add_argument("--passes", type=int, default=5)
    parser.add_argument("--cpus", default="", help="CPU lógicas en Linux")
    parser.add_argument("--output", type=Path, required=True, help="Carpeta nueva")
    args = parser.parse_args()
    if args.output.exists():
        parser.error("Usa una carpeta nueva para no mezclar mediciones.")
    cpus = bench.cpu_list(args.cpus)
    if cpus and hasattr(os, "sched_setaffinity"):
        os.sched_setaffinity(0, cpus)
    arena, juego = preparar(args.arena.resolve(), args.pdfs.resolve(), args.output.resolve())
    observaciones = []
    for pasada in range(args.passes):
        orden = args.variant if pasada % 2 == 0 else args.variant[::-1]
        for v in orden:
            libre = bench.rest()
            binario = str(Path(v["binary"]).resolve())
            os.environ.update(v["env"])
            arena.comando = lambda lector, fichero, prefijo, paginas: [
                binario, fichero, str(arena.LADO), prefijo, *map(str, paginas)]
            registro = juego.medir_lector("centollo", juego.LIMITE)
            for clave in v["env"]:
                del os.environ[clave]
            notas, total = juego.puntuar(registro)
            datos = {k: x for k, x in registro.items() if k not in ("maquina", "lector", "fecha")}
            observaciones.append(dict(variant=v["name"], run=pasada, idle=libre, score=total,
                                      notes=notas) | datos)
    # Sin las diferencias de las 12 páginas y del zoom la nota no acredita el dibujo.
    completas = all(o["dif_zoom"] is not None and None not in o["dif_paginas"].values()
                    for o in observaciones)
    correctas = not any(o["dibujo"] for o in observaciones)
    (args.output / "interactividad.json").write_text(json.dumps(dict(
        environment=bench.environment(), cpus=args.cpus, checked=completas, correct=correctas,
        variants=[dict(name=v["name"], sha256=bench.digest(v["binary"]), env=v["env"])
                  for v in args.variant], observations=observaciones),
        indent=1, ensure_ascii=False) + "\n")
    for v in args.variant:
        filas = [o for o in observaciones if o["variant"] == v["name"]]
        medias = {k: median(o[k] or float("inf") for o in filas)
                  for k in ("scroll_ms", "salto_ms", "zoom_ms", "gigante_ms")}
        nota = median(o["score"] for o in filas)
        altas = sum(o["score"] >= .97 for o in filas)
        print(f"{v['name']:<4} nota {100 * nota:.2f} % (≥ 97 %: {altas} de {len(filas)})  "
              + "  ".join(f"{k[:-3]} {x:.2f} ms" for k, x in medias.items()))
    print("Dibujo comprobado" if completas and correctas else
          "Dibujo incorrecto" if completas else "Estimación de latencia sin comprobar el dibujo")
    return int(not correctas)


if __name__ == "__main__":
    raise SystemExit(main())
