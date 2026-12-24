"""Contrasta la verificación de firmas y los niveles PAdES con otros programas.

Levanta en este equipo una autoridad con sellado de tiempo, OCSP y CRL, todo con
OpenSSL. Comprueba en los dos sentidos: lo que firma el motor lo revisan OpenSSL,
Poppler y pyHanko, y lo que firma pyHanko lo revisa el motor. Necesita OpenSSL
3.4 o posterior, curl, pdfsig y pyHanko. Con --informe escribe el resultado.
"""
import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.metadata import version
import io
import json
import logging
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import warnings

ROOT = Path(__file__).resolve().parents[1]
BASE = """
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
[emisor]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
crlDistributionPoints = URI:{url}/raiz.crl
authorityInfoAccess = caIssuers;URI:{url}/raiz.cer
[persona]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature,nonRepudiation
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
crlDistributionPoints = URI:{url}/emisor.crl
authorityInfoAccess = OCSP;URI:{url}/ocsp,caIssuers;URI:{url}/emisor.cer
[lista]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature,nonRepudiation
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
crlDistributionPoints = URI:{url}/emisor.crl
authorityInfoAccess = OCSP;URI:{url}/averiado,caIssuers;URI:{url}/emisor.cer
[sello]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,timeStamping
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
crlDistributionPoints = URI:{url}/emisor.crl
authorityInfoAccess = caIssuers;URI:{url}/emisor.cer
[consulta]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = OCSPSigning
noCheck = ignored
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
[tsa]
default_tsa = t
[t]
serial = {dir}/sello.srl
crypto_device = builtin
signer_digest = sha256
default_policy = 1.2.3.4.1
digests = sha256, sha384, sha512
accuracy = secs:1
ess_cert_id_alg = sha256
[lista_raiz]
database = {dir}/raiz.txt
crlnumber = {dir}/raiz.num
default_md = sha256
[lista_emisor]
database = {dir}/emisor.txt
crlnumber = {dir}/emisor.num
default_md = sha256
"""
SERIALS = {"emisor": 0x11, "rsa": 0x21, "p256": 0x22, "p384": 0x23, "lista": 0x24,
           "revocada": 0x25, "sello": 0x31, "ocsp": 0x32}


def run(*cmd, ok=True, **kw):
    result = subprocess.run([str(c) for c in cmd], capture_output=True, timeout=120, **kw)
    if ok and result.returncode:
        raise RuntimeError(f"{cmd[0]} {cmd[1]} ({result.returncode}) "
                           f"{result.stderr.decode(errors='replace')}")
    return result.stdout


