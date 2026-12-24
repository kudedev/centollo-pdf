//! Firma una copia con una clave que solo conoce OpenSSL. El motor recibe los
//! certificados y el valor de la firma, como cuando la clave está en un almacén.
use centollo_pdf::{Document, write::SignatureOptions};
use std::{
    env,
    error::Error,
    fs,
    io::Write,
    process::{Command, Stdio},
    time::SystemTime,
};

const USAGE: &str = "sign_pdf [--campo NOMBRE] [--caja PÁGINA,X,Y,ANCHO,ALTO] [--sello URL] \
                     PDF DESTINO CLAVE.pem CERTIFICADO.der [EMISOR.der…]";

/// Ejecuta un programa con unos datos en su entrada y devuelve su salida.
fn pipe(command: &mut Command, input: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut tool = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    tool.stdin.take().ok_or("entrada")?.write_all(input)?;
    let result = tool.wait_with_output()?;
    if !result.status.success() {
        return Err(format!("{:?} no terminó bien", command.get_program()).into());
    }
    Ok(result.stdout)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args: Vec<_> = env::args().skip(1).collect();
    let mut options = SignatureOptions::default();
    let mut stamp = None;
    while args.first().is_some_and(|a| a.starts_with("--")) && args.len() > 1 {
        let value = args.remove(1);
        match args.remove(0).as_str() {
            "--campo" => options.field = Some(value),
            "--caja" => {
                let numbers: Vec<f64> =
                    value.split(',').map(str::parse).collect::<Result<_, _>>()?;
                let [page, x, y, w, h] = numbers[..] else {
                    return Err(USAGE.into());
                };
                options.position = Some((page as usize, [x, y, w, h]));
            }
            "--sello" => stamp = Some(value),
            _ => return Err(USAGE.into()),
        }
    }
    let [source, target, key, chain @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    options.timestamp = stamp.is_some();
    let chain = chain.iter().map(fs::read).collect::<Result<Vec<_>, _>>()?;
    let doc = Document::open(source)?;
    let pending = doc.prepare_signature_with(&chain, SystemTime::now(), &options)?;
    let signer = pending.certificate();
    println!(
        "{} · {} · {} · cualificado: {}",
        signer.holder(),
        signer.identifier().unwrap_or("sin número de identidad"),
        signer.issuer(),
        signer.qualified()
    );
    let mut openssl = Command::new("openssl");
    openssl.args(["dgst", "-sha256", "-sign", key]);
    let value = pipe(&mut openssl, pending.to_sign())?;
    let bytes = match stamp {
        None => pending.finish(&value)?,
        Some(url) => {
            let pending = pending.timestamp(&value)?;
            let mut curl = Command::new("curl");
            curl.args([
                "--silent",
                "--fail",
                "--max-time",
                "30",
                "--data-binary",
                "@-",
            ]);
            curl.args(["-H", "Content-Type: application/timestamp-query", &url]);
            let response = pipe(&mut curl, pending.request())?;
            pending.finish(&response)?
        }
    };
    let mut file = fs::File::create_new(target)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}
