//! Imágenes: códecs, muestras, máscaras de imagen, paletas y ventanas de decodificación.
use super::*;
#[cfg(feature = "jpeg")]
#[test]
fn jpeg_tiles_keep_their_clip_order_and_decoding_budget() {
    // JPEG gris de 256 × 128. Un DC inicial y 511 bloques sin cambios.
    let mut jpg = vec![255, 216, 255, 219, 0, 67, 0];
    jpg.extend([192; 64]);
    jpg.extend([255, 192, 0, 11, 8, 0, 128, 1, 0, 1, 1, 17, 0]);
    jpg.extend([255, 196, 0, 21, 0, 1, 1]);
    jpg.extend([0; 14]);
    jpg.extend([0, 3]);
    jpg.extend([255, 196, 0, 20, 16, 1]);
    jpg.extend([0; 15]);
    jpg.extend([0, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0, 160]);
    jpg.extend([0; 127]);
    jpg.extend([15, 255, 217]);
    let header = "/Type/XObject/Subtype/Image/Filter/DCTDecode/ColorSpace/DeviceGray/Width 256/Height 128/BitsPerComponent 8";
    let content =
        b"q 16 0 0 8 0 0 cm /A Do Q q 4 0 8 8 re W n 16 0 0 8 0 0 cm /B Do Q 1 0 0 rg 7 0 2 8 re f";
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 16 8]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<</XObject<</A 5 0 R/B 6 0 R>>>>/Contents 4 0 R>>"
            .to_vec(),
        stream("", content),
        stream(header, &jpg),
        stream(&format!("{header}/Decode[1 0]"), &jpg),
    ]);
    let render = |threads, decoded_bytes| {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                threads,
                decoded_bytes,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let pixels = r.render(1, 512)?;
        Ok::<_, Error>((pixels, r.stats().bytes_decoded))
    };
    let (a, bytes) = render(1, 1 << 20).unwrap();
    let (b, charged) = render(4, bytes).unwrap();
    assert!(a == b);
    assert_eq!(charged, bytes);
    assert!(b[(10, 30)].0[0] > 200);
    assert!(b[(160, 30)].0[0] < 50);
    assert_eq!(b[(250, 30)].0, [255, 0, 0]);
    assert_eq!(b[(510, 30)], b[(10, 30)]);
    assert!(matches!(render(4, bytes - 1), Err(Error::Limit(_))));
}

#[cfg(feature = "flate")]
#[test]
fn predicted_images_stream_within_surface_and_decoding_budgets() {
    let pixels: Vec<_> = (0..256 * 257).map(|p| (p * 13 + p / 257) as u8).collect();
    let mut encoded = vec![];
    let mut prev = [0u8; 257];
    for row in pixels.as_chunks::<257>().0 {
        encoded.push(2);
        encoded.extend(row.iter().zip(prev).map(|(x, y)| x.wrapping_sub(y)));
        prev.copy_from_slice(row);
    }
    let desc = "/Type /XObject /Subtype /Image /Width 257 /Height 256 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let filter = "/Filter [/FlateDecode] /DecodeParms [<< /Predictor 15 /Columns 257 >>]";
    for matrix in ["32 0 0 32 0 0", "227 0 0 223 -94 -120"] {
        let body = format!("{matrix} cm /I Do");
        let data = |extra: &str, bytes: &[u8]| {
            pdf(&[
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/MediaBox[0 0 32 32]/Count 1/Kids[3 0 R]>>".to_vec(),
                b"<</Type/Page/Parent 2 0 R/Resources<</XObject<</I 5 0 R>>>>/Contents 4 0 R>>"
                    .to_vec(),
                stream("", body.as_bytes()),
                stream(&format!("{desc} {extra}"), bytes),
            ])
        };
        let expected = Document::from_bytes(data("", &pixels))
            .unwrap()
            .renderer()
            .render(1, 32)
            .unwrap();
        let render = |bytes: &[u8], decoded_bytes| {
            Document::from_bytes_with(
                data(filter, &stored(bytes)),
                Options {
                    surface_bytes: 32 << 10,
                    decoded_bytes,
                    ..Default::default()
                },
            )
            .unwrap()
            .renderer()
            .render(1, 32)
        };
        let budget = (body.len() + encoded.len()) as u64;
        assert_eq!(render(&encoded, budget).unwrap(), expected);
        assert!(matches!(render(&encoded, budget - 1), Err(Error::Limit(_))));
        assert!(render(&encoded[..encoded.len() - 258], budget).is_err());
        assert!(render(&encoded[..encoded.len() - 1], budget).is_err());
    }
}
#[test]
fn gray_samples_respect_row_padding_and_decode() {
    let doc = sample_image(
        "/Width 3 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Decode [1 0]",
        &[0xa0, 0x40],
    );
    let im = doc.renderer().render(1, 16).unwrap();
    assert_eq!(im[(0, 1)].0, [0; 3]);
    assert_eq!(im[(8, 1)].0, [255; 3]);
    assert_eq!(im[(0, 7)].0, [255; 3]);
    assert_eq!(im[(8, 7)].0, [0; 3]);
}

