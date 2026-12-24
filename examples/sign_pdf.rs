//! Firma una copia con una clave que solo conoce OpenSSL. El motor recibe los
//! certificados y el valor de la firma, como cuando la clave está en un almacén.
use centollo_pdf::Document;
use std::{
    env,
    error::Error,
    fs,
    io::Write,
    process::{Command, Stdio},
    time::SystemTime,
};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [source, target, key, chain @ ..] = args.as_slice() else {
        return Err("sign_pdf PDF DESTINO CLAVE.pem CERTIFICADO.der [EMISOR.der…]".into());
    };
    let chain = chain.iter().map(fs::read).collect::<Result<Vec<_>, _>>()?;
    let pending = Document::open(source)?.prepare_signature(&chain, SystemTime::now())?;
    let signer = pending.certificate();
    println!(
        "{} · {} · {} · cualificado: {}",
        signer.holder(),
        signer.identifier().unwrap_or("sin número de identidad"),
        signer.issuer(),
        signer.qualified()
    );
    let mut tool = Command::new("openssl")
        .args(["dgst", "-sha256", "-sign"])
        .arg(key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    tool.stdin
        .take()
        .ok_or("entrada de OpenSSL")?
        .write_all(pending.to_sign())?;
    let result = tool.wait_with_output()?;
    if !result.status.success() {
        return Err("OpenSSL no pudo firmar".into());
    }
    let mut file = fs::File::create_new(target)?;
    file.write_all(&pending.finish(&result.stdout)?)?;
    file.sync_all()?;
    Ok(())
}