class Authority:
    """Certificados, listas y servicios que usan los dos sentidos."""

    def __init__(self, work):
        self.dir = work
        self.lock = threading.Lock()
        owner = self

        class Handler(BaseHTTPRequestHandler):
            def reply(self, body):
                self.send_response(200 if body else 404)
                self.send_header("Content-Length", str(len(body or b"")))
                self.end_headers()
                self.wfile.write(body or b"")

            def do_GET(self):
                self.reply(owner.files.get(self.path))

            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                service = {"/sello": owner.stamp, "/ocsp": owner.ocsp}.get(self.path)
                self.reply(service(body) if service else None)

            def log_message(self, *_):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.conf = work / "openssl.cnf"
        self.conf.write_text(BASE.format(url=self.url, dir=work), encoding="utf-8")
        rsa = ("RSA", "-pkeyopt", "rsa_keygen_bits:2048")
        p256 = ("EC", "-pkeyopt", "ec_paramgen_curve:P-256")
        p384 = ("EC", "-pkeyopt", "ec_paramgen_curve:P-384")
        self.issue("raiz", rsa, "ca")
        self.issue("emisor", rsa, "emisor", "raiz")
        for name, key, section in (("rsa", rsa, "persona"), ("p256", p256, "persona"),
                                   ("p384", p384, "persona"), ("lista", rsa, "lista"),
                                   ("revocada", rsa, "persona"), ("sello", rsa, "sello"),
                                   ("ocsp", rsa, "consulta")):
            self.issue(name, key, section, "emisor")
        yesterday = datetime.now(timezone.utc) - timedelta(days=1)
        for issuer in ("raiz", "emisor"):
            (work / f"{issuer}.num").write_text("01\n")
            lines = []
            for name, serial in SERIALS.items():
                if (name == "emisor") != (issuer == "raiz"):
                    continue
                state, date = "V", ""
                if name == "revocada":
                    state, date = "R", yesterday.strftime("%y%m%d%H%M%SZ") + ",keyCompromise"
                lines.append(f"{state}\t460101000000Z\t{date}\t{serial:02X}\tunknown\t/CN={name}\n")
            (work / f"{issuer}.txt").write_text("".join(lines))
            run("openssl", "ca", "-gencrl", "-config", self.conf, "-name", f"lista_{issuer}",
                "-crldays", "7", "-keyfile", work / f"{issuer}.key", "-cert", work / f"{issuer}.pem",
                "-out", work / f"{issuer}.crl.pem")
            run("openssl", "crl", "-in", work / f"{issuer}.crl.pem", "-outform", "DER",
                "-out", work / f"{issuer}.crl")
        (work / "sello.srl").write_text("01\n")
        (work / "cadena.pem").write_bytes((work / "emisor.pem").read_bytes())
        self.files = {f"/{n}.{e}": (work / f"{n}.{x}").read_bytes()
                      for n in ("raiz", "emisor") for e, x in (("crl", "crl"), ("cer", "der"))}

    def issue(self, name, key, section, issuer=None):
        work = self.dir
        run("openssl", "genpkey", "-algorithm", *key, "-out", work / f"{name}.key")
        cmd = ["openssl", "req", "-new", "-x509", "-utf8", "-config", self.conf,
               "-key", work / f"{name}.key", "-subj", f"/C=ES/O=Centollo/CN=Prueba {name}",
               "-extensions", section, "-sha256", "-not_before", "20260101000000Z",
               "-not_after", "20460101000000Z", "-out", work / f"{name}.pem"]
        if issuer:
            cmd += ["-CA", work / f"{issuer}.pem", "-CAkey", work / f"{issuer}.key",
                    "-set_serial", hex(SERIALS[name])]
        run(*cmd)
        run("openssl", "x509", "-in", work / f"{name}.pem", "-outform", "DER",
            "-out", work / f"{name}.der")

    def stamp(self, query):
        # El número de serie está en un archivo: una respuesta cada vez.
        with self.lock, tempfile.TemporaryDirectory(dir=self.dir) as directory:
            file = Path(directory) / "peticion"
            file.write_bytes(query)
            return run("openssl", "ts", "-reply", "-config", self.conf, "-section", "t",
                       "-queryfile", file, "-inkey", self.dir / "sello.key",
                       "-signer", self.dir / "sello.pem", "-chain", self.dir / "cadena.pem")

    def ocsp(self, query):
        with tempfile.TemporaryDirectory(dir=self.dir) as directory:
            work = Path(directory)
            (work / "peticion").write_bytes(query)
            run("openssl", "ocsp", "-index", self.dir / "emisor.txt", "-CA", self.dir / "emisor.pem",
                "-rsigner", self.dir / "ocsp.pem", "-rkey", self.dir / "ocsp.key", "-ndays", "2",
                "-reqin", work / "peticion", "-respout", work / "respuesta")
            return (work / "respuesta").read_bytes()

    def status(self, name):
        """Estado OCSP de un certificado, para quien no consulta la red."""
        with tempfile.TemporaryDirectory(dir=self.dir) as directory:
            file = Path(directory) / "peticion"
            run("openssl", "ocsp", "-issuer", self.dir / "emisor.pem", "-cert",
                self.dir / f"{name}.pem", "-no_nonce", "-reqout", file)
            return self.ocsp(file.read_bytes())


