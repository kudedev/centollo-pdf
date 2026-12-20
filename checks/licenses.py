"""Licencias declaradas en cada manifiesto del grafo de Cargo con todas las opciones."""
import csv
import json
from pathlib import Path
import subprocess
import sys
import tomllib


def inventory(root, destination):
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    locked = {(p["name"], p["version"]): p.get("checksum", "") for p in lock["package"]}
    info = subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1",
                                    "--all-features"], cwd=root)
    packages = json.loads(info)["packages"]
    writer = csv.writer(destination, lineterminator="\n")
    writer.writerow(["package", "version", "license", "sha256", "repository"])
    found = set()
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        key = package["name"], package["version"]
        if not package["license"]:
            raise ValueError(f"Revisar el aviso de licencia de {key}")
        writer.writerow([*key, package["license"], locked[key], package.get("repository") or ""])
        found.add(key)
    if found != set(locked):
        raise ValueError(f"Revisar paquetes sin inventario {set(locked) - found}")


if __name__ == "__main__":
    inventory(Path(__file__).resolve().parents[1], sys.stdout)
