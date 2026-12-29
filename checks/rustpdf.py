"""Compila una copia de RustPDF contra este motor.

RustPDF fija el motor en una revisión publicada, así que compilarlo tal cual no
dice nada del código local. Este control copia su última revisión a una carpeta
temporal, cambia esa dependencia por la ruta del motor en todos los manifiestos
que la fijan y comprueba que compilan sus bibliotecas, programas, pruebas y
ejemplos: el editor de escritorio y el núcleo de las aplicaciones móviles, que
es otro espacio de trabajo. No modifica RustPDF. Solo para desarrollo: RustPDF
es otro repositorio y no entra en la integración continua."""
import argparse
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
# Solo la dependencia fijada a una revisión publicada. Una sonda que ya apunta a
# otra carpeta por su ruta se queda como está.
DEPENDENCY = re.compile(r"^centollo-pdf = \{(.*\bgit = .*)\}$", re.MULTILINE)
PINNED = re.compile(r'\b(git|rev|version|path) = "[^"]*",?\s*')


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("rustpdf", type=Path, help="Carpeta del repositorio de RustPDF")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target" / "rustpdf",
                        help="Carpeta de la copia y de la compilación. Se reutiliza entre ejecuciones")
    parser.add_argument("--jobs", type=int)
    args = parser.parse_args()
    archive = subprocess.run(["git", "-C", args.rustpdf, "archive", "HEAD"], check=True,
                             capture_output=True).stdout
    args.target_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="copia-", dir=args.target_dir) as copy:
        with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
            tar.extractall(copy, filter="data")
        roots = {}
        for manifest in sorted(Path(copy).rglob("Cargo.toml")):
            text = manifest.read_text(encoding="utf-8")
            found = DEPENDENCY.findall(text)
            if not found:
                continue
            if len(found) != 1:
                raise SystemExit(f"No se reconoce la dependencia de centollo-pdf en {manifest.relative_to(copy)}")
            local = f"centollo-pdf = {{ path = {json.dumps(str(ROOT))}, {PINNED.sub('', found[0]).strip()} }}"
            manifest.write_text(DEPENDENCY.sub(lambda _: local, text), encoding="utf-8")
            print(f"+ {manifest.relative_to(copy)}: {local}")
            roots.setdefault(workspace(manifest.parent, Path(copy)), []).append(manifest)
        if Path(copy) not in roots:
            raise SystemExit("No se reconoce la dependencia de centollo-pdf en RustPDF")
        failed = []
        for root in roots:
            # En el editor, los paquetes por defecto. En los demás espacios, todos sus miembros.
            command = ["cargo", "check", "--offline", "--all-targets", *(["--workspace"] if root != Path(copy) else []),
                       "--target-dir", str(args.target_dir.resolve() / "obj")]
            if args.jobs:
                command += ["--jobs", str(args.jobs)]
            name = root.relative_to(copy).as_posix()
            print(f"+ {name}:", *command, flush=True)
            if subprocess.run(command, cwd=root).returncode:
                failed.append(name)
        names = ", ".join(root.relative_to(copy).as_posix() for root in roots)
    if failed:
        print(f"RustPDF no compila contra el motor local: {', '.join(failed)}")
        return 1
    print(f"RustPDF compila contra el motor local: {names}")
    return 0


def workspace(folder, top):
    """Carpeta del espacio de trabajo al que pertenece un paquete de la copia."""
    while folder != top and "[workspace]" not in (folder / "Cargo.toml").read_text(encoding="utf-8").splitlines():
        folder = folder.parent
        while not (folder / "Cargo.toml").is_file():
            folder = folder.parent
    return folder


if __name__ == "__main__":
    raise SystemExit(main())