def expect(condition, message):
    if not condition:
        raise AssertionError(message)


# ---------------------------------------------------------------- pyHanko

def hanko_context(ca, *names):
    from asn1crypto import crl, ocsp, x509
    from pyhanko_certvalidator import ValidationContext

    load = lambda name: x509.Certificate.load((ca.dir / f"{name}.der").read_bytes())
    lists = [crl.CertificateList.load(ca.files[f"/{n}.crl"]) for n in ("raiz", "emisor")]
    return ValidationContext(trust_roots=[load("raiz")], other_certs=[load("emisor"), load("ocsp")],
                             crls=lists, allow_fetching=False,
                             ocsps=[ocsp.OCSPResponse.load(ca.status(n)) for n in names])


def hanko_check(ca, data, etsi=False):
    """Firmas y sellos correctos según pyHanko, con su propio análisis de cambios."""
    from pyhanko.pdf_utils.reader import PdfFileReader
    from pyhanko.sign.validation import validate_pdf_signature, validate_pdf_timestamp

    out = []
    for signature in PdfFileReader(io.BytesIO(data)).embedded_signatures:
        if signature.sig_object_type == "/DocTimeStamp":
            status = validate_pdf_timestamp(signature, hanko_context(ca))
            out.append(status.intact and status.valid and status.trusted)
        else:
            status = validate_pdf_signature(signature, hanko_context(ca),
                                            ts_validation_context=hanko_context(ca))
            out.append(status.bottom_line)
            if etsi:
                hanko_ades(ca, signature)
    return out


def hanko_ades(ca, signature):
    """Validación B-LTA de ETSI EN 319 102-1, hoy y simulada dentro de diez años.

    Solo recibe la raíz: todo lo demás debe estar dentro del PDF. pyHanko 0.38 no
    resuelve en el pasado una CRL firmada por una autoridad intermedia, tampoco en
    los archivos que crea él. Por eso aquí el firmante tiene respuesta OCSP.
    """
    from asn1crypto import x509
    from pyhanko.sign.ades.report import AdESPassed
    from pyhanko.sign.validation.ades import (ades_lta_validation,
                                              simulate_future_ades_lta_validation)
    from pyhanko.sign.validation.policy_decl import (
        PdfSignatureValidationSpec, RevinfoOnlineFetchingRule, RevocationInfoGatheringSpec,
        SignatureValidationSpec)
    from pyhanko_certvalidator.context import CertValidationPolicySpec
    from pyhanko_certvalidator.policy_decl import REQUIRE_REVINFO, CertRevTrustPolicy
    from pyhanko_certvalidator.registry import SimpleTrustManager

    root = x509.Certificate.load((ca.dir / "raiz.der").read_bytes())
    spec = PdfSignatureValidationSpec(SignatureValidationSpec(
        CertValidationPolicySpec(SimpleTrustManager.build(trust_roots=[root]),
                                 CertRevTrustPolicy(REQUIRE_REVINFO)),
        RevocationInfoGatheringSpec(RevinfoOnlineFetchingRule.LOCAL_ONLY)))
    later = datetime.now(timezone.utc) + timedelta(days=3650)
    for task in (ades_lta_validation(signature, spec),
                 simulate_future_ades_lta_validation(signature, spec, later)):
        result = asyncio.run(task)
        expect(result.ades_subindic == AdESPassed.OK,
               f"ETSI: {result.ades_subindic} {result.failure_msg}")


def hanko_stamper(ca):
    from asn1crypto import tsp
    from pyhanko.sign.timestamps import TimeStamper

    class Local(TimeStamper):
        async def async_request_tsa_response(self, req):
            return tsp.TimeStampResp.load(ca.stamp(req.dump()))

    return Local()


