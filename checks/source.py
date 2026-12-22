"""Crea un paquete de fuentes local reproducible."""
import argparse
import gzip
import hashlib
from pathlib import Path
import subprocess
import tarfile

ROOT = Path(__file__).resolve().parents[1]
PATHS = ("Cargo.toml", "Cargo.lock", "build.rs", "LICENSE", "NOTICE", "docs", "README.md", "src", "tests",
         "vendor", "examples", "checks", "crates", "arena", "assets", ".gitattributes")


def package(output, worktree):
    cmd = ["git", "ls-files", "-z", "--cached"]
    if worktree:
        cmd.extend(["--others", "--exclude-standard"])
    elif subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT):
        raise SystemExit("Se necesita un árbol limpio o --worktree para probar modificaciones locales")
    records = subprocess.check_output([*cmd, "--", *PATHS], cwd=ROOT)
    files = sorted({Path(name.decode()) for name in records.split(b"\0") if name})
    if worktree:
        files = [p for p in files if (ROOT / p).exists()]
    for name in files:
        path = ROOT / name
        if not path.is_file() or path.is_symlink() or not path.resolve().is_relative_to(ROOT):
            raise ValueError(f"Archivo no regular {name}")
    archive(output, ROOT, files)

def archive(output, root, files):
    with output.open("xb") as file:
        with gzip.GzipFile(fileobj=file, filename="", mode="wb", mtime=0) as zipped:
            with tarfile.open(fileobj=zipped, mode="w", format=tarfile.PAX_FORMAT) as tar:
                for name in files:
                    src = root / name
                    info = tarfile.TarInfo("centollo-pdf/" + name.as_posix())
                    info.size = src.stat().st_size
                    info.mode = 0o644
                    with src.open("rb") as stream:
                        tar.addfile(info, stream)
    with output.open("rb") as src:
        print(hashlib.file_digest(src, "sha256").hexdigest(), output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--worktree", action="store_true", help="Incluir cambios locales y archivos nuevos")
    args = parser.parse_args()
    package(args.output.resolve(), args.worktree)
