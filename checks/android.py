"""Valida el motor en un dispositivo Android elegido explícitamente."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from device_suites import SUITES

ROOT = Path(__file__).resolve().parents[1]
ARCH = {"arm64-v8a": "aarch64", "x86_64": "x86_64"}


def configure(target):
    host = {"darwin": "darwin-x86_64", "linux": "linux-x86_64"}[sys.platform]
    ndk = Path(os.environ["ANDROID_NDK_ROOT"])
    tools = ndk / "toolchains/llvm/prebuilt" / host / "bin"
    clang = str(tools / f"{target}26-clang")
    suffix = target.replace("-", "_")
    os.environ[f"CARGO_TARGET_{suffix.upper()}_LINKER"] = clang
    os.environ[f"CC_{suffix}"] = clang
    os.environ[f"AR_{suffix}"] = str(tools / "llvm-ar")
    return tools


def build(target, args):
    raw = subprocess.check_output(
        ["cargo", *args, "--locked", "--release", "--target", target, "--message-format=json-render-diagnostics"],
        cwd=ROOT, text=True)
    return {msg["target"]["name"]: Path(msg["executable"]) for msg in
            map(json.loads, raw.splitlines()) if msg.get("executable")
            and (args[0] != "test" or msg["profile"]["test"])}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True, help="Identificador de adb devices")
    parser.add_argument("--probe", type=Path, help="Directorio para la comparación de píxeles")
    args = parser.parse_args()
    adb = ["adb", "-s", args.serial]

    def shell(command):
        return subprocess.check_output([*adb, "shell", command], text=True, timeout=60).strip()

    abi = shell("getprop ro.product.cpu.abi")
    print("Android", shell("getprop ro.build.version.release"), abi, flush=True)
    target = ARCH[abi] + "-linux-android"
    tools = configure(target)
    tests = ["test", "--no-run", "--lib"]
    for name in SUITES:
        tests.extend(["--test", name])
    binaries = build(target, tests)
    if set(binaries) != {*SUITES, "centollo_pdf"}:
        raise RuntimeError(f"Conjunto de pruebas inesperado {sorted(binaries)}")
    if args.probe:
        binaries["platform_probe"] = build(
            target, ["build", "--example", "platform_probe"])["platform_probe"]
    directory = shell("mktemp -d /data/local/tmp/centollo.XXXXXX")
    if not re.fullmatch(r"/data/local/tmp/centollo\.[a-zA-Z0-9]{6}", directory):
        raise RuntimeError("Directorio de pruebas inesperado")
    failed = []
    try:
        with tempfile.TemporaryDirectory() as tmp:
            for name, path in sorted(binaries.items()):
                print(f"\n== {name} ==", flush=True)
                probe = name == "platform_probe"
                dest = Path(tmp) / name
                subprocess.run([tools / "llvm-strip", "-o", dest, path], check=True)
                subprocess.run([*adb, "push", dest, f"{directory}/run"], check=True, timeout=120)
                command = "./run frames" if probe else "./run --test-threads=2"
                result = subprocess.run([*adb, "shell",
                    f"cd {directory} && chmod 700 run && TMPDIR={directory} {command}"], timeout=300)
                if result.returncode:
                    failed.append(name)
                elif probe:
                    args.probe.mkdir(parents=True, exist_ok=True)
                    subprocess.run([*adb, "pull", directory + "/frames/.", args.probe],
                                   check=True, timeout=120)
                    path = args.probe / "report.json"
                    data = json.loads(path.read_text(encoding="utf-8"))
                    data["probe_bytes"] = dest.stat().st_size
                    path.write_text(json.dumps(data, indent=2), encoding="utf-8")
    finally:
        shell(f"rm -r {directory}")
    if failed:
        raise SystemExit(f"Fallos en {failed}")


if __name__ == "__main__":
    main()
