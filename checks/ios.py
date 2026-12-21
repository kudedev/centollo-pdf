"""Ejecuta pruebas de integración del motor sobre un iPhone simulado en Apple Silicon."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from device_suites import SUITES

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-apple-ios-sim"


def choose_device(devices):
    for runtime, entries in devices.items():
        if ".iOS-" not in runtime:
            continue
        for item in entries:
            if item.get("isAvailable") and item["name"].startswith("iPhone"):
                return item["udid"], item["state"]
    raise RuntimeError("Instala un simulador de iPhone desde Xcode")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe", type=Path)
    output = parser.parse_args().probe
    sim = ["xcrun", "simctl"]
    raw = subprocess.check_output([*sim, "list", "devices", "available", "-j"])
    device, state = choose_device(json.loads(raw)["devices"])
    print("Simulador de iOS", device, flush=True)
    env = os.environ.copy()
    env["CARGO_TARGET_AARCH64_APPLE_IOS_SIM_RUNNER"] = f"xcrun simctl spawn {device}"
    args = ["cargo", "+stable", "test", "--release", "--target", TARGET, "--locked"]
    args.append("--lib")
    for suite in SUITES:
        args.extend(("--test", suite))
    subprocess.run([*args, "--no-run"], cwd=ROOT, env=env, check=True)
    try:
        subprocess.run([*sim, "bootstatus", device, "-b"], check=True, timeout=300)
        subprocess.run([*args, "--", "--test-threads=2"], cwd=ROOT, env=env, check=True)
        if output:
            subprocess.run(["cargo", "+stable", "run", "--release", "--target", TARGET, "--locked",
                            "--example", "platform_probe", "--", output.resolve()],
                           cwd=ROOT, env=env, check=True, timeout=600)
            target_dir = Path(env.get("CARGO_TARGET_DIR", "target"))
            binary = ROOT / target_dir / TARGET / "release" / "examples" / "platform_probe"
            path = output / "report.json"
            data = json.loads(path.read_text(encoding="utf-8"))
            data["probe_bytes"] = binary.stat().st_size
            path.write_text(json.dumps(data, indent=2), encoding="utf-8")
    finally:
        if state == "Shutdown":
            subprocess.run([*sim, "shutdown", device], check=False)


if __name__ == "__main__":
    main()
