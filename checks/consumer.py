"""Compila un consumidor externo que solo depende de centollo-pdf."""
from pathlib import Path
import json
import os
import shutil
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory(prefix="centollo-client-") as temp:
    client = Path(temp)
    (client / "src").mkdir()
    shutil.copyfile(root / "checks/consumer.rs", client / "src/main.rs")
    profile = sys.argv[1] if len(sys.argv) > 1 else "default"
    options = "" if profile == "default" else ", default-features = false, features = " + json.dumps(
        [] if profile == "minimal" else profile.split(","))
    (client / "Cargo.toml").write_text(
        '[package]\nname="consumer"\nversion="0.0.0"\nedition="2024"\n[dependencies]\n'
        'centollo-pdf = { path = ' + json.dumps(str(root)) + options + ' }\n', encoding="utf-8")
    with (client / "Cargo.toml").open("a", encoding="utf-8") as file:
        file.write("[features]\nread_text=[]\nwrite_copy=[]\n")
    args = ["cargo", "run", "--release", "--quiet"]
    features = {"codecs"} if profile == "default" else set(profile.split(","))
    env = os.environ.copy()
    if features <= {"minimal", "ccitt", "jbig2", "jpeg2000"}:
        # El consumidor debe resolver la biblioteca desde cero, incluso sin
        # acceso al índice de paquetes ni a la caché del desarrollador.
        env.update(CARGO_HOME=str(client / "cargo"), CARGO_NET_OFFLINE="true")
    if features & {"write", "codecs"}:
        args += ["--features", "write_copy"]
    if features & {"habitual", "codecs"}:
        args += ["--features","read_text"]
        args += ["--", str(root / "vendor/tests/pdfs/custom/text_with_rise.pdf")]
    subprocess.run(args, cwd=client, env=env, check=True)
    tree = subprocess.check_output(["cargo", "tree", "-e", "normal,build", "--prefix", "none"],
                                   cwd=client, env=env, text=True)
    for line in tree.splitlines():
        if line.startswith(("hayro ", "hayro-", "vello_", "vello ", "image ", "pdfium-render ", "mupdf ", "poppler ")):
            raise SystemExit("Dependencia inesperada: " + line)
        # Solo quien pide la GPU enlaza su controlador.
        if line.startswith("wgpu") and "gpu" not in features:
            raise SystemExit(f"El perfil {profile} enlaza {line}")
    print(f"Consumidor {profile} verificado")
