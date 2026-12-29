//! Caché y teselas: superficies compartidas, vista previa, precarga, presupuestos de memoria y cancelación.
use super::*;
#[test]
fn shared_surfaces_follow_document_lifetime_and_isolate_revisions() {
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let barrier = std::sync::Barrier::new(8);
    let results = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    let mut r = doc.renderer();
                    barrier.wait();
                    let image = r.render(1, 768).unwrap();
                    (r.stats(), image)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().map(|(stats, _)| stats.draws).sum::<u64>(), 1);
    assert_eq!(
        results
            .iter()
            .map(|(stats, _)| stats.shared_hits)
            .sum::<u64>(),
        7
    );
    let mut other = Document::from_bytes(scene(&[PAINT], false))
        .unwrap()
        .renderer();
    assert_eq!(other.render(1, 768).unwrap(), results[0].1);
    assert_eq!(other.stats().shared_hits, 0);
    drop(results);
    let mut r = doc.renderer();
    r.render(1, 768).unwrap();
    assert_eq!(r.stats().draws, 1);
}

#[test]
fn shared_handles_scoped_caches_and_stride() {
    fn shared<T: Send + Sync + 'static>() {}
    shared::<Document>();
    shared::<Session>();
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let a = doc.session();
    let b = doc.session();
    a.cancel();
    let pool: Vec<_> = [a, b]
        .into_iter()
        .map(|s| {
            std::thread::spawn(move || {
                let mut r = s.renderer();
                let rgb = r.render(1, 16).unwrap();
                assert_eq!(r.render(1, 16).unwrap(), rgb);
                assert_eq!(r.stats().cache_hits, 1);
                let mut rows = [42; 8 * 65];
                rgb.write_to(&mut rows, 65, Format::Rgba).unwrap();
                assert_eq!(&rows[..4], &[255, 0, 0, 255]);
                assert!(rows.chunks(65).all(|row| row[64] == 42));
                assert!(rgb.write_to(&mut rows, 63, Format::Rgba).is_err());
                rgb
            })
        })
        .collect();
    let mut values = pool.into_iter().map(|t| t.join().unwrap());
    assert_eq!(values.next(), values.next());
}
#[test]
fn document_retains_snapshot_after_changes() {
    for mode in 0..4 {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("original.pdf");
        std::fs::write(&p, scene(&[PAINT], false)).unwrap();
        let doc = Document::open(&p).unwrap();
        match mode {
            0 => std::fs::write(&p, scene(&[b"0 g 0 0 10 5 re f"], false)).unwrap(),
            1 => {
                std::fs::rename(&p, d.path().join("old")).unwrap();
                std::fs::write(&p, b"otro").unwrap()
            }
            2 => std::fs::File::create(&p).unwrap().set_len(0).unwrap(),
            _ => std::fs::remove_file(&p).unwrap(),
        }
        let mut r = doc.renderer();
        assert_eq!(r.render(1, 16).unwrap()[(5, 6)].0, [0, 255, 0]);
        assert_eq!(
            r.render_region(1, 1., [5, 6, 1, 1]).unwrap()[(0, 0)].0,
            [0, 255, 0]
        );
    }
}

#[test]
fn preview_tiles_generation_and_reuse() {
    use centollo_pdf::native::Viewport;
    let doc = Document::from_bytes(scene(&[PAINT], false)).unwrap();
    let s = doc.session();
    let mut r = s.renderer();
    r.render(1, 256).unwrap();
    let view = Viewport {
        page: 1,
        scale: 64.,
        visible: Region {
            x: 40,
            y: 30,
            width: 800,
            height: 450,
        },
        focus: [795, 317],
        tile_side: 256,
    };
    let stale = s
        .request(Viewport {
            focus: [0, 0],
            ..view
        })
        .unwrap();
    let duplicate = s.request(view).unwrap();
    let req = s.request(view).unwrap();
    assert!(duplicate.is_current());
    assert!(matches!(
        r.viewport(&stale, |_| panic!()),
        Err(Error::Cancelled)
    ));
    let mut parts = vec![];
    r.viewport(&req, |p| parts.push(p)).unwrap();
    assert_eq!(parts.len(), 9);
    assert!(parts[0].preview);
    assert_eq!((parts[1].region.x, parts[1].region.y), (768, 256));
    let whole = doc.renderer().render(1, 1024).unwrap();
    for part in &parts[1..] {
        for (x, y, p) in part.image.enumerate_pixels() {
            assert_eq!(
                *p,
                whole[(x + part.region.x as u32, y + part.region.y as u32)]
            );
        }
    }
    let mut count = 0;
    r.viewport(&duplicate, |p| {
        assert!(!p.preview);
        count += 1
    })
    .unwrap();
    assert_eq!(count, 8);
    assert_eq!(r.stats().cache_hits, 8);
    assert!(matches!(
        r.viewport(&req, |_| s.cancel()),
        Err(Error::Cancelled)
    ));
    assert!(r.cached_pixel_bytes() > 0);
    r.clear();
    assert_eq!(r.cached_pixel_bytes(), 0);
}