def hanko_sign(ca, source, key="rsa", field="Ana", pss=False, box=None, stamp=False, **meta):
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    from pyhanko.sign import fields, signers

    signer = signers.SimpleSigner.load(ca.dir / f"{key}.key", ca.dir / f"{key}.pem",
                                       ca_chain_files=[ca.dir / "emisor.pem"], prefer_pss=pss)
    if meta.get("embed_validation_info"):
        meta["validation_context"] = hanko_context(ca, key, "sello")
    meta.setdefault("subfilter", fields.SigSeedSubFilter.PADES)
    out = io.BytesIO()
    signers.sign_pdf(IncrementalPdfFileWriter(io.BytesIO(source)),
                     signers.PdfSignatureMetadata(field_name=field, **meta), signer=signer,
                     timestamper=hanko_stamper(ca) if stamp else None, output=out,
                     new_field_spec=fields.SigFieldSpec(field, box=box) if box else None)
    return out.getvalue()


# ---------------------------------------------------------------- el motor

class Engine:
    def __init__(self, ca, tools, work):
        self.ca, self.work = ca, work
        self.sign_tool, self.check_tool = (tools / n for n in ("sign_pdf", "validate_pdf"))

    def path(self, data=None):
        path = Path(tempfile.mkdtemp(dir=self.work)) / "documento.pdf"
        if data is not None:
            path.write_bytes(data)
        return path

    def sign(self, source, key="rsa", *options):
        out = self.path()
        run(self.sign_tool, *options, self.path(source), out, self.ca.dir / f"{key}.key",
            self.ca.dir / f"{key}.der", self.ca.dir / "emisor.der")
        return out.read_bytes()

    def complete(self, source):
        out = self.path()
        run(self.check_tool, "completar", self.path(source), out, self.ca.url + "/sello",
            self.ca.dir / "raiz.der")
        return out.read_bytes()

    def check(self, data, mode="consultar"):
        text = run(self.check_tool, mode, self.path(data), self.ca.dir / "raiz.der").decode()
        names = ("field", "verdict", "kind", "format", "level", "changes", "timestamp", "signer")
        return [dict(zip(names, line.split("\t"))) for line in text.splitlines()]


def openssl_check(ca, work, data):
    """Comprueba con OpenSSL cada mensaje, leyendo los bytes sin un lector de PDF."""
    at, found = 0, 0
    while (at := data.find(b"/ByteRange [", at)) >= 0:
        at += 12
        zero, before, after, rest = map(int, data[at:data.index(b"]", at)].split())
        content, message = work / "contenido", work / "mensaje"
        content.write_bytes(data[zero:before] + data[after:after + rest])
        message.write_bytes(bytes.fromhex(data[before + 1:after - 1].decode()))
        # El tipo de contenido de un sello es id-ct-TSTInfo.
        if bytes.fromhex("060b2a864886f70d0109100104") in message.read_bytes()[:200]:
            # `openssl ts` no admite el relleno de Contents.
            token = message.read_bytes()
            size = token[1] & 127
            message.write_bytes(token[:2 + size + int.from_bytes(token[2:2 + size])])
            run("openssl", "ts", "-verify", "-token_in", "-in", message, "-data", content,
                "-CAfile", ca.dir / "raiz.pem", "-untrusted", ca.dir / "emisor.pem")
        else:
            run("openssl", "cms", "-verify", "-inform", "DER", "-in", message, "-binary",
                "-content", content, "-CAfile", ca.dir / "raiz.pem", "-purpose", "any", "-cades",
                "-out", os.devnull)
        found += 1
    expect(found, "no hay firmas")


def poppler_check(work, data):
    path = work / "poppler.pdf"
    path.write_bytes(data)
    # Poppler no interpreta los sellos del documento y termina con un error.
    text = run("pdfsig", "-nocert", path, ok=False).decode()
    skipped = text.count("is not signed") + text.count("Signature Type: unknown")
    count = text.count("Signature #") - skipped
    expect(count and text.count("Signature is Valid.") == count, f"pdfsig\n{text}")