#[test]
fn optional_image_codecs() {
    for (enabled, name, data) in [
        (
            cfg!(feature = "jpeg"),
            "DCTDecode",
            include_bytes!("../data/rgb.jpg").as_slice(),
        ),
        (
            cfg!(feature = "jpeg2000"),
            "JPXDecode",
            include_bytes!("../data/rgb.jp2").as_slice(),
        ),
    ] {
        let result = sample_image(
            &format!(
                "/Width 4 /Height 3 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /{name}"
            ),
            data,
        )
        .renderer()
        .render(1, 16);
        if enabled {
            let p = result.unwrap()[(8, 4)].0;
            assert!(p[0].abs_diff(220) <= 2 && p[1].abs_diff(52) <= 2 && p[2].abs_diff(68) <= 2);
        } else {
            assert!(matches!(result, Err(Error::Unsupported(_))))
        }
    }
}
#[cfg(feature = "ccitt")]
#[test]
fn group_four_white_line() {
    let doc = sample_image(
        "/Width 8 /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /CCITTFaxDecode /DecodeParms << /Columns 8 /Rows 1 /EndOfBlock false /K -1 /BlackIs1 true >>",
        &[0x80],
    );
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(8, 4)].0, [0; 3]);
}
#[test]
fn stencils_inline_bytes_and_stream_boundaries() {
    let data = b"q 0 0 1 rg 16 0 0 8 0 0 cm BI /W 2 /H 1 /IM true ID \x40 EI Q";
    let whole = Document::from_bytes(scene(&[data], false))
        .unwrap()
        .renderer()
        .render(1, 16)
        .unwrap();
    assert_eq!(whole[(0, 1)].0, [0, 0, 255]);
    assert_eq!(whole[(10, 1)].0, [255; 3]);
    // Los datos de la imagen, entre ID y EI, forman parte de un solo operador.
    let find = |key: &[u8]| data.windows(2).position(|w| w == key).unwrap();
    let samples = find(b"ID") + 2..find(b"EI");
    for i in boundaries(data)
        .into_iter()
        .filter(|i| !samples.contains(i))
    {
        let (a, b) = data.split_at(i);
        let doc = Document::from_bytes(scene(&[a, b], true)).unwrap();
        assert_eq!(whole, doc.renderer().render(1, 16).unwrap());
    }
    let doc = resources(
        "",
        b"16 0 0 8 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 ID  EI EI",
        &[],
    );
    assert_eq!(doc.renderer().render(1, 16).unwrap()[(3, 4)].0, *b" EI");
}

