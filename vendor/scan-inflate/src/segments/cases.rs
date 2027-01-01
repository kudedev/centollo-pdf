//! Exercise the smallest exact stream that uses a parallel fold.
use super::*;
use std::sync::Mutex;
use zlib_rs::{DeflateConfig, Strategy};

const SIZE: usize = 16 << 20;

fn samples() -> Vec<u8> {
    let mut state = 0xada5189du32;
    (0..SIZE)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state & 15) as u8
        })
        .collect()
}

fn compress(input: &[u8], level: i32, strategy: Strategy) -> Vec<u8> {
    let config = DeflateConfig {
        level,
        strategy,
        ..Default::default()
    };
    let mut buf = vec![0; zlib_rs::compress_bound(input.len()) * 2];
    let (encoded, _) = zlib_rs::compress_slice(&mut buf, input, config);
    let mut reference = vec![0; input.len() + 1];
    let result = Decoder::new().unwrap().read(encoded, &mut reference);
    assert_eq!(result, Some((input.len(), true)));
    assert!(input == &reference[..input.len()]);
    encoded.to_vec()
}

fn read(data: &[u8]) -> impl Fn(usize, &mut [u8]) -> Option<()> + '_ {
    |at, out| {
        out.copy_from_slice(data.get(at..at + out.len())?);
        Some(())
    }
}

fn check(data: &[u8], input: &[u8], threads: usize) -> bool {
    let spans = Mutex::new(Vec::new());
    let result = fold_at(data, input.len(), threads, &read(data), &|at, bytes| {
        assert!(!bytes.is_empty());
        assert!(
            input.get(at..at + bytes.len()) == Some(&*bytes),
            "offset {at}"
        );
        spans.lock().unwrap().push((at, bytes.len()));
        // The image predictor is allowed to modify the delivered data.
        bytes.fill(0);
        Some(())
    });
    if result.is_none() {
        return false;
    }
    let mut spans = spans.into_inner().unwrap();
    spans.sort_unstable();
    let mut total = 0;
    for (offset, len) in spans {
        assert_eq!(offset, total);
        total += len;
    }
    assert_eq!(total, input.len());
    true
}

#[test]
#[cfg_attr(miri, ignore = "large stream")]
fn fixed_and_stored_blocks_have_no_dynamic_restart_points() {
    let input = samples();
    for (level, strategy, kind) in [(0, Strategy::Default, 0), (6, Strategy::Fixed, 1)] {
        let data = compress(&input, level, strategy);
        assert_eq!((data[2] >> 1) & 3, kind);
        assert!(locate(&data, data.len() / 2).is_none());
        assert!(check(&data, &input, 4), "block type {kind}");
    }
}

#[test]
#[cfg_attr(miri, ignore = "large stream")]
fn a_compressible_strip_can_overflow_a_part_between_valid_cuts() {
    let mut input = samples();
    let data = compress(&input, 6, Strategy::Default);
    for workers in [1, 2, 4, 8] {
        assert_eq!(check(&data, &input, workers), workers >= 4);
    }
    input[5 << 20..10 << 20].fill(42);
    let data = compress(&input, 6, Strategy::Default);
    // All cuts in the small-stream schedule are available.
    for index in 1..32 {
        assert!(locate(&data, data.len() * index / 32).is_some());
    }
    assert!(!check(&data, &input, 8));
}
