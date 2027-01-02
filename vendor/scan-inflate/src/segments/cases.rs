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
        assert_eq!(sparse(data.len(), input.len(), &read(&data)), Some(true));
        assert!(check(&data, &input, 4), "block type {kind}");
    }
}

#[test]
#[cfg_attr(miri, ignore = "large stream")]
fn a_compressible_strip_can_overflow_a_part_between_valid_cuts() {
    let mut input = samples();
    let data = compress(&input, 6, Strategy::Default);
    assert_eq!(sparse(data.len(), input.len(), &read(&data)), Some(false));
    assert_eq!(sparse(data.len(), input.len(), &|_, _| None), None);
    let total = std::sync::atomic::AtomicUsize::new(0);
    fold_once_at(&data, input.len(), 8, &read(&data), &|at, part| {
        assert!(input.get(at..at + part.len()) == Some(&*part));
        total.fetch_add(part.len(), std::sync::atomic::Ordering::Relaxed);
        Some(())
    })
    .unwrap();
    assert_eq!(total.into_inner(), input.len());
    assert_eq!(sparse(12, input.len(), &|_, _| None), Some(true));
    for workers in [1, 2, 4, 8] {
        assert_eq!(check(&data, &input, workers), workers >= 4);
    }
    input[5 << 20..10 << 20].fill(42);
    let data = compress(&input, 6, Strategy::Default);
    // All cuts in the small-stream schedule are available.
    for index in 1..32 {
        assert!(locate(&data, data.len() * index / 32).is_some());
    }
    assert!(check(&data, &input, 8));
}

/// One fixed block with a long match run, followed by ordinary dynamic
/// blocks. No dictionary is required at the join.
fn long_block() -> (Vec<u8>, Vec<u8>) {
    let mut plain = samples();
    let matches = 20_000;
    let end = 1 + 258 * matches;
    plain[..end].fill(0);
    let tail = compress(&plain[end..], 1, Strategy::Default);
    let mut bytes = vec![0x78, 0x01];
    let mut bit = 0;
    let mut push = |value: u8, width: usize| {
        for i in 0..width {
            if bit == 0 {
                bytes.push(0);
            }
            *bytes.last_mut().unwrap() |= ((value >> i) & 1) << bit;
            bit = (bit + 1) % 8;
        }
    };
    push(2, 3);
    push(48u8.reverse_bits(), 8); // literal zero
    for _ in 0..matches {
        push(197u8.reverse_bits(), 8); // length 258
        push(0, 5); // distance 1
    }
    push(0, 7); // end of block
    push(0, 3); // empty stored block to align the next header
    bytes.extend([0, 0, 255, 255]);
    bytes.extend_from_slice(&tail[2..tail.len() - 4]);
    bytes.extend(adler32(1, &plain).to_be_bytes());
    (plain, bytes)
}

#[test]
#[cfg_attr(miri, ignore = "large stream")]
fn a_long_block_is_streamed_and_the_verified_suffix_can_resume() {
    let (input, mut data) = long_block();
    let mut reference = vec![0; input.len() + 1];
    let decoded = Decoder::new().unwrap().read(&data, &mut reference);
    assert_eq!(decoded, Some((input.len(), true)));
    assert!(input == reference[..input.len()]);
    for workers in [4, 8] {
        assert!(check(&data, &input, workers));
    }
    let reject = |_: usize, _: &mut [u8]| None;
    let accept = |_: usize, _: &mut [u8]| Some(());
    assert!(fold_at(&data, input.len(), 8, &reject, &accept).is_none());
    assert!(fold_at(&data, input.len(), 8, &read(&data), &reject).is_none());
    for expected in [input.len() - 1, input.len() + 1] {
        assert!(
            fold_at(&data, expected, 8, &read(&data), &|at, part| {
                assert!(at + part.len() <= expected);
                Some(())
            })
            .is_none()
        );
    }
    let truncated = &data[..data.len() - 1];
    assert!(fold_at(truncated, input.len(), 8, &read(truncated), &accept).is_none());
    *data.last_mut().unwrap() ^= 1;
    assert!(fold_at(&data, input.len(), 8, &read(&data), &accept).is_none());
}
