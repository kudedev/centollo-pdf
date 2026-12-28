// Los perfiles sin Flate conservan los TTF originales. La familia normal
// permanece sin comprimir para no penalizar la apertura del primer texto.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(all(feature = "font-styles", feature = "flate"))]
    pack_styles();
    #[cfg(feature = "cjk")]
    split_cjk_font();
    #[cfg(feature = "icc")]
    single_inks();
}

/// Reparte la fuente CJK en bloques que se pueden descomprimir a la vez.
#[cfg(feature = "cjk")]
fn split_cjk_font() {
    use std::{env, fs, path::PathBuf};
    use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice, decompress_slice};
    const BLOCK: usize = 256 << 10;
    let path = "assets/cjk/DroidSansFallbackFull.ttf.z";
    println!("cargo:rerun-if-changed={path}");
    let mut buffer = vec![0; 5 << 20];
    let (font, status) =
        decompress_slice(&mut buffer, &fs::read(path).unwrap(), Default::default());
    assert_eq!(status, ReturnCode::Ok, "{path}");
    let blocks: Vec<Vec<u8>> = font
        .chunks(BLOCK)
        .map(|part| {
            let mut out = vec![0; compress_bound(part.len())];
            let (packed, status) = compress_slice(&mut out, part, DeflateConfig::new(9));
            assert_eq!(status, ReturnCode::Ok, "{path}");
            packed.to_vec()
        })
        .collect();
    // Tamaño, bloque y número de bloques, con lo que ocupa cada uno.
    let mut file = Vec::new();
    let lengths = blocks.iter().map(Vec::len);
    for n in [font.len(), BLOCK, blocks.len()].into_iter().chain(lengths) {
        file.extend((n as u32).to_le_bytes());
    }
    file.extend(blocks.concat());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("cjk-font.blocks"), file).unwrap();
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

// Una página puede usar DeviceCMYK únicamente para texto negro. Guardar
// los 256 niveles de cada tinta evita construir la tabla de cuatro canales
// al abrirla. Se usa el mismo perfil de impresión que en el motor.
#[cfg(feature = "icc")]
fn single_inks() {
    use moxcms::{ColorProfile, Layout, RenderingIntent, TransformOptions};
    use std::{env, fs, path::PathBuf};
    let path = "assets/icc/CGATS001Compat-v2-micro.icc";
    println!("cargo:rerun-if-changed={path}");
    let profile = ColorProfile::new_from_slice(&fs::read(path).unwrap()).unwrap();
    let options = TransformOptions {
        rendering_intent: if profile.lut_a_to_b_colorimetric.is_some() {
            RenderingIntent::RelativeColorimetric
        } else {
            RenderingIntent::Perceptual
        },
        ..Default::default()
    };
    let transform = profile
        .create_transform_8bit(
            Layout::Rgba,
            &ColorProfile::new_srgb(),
            Layout::Rgb,
            options,
        )
        .unwrap();
    let mut samples = [[0u8; 4]; 4 * 256];
    for (i, sample) in samples.iter_mut().enumerate() {
        sample[i / 256] = i as u8;
    }
    let mut colors = [0; 4 * 256 * 3];
    transform
        .transform(samples.as_flattened(), &mut colors)
        .unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("single-inks.rgb"), colors).unwrap();
}
