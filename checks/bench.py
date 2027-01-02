"""Medición común de los controles. Un proceso nuevo por pasada, con el equipo
en reposo y la huella de cada imagen. Lo usan sweep.py, variants.py y reference.py."""
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import threading
import time

REST = .92
WINDOWS = sys.platform == "win32"
if WINDOWS:
    import ctypes
    from ctypes import byref, sizeof, wintypes


def filetimes(call, *head):
    """Llama a una función de Windows que devuelve varios tiempos seguidos, en
    unidades de 100 ns."""
    values = [wintypes.FILETIME() for _ in range(4 if head else 3)]
    if not call(*head, *map(byref, values)):
        raise ctypes.WinError()
    return [v.dwHighDateTime << 32 | v.dwLowDateTime for v in values]


def windows_usage(handle):
    """CPU en segundos y RSS máximo en MiB de un proceso que ya terminó."""
    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD),
                    *((n, ctypes.c_size_t) for n in ("peak", "now", "peak_paged", "paged", "peak_other",
                                                     "other", "pagefile", "peak_pagefile"))]
    counters = Counters(cb=sizeof(Counters))
    handle = wintypes.HANDLE(handle)
    _, _, kernel, user = filetimes(ctypes.windll.kernel32.GetProcessTimes, handle)
    if not ctypes.windll.psapi.GetProcessMemoryInfo(handle, byref(counters), counters.cb):
        raise ctypes.WinError()
    return (kernel + user) / 1e7, counters.peak / 2**20


def cpu_ticks():
    fields = Path("/proc/stat").read_text().split("\n", 1)[0].split()[1:9]
    values = list(map(int, fields))
    return values[3] + values[4], sum(values)


def idle(seconds=.25):
    """Fracción ociosa de la CPU, o None si el sistema no la ofrece."""
    if sys.platform.startswith("linux"):
        free, total = cpu_ticks()
        time.sleep(seconds)
        free2, total2 = cpu_ticks()
        return (free2 - free) / max(total2 - total, 1)
    if sys.platform == "darwin":
        text = subprocess.run(["top", "-l", "2", "-n", "0", "-s", "1"],
                              capture_output=True, text=True, check=True).stdout
        line = [l for l in text.splitlines() if l.startswith("CPU usage")][-1]
        return float(line.split(",")[-1].split("%")[0]) / 100
    if WINDOWS:
        # El tiempo del núcleo incluye el ocioso.
        free, kernel, user = filetimes(ctypes.windll.kernel32.GetSystemTimes)
        time.sleep(seconds)
        free2, kernel2, user2 = filetimes(ctypes.windll.kernel32.GetSystemTimes)
        return (free2 - free) / max(kernel2 - kernel + user2 - user, 1)
    return None


def rest(minimum=REST, timeout=90):
    """Espera a que otras cargas terminen. Devuelve la última lectura, que se
    guarda con la pasada aunque no alcance el mínimo."""
    limit = time.monotonic() + timeout
    while True:
        value = idle()
        if value is None or value >= minimum or time.monotonic() > limit:
            return None if value is None else round(value, 3)


def cpu_list(text):
    """Convierte 0-7,16-19 en un conjunto de CPU lógicas."""
    result = set()
    for part in filter(None, (text or "").split(",")):
        first, _, last = part.partition("-")
        result.update(range(int(first), int(last or first) + 1))
    return result


