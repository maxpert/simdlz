//! Frame v2 (FORMAT.md §2, feature `frame`), golden set F1 and one reject per rule.
//!
//! The F1 frames are written by `tools/golden-gen` with the crate.
//! `FrameOptions` defaults are not specified, so every test sets both options explicitly.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 400), `SIMDLZ_SEED` replays one.

mod common;

use std::panic::{catch_unwind, AssertUnwindSafe};

use common::api::seeds;
use common::format::model_decode;
use common::golden::{self, xxh3};
use common::inputs::{gen, Rng};
use simdlz::frame::{self, FrameOptions};
use simdlz::{Dict, EncoderDict, Error};

struct F1 {
    name: String,
    content: Vec<u8>,
    dict: Option<Vec<u8>>,
    checksum: bool,
    block_size: usize,
    frame_digest: u64,
    stored: Vec<u8>,
}

fn f1() -> Vec<F1> {
    let bin = golden::read("frames.bin");
    golden::manifest()
        .into_iter()
        .filter(|l| l.set == "F1")
        .map(|l| {
            let (at, len) = l.place.expect("F1 frames are stored");
            let content = gen(
                l.kv("kind").unwrap(),
                l.kv("seed").unwrap().parse().unwrap(),
                l.raw_len,
            );
            assert_eq!(
                Some(xxh3(&content)),
                l.ok_digest(),
                "{}: content generator drifted",
                l.name
            );
            let stored = bin[at..at + len].to_vec();
            assert_eq!(xxh3(&stored), l.block.1, "frames.bin damaged at {}", l.name);
            F1 {
                name: l.name.clone(),
                content,
                dict: (l.dict != "none").then(golden::train64k),
                checksum: l.kv("checksum") == Some("true"),
                block_size: l.kv("block_size").unwrap().parse().unwrap(),
                frame_digest: l.block.1,
                stored,
            }
        })
        .collect()
}

fn opts(checksum: bool, bs: usize) -> FrameOptions {
    FrameOptions::new()
        .checksum(checksum)
        .block_size(bs)
        .unwrap()
}

/// Header length: 16 fixed bytes, + 4 with a dict_id, + 1 check byte.
fn header_len(f: &[u8]) -> usize {
    16 + if f[5] & 1 != 0 { 4 } else { 0 } + 1
}

/// Recomputes the header check byte (FORMAT §2: low byte of XXH3-64 of the bytes before it).
fn reseal(f: &mut [u8]) {
    let h = header_len(f) - 1;
    f[h] = xxh3(&f[..h]) as u8;
}

/// The content of a golden frame by FORMAT.md §2 and the model decoder: behind the header, each
/// block after a u16 of its length less 1, then the checksum.
fn model_decode_frame(v: &F1) -> Vec<u8> {
    let f = &v.stored;
    let end = f.len() - if v.checksum { 4 } else { 0 };
    let mut at = header_len(f);
    let mut out = Vec::new();
    for chunk in v.content.chunks(v.block_size) {
        let len = 1 + u16::from_le_bytes([f[at], f[at + 1]]) as usize;
        let block = &f[at + 2..at + 2 + len];
        let dict = v.dict.as_deref().unwrap_or(&[]);
        out.extend(
            model_decode(block, dict, chunk.len()).unwrap_or_else(|e| panic!("{}: {e:?}", v.name)),
        );
        at += 2 + len;
    }
    assert_eq!(at, end, "{}: bytes behind the last block", v.name);
    out
}

#[test]
fn f1_golden_frames_encode_and_decode() {
    for v in f1() {
        let ed = v.dict.as_ref().map(|d| EncoderDict::new(d).unwrap());
        let f = frame::compress(&v.content, ed.as_ref(), &opts(v.checksum, v.block_size))
            .unwrap_or_else(|e| panic!("{}: {e:?}", v.name));
        assert_eq!(
            xxh3(&f),
            v.frame_digest,
            "{}: frame bytes differ from the recorded ones",
            v.name
        );
        check_stored_frame(&v);
    }
}

fn check_stored_frame(v: &F1) {
    let dd = v.dict.as_ref().map(|d| Dict::new(d).unwrap());
    assert!(
        model_decode_frame(v) == v.content,
        "{}: the model's content",
        v.name
    );
    let back = frame::decompress(&v.stored, dd.as_ref(), usize::MAX)
        .unwrap_or_else(|e| panic!("{}: {e:?}", v.name));
    assert!(back == v.content, "{}: decoded content", v.name);
    assert_eq!(
        frame::decompress(&v.stored, dd.as_ref(), v.content.len()).map(|b| b.len()),
        Ok(v.content.len()),
        "{}: max_size = content size",
        v.name
    );
}

