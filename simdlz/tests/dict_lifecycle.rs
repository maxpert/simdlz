//! DESIGN.md §7 dictionary lifecycle, option A (both index paths):
//! - `EncoderDict::to_bytes` / `from_bytes` round trip; a reloaded index gives the encoder
//!   bytes of the fresh one (replay and freq3);
//! - a damaged blob (every single-byte change, every truncation, appended bytes, other blobs'
//!   bytes, random bytes) is an error, never a panic;
//! - freq3 vs replay: decoding does not depend on the path; both round trip;
//! - `Dict` / `EncoderDict` are `Send + Sync` and shareable across threads; contexts are `Send`;
//! - `DictDecompressor::rebind`.
//!
//! Not testable through the public API (no blob layout is specified): a blob with a *valid*
//! checksum but a hostile index (out-of-range positions). See the report of slice S1.

mod common;

use std::sync::Arc;

use common::api::{encode_all, seeds, Decoders};
use common::golden::train64k;
use common::inputs::{gen, training_samples, Rng, KINDS, TRAIN_SEED};
use simdlz::{Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Level, MAX_DICT_SIZE};

fn samples() -> Vec<Vec<u8>> {
    training_samples(TRAIN_SEED)
}

fn replay_and_freq3() -> (EncoderDict, EncoderDict) {
    let s = samples();
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let r = simdlz::train_encoder_dictionary(&refs, MAX_DICT_SIZE, Level::Default).unwrap();
    let f = EncoderDict::new(&train64k(), Level::Default).unwrap();
    (r, f)
}

fn inputs() -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    for kind in KINDS {
        for n in [1usize, 33, 4096, 65_536] {
            v.push(gen(kind, 51, n));
        }
    }
    v
}

#[test]
fn dict_and_encoder_dict_keep_their_bytes() {
    for bytes in [
        vec![],
        vec![0xFF],
        gen("text", 1, 1000),
        vec![0xFF; MAX_DICT_SIZE],
    ] {
        let d = Dict::new(&bytes).unwrap();
        assert!(d.as_bytes() == &bytes[..]);
        assert!(d.memory_bytes() >= bytes.len());
        let ed = EncoderDict::new(&bytes, Level::Default).unwrap();
        assert!(ed.as_bytes() == &bytes[..]);
        assert_eq!(ed.level(), Level::Default);
        assert!(ed.memory_bytes() >= bytes.len());
    }
}

#[test]
fn blob_round_trip_gives_identical_encoder_bytes() {
    let (r, f) = replay_and_freq3();
    let small = EncoderDict::new(b"tiny", Level::Default).unwrap();
    let empty = EncoderDict::new(&[], Level::Default).unwrap();
    let mut c = Compressor::new();
    for (name, ed) in [
        ("replay", &r),
        ("freq3", &f),
        ("tiny", &small),
        ("empty", &empty),
    ] {
        let blob = ed.to_bytes();
        assert!(
            blob == ed.to_bytes(),
            "{name}: to_bytes is not deterministic"
        );
        let back =
            EncoderDict::from_bytes(&blob).unwrap_or_else(|e| panic!("{name}: from_bytes: {e:?}"));
        assert!(back.as_bytes() == ed.as_bytes(), "{name}: dictionary bytes");
        assert_eq!(back.level(), ed.level());
        assert!(
            back.to_bytes() == blob,
            "{name}: blob of the reloaded dictionary differs"
        );
        for (i, src) in inputs().iter().enumerate() {
            let a = encode_all(&mut c, src, Some(ed), &format!("{name} input {i} fresh"));
            let b = encode_all(
                &mut c,
                src,
                Some(&back),
                &format!("{name} input {i} reloaded"),
            );
            assert!(
                a == b,
                "{name} input {i}: the reloaded index gives other bytes (§7)"
            );
        }
    }
    // The replay index is carried by the blob: reloading it must not fall back to freq3.
    let rb = EncoderDict::from_bytes(&r.to_bytes()).unwrap();
    let differs = inputs()
        .iter()
        .chain([gen("json", 999, 4096)].iter())
        .any(|src| {
            let a = encode_all(&mut c, src, Some(&rb), "replay reloaded");
            let b = encode_all(&mut c, src, Some(&f), "freq3");
            a != b
        });
    assert!(
        differs || r.to_bytes() == f.to_bytes(),
        "the reloaded replay dictionary encodes exactly like freq3 on every input"
    );
}

#[test]
fn freq3_and_replay_decode_identically_and_round_trip() {
    let (r, f) = replay_and_freq3();
    assert!(
        r.as_bytes() == f.as_bytes(),
        "both paths must carry the same dictionary bytes"
    );
    let dict = Dict::new(r.as_bytes()).unwrap();
    let mut c = Compressor::new();
    let mut dd = DictDecompressor::new(&dict);
    for (i, src) in inputs().iter().enumerate() {
        for (name, ed) in [("replay", &r), ("freq3", &f)] {
            let b = encode_all(&mut c, src, Some(ed), &format!("{name} input {i}"));
            assert_eq!(
                dd.decompress_block_ref(&b, src.len()).unwrap(),
                &src[..],
                "{name} input {i}"
            );
        }
    }
}