def base(extra=""):
    """PDF con un campo de texto y uno de firma vacío, sin visor de por medio."""
    objects = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R 6 0 R] /DA (/Helv 0 Tf 0 g) >> >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 300 200] >>",
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R 6 0 R] >>",
        "<< /Length 18 >>\nstream\n0 0 50 50 re f q Q\nendstream",
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (importe) /V (10) /F 4 /Rect [5 5 90 20] >>",
        f"<< /Type /Annot /Subtype /Widget /FT /Sig /T (Reservado) /F 4 /Rect [150 20 290 70] {extra} >>",
    ]
    out, table = b"%PDF-1.7\n", "0000000000 65535 f \n"
    for n, body in enumerate(objects, 1):
        table += f"{len(out):010} 00000 n \n"
        out += f"{n} 0 obj\n{body}\nendobj\n".encode()
    return out + (f"xref\n0 {len(objects) + 1}\n{table}trailer\n<< /Size {len(objects) + 1} "
                  f"/Root 1 0 R /ID [<00> <00>] >>\nstartxref\n{len(out)}\n%%EOF\n").encode()


def modify(data, change):
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter

    writer = IncrementalPdfFileWriter(io.BytesIO(data))
    change(writer)
    out = io.BytesIO()
    writer.write(out)
    return out.getvalue()


def changes():
    from pyhanko.pdf_utils import generic
    from pyhanko.pdf_utils.generic import pdf_name, pdf_string

    page = lambda w: w.root["/Pages"]["/Kids"][0]

    def rotate(w):
        page(w)["/Rotate"] = generic.NumberObject(90)
        w.update_container(page(w))

    def content(w):
        page(w)["/Contents"] = w.add_object(generic.StreamObject(stream_data=b"0 0 9 9 re f"))
        w.update_container(page(w))

    def field(key, value):
        def change(w):
            target = w.root["/AcroForm"]["/Fields"][0]
            target[pdf_name(key)] = value
            w.update_container(target)
        return change

    def javascript(w):
        w.root["/OpenAction"] = generic.DictionaryObject(
            {pdf_name("/S"): pdf_name("/JavaScript"), pdf_name("/JS"): pdf_string("app.alert(1)")})
        w.update_root()

    def metadata(w):
        w.root["/Metadata"] = w.add_object(generic.StreamObject(stream_data=b"<x/>"))
        w.update_root()

    box = generic.ArrayObject([generic.NumberObject(n) for n in (0, 0, 300, 200)])
    return {"girar la página": (rotate, False), "cambiar el contenido": (content, False),
            "rellenar un campo": (field("/V", pdf_string("99")), True),
            "mover un campo": (field("/Rect", box), False),
            "abrir con un programa": (javascript, False), "añadir metadatos": (metadata, True)}


# ---------------------------------------------------------------- escenarios

