"""Contrasta las firmas PAdES con OpenSSL, Poppler y pyHanko.

Crea una autoridad de prueba con el perfil de los certificados de ciudadano que
publica la FNMT. Con --fixtures renueva los certificados de tests/data/firma.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests" / "data" / "firma"
CONFIG = """
[req]
distinguished_name = dn
prompt = no
string_mask = utf8only
utf8 = yes
[dn]
[ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
[persona]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature,nonRepudiation,keyEncipherment
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
1.3.6.1.5.5.7.1.3 = ASN1:SEQUENCE:qc
[cifrado]
basicConstraints = CA:FALSE
keyUsage = critical,keyEncipherment
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
[qc]
a = SEQUENCE:cumple
b = SEQUENCE:periodo
c = SEQUENCE:tipo
[cumple]
id = OID:0.4.0.1862.1.1
[periodo]
id = OID:0.4.0.1862.1.3
valor = INTEGER:15
[tipo]
id = OID:0.4.0.1862.1.6
lista = SEQUENCE:usos
[usos]
firma = OID:0.4.0.1862.1.6.1
"""
HOLDER = "/C=ES/serialNumber=IDCES-00000000T/GN=JUAN/SN=ESPAÑOL ESPAÑOL/CN=ESPAÑOL ESPAÑOL JUAN - 00000000T"


def run(*cmd, **kw):
    result = subprocess.run([str(c) for c in cmd], capture_output=True, timeout=300, **kw)
    if result.returncode:
        raise RuntimeError(f"{cmd[0]} ({result.returncode}) {result.stderr.decode(errors='replace')}")
    return result.stdout


def authority(work):
    """Raíz, autoridad intermedia y cuatro certificados finales."""
    conf = work / "openssl.cnf"
    conf.write_text(CONFIG, encoding="utf-8")
    rsa = ("RSA", "-pkeyopt", "rsa_keygen_bits:2048")
    curve = ("EC", "-pkeyopt", "ec_paramgen_curve:P-256")

    def issue(name, key, subject, section, issuer=None):
        run("openssl", "genpkey", "-algorithm", *key, "-out", work / f"{name}.key")
        cmd = ["openssl", "req", "-new", "-x509", "-utf8", "-config", conf, "-key", work / f"{name}.key",
               "-subj", subject, "-extensions", section, "-sha256",
               "-not_before", "20260101000000Z", "-not_after", "20460101000000Z",
               "-out", work / f"{name}.pem"]
        if issuer:
            cmd += ["-CA", work / f"{issuer}.pem", "-CAkey", work / f"{issuer}.key"]
        run(*cmd)
        run("openssl", "x509", "-in", work / f"{name}.pem", "-outform", "DER", "-out", work / f"{name}.der")

    issue("raiz", rsa, "/C=ES/O=Centollo/CN=AC RAIZ de prueba", "ca")
    issue("emisor", rsa, "/C=ES/O=Centollo/OU=Ceres/CN=AC Usuarios de prueba", "ca", "raiz")
    issue("rsa", rsa, HOLDER, "persona", "emisor")
    issue("curva", curve, HOLDER, "persona", "emisor")
    issue("cifrado", rsa, HOLDER, "cifrado", "emisor")
    issue("corta", ("RSA", "-pkeyopt", "rsa_keygen_bits:1024"), HOLDER, "persona", "emisor")


def fields(path):
    """Extrae la firma leyendo los bytes, sin usar un lector de PDF."""
    data = path.read_bytes()
    at = data.rindex(b"/ByteRange [") + 12
    zero, before, after, rest = map(int, data[at:data.index(b"]", at)].split())
    if zero or after + rest != len(data) or data[before:before + 1] + data[after - 1:after] != b"<>":
        raise ValueError("ByteRange no cubre el archivo")
    return data[:before] + data[after:], bytes.fromhex(data[before + 1:after - 1].decode()), data


def verify(ca, work, path, original):
    content, message, data = fields(path)
    if not data.startswith(original):
        raise ValueError("La firma cambió los bytes originales")
    now = datetime.now(timezone.utc).strftime("/M (D:%Y%m%d").encode()
    if now not in data or b"/SubFilter /ETSI.CAdES.detached" not in data:
        raise ValueError("Diccionario de firma")
    (work / "contenido").write_bytes(content)
    (work / "firma.der").write_bytes(message)
    check = ["openssl", "cms", "-verify", "-inform", "DER", "-in", work / "firma.der", "-binary",
             "-content", work / "contenido", "-CAfile", ca / "raiz.pem", "-purpose", "any",
             "-cades", "-out", work / "salida"]
    run(*check)
    with (work / "contenido").open("ab") as out:
        out.write(b" ")
    if subprocess.run([str(c) for c in check], capture_output=True).returncode == 0:
        raise ValueError("OpenSSL aceptó un contenido distinto")
    report = run("pdfsig", "-nocert", path).decode()
    for text in ("Signature is Valid.", "ETSI.CAdES.detached", "Total document signed", "SHA-256"):
        if text not in report:
            raise ValueError(f"pdfsig no confirma «{text}»\n{report}")
    hanko(ca, path)
    run("pdftoppm", "-r", "40", "-l", "1", "-png", path, work / "pagina")


def hanko(ca, path):
    from asn1crypto import cms, x509
    from pyhanko.pdf_utils.reader import PdfFileReader
    from pyhanko.sign.validation import validate_pdf_signature
    from pyhanko_certvalidator import ValidationContext

    root = x509.Certificate.load((ca / "raiz.der").read_bytes())
    with path.open("rb") as stream:
        # Las demás ya estaban en el documento. Solo la última lo cubre entero.
        sig = PdfFileReader(stream).embedded_signatures[-1]
        status = validate_pdf_signature(sig, ValidationContext(trust_roots=[root], allow_fetching=False))
        if not (status.intact and status.valid and status.trusted and status.bottom_line
                and status.coverage.name == "ENTIRE_FILE"):
            raise ValueError(status.pretty_print_details())
        info = sig.signer_info
        kinds = {a["type"].native for a in info["signed_attrs"]}
        # PAdES B-B exige estos tres y prohíbe signing-time.
        if kinds != {"content_type", "message_digest", "signing_certificate_v2"}:
            raise ValueError(f"Atributos firmados: {kinds}")
        # Una codificación DER no cambia al volver a escribirla.
        raw = cms.ContentInfo.load(bytes(sig.pkcs7_content), strict=False)
        if raw.dump(force=True) != raw.dump():
            raise ValueError("La firma no está en DER")


def job(tool, ca, source):
    """Firma y comprueba un documento con las dos claves."""
    with tempfile.TemporaryDirectory(dir=ca) as directory:
        work = Path(directory)
        for key in ("rsa", "curva"):
            out = work / f"{key}.pdf"
            result = subprocess.run([tool, source, out, ca / f"{key}.key", ca / f"{key}.der",
                                     ca / "emisor.der"], capture_output=True, text=True, timeout=300)
            if result.returncode:
                # Un documento rechazado no puede dejar un archivo a medias.
                if out.exists() or "Error" not in result.stderr or "panicked" in result.stderr:
                    raise ValueError(f"{source}: {result.stderr}")
                return result.stderr.strip()
            try:
                verify(ca, work, out, source.read_bytes())
            except Exception as error:
                raise ValueError(f"{source} ({key}): {error}") from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("documentos", nargs="*", type=Path)
    parser.add_argument("--fixtures", action="store_true")
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="centollo-firma-") as directory:
        ca = Path(directory)
        authority(ca)
        if args.fixtures:
            FIXTURES.mkdir(exist_ok=True)
            for name in ("emisor", "rsa", "curva", "cifrado", "corta"):
                shutil.copy(ca / f"{name}.der", FIXTURES)
            return
        run("cargo", "build", "--release", "--locked", "--example", "sign_pdf",
            "--no-default-features", "--features", "codecs,verification", cwd=ROOT)
        tool = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release/examples/sign_pdf"
        reasons, broken = {}, []
        with ThreadPoolExecutor(args.jobs) as pool:
            tasks = [(p, pool.submit(job, tool, ca, p)) for p in args.documentos]
            for path, task in tasks:
                try:
                    reasons.setdefault(task.result(), []).append(path.name)
                except Exception as error:
                    broken.append(str(error))
        signed = reasons.pop(None, [])
        print(f"{len(signed)} documentos firmados y verificados con RSA y P-256")
        for reason, names in sorted(reasons.items(), key=lambda v: -len(v[1])):
            print(f"{len(names):4} sin firmar · {reason} · {', '.join(names[:3])}")
        for error in broken:
            print("FALLO", error)
        if broken or not signed:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