#[test]
fn frame_options_validate_block_size() {
    for bs in [256usize, 512, 4096, 65_536] {
        assert!(
            FrameOptions::new().block_size(bs).is_ok(),
            "block size {bs}"
        );
    }
    for bs in [
        0usize,
        1,
        128,
        255,
        257,
        3000,
        65_535,
        65_537,
        131_072,
        usize::MAX,
    ] {
        assert_eq!(
            FrameOptions::new().block_size(bs).err(),
            Some(Error::InvalidParams),
            "block size {bs}"
        );
    }
    let _ = FrameOptions::default();
}

#[test]
fn empty_content_is_a_frame_with_no_blocks() {
    for ck in [false, true] {
        let f = frame::compress(&[], None, &opts(ck, 4096)).unwrap();
        assert_eq!(f.len(), 17 + if ck { 4 } else { 0 });
        assert_eq!(frame::decompress(&f, None, 0), Ok(vec![]));
    }
}

/// A frame written out by hand: two raw blocks, of 256 bytes and of 1.
#[test]
fn a_frame_of_raw_blocks_byte_by_byte() {
    let src = gen("random", 8, 257);
    let mut want = b"SDLZ\x02\x00\x08\x00".to_vec();
    want.extend(257u64.to_le_bytes());
    want.push(xxh3(&want) as u8);
    want.extend([255, 0]);
    want.extend(&src[..256]);
    want.extend([0, 0, src[256]]);
    assert_eq!(
        frame::compress(&src, None, &opts(false, 256)),
        Ok(want.clone())
    );
    assert_eq!(frame::decompress(&want, None, 257), Ok(src));
}

#[test]
fn round_trips_with_and_without_dictionary() {
    let t = golden::train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let d = Dict::new(&t).unwrap();
    for n in [1usize, 255, 256, 257, 4096, 10_000, 65_536, 200_000] {
        for bs in [256usize, 4096, 65_536] {
            for ck in [false, true] {
                let src = gen("mixed", n as u64, n);
                let f = frame::compress(&src, None, &opts(ck, bs)).unwrap();
                assert_eq!(
                    frame::decompress(&f, None, n),
                    Ok(src.clone()),
                    "{n} B, bs {bs}, ck {ck}"
                );
                let f = frame::compress(&src, Some(&ed), &opts(ck, bs)).unwrap();
                assert_eq!(
                    frame::decompress(&f, Some(&d), n),
                    Ok(src.clone()),
                    "{n} B, bs {bs}, ck {ck}, dict"
                );
                assert_eq!(f[5] & 1, 1, "dict_id flag");
                assert_eq!(
                    &f[16..20],
                    &(xxh3(&t) as u32).to_le_bytes(),
                    "dict_id = low 32 bits of XXH3-64 of the dictionary"
                );
            }
        }
    }
}

/// The check of `content_size` against the input length must allow for the smallest blocks there
/// are: 1-byte raw blocks (3 bytes with their length), and full blocks of one repeated byte.
#[test]
fn smallest_blocks_are_within_the_content_size_limit() {
    for bs in [256usize, 65_536] {
        for n in [1, bs, bs + 1, 2 * bs + 1, 3 * bs] {
            let src = vec![0u8; n];
            let f = frame::compress(&src, None, &opts(false, bs)).unwrap();
            assert_eq!(
                frame::decompress(&f, None, n).map(|b| b == src),
                Ok(true),
                "{n} zero bytes in blocks of {bs}: a frame of {} bytes",
                f.len()
            );
        }
    }
}

