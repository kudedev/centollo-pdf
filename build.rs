// Los perfiles sin Flate conservan los TTF originales. La familia normal
// permanece sin comprimir para no penalizar la apertura del primer texto.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(all(feature = "font-styles", feature = "flate"))]
    pack_styles();
}

#[cfg(all(feature = "font-styles", feature = "flate"))]
fn pack_styles() {
    use std::{env, fs, path::PathBuf};
    use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for face in ["Sans", "Serif", "Mono"] {
        for style in ["Bold", "Italic", "BoldItalic"] {
            let name = format!("Liberation{face}-{style}.ttf");
            let path = format!("assets/liberation/{name}");
            println!("cargo:rerun-if-changed={path}");
            let bytes = fs::read(&path).unwrap();
            assert!(bytes.len() <= 512 * 1024, "{path}");
            let mut buffer = vec![0; compress_bound(bytes.len())];
            let (packed, status) = compress_slice(&mut buffer, &bytes, DeflateConfig::new(9));
            assert_eq!(status, ReturnCode::Ok, "{path}");
            fs::write(out.join(format!("{name}.z")), packed).unwrap();
        }
    }
}
