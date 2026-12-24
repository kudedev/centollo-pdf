//! Comprueba las firmas de un PDF y, si se pide, le añade lo necesario para que
//! sigan siendo comprobables dentro de unos años. La red es cosa del programa:
//! aquí las consultas las hace curl.
use centollo_pdf::{
    Document,
    write::verify::{Request, Trust},
};
use std::{
    env,
    error::Error,
    fs,
    io::Write,
    process::{Command, Stdio},
};

const USAGE: &str = "validate_pdf verificar PDF RAÍZ.der…
validate_pdf consultar PDF RAÍZ.der…
validate_pdf completar PDF DESTINO URL_DEL_SELLO RAÍZ.der…";

fn send(url: &str, body: &[u8], kind: Option<&str>) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut curl = Command::new("curl");
    curl.args([
        "--silent",
        "--fail",
        "--max-time",
        "30",
        "--max-filesize",
        "33554432",
    ]);
    if let Some(kind) = kind {
        curl.args([
            "--data-binary",
            "@-",
            "-H",
            &format!("Content-Type: {kind}"),
        ]);
    }
    let mut tool = curl
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    tool.stdin
        .take()
        .ok_or("entrada de curl")?
        .write_all(body)?;
    let result = tool.wait_with_output()?;
    if result.status.success() {
        Ok(result.stdout)
    } else {
        Err(format!("sin respuesta de {url}").into())
    }
}

/// Repite las consultas hasta que no falte nada o no quede dónde preguntar. Un
/// programa real limitaría además a qué direcciones se conecta.
fn collect(doc: &Document, trust: &mut Trust) -> Result<(), Box<dyn Error>> {
    loop {
        let requests: Vec<Request> = doc.validation_requests(trust)?;
        if requests.is_empty() {
            return Ok(());
        }
        for request in &requests {
            let result = match send(&request.url, &request.body, request.content_type()) {
                Ok(body) => trust.answer(request, &body).map_err(Into::into),
                Err(error) => {
                    trust.skip(request);
                    Err(error)
                }
            };
            if let Err(error) = result {
                eprintln!("{:?} {}: {error}", request.kind, request.url);
            }
        }
    }
}

fn report(doc: &Document, trust: &Trust) -> Result<(), Box<dyn Error>> {
    for r in doc.verify_signatures(trust)? {
        let signer = r.signer.as_ref().map_or("", |c| c.holder());
        println!(
            "{}\t{:?}\t{:?}\t{}\t{:?}\t{:?}\t{:?}\t{signer}",
            r.field, r.verdict, r.kind, r.format, r.level, r.changes, r.timestamp
        );
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let load = |roots: &[&str]| -> Result<Trust, Box<dyn Error>> {
        let roots = roots.iter().map(fs::read).collect::<Result<Vec<_>, _>>()?;
        Ok(Trust::new(&roots)?)
    };
    match args[..] {
        ["verificar", source, ref roots @ ..] => report(&Document::open(source)?, &load(roots)?),
        ["consultar", source, ref roots @ ..] => {
            let doc = Document::open(source)?;
            let mut trust = load(roots)?;
            collect(&doc, &mut trust)?;
            report(&doc, &trust)
        }
        ["completar", source, target, stamp, ref roots @ ..] => {
            let mut doc = Document::open(source)?;
            let mut trust = load(roots)?;
            collect(&doc, &mut trust)?;
            if let Some(bytes) = doc.add_validation(&trust)? {
                doc = Document::from_bytes(bytes)?;
            }
            let pending = doc.prepare_timestamp()?;
            let kind = Some("application/timestamp-query");
            let response = send(stamp, pending.request(), kind)?;
            let bytes = pending.finish(&response)?;
            let mut file = fs::File::create_new(target)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            report(&Document::from_bytes(bytes)?, &trust)
        }
        _ => Err(USAGE.into()),
    }
}