def execute(command, timeout=90, cpus=None, env=None):
    """Ejecuta un proceso y recoge reloj, CPU y RSS máximo del propio hijo."""
    def limit():
        if cpus:
            os.sched_setaffinity(0, cpus)

    expired = threading.Event()
    start = time.perf_counter()
    process = subprocess.Popen(
        list(map(str, command)), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        env={**os.environ, **(env or {})}, preexec_fn=limit if cpus else None)

    def stop():
        expired.set()
        process.kill()

    clock = threading.Timer(timeout, stop)
    clock.start()
    errors = []
    reader = threading.Thread(target=lambda: errors.append(process.stderr.read()))
    reader.start()
    output = process.stdout.read()
    if WINDOWS:
        process.wait()
        elapsed = time.perf_counter() - start
        cpu, rss = windows_usage(int(process._handle))
    else:
        _, status, usage = os.wait4(process.pid, 0)
        elapsed = time.perf_counter() - start
        process.returncode = os.waitstatus_to_exitcode(status)
        cpu = usage.ru_utime + usage.ru_stime
        rss = usage.ru_maxrss / (2**20 if sys.platform == "darwin" else 1024)
    clock.cancel()
    reader.join()
    process.stdout.close()
    process.stderr.close()
    return dict(status=process.returncode, expired=expired.is_set(), real_s=elapsed,
                cpu_s=cpu, rss_mib=rss, stdout=output.decode(), stderr=errors[0].decode(errors="replace"))


def session(binary, pdf, side, page, folder, timeout=90, cpus=None, env=None):
    """Una página en un proceso nuevo de centollo-arena. Falla si el evento
    falta, se repite, contiene un error, agota el plazo o no deja imagen.
    Las revisiones anteriores a la 1.3.0 no escriben el informe."""
    prefix = Path(folder) / "page"
    image = Path(f"{prefix}_p{page}.ppm")
    report = Path(folder) / "report"
    image.unlink(missing_ok=True)
    report.unlink(missing_ok=True)
    run = execute([binary, pdf, side, prefix, page], timeout, cpus,
                  {**(env or {}), "CENTOLLO_REPORT": str(report)})
    result = {k: round(run[k], 6) for k in ("real_s", "cpu_s", "rss_mib")}
    if report.is_file():
        result["report"] = json.loads(report.read_text().splitlines()[-1])
    if run["expired"]:
        return result | dict(error=f"plazo de {timeout} s")
    events = [json.loads(line) for line in run["stdout"].splitlines()]
    opened = [e for e in events if e["paso"] == "abrir"]
    drawn = [e for e in events if e["paso"] == "pagina" and e.get("n") == page]
    failed = next((e["error"] for e in events if "error" in e), None)
    if failed or run["status"] or len(opened) != 1 or len(drawn) != 1:
        return result | dict(error=failed or f"estado {run['status']}, {len(drawn)} eventos")
    if not image.is_file():
        return result | dict(error="falta la imagen")
    result |= dict(open_s=opened[0]["s"], draw_s=drawn[0]["s"], px=drawn[0]["px"],
                   sha256=hashlib.sha256(image.read_bytes()).hexdigest())
    image.unlink()
    return result


def digest(path):
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def command_text(*command):
    try:
        return subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return ""


def environment():
    """Equipo y compilador, sin identificadores únicos ni rutas personales."""
    info = dict(system=platform.system(), release=platform.release(),
                machine=platform.machine(), python=platform.python_version(),
                rustc=command_text("rustc", "-V"), cpus=os.cpu_count())
    if sys.platform.startswith("linux"):
        names = [l.split(":", 1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines()
                 if l.startswith("model name")]
        info["cpu"] = names[0] if names else platform.machine()
        info["memory_gib"] = round(int(Path("/proc/meminfo").read_text().split()[1]) / 2**20, 1)
        governor = Path("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
        info["governor"] = governor.read_text().strip() if governor.exists() else None
    elif sys.platform == "darwin":
        info["cpu"] = command_text("sysctl", "-n", "machdep.cpu.brand_string")
        info["memory_gib"] = round(int(command_text("sysctl", "-n", "hw.memsize") or 0) / 2**30, 1)
        info["performance_cpus"] = command_text("sysctl", "-n", "hw.perflevel0.logicalcpu")
        info["power"] = command_text("pmset", "-g", "batt").splitlines()[:1]
    elif WINDOWS:
        import winreg
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
            info["cpu"] = winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
        kib = ctypes.c_ulonglong()
        if ctypes.windll.kernel32.GetPhysicallyInstalledSystemMemory(byref(kib)):
            info["memory_gib"] = round(kib.value / 2**20, 1)
    return info