def scenarios(ca, engine, documents):
    from pyhanko.sign.fields import MDPPerm, SigSeedSubFilter

    valid = lambda reports: all(r["verdict"] == "Valid" for r in reports)
    url = ca.url + "/sello"

    def ours(name, source, key, level):
        """El motor firma. Los demás revisan cada nivel."""
        def test(work):
            try:
                steps = {"B": engine(work).sign(source, key, "--campo", "Motor")}
            except RuntimeError as error:
                # Un documento ajeno puede estar cifrado o dañado.
                expect(name != "formulario" and "Unsupported" in str(error), str(error))
                return "sin firmar, " + str(error).split("Error: ")[-1].strip()
            if level != "B":
                steps["T"] = engine(work).sign(source, key, "--campo", "Motor", "--sello", url)
            if level == "LTA":
                steps["LTA"] = engine(work).complete(steps["T"])
            expected = {"B": "Some(Basic)", "T": "Some(Timestamped)", "LTA": "Some(Archived)"}
            for step, data in steps.items():
                expect(data.startswith(source), "la firma cambió los bytes originales")
                reports = engine(work).check(data, "verificar" if step == "LTA" else "consultar")
                expect(valid(reports) and reports[0]["level"] == expected[step], f"{step} {reports}")
                openssl_check(ca, work, data)
                poppler_check(work, data)
                status = hanko_check(ca, data, etsi=step == "LTA" and key != "lista")
                expect(status and all(status), f"pyHanko {step}: {status}")
        return f"El motor firma con {key} hasta B-{level} · {name}", test

    def theirs(title, level, check=None, **options):
        """pyHanko firma. El motor revisa."""
        def test(work):
            data = hanko_sign(ca, base(), **options)
            [report, *rest] = engine(work).check(data)
            expect(report["verdict"] == "Valid" and valid(rest), f"{report} {rest}")
            expect(report["level"] == level, report["level"])
            # Un byte cambiado en cualquier parte firmada debe notarse.
            damaged = bytearray(data)
            damaged[data.index(b"50 50 re")] ^= 1
            [report, *_] = engine(work).check(bytes(damaged), "verificar")
            expect(report["verdict"] == "Invalid(Altered)", f"alterado {report}")
            if check:
                check(work, data)
        return f"pyHanko firma · {title}", test

    for name, source in documents.items():
        yield ours(name, source, "rsa", "LTA")
    for key in ("p256", "p384", "lista"):
        yield ours("formulario", base(), key, "LTA")
    lta = {"stamp": True, "embed_validation_info": True, "use_pades_lta": True}
    yield theirs("B-B con RSA", "Some(Basic)")
    yield theirs("B-B con P-256", "Some(Basic)", key="p256")
    yield theirs("B-B con P-384 y SHA-384", "Some(Basic)", key="p384", md_algorithm="sha384")
    yield theirs("B-B con RSA-PSS y SHA-512", "Some(Basic)", pss=True, md_algorithm="sha512")
    yield theirs("adbe.pkcs7.detached", "None", subfilter=SigSeedSubFilter.ADOBE_PKCS7_DETACHED)
    yield theirs("visible", "Some(Basic)", box=(10, 100, 120, 150))
    yield theirs("B-T", "Some(Timestamped)", stamp=True)
    yield theirs("B-LT", "Some(LongTerm)", stamp=True, embed_validation_info=True)
    yield theirs("B-LTA", "Some(Archived)", **lta)

    def certified(level, allowed):
        def test(work):
            data = hanko_sign(ca, base(), field="Autor", certify=True, docmdp_permissions=level)
            expect(engine(work).check(data)[0]["kind"] == "Certification", "tipo")
            try:
                both = engine(work).sign(data, "p256", "--campo", "Segunda")
            except RuntimeError as error:
                expect(not allowed and "cerrado" in str(error), str(error))
                return
            expect(allowed, "el motor firmó un documento cerrado")
            expect(valid(engine(work).check(both)) and all(hanko_check(ca, both)), "segunda")
        return f"Certificación de pyHanko con {level.name}", test

    yield certified(MDPPerm.NO_CHANGES, False)
    yield certified(MDPPerm.FILL_FORMS, True)
    yield certified(MDPPerm.ANNOTATE, True)

    def together(work):
        data = engine(work).sign(base(), "rsa", "--campo", "Reservado")
        data = hanko_sign(ca, data, "p256", field="Segunda")
        data = engine(work).sign(data, "p384", "--caja", "1,10,20,120,40", "--campo", "Tercera")
        data = hanko_sign(ca, data, "lista", field="Cuarta", box=(10, 60, 100, 90))
        reports = engine(work).check(data)
        expect(len(reports) == 4 and valid(reports), str(reports))
        status = hanko_check(ca, data)
        expect(len(status) == 4 and all(status), f"pyHanko: {status}")
        openssl_check(ca, work, data)
        poppler_check(work, data)
    yield "Cuatro personas firman por turnos con los dos programas", together

    def locked(work):
        source = base("/Lock << /Type /SigFieldLock /Action /Include /Fields [(importe)] >>")
        data = engine(work).sign(source, "rsa", "--campo", "Reservado")
        expect(all(hanko_check(ca, data)), "pyHanko rechaza el bloqueo")
        change, _ = changes()["rellenar un campo"]
        data = modify(data, change)
        expect(engine(work).check(data)[0]["verdict"] == "Invalid(Forbidden)", "el motor lo admite")
        expect(not any(hanko_check(ca, data)), "pyHanko lo admite")
    yield "Un campo bloqueado no se puede cambiar", locked

    def revoked(work):
        data = engine(work).sign(base(), "revocada", "--campo", "Motor", "--sello", url)
        report = engine(work).check(data)[0]
        expect("Revoked" in report["verdict"], str(report))
        expect(not any(hanko_check(ca, data)), "pyHanko lo admite")
    yield "Un certificado revocado no da una firma válida", revoked

    def renewed(work):
        data = hanko_sign(ca, base(), **lta)
        expect(all(hanko_check(ca, data, etsi=True)), "pyHanko, antes de renovar")
        data = engine(work).complete(data)
        reports = engine(work).check(data, "verificar")
        expect(len(reports) == 3 and valid(reports) and reports[0]["level"] == "Some(Archived)",
               str(reports))
        expect(all(hanko_check(ca, data, etsi=True)), "pyHanko")
    yield "El motor renueva la protección de una firma ajena", renewed

    def compared(name, change, accepted):
        def test(work):
            data = modify(engine(work).sign(base(), "rsa", "--campo", "Motor"), change)
            report = engine(work).check(data)[0]
            status = hanko_check(ca, data)[0]
            expect((report["verdict"] == "Valid") == accepted, str(report))
            expect(bool(status) == accepted, f"pyHanko: {status}")
        return f"Cambio posterior: {name}", test

    for name, (change, accepted) in changes().items():
        yield compared(name, change, accepted)