#[test]
fn image_cache_is_reused_and_cleared_between_tiles() {
    let doc = sample_image(
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
        &[12, 34, 56],
    );
    let mut r = doc.renderer();
    for i in [0, 4, 8] {
        let tile = r.render_region(1, 1., [i, 0, 4, 4]).unwrap();
        assert_eq!(tile[(1, 1)].0, [12, 34, 56]);
    }
    assert_eq!(r.stats().image_hits, 2);
    assert_eq!(r.cached_image_bytes(), 4);
    r.clear();
    assert_eq!(r.cached_image_bytes(), 0);
}
#[test]
fn palette_expands_before_box_filter_and_bilinear_preserves_alpha() {
    let doc = sample_image(
        "/Width 4 /Height 1 /BitsPerComponent 2 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /Decode [3 0]",
        &[0x1b],
    );
    let img = doc.renderer().render(1, 16).unwrap();
    assert_eq!(img[(0, 1)].0, [255, 255, 0]);
    assert_eq!(img[(6, 1)].0, [0, 0, 255]);
    assert_eq!(doc.renderer().render(1, 2).unwrap()[(0, 0)].0, [128; 3]);
    let doc = sample_image(
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Mask [0 0 0 0 255 255] /Interpolate true",
        &[255, 0, 0, 0, 0, 255],
    );
    let mut renderer = doc.renderer();
    let img = renderer.render(1, 16).unwrap();
    assert_eq!(img[(0, 0)].0, [255, 0, 0]);
    assert_eq!(img[(7, 0)].0, [255, 112, 112]);
    assert_eq!(img[(15, 0)].0, [255; 3]);
    let tile = renderer.render_region(1, 1., [6, 0, 4, 8]).unwrap();
    for (x, y, color) in tile.enumerate_pixels() {
        assert_eq!(*color, img[(6 + x, y)])
    }
}

#[test]
fn embedded_jbig2_monochrome() {
    // Dos páginas generadas con los valores de fondo opuestos. El segmento
    // de información contiene dimensiones, resolución, banderas y franjas.
    for (flags, value) in [(0, 255), (4, 0)] {
        let mut bytes = vec![0, 0, 0, 1, 48, 0, 1, 0, 0, 0, 19];
        for field in [8u32, 2, 0, 0] {
            bytes.extend(field.to_be_bytes())
        }
        bytes.extend([flags, 0, 0]);
        bytes.extend([0, 0, 0, 2, 49, 0, 1, 0, 0, 0, 0]);
        let mut file = b"\x97JB2\r\n\x1a\n\x01\0\0\0\x01".to_vec();
        file.extend_from_slice(&bytes);
        file.extend([0, 0, 0, 3, 51, 0, 0, 0, 0, 0, 0]);
        for source in [&bytes, &file] {
            let doc = sample_image(
                "/Width 8 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
                source,
            );
            let result = doc.renderer().render(1, 16);
            if cfg!(feature = "jbig2") {
                let image = result.unwrap();
                assert!(image.enumerate_pixels().all(|(_, _, p)| p.0 == [value; 3]));
            } else {
                assert!(matches!(result, Err(Error::Unsupported(_))))
            }
        }
        let wrong = sample_image(
            "/Width 9 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
            &file,
        );
        assert!(wrong.renderer().render(1, 16).is_err());
    }
}

