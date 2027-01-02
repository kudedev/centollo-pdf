"""Controles del motor que comparten los trabajos de escritorio y el desarrollo local."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CODECS = ["-p", "centollo-ccitt", "-p", "centollo-jbig2", "-p", "centollo-jpeg2000"]
PACKAGES = [*CODECS, "-p", "centollo-syntax", "-p", "centollo-raster", "-p", "centollo-gpu", "-p", "centollo-pdf"]
# Los perfiles con `gpu` no necesitan una GPU. Las pruebas que la usan se omiten
# sin ella, salvo que CENTOLLO_GPU_TEST exija un adaptador por su nombre.
PROFILES = ("default", "minimal", "flate", "write", "habitual", "codecs", "codecs,arena",
            "verification", "codecs,verification", "offload", "gpu", "codecs,gpu", "codecs,arena,gpu")


def run(*cmd):
    print("+", *cmd, flush=True)
    subprocess.run(cmd, check=True, cwd=ROOT)


def main():
    run("cargo", "fmt", "--check", *PACKAGES, "-p", "scan-inflate")
    # Las capas de src/native: ningún módulo depende de otro de su capa o de una posterior.
    run(sys.executable, "-B", "checks/layers.py")
    run("cargo", "test", "--release", "--locked", "-p", "centollo-syntax",
        "-p", "centollo-raster", "-p", "scan-inflate", "-p", "centollo-gpu", *CODECS)
    run("cargo", "test", "--release", "--locked", "-p", "centollo-gpu", "--features", "noop")
    for profile in PROFILES:
        extra = [] if profile == "default" else ["--no-default-features"]
        if profile not in ("default","minimal"):
            extra.extend(["--features",profile])
        run("cargo", "test", "--release", "--locked", *extra)
    for features in ("codecs,arena", "codecs,arena,verification,gpu"):
        run("cargo", "clippy", "--locked", *PACKAGES, "--no-default-features",
            "--features", features, "--all-targets", "--no-deps", "--", "-D", "warnings")
        run("cargo", "doc", "--locked", "--release", "--no-default-features",
            "--features", features, "-p", "centollo-pdf", "--no-deps")
    target = os.environ.get("CARGO_TARGET_DIR", ROOT / "target")
    os.environ["CARGO_TARGET_DIR"] = str(Path(target).resolve())
    for profile in (*PROFILES, "ccitt,jbig2,jpeg2000"):
        run(sys.executable, "-B", "checks/consumer.py", profile)
    with tempfile.TemporaryDirectory(prefix="centollo-install-") as directory:
        run("cargo", "install", "--path", ".", "--root", directory, "--no-default-features",
            "--features", "codecs,arena", "--locked")
        exe = Path(directory) / "bin" / ("centollo-arena.exe" if os.name == "nt" else "centollo-arena")
        run(exe, "vendor/tests/pdfs/custom/text_with_rise.pdf", "256", Path(directory) / "sample", "1")
        if not (Path(directory) / "sample_p1.ppm").read_bytes().startswith(b"P6\n198 256\n255\n"):
            raise ValueError("El adaptador instalado produjo una imagen incorrecta")


if __name__ == "__main__":
    main()
