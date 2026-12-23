#!/usr/bin/env python3
"""Ejecuta las sesiones originales de PDF Arena con centollo-arena."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import sys
from types import SimpleNamespace

RAIZ = Path(__file__).resolve().parents[1]
LECTOR = "centollo"


def configurar_linux(arena):
    """El adaptador usa hilos en un solo proceso. Linux da el RSS en KiB."""
    def wait4(pid, opciones):
        pid, estado, uso = os.wait4(pid, opciones)
        return pid, estado, SimpleNamespace(
            ru_maxrss=uso.ru_maxrss * 1024, ru_utime=uso.ru_utime, ru_stime=uso.ru_stime
        )

    def memoria(pid):
        try:
            lineas = Path(f"/proc/{pid}/status").read_text().splitlines()
        except (FileNotFoundError, ProcessLookupError):
            return 0
        return sum(int(l.split()[1]) * 1024 for l in lineas
                   if l.startswith(("VmRSS:", "VmSwap:")))

    cpu = next((l.split(":", 1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines()
                if l.startswith("model name")), platform.machine())
    ram = int(Path("/proc/meminfo").read_text().split()[1]) / 2**20
    arena.maquina = lambda: f"{cpu}, {ram:.1f} GiB, Linux {platform.release()}"
    arena.huella_grupo = memoria
    # Cambia solo el objeto que consulta el orquestador.
    arena.os = SimpleNamespace(**vars(os))
    arena.os.wait4 = wait4


def usar_ronda(arena, pdfs, medidas, patron="referencia_*.ppm"):
    """Mide los PDF de otra carpeta sin escribir en ella. La semilla y el lado de
    la ronda se registran junto a los PDF, y sus referencias, en `medidas`."""
    arena.PDFS_DIR = str(pdfs)
    arena.IMAGENES = str(medidas)
    if hasattr(arena, "_generar"):
        generar = arena._generar()
        generar.RONDAS, generar.LADOS = str(pdfs / "rondas.json"), str(pdfs / "lados.json")
    for referencia in (pdfs / "medidas").rglob(patron):
        destino = medidas / referencia.relative_to(pdfs / "medidas")
        destino.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(referencia, destino)


def buscar_referencia(medidas, nombre, semilla):
    """Cada ronda guarda sus referencias en una carpeta propia. Las versiones
    anteriores de PDF Arena las dejaban todas juntas."""
    rutas = medidas / f"referencias/{semilla}/referencia_{nombre}", medidas / f"referencia_{nombre}"
    return next((ruta for ruta in rutas if ruta.is_file()), None)


def comprobar(arena, salida):
    registros = arena.ultimos()
    veredictos = arena.cargar_veredictos()
    medidas = salida / "medidas"
    errores, resumen, huellas = [], [], []
    for pdf, sesion, paginas in arena.SESIONES:
        r = registros.get((LECTOR, pdf, sesion))
        if (not r or r["estado"] != "ok" or r["motor"].get("nombre") != "centollo-pdf"
                or arena.valor_paso(r, veredictos, "abrir")[0] != "ok"):
            errores.append(f"{pdf} ({sesion})")
            continue
        for n in paginas:
            nombre = f"{pdf}_p{n}.ppm"
            ruta = medidas / f"{LECTOR}_{nombre}"
            if not ruta.is_file() or arena.valor_paso(r, veredictos, "pagina", n)[0] != "ok":
                errores.append(nombre)
                continue
            img = arena.leer_ppm(ruta)
            if max(img.shape[:2]) != arena.LADO:
                errores.append(nombre)
            huellas.append(f"{hashlib.sha256(ruta.read_bytes()).hexdigest()}  {ruta.name}\n")
            ref = buscar_referencia(medidas, nombre, r.get("semilla"))
            if ref:
                esperado = arena.leer_ppm(ref)
                if esperado.shape != img.shape:
                    errores.append(nombre)
                    continue
                mae = abs(img.astype("int16") - esperado).mean()
                resumen.append(f"{pdf},{n},{mae:.8f}\n")
                # El propio banco descarta un dibujo que se aleja demasiado.
                if (hasattr(arena, "con_referencia")
                        and arena.con_referencia("ok", None, pdf, mae)[0] != "ok"):
                    errores.append(nombre)
    (salida / "imagenes.sha256").write_text("".join(sorted(huellas)))
    (salida / "errores.csv").write_text("pdf,pagina,error_absoluto_medio_rgb\n" + "".join(resumen))
    if errores:
        raise SystemExit("Sesiones que requieren revisión: " + ", ".join(errores))
    print(f"{len(registros)} sesiones completas. {len(resumen)} comparaciones con referencia.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena", type=Path, required=True, help="Clon de PDF Arena")
    parser.add_argument("--binario", type=Path, default=RAIZ / "target/release/centollo-arena")
    parser.add_argument("--pdfs", type=Path, help="Carpeta out con los PDF y sus referencias en medidas")
    parser.add_argument("--salida", type=Path, default=RAIZ / "arena/run", help="Directorio nuevo")
    args = parser.parse_args()
    if sys.platform not in ("linux", "darwin"):
        parser.error("El orquestador necesita Linux o macOS.")
    medir = args.arena.resolve() / "medir"
    if not (medir / "arena.py").is_file() or not args.binario.is_file():
        parser.error("Revisa la ruta de PDF Arena y compila centollo-arena en release.")
    sys.path.insert(0, str(medir))
    import arena

    pdfs = (args.pdfs or args.arena / "out").resolve()
    salida = args.salida.resolve()
    medidas = salida / "medidas"
    if salida.exists():
        parser.error("Usa una --salida nueva para evitar mezclar mediciones.")
    for pdf in arena.PDFS:
        if not (pdfs / f"singularidad_{pdf}.pdf").is_file():
            parser.error(f"Falta el PDF de {pdf}. Ejecuta generar.py todos.")
    medidas.mkdir(parents=True)
    usar_ronda(arena, pdfs, medidas)
    arena.RESULTADOS = str(salida / "resultados.jsonl")
    arena.HOJA = str(salida / "hoja.png")
    arena.LECTORES = {LECTOR: "centollo-pdf"}
    binario = str(args.binario.resolve())
    arena.comando = lambda lector, fichero, prefijo, paginas: [
        binario, fichero, str(arena.LADO), prefijo, *map(str, paginas)
    ]
    if sys.platform == "linux":
        configurar_linux(arena)
    arena.medir(SimpleNamespace(lectores=[LECTOR], pdfs=arena.PDFS, sesiones=None,
                                limite=getattr(arena, "LIMITE", 300)))
    arena.hoja(None)
    comprobar(arena, salida)


if __name__ == "__main__":
    main()