#[test]
fn one_reject_per_rule() {
    let t = golden::train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let d = Dict::new(&t).unwrap();
    let src = gen("json", 3, 10_000);
    let plain = frame::compress(&src, None, &opts(true, 4096)).unwrap();
    let with_dict = frame::compress(&src, Some(&ed), &opts(true, 4096)).unwrap();
    let dec = |f: &[u8], dict: Option<&Dict>| frame::decompress(f, dict, usize::MAX);
    assert_eq!(dec(&plain, None), Ok(src.clone()));

    let mut f = plain.clone();
    f[0] = b'X';
    assert_eq!(dec(&f, None).err(), Some(Error::BadMagic));
    for v in [0u8, 1, 3, 255] {
        let mut f = plain.clone();
        f[4] = v;
        reseal(&mut f);
        assert_eq!(
            dec(&f, None).err(),
            Some(Error::UnsupportedVersion(v)),
            "version {v}"
        );
    }
    // Reserved flag bits, block_log2 outside 8..=16, reserved byte 7: rejects (class not named).
    for bit in 2..8 {
        let mut f = plain.clone();
        f[5] |= 1 << bit;
        reseal(&mut f);
        assert!(dec(&f, None).is_err(), "reserved flag bit {bit}");
    }
    for l in [0u8, 7, 17, 255] {
        let mut f = plain.clone();
        f[6] = l;
        reseal(&mut f);
        assert!(dec(&f, None).is_err(), "block_log2 {l}");
    }
    let mut f = plain.clone();
    f[7] = 1;
    reseal(&mut f);
    assert!(dec(&f, None).is_err(), "reserved byte 7");
    // Header check.
    let mut f = plain.clone();
    f[16] ^= 1;
    assert!(dec(&f, None).is_err(), "header check");
    // Dictionary binding.
    assert_eq!(dec(&with_dict, None).err(), Some(Error::DictRequired));
    let other = Dict::new(&t[..1000]).unwrap();
    assert_eq!(
        dec(&with_dict, Some(&other)).err(),
        Some(Error::DictMismatch)
    );
    assert_eq!(dec(&with_dict, Some(&d)), Ok(src.clone()));
    // Content checksum.
    let mut f = plain.clone();
    let k = f.len() - 1;
    f[k] ^= 0x40;
    assert_eq!(dec(&f, None).err(), Some(Error::ChecksumMismatch));
    // Trailing bytes.
    let mut f = plain.clone();
    f.push(0);
    assert!(dec(&f, None).is_err(), "trailing byte");
    // The caller's limit, and a content size the input cannot hold (checked before allocating).
    assert_eq!(
        frame::decompress(&plain, None, src.len() - 1).err(),
        Some(Error::LimitExceeded)
    );
    for cs in [src.len() as u64 + 1, 1 << 40, u64::MAX] {
        let mut f = plain.clone();
        f[8..16].copy_from_slice(&cs.to_le_bytes());
        reseal(&mut f);
        assert!(dec(&f, None).is_err(), "content_size {cs}");
    }
    // A content size of 0 with blocks following: trailing bytes.
    let mut f = plain.clone();
    f[8..16].copy_from_slice(&0u64.to_le_bytes());
    reseal(&mut f);
    assert!(dec(&f, None).is_err(), "content_size 0 with blocks");
}

#[test]
fn every_truncation_and_byte_change_of_a_checksummed_frame_is_an_error() {
    let src = gen("text", 4, 3000);
    let f = frame::compress(&src, None, &opts(true, 1024)).unwrap();
    for k in 0..f.len() {
        assert!(
            frame::decompress(&f[..k], None, usize::MAX).is_err(),
            "truncated to {k}"
        );
    }
    let mut r = Rng::new(0xF7);
    for i in 0..f.len() {
        let mut m = f.clone();
        m[i] ^= 1 + r.below(255) as u8;
        assert!(
            frame::decompress(&m, None, usize::MAX).is_err(),
            "byte {i} changed: accepted"
        );
    }
}

#[test]
fn hostile_frames_never_panic() {
    let base = frame::compress(&gen("json", 5, 9000), None, &opts(true, 4096)).unwrap();
    for seed in seeds(400) {
        let mut r = Rng::new(seed ^ 0xF4A);
        let mut f = if r.below(3) == 0 {
            let mut b = vec![0u8; r.range(0, 200)];
            r.fill(&mut b);
            if b.len() >= 4 {
                b[..4].copy_from_slice(b"SDLZ");
            }
            b
        } else {
            common::api::mutate(&mut r, &base)
        };
        if f.len() > 21 && r.below(2) == 0 {
            reseal(&mut f);
        }
        let max = [0usize, 100, 1 << 20, usize::MAX][r.below(4) as usize];
        let res = catch_unwind(AssertUnwindSafe(|| frame::decompress(&f, None, max)));
        match res {
            Err(_) => panic!(
                "seed {seed}: frame::decompress panicked (G1); replay with SIMDLZ_SEED={seed}"
            ),
            Ok(Ok(out)) => assert!(out.len() <= max),
            Ok(Err(_)) => {}
        }
    }
}