#[test]
#[cfg(all(feature = "jpeg", feature = "flate"))]
fn flate_wrapped_jpeg_matches_plain_stream() {
    let jpeg = include_bytes!("../data/rgb.jpg");
    let header = "/Width 4 /Height 3 /BitsPerComponent 8 /ColorSpace /DeviceRGB";
    let plain = sample_image(&format!("{header} /Filter /DCTDecode"), jpeg)
        .renderer()
        .render(1, 16)
        .unwrap();
    let mut wrapped = sample_image(
        &format!("{header} /Filter [/FlateDecode /DCTDecode] /DecodeParms [null null]"),
        &stored(jpeg),
    )
    .renderer();
    assert_eq!(wrapped.render(1, 16).unwrap(), plain);
    assert!(wrapped.stats().bytes_decoded > jpeg.len() as u64);
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_preview_uses_a_bounded_level_and_checks_original_dimensions() {
    let make = |width: usize, limit| {
        let data = pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 64 64] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", b"64 0 0 64 0 0 cm /Im Do"),
            stream(&format!("/Type /XObject /Subtype /Image /ColorSpace /DeviceGray /Width {width} /Height 521 /Filter /JPXDecode"), include_bytes!("../data/bands.jp2")),
        ]);
        Document::from_bytes_for_rendering(
            data,
            Options {
                surface_bytes: 256 << 10,
                decoded_bytes: limit,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let doc = make(575, 1 << 20);
    let image = doc.renderer().render(1, 64).unwrap();
    let rgb = image.as_raw();
    assert!(rgb.iter().any(|&c| c < 64));
    assert!(rgb.iter().any(|&c| c > 192));
    // Con otras dimensiones la imagen se omite y queda anotado.
    let mut renderer = make(576, 1 << 20).renderer();
    let image = renderer.render(1, 64).unwrap();
    assert!(image.as_raw().iter().all(|&c| c == 255));
    assert_eq!(renderer.stats().recovered, 1);
    assert!(matches!(
        make(575, 4096).renderer().render(1, 64),
        Err(Error::Limit(_))
    ));
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_parallel_block_rows_match_the_lossless_samples() {
    use centollo_jpeg2000::{DecoderContext, Image};
    // Píxeles propios, Pillow 12.1.1 en gris sin pérdidas, num_resolutions=5.
    // Los tamaños impares recortan los últimos bloques de ambas dimensiones.
    let bytes = include_bytes!("../data/bands.jp2");
    let image = Image::new(bytes, &Default::default()).unwrap();
    let expected: Vec<u8> = (0..521)
        .flat_map(|y| (0..575).map(move |x| (((x / 19 + y / 23) * 13) % 256) as u8))
        .collect();
    let mut context = DecoderContext::default();
    for workers in [1, 2, 3, 12, 0, usize::MAX] {
        context.set_workers(workers);
        let actual = image.decode(&mut context).unwrap().data_u8().unwrap();
        assert_eq!(actual, expected);
    }
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_odd_tiles_keep_blank_blocks_clear() {
    use centollo_jpeg2000::{DecoderContext, Image};
    // Gris sin pérdidas, Pillow 12.1.1. Origen de imagen y mosaico (1, 3),
    // teselas 51 × 37, cuatro niveles, regiones 32 × 32 y bloques 16 × 16.
    // Solo la primera tesela tiene detalle. Las siguientes reutilizan el búfer.
    let bytes = include_bytes!("../data/odd-tiles.jp2");
    let image = Image::new(bytes, &Default::default()).unwrap();
    let mut context = DecoderContext::default();
    let expected: Vec<u8> = (0..77)
        .flat_map(|y| {
            (0..103).map(move |x| {
                if x < 51 && y < 37 {
                    ((3 * x + 7 * y + 5 * (x ^ y)) % 256) as u8
                } else {
                    128
                }
            })
        })
        .collect();
    for _ in 0..2 {
        let pixels = image.decode(&mut context).unwrap().data_u8().unwrap();
        assert_eq!(pixels, expected);
    }
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_reuses_workers_across_sub_bands_of_one_component() {
    use centollo_jpeg2000::{CancelHandle, DecodeSettings, DecoderContext, Image};
    use std::{
        collections::HashSet,
        sync::{Arc, Mutex},
    };
    let ids = Arc::new(Mutex::new(HashSet::new()));
    let recorded = Arc::clone(&ids);
    let settings = DecodeSettings {
        cancel: Some(CancelHandle::new(move || {
            recorded.lock().unwrap().insert(std::thread::current().id());
            false
        })),
        ..Default::default()
    };
    let image = Image::new(include_bytes!("../data/bands.jp2"), &settings).unwrap();
    let mut context = DecoderContext::default();
    for workers in [1, 3, 2] {
        ids.lock().unwrap().clear();
        context.set_workers(workers);
        image.decode(&mut context).unwrap();
        assert_eq!(ids.lock().unwrap().len(), workers);
    }
}

#[cfg(feature = "jpeg2000")]
#[test]
fn jpeg2000_can_cancel_in_a_worker_and_resume_with_a_clean_context() {
    use centollo_jpeg2000::{CancelHandle, DecodeError, DecodeSettings, DecoderContext, Image};
    let bytes = include_bytes!("../data/bands.jp2");
    let caller = std::thread::current().id();
    let settings = DecodeSettings {
        cancel: Some(CancelHandle::new(move || {
            std::thread::current().id() != caller
        })),
        ..Default::default()
    };
    let image = Image::new(bytes, &settings).unwrap();
    let mut context = DecoderContext::default();
    context.set_workers(3);
    assert!(matches!(
        image.decode(&mut context),
        Err(DecodeError::Cancelled)
    ));
    context.set_workers(1);
    let pixels = image.decode(&mut context).unwrap().data_u8().unwrap();
    assert_eq!(pixels.len(), 575 * 521);
}

#[test]
fn streamed_rgb_matches_raw_including_the_last_partial_block() {
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let image = doc.renderer().render(1, 257).unwrap();
    let mut bytes = Vec::new();
    image.write_rgb(&mut bytes).unwrap();
    assert_eq!(
        bytes.len(),
        image.width() as usize * image.height() as usize * 3
    );
    assert_eq!(bytes, image.as_raw());
    assert!(image.write_rgb(&mut [0u8; 100][..]).is_err());
}

#[test]
fn large_image_windows_match_full_decode_with_partial_rows_and_rotation() {
    for (space, n) in [("DeviceGray", 1), ("DeviceRGB", 3)] {
        let raw: Vec<u8> = (0..257 * 256 * n)
            .map(|p| ((p / 19 + p * 7) % 255) as u8)
            .collect();
        for matrix in ["227 0 0 223 -94 -120", "0 225 -214 0 155 -87"] {
            let bytes = pdf(&[
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/MediaBox[0 0 32 32]/Count 1/Kids[3 0 R]>>".to_vec(),
                b"<</Type/Page/Parent 2 0 R/Resources<</XObject<</I 5 0 R>>>>/Contents 4 0 R>>"
                    .to_vec(),
                stream("", format!("{matrix} cm /I Do").as_bytes()),
                stream(
                    &format!(
                        "/Type/XObject/Subtype/Image/Width 257/Height 256/ColorSpace/{space}/BitsPerComponent 8"
                    ),
                    &raw,
                ),
            ]);
            let render = |surface_bytes| {
                Document::from_bytes_with(
                    bytes.clone(),
                    Options {
                        surface_bytes,
                        ..Default::default()
                    },
                )
                .unwrap()
                .renderer()
                .render(1, 32)
                .unwrap()
            };
            assert_eq!(render(64 << 10), render(1 << 20));
        }
    }
}

#[test]
#[cfg(feature = "jpeg")]
fn cmyk_decode_controls_inversion() {
    // Un MCU de cuatro componentes, DC = -8 con cuantización 128 y AC nulas.
    // Un único código de longitud uno para DC de categoría 4 y otro para EOB.
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    jpeg.extend([128; 64]);
    jpeg.extend([0xff, 0xc0, 0, 20, 8, 0, 8, 0, 8, 4]);
    for id in b"CMYK" {
        jpeg.extend([*id, 0x11, 0]);
    }
    for (table, v) in [(0, 4), (16, 0)] {
        jpeg.extend([0xff, 0xc4, 0, 20, table, 1]);
        jpeg.extend([0; 15]);
        jpeg.push(v);
    }
    jpeg.extend([0xff, 0xda, 0, 14, 4]);
    for id in b"CMYK" {
        jpeg.extend([*id, 0]);
    }
    jpeg.extend([0, 63, 0, 0x38, 0xe3, 0x8e, 0xff, 0xd9]);
    let render = |decode: &str| {
        let doc = sample_image(
            &format!(
                "/Width 8 /Height 8 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /Filter /DCTDecode {decode}"
            ),
            &jpeg,
        );
        doc.renderer().render(1, 16).unwrap()[(6, 2)].0
    };
    assert!(render("").iter().all(|&x| x > 240));
    assert!(render("/Decode [1 0 1 0 1 0 1 0]").iter().all(|&x| x < 30));
}

#[test]
fn image_soft_mask_overrides_graphics_mask_and_color_key_only_for_that_image() {
    let doc = resources(
        "/XObject << /I 5 0 R >> /ExtGState << /G << /SMask << /S /Alpha /G 7 0 R >> >> >>",
        b"/G gs 8 0 0 8 0 0 cm /I Do 0 0 1 rg 1 0 1 1 re f",
        &[
            stream(
                "/Subtype/Image /Width 1 /Height 1 /ColorSpace/DeviceRGB /BitsPerComponent 8 /SMask 6 0 R /Mask [255 255 0 0 0 0]",
                &[255, 0, 0],
            ),
            stream(
                "/Subtype/Image /Width 1 /Height 1 /ColorSpace/DeviceGray /BitsPerComponent 8",
                &[255],
            ),
            stream(
                "/Subtype/Form /BBox [0 0 16 8] /Group << /S /Transparency /I true >>",
                b"",
            ),
        ],
    );
    let pixels = doc.renderer().render(1, 16).unwrap();
    assert_eq!(pixels[(3, 4)].0, [255, 0, 0]);
    assert_eq!(pixels[(12, 4)].0, [255; 3]);
}