#[test]
fn directional_prefetch_and_budget_pressure() {
    use centollo_pdf::native::{Direction, Viewport};
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 512 512]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 5 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 5 0 R>>".to_vec(),
        stream("", b"1 0 0 rg 0 0 512 512 re f"),
    ]);
    for capacity in [0, 32 << 20] {
        let doc = Document::from_bytes_with(
            bytes.clone(),
            Options {
                cache_bytes: capacity,
                ..Default::default()
            },
        )
        .unwrap();
        let s = doc.session();
        let mut r = s.renderer();
        let view = Viewport {
            page: 1,
            scale: 1.,
            visible: Region {
                x: 0,
                y: 0,
                width: 256,
                height: 256,
            },
            focus: [8, 8],
            tile_side: 256,
        };
        let first = s.request(view).unwrap();
        assert!(!r.prefetch_motion(&first, 0.).unwrap());
        assert!(!r.prefetch_motion(&first, -150.).unwrap());
        assert_eq!(r.prefetch_motion(&first, 150.).unwrap(), capacity != 0);
        assert!(!r.prefetch_motion(&first, 150.).unwrap());
        r.clear();
        assert!(!r.prefetch_neighbor(&first, Direction::Backward).unwrap());
        assert_eq!(
            r.prefetch_neighbor(&first, Direction::Forward).unwrap(),
            capacity != 0
        );
        assert!(!r.prefetch_neighbor(&first, Direction::Forward).unwrap());
        let next = s.request(Viewport { page: 2, ..view }).unwrap();
        assert!(matches!(
            r.prefetch_motion(&first, 150.),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            r.prefetch_neighbor(&first, Direction::Forward),
            Err(Error::Cancelled)
        ));
        r.viewport(&next, |p| assert_eq!(p.image[(0, 0)].0, [255, 0, 0]))
            .unwrap();
        assert_eq!(r.stats().cache_hits, u64::from(capacity != 0));
        assert_eq!(
            r.prefetch_neighbor(&next, Direction::Backward).unwrap(),
            capacity != 0
        );
        for limit in [220000, 256, 0] {
            r.trim_cache(limit);
            assert!(
                r.cached_list_bytes() + r.cached_image_bytes() + r.cached_pixel_bytes() <= limit
            )
        }
    }
}

#[test]
fn zoom_reuses_free_image_space_then_returns_it_on_page_change() {
    const LIMIT: usize = 512 << 10;
    let input = pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Resources << /XObject << /Im 7 0 R >> >> >>".to_vec(),
        stream("", b"1 0 0 rg 0 0 16 8 re f"),
        stream("", b"q 16 0 0 8 0 0 cm /Im Do Q"),
        stream("/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 200 /Height 200 /BitsPerComponent 8", &vec![27; 120_000]),
    ]);
    let doc = Document::from_bytes_with(
        input,
        Options {
            cache_bytes: LIMIT,
            ..Default::default()
        },
    )
    .unwrap();
    let mut r = doc.renderer();
    let bytes = |r: &centollo_pdf::native::Renderer| {
        r.cached_pixel_bytes() + r.cached_image_bytes() + r.cached_list_bytes()
    };
    for side in [256, 400, 800, 400, 256] {
        assert_eq!(r.render(1, side).unwrap()[(0, 0)].0, [255, 0, 0]);
        assert!(bytes(&r) <= LIMIT);
    }
    assert_eq!(r.stats().cache_hits, 2);
    assert_eq!(r.cached_pixel_bytes(), (256 * 128 + 400 * 200) * 3);
    assert_eq!(r.render(2, 400).unwrap()[(0, 0)].0, [27; 3]);
    assert_eq!(r.cached_image_bytes(), 200 * 200 * 4);
    assert!(bytes(&r) <= LIMIT);
    r.trim_cache(0);
    assert_eq!(bytes(&r), 0);
}

