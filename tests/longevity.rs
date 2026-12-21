//! Carga de lectura repetible. No necesita documentos de usuario.
use centollo_pdf::native::{Document, Options};
#[allow(dead_code)]
mod support;

#[cfg(target_os = "linux")]
fn rss() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find(|line| line.starts_with("VmRSS:"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
#[ignore = "Prueba de permanencia, ejecutar en release"]
fn repeated_open_and_parallel_views() {
    use std::sync::Arc;
    let input: Arc<[u8]> = support::scene(&[b"1 0 0 rg 0 0 16 8 re f"], false).into();
    let options = Options {
        threads: 2,
        cache_bytes: 256 << 10,
        surface_bytes: 8 << 20,
        ..Default::default()
    };
    let worker = || {
        for _ in 0..50 {
            let bytes = Arc::clone(&input);
            let d = Document::from_snapshot(bytes, options.clone()).unwrap();
            let mut r = d.renderer();
            for side in [64, 128, 256, 128, 64] {
                let pixels = r.render(1, side).unwrap();
                assert_eq!(pixels[(0, 0)].0, [255, 0, 0]);
                assert!(
                    r.cached_list_bytes() + r.cached_image_bytes() + r.cached_pixel_bytes()
                        <= options.cache_bytes
                );
            }
            r.clear();
            assert_eq!(r.cached_pixel_bytes(), 0);
        }
    };
    #[cfg(target_os = "linux")]
    let mut samples = Vec::new();
    for _ in 0..20 {
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(worker);
            }
        });
        #[cfg(target_os = "linux")]
        samples.push(rss());
    }
    assert_eq!(Arc::strong_count(&input), 1);
    #[cfg(target_os = "linux")]
    {
        println!("RSS en KiB {samples:?}");
        let early = samples[4..9].iter().sum::<usize>() / 5;
        let late = samples[15..].iter().sum::<usize>() / 5;
        assert!(
            late <= early + 8192,
            "RSS sostenido de {early} a {late} KiB"
        );
    }
}