#[test]
fn damaged_blobs_are_errors() {
    let small = EncoderDict::new(&gen("text", 3, 100), Level::Default).unwrap();
    let blob = small.to_bytes();
    assert!(blob.len() > 100, "a blob carries at least the dictionary");
    assert!(EncoderDict::from_bytes(&[]).is_err());
    // Every truncation.
    for k in 0..blob.len() {
        assert!(
            EncoderDict::from_bytes(&blob[..k]).is_err(),
            "blob truncated to {k} of {} bytes was accepted",
            blob.len()
        );
    }
    // Appended bytes (a blob is exactly its fields).
    for extra in [&[0u8][..], &[0xFF], &[0; 64]] {
        let mut b = blob.clone();
        b.extend_from_slice(extra);
        assert!(
            EncoderDict::from_bytes(&b).is_err(),
            "blob with {} appended bytes was accepted",
            extra.len()
        );
    }
    // Every single-byte change (magic, version, level, dictionary, index, checksum).
    let mut r = Rng::new(0xB10B);
    for i in 0..blob.len() {
        let mut b = blob.clone();
        b[i] ^= 1 + r.below(255) as u8;
        assert!(
            EncoderDict::from_bytes(&b).is_err(),
            "blob with byte {i} of {} changed was accepted",
            blob.len()
        );
    }
}

#[test]
fn foreign_and_random_blobs_are_errors() {
    let (r, f) = replay_and_freq3();
    let rb = r.to_bytes();
    let fb = f.to_bytes();
    // Splices of two valid blobs.
    for cut in [8usize, 64, 1000, rb.len() / 2, rb.len() - 8] {
        let mut b = rb[..cut].to_vec();
        b.extend_from_slice(&fb[cut.min(fb.len())..]);
        if b != rb && b != fb {
            assert!(
                EncoderDict::from_bytes(&b).is_err(),
                "splice at {cut} was accepted"
            );
        }
    }
    for seed in seeds(300) {
        let mut x = Rng::new(seed ^ 0xB1);
        let n = [0usize, 1, 8, 16, 64, 1000, 70_000, 140_000][x.below(8) as usize];
        let mut b = vec![0u8; n];
        x.fill(&mut b);
        // Keep a valid prefix of a real blob in half the cases, so the header checks pass.
        if x.below(2) == 0 {
            let k = x.range(0, rb.len().min(n));
            b[..k].copy_from_slice(&rb[..k]);
        }
        if b != rb {
            assert!(
                EncoderDict::from_bytes(&b).is_err(),
                "seed {seed}: random blob accepted; replay with SIMDLZ_SEED={seed}"
            );
        }
    }
}

#[test]
fn dictionaries_are_send_sync_and_shareable() {
    fn send_sync<T: Send + Sync>() {}
    fn send<T: Send>() {}
    send_sync::<Dict>();
    send_sync::<EncoderDict>();
    send::<Compressor>();
    send::<Decompressor>();
    send::<DictDecompressor>();
    // Eight threads share one EncoderDict and one Dict: the same blocks as one thread (G4).
    let ed = Arc::new(EncoderDict::new(&train64k(), Level::Default).unwrap());
    let dict = Arc::new(Dict::new(&train64k()).unwrap());
    let srcs: Arc<Vec<Vec<u8>>> = Arc::new(
        (0..16)
            .map(|i| gen(KINDS[i % KINDS.len()], i as u64, 4096))
            .collect(),
    );
    let mut c = Compressor::new();
    let want: Vec<Vec<u8>> = srcs
        .iter()
        .map(|s| encode_all(&mut c, s, Some(&ed), "single thread"))
        .collect();
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let (ed, dict, srcs) = (ed.clone(), dict.clone(), srcs.clone());
            std::thread::spawn(move || {
                let mut c = Compressor::new();
                let mut dd = DictDecompressor::new(&dict);
                srcs.iter()
                    .map(|s| {
                        let mut out = Vec::new();
                        c.compress_block_append(s, Some(&ed), &mut out).unwrap();
                        assert_eq!(dd.decompress_block_ref(&out, s.len()).unwrap(), &s[..]);
                        out
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    for h in hs {
        assert!(h.join().unwrap() == want, "a thread produced other bytes");
    }
}

#[test]
fn rebind_switches_dictionaries() {
    let t = train64k();
    let dicts: Vec<Vec<u8>> = vec![
        t.clone(),
        vec![],
        vec![0xFF],
        gen("json", 8, 30_000),
        t.iter().rev().copied().collect(),
    ];
    let eds: Vec<EncoderDict> = dicts
        .iter()
        .map(|d| EncoderDict::new(d, Level::Default).unwrap())
        .collect();
    let mut c = Compressor::new();
    let src = gen("json", 9, 4096);
    let blocks: Vec<Vec<u8>> = eds
        .iter()
        .map(|ed| encode_all(&mut c, &src, Some(ed), "rebind"))
        .collect();
    for isa in common::api::isas() {
        let mut dd = DictDecompressor::with_isa(&Dict::new(&dicts[0]).unwrap(), isa).unwrap();
        // Forwards, backwards and repeated switches.
        for &i in &[0usize, 1, 2, 3, 4, 3, 0, 0, 2, 4, 1] {
            dd.rebind(&Dict::new(&dicts[i]).unwrap());
            assert_eq!(
                dd.decompress_block_ref(&blocks[i], src.len()).unwrap(),
                &src[..],
                "dictionary {i} ({isa:?})"
            );
            let mut out = vec![0u8; src.len()];
            dd.decompress_block_into(&blocks[i], &mut out).unwrap();
            assert!(out == src);
            assert_eq!(dd.isa(), isa, "rebind changed the ISA");
        }
    }
    // A rebound context decodes like a fresh one (also through Decompressor::with_dict).
    let mut fresh = Decompressor::new().with_dict(&Dict::new(&dicts[3]).unwrap());
    assert_eq!(
        fresh.decompress_block_ref(&blocks[3], src.len()).unwrap(),
        &src[..]
    );
    let mut d = Decoders::new(simdlz::Isa::Scalar);
    let r = d.run(&blocks[4], &dicts[4], src.len(), true, "Decoders");
    common::api::assert_all_ok(&r, &src, "rebind via Decoders");
}