/// Al leer páginas seguidas con la caché llena, la imagen más antigua cede su
/// sitio a la nueva. Una copia que conserva el consumidor no cambia, y si
/// sigue viva se reutiliza sin dibujar otra vez.
#[test]
fn sequential_pages_drop_the_oldest_image_and_leave_kept_copies_intact() {
    const LIMIT: usize = 512 << 10;
    const IMAGE: usize = 256 * 128 * 3;
    let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 4 /Kids [3 0 R 4 0 R 5 0 R 6 0 R] /MediaBox [0 0 16 8] >>"
            .to_vec(),
    ];
    objects.extend(
        (7..11)
            .map(|id| format!("<< /Type /Page /Parent 2 0 R /Contents {id} 0 R >>").into_bytes()),
    );
    objects.extend(colors.iter().map(|[r, g, b]| {
        let paint = format!("{} {} {} rg 0 0 16 8 re f", r / 255, g / 255, b / 255);
        stream("", paint.as_bytes())
    }));
    let whole = |image: &centollo_pdf::native::RgbImage, color: [u8; 3]| {
        image.dimensions() == (256, 128) && image.enumerate_pixels().all(|(_, _, p)| p.0 == color)
    };
    for keep in [false, true] {
        let doc = Document::from_bytes_with(
            pdf(&objects),
            Options {
                cache_bytes: LIMIT,
                ..Default::default()
            },
        )
        .unwrap();
        let mut r = doc.renderer();
        let mut kept = Vec::new();
        // En la cuota de píxeles caben dos imágenes y no tres.
        for (n, color) in colors.into_iter().enumerate() {
            let image = r.render(n + 1, 256).unwrap();
            assert!(whole(&image, color), "{keep} {n}");
            assert_eq!(r.cached_pixel_bytes(), IMAGE * (n + 1).min(2));
            if keep {
                kept.push(image);
            }
        }
        assert_eq!((r.stats().cache_hits, r.stats().draws), (0, 4));
        for (image, color) in kept.iter().zip(colors) {
            assert!(whole(image, color));
        }
        // Quedan las dos últimas, en cualquier orden.
        for n in [3, 4] {
            assert!(whole(&r.render(n, 256).unwrap(), colors[n - 1]));
        }
        assert_eq!((r.stats().cache_hits, r.stats().draws), (2, 4));
        // La primera salió de la caché. Solo se ahorra el dibujo si el
        // consumidor conserva su copia.
        assert!(whole(&r.render(1, 256).unwrap(), colors[0]));
        let stats = r.stats();
        assert_eq!(
            (stats.cache_hits, stats.shared_hits, stats.draws),
            if keep { (2, 1, 4) } else { (2, 0, 5) }
        );
        assert_eq!(r.cached_pixel_bytes(), IMAGE * 2);
    }
}