def main():
    # Avisos de las bibliotecas sobre algoritmos que aquí no se usan.
    warnings.filterwarnings("ignore")
    logging.disable(logging.WARNING)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("documentos", nargs="*", type=Path)
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    parser.add_argument("--informe", type=Path)
    args = parser.parse_args()
    run("cargo", "build", "--release", "--locked", "--example", "sign_pdf", "--example",
        "validate_pdf", "--no-default-features", "--features", "codecs,verification", cwd=ROOT)
    tools = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release/examples"
    documents = {"formulario": base()}
    documents.update({p.name: p.read_bytes() for p in args.documentos})
    results = []
    with tempfile.TemporaryDirectory(prefix="centollo-validacion-") as directory:
        ca = Authority(Path(directory))

        def job(test):
            with tempfile.TemporaryDirectory(dir=ca.dir) as inner:
                try:
                    return True, test(Path(inner)) or ""
                except Exception as error:
                    return False, f"{type(error).__name__}: {error}"

        with ThreadPoolExecutor(args.jobs) as pool:
            tasks = [(name, pool.submit(job, test))
                     for name, test in scenarios(ca, lambda work: Engine(ca, tools, work), documents)]
            for name, task in tasks:
                good, note = task.result()
                results.append({"caso": name, "correcto": good, "nota": note})
                print("bien " if good else "FALLO", name, note and f"({note})")
        ca.server.shutdown()
    broken = sum(not r["correcto"] for r in results)
    print(f"{len(results) - broken} de {len(results)} casos correctos")
    if args.informe:
        tools = {"OpenSSL": run("openssl", "version").decode().split()[1],
                 "Poppler": subprocess.run(["pdfsig", "-v"], capture_output=True, text=True)
                 .stderr.splitlines()[0].split()[-1], "pyHanko": version("pyHanko")}
        args.informe.write_text(json.dumps({"programas": tools, "casos": results},
                                           ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    if broken:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