#[test]
fn shared_cache_budget_across_documents_and_sessions() {
    const PER_VIEW: usize = 512 << 10;
    let docs = [b"1 0 0 rg 0 0 16 8 re f", b"0 1 0 rg 0 0 16 8 re f"].map(|paint| {
        Document::from_bytes_with(
            scene(&[paint], false),
            Options {
                cache_bytes: PER_VIEW,
                threads: 2,
                ..Default::default()
            },
        )
        .unwrap()
    });
    let views: Vec<_> = docs
        .iter()
        .flat_map(|doc| [doc.session(), doc.session()])
        .collect();
    let results = std::thread::scope(|scope| {
        let jobs: Vec<_> = views
            .iter()
            .map(|session| {
                scope.spawn(|| {
                    let mut r = session.renderer();
                    for side in [256, 384, 512, 256, 320] {
                        let image = r.render(1, side).unwrap();
                        assert_eq!(image.width(), side);
                    }
                    let bytes = |r: &centollo_pdf::native::Renderer| {
                        r.cached_image_bytes() + r.cached_list_bytes() + r.cached_pixel_bytes()
                    };
                    let peak = bytes(&r);
                    assert!(peak <= PER_VIEW);
                    let retained = r.render(1, 320).unwrap();
                    r.trim_cache(0);
                    assert_eq!(bytes(&r), 0);
                    (peak, retained[(1, 1)].0)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(results.iter().map(|p| p.0).sum::<usize>() <= 4 * PER_VIEW);
    assert_eq!(results[0].1, [255, 0, 0]);
    assert_eq!(results[2].1, [0, 255, 0]);
    assert_eq!(results[0].1, results[1].1);
    assert_eq!(results[2].1, results[3].1);
}

#[test]
fn memory_budget_releases_failures_cache_and_final_clone() {
    use centollo_pdf::native::MemoryBudget;
    let budget = MemoryBudget::new(66 << 20);
    let options = Options {
        objects: 256,
        pages: 10,
        surface_bytes: 1 << 20,
        cache_bytes: 1 << 19,
        ..Default::default()
    };
    let bytes = scene(&[PAINT], false);
    assert!(budget.from_bytes(vec![0; 4], options.clone()).is_err());
    assert_eq!(budget.reserved_bytes(), 0);
    let doc = budget.from_bytes(bytes.clone(), options.clone()).unwrap();
    let baseline = budget.reserved_bytes();
    assert!(matches!(
        budget.clone().from_bytes(bytes.clone(), options.clone()),
        Err(Error::Limit(_))
    ));
    assert_eq!(budget.reserved_bytes(), baseline);
    let mut r = doc.renderer();
    let mut other = doc.clone().renderer();
    drop(doc);
    assert_eq!(budget.reserved_bytes(), baseline);
    r.render(1, 16).unwrap();
    assert_eq!(budget.reserved_bytes(), baseline + (1 << 19));
    assert!(matches!(
        other.render(1, 32),
        Err(Error::Limit("memoria compartida"))
    ));
    assert_eq!(budget.reserved_bytes(), baseline + (1 << 19));
    r.trim_cache(0);
    other.render(1, 32).unwrap();
    other.clear();
    assert_eq!(budget.reserved_bytes(), baseline);
    r.render(1, 16).unwrap();
    assert_eq!(budget.reserved_bytes(), baseline + (1 << 19));
    drop((r, other));
    assert_eq!(budget.reserved_bytes(), 0);
    assert!(budget.peak_bytes() <= 66 << 20);
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), bytes).unwrap();
    let reopened = budget.open(file.path(), options).unwrap();
    assert_eq!(reopened.page_count(), 1);
    drop(reopened);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn annotation_visibility_is_part_of_each_raster_cache_key() {
    let doc = Document::from_bytes(pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/MediaBox[0 0 16 8]/Count 1/Kids[3 0 R]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Annots[4 0 R]>>".to_vec(),
        b"<</Subtype/Stamp/Name/Test/Rect[0 0 8 8]/AP<</N 5 0 R>>>>".to_vec(),
        stream(
            "/Type/XObject/Subtype/Form/BBox[0 0 8 8]",
            b"1 0 0 rg 0 0 8 8 re f",
        ),
    ]))
    .unwrap();
    assert_eq!(doc.annotations(1).unwrap()[0].name.as_deref(), Some("Test"));
    let mut a = doc.renderer();
    let mut b = doc.renderer();
    let painted = a.render(1, 16).unwrap();
    assert_eq!(painted[(3, 4)].0, [255, 0, 0]);
    b.set_annotations(false);
    let clean = b.render(1, 16).unwrap();
    assert_eq!(clean[(3, 4)].0, [255; 3]);
    a.set_annotations(false);
    assert_eq!(a.render(1, 16).unwrap(), clean);
    a.set_annotations(true);
    assert_eq!(a.render(1, 16).unwrap(), painted);
    assert_eq!(b.render(1, 16).unwrap(), clean);
}

#[test]
fn interrupted_region_does_not_publish_partial_pixels_or_poison_the_next_draw() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut path = "0.5 w 0 0 m 16 8 l S ".repeat(600);
    path.push_str("1 0 0 rg 0 0 16 8 re f");
    let bytes = scene(&[path.as_bytes()], false);
    let doc = Document::from_bytes(bytes.clone()).unwrap();
    let mut renderer = doc.renderer();
    let area = Region {
        x: 0,
        y: 0,
        width: 16,
        height: 8,
    };
    let queries = AtomicUsize::new(0);
    let stopped = renderer.region_with_cancel(1, 1., area, move || {
        queries.fetch_add(1, Ordering::Relaxed) >= 10
    });
    assert!(matches!(stopped, Err(Error::Cancelled)));
    assert_eq!(renderer.stats().draws, 0);
    assert_eq!(renderer.cached_pixel_bytes(), 0);
    let expected = Document::from_bytes(bytes)
        .unwrap()
        .renderer()
        .region(1, 1., area)
        .unwrap();
    assert_eq!(renderer.region(1, 1., area).unwrap(), expected);
    assert_eq!(renderer.stats().draws, 1);
    assert!(matches!(
        renderer.region_with_cancel(1, 1., area, || true),
        Err(Error::Cancelled)
    ));
    assert_eq!(doc.renderer().region(1, 1., area).unwrap(), expected);
}

/// Dos sesiones piden la misma imagen. Una la dibuja y la otra espera.
#[test]
fn cancelling_either_session_leaves_the_other_with_its_image() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};
    let path = "0.5 w 0 0 m 16 8 l S ".repeat(600);
    let bytes = scene(&[path.as_bytes()], false);
    let area = Region {
        x: 0,
        y: 0,
        width: 16,
        height: 8,
    };
    let draw = |r: &mut Renderer| r.region(1, 1., area);
    let expected = draw(&mut Document::from_bytes(bytes.clone()).unwrap().renderer()).unwrap();
    let wait = |ready: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(30), "relevo perdido");
            std::thread::yield_now()
        }
    };
    for cancel_first in [true, false] {
        let doc = Document::from_bytes(bytes.clone()).unwrap();
        // Consultas de cancelación de cada sesión. Dentro de la espera se
        // repiten, así que varias indican que ya está esperando.
        let asked = [const { AtomicUsize::new(0) }; 2].map(Arc::new);
        let second_left = Arc::new(AtomicBool::new(false));
        let (first, second) = (doc.session(), doc.session());
        let (a, b) = std::thread::scope(|scope| {
            let drawing = {
                let (asked, left) = (asked.clone(), second_left.clone());
                scope.spawn(move || {
                    let mut renderer = first.renderer();
                    let result = renderer.region_with_cancel(1, 1., area, move || {
                        if asked[0].fetch_add(1, SeqCst) != 10 {
                            return cancel_first && asked[0].load(SeqCst) > 10;
                        }
                        // A mitad del dibujo, hasta que la otra espera o se va.
                        wait(&|| match cancel_first {
                            true => asked[1].load(SeqCst) > 5,
                            false => left.load(SeqCst),
                        });
                        cancel_first
                    });
                    (result, renderer.stats())
                })
            };
            wait(&|| asked[0].load(SeqCst) > 10);
            let mut renderer = second.renderer();
            let asked = asked[1].clone();
            let result = renderer.region_with_cancel(1, 1., area, move || {
                asked.fetch_add(1, SeqCst) > 5 && !cancel_first
            });
            second_left.store(true, SeqCst);
            (drawing.join().unwrap(), (result, renderer.stats()))
        });
        let (finished, stopped) = if cancel_first { (b, a) } else { (a, b) };
        assert_eq!(finished.0.unwrap(), expected);
        assert_eq!((finished.1.draws, finished.1.shared_hits), (1, 0));
        assert!(matches!(stopped.0, Err(Error::Cancelled)));
        assert_eq!((stopped.1.draws, stopped.1.shared_hits), (0, 0));
        // Una tercera recibe la terminada. Si ya no existe, dibuja la suya.
        assert_eq!(draw(&mut doc.renderer()).unwrap(), expected);
    }
}
