//! The encoder-dictionary blob (FORMAT.md §4, added by the S1 implementer): round trip, and
//! hostile blobs. A damaged blob is an error; a blob with a *valid checksum* but a hostile index
//! is an error too (every slot is checked against the dictionary bytes), and the only hostile
//! indexes that load are made of valid slots, which are harmless: the encoder still writes
//! blocks that decode to the input.
//!
//! Layout used here (FORMAT.md §4): magic (4) | version | level | index bits | reserved |
//! dict_len u32 | dictionary | 2^14 slots u32 LE | XXH3-64 (seed 0) of everything before it.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 200), `SIMDLZ_SEED` replays one.

mod common;

use common::api::seeds;
use common::golden::{train64k, xxh3};
use common::inputs::{gen, training_samples, Rng, KINDS, TRAIN_SEED};
use simdlz::{Compressor, Dict, DictDecompressor, EncoderDict, Error, Level};

const SLOTS: usize = 1 << 14;
const FIXED: usize = 12;

fn dict_len(b: &[u8]) -> usize {
    u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize
}
fn slot_at(b: &[u8]) -> usize {
    FIXED + dict_len(b)
}
fn get_slot(b: &[u8], i: usize) -> u32 {
    let at = slot_at(b) + 4 * i;
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn set_slot(b: &mut [u8], i: usize, v: u32) {
    let at = slot_at(b) + 4 * i;
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
/// Recomputes the trailing checksum.
fn reseal(b: &mut [u8]) {
    let k = b.len() - 8;
    let h = xxh3(&b[..k]);
    b[k..].copy_from_slice(&h.to_le_bytes());
}

/// Encodes inputs like the samples with `ed` and checks that they decode back.
fn harmless(ed: &EncoderDict, ctx: &str) {
    let d = Dict::new(ed.as_bytes()).unwrap();
    let mut dd = DictDecompressor::new(&d);
    let mut c = Compressor::new();
    for kind in KINDS {
        for n in [1usize, 100, 4096, 65_536] {
            let src = gen(kind, 7, n);
            let mut b = Vec::new();
            c.compress_block_append(&src, Some(ed), &mut b)
                .unwrap_or_else(|e| panic!("{ctx}: encode {kind}-{n}: {e:?}"));
            assert_eq!(
                dd.decompress_block_ref(&b, n),
                Ok(&src[..]),
                "{ctx}: {kind}-{n} does not round-trip"
            );
        }
    }
}

fn dicts() -> Vec<(String, EncoderDict)> {
    let t = train64k();
    let s = training_samples(TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let mut v = Vec::new();
    for n in [0usize, 1, 5, 6, 7, 100, 4096, 65_535] {
        v.push((
            format!("freq3-{n}"),
            EncoderDict::new(&t[..n], Level::Default).unwrap(),
        ));
    }
    v.push((
        "replay-64k".into(),
        simdlz::train_encoder_dictionary(&refs, 65_535, Level::Default).unwrap(),
    ));
    v
}

#[test]
fn blob_round_trip_and_layout() {
    for (name, ed) in dicts() {
        let b = ed.to_bytes();
        let n = ed.as_bytes().len();
        assert_eq!(b.len(), FIXED + n + 4 * SLOTS + 8, "{name}: blob length");
        assert_eq!(dict_len(&b), n, "{name}");
        assert_eq!(&b[FIXED..FIXED + n], ed.as_bytes(), "{name}");
        assert_eq!(
            xxh3(&b[..b.len() - 8]).to_le_bytes(),
            b[b.len() - 8..],
            "{name}: checksum"
        );
        let r = EncoderDict::from_bytes(&b).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(r.to_bytes() == b, "{name}: reload changes the blob");
        assert_eq!(r.as_bytes(), ed.as_bytes());
        assert_eq!(r.level(), Level::Default);
    }
}

#[test]
fn damaged_blobs_are_errors() {
    let ed = EncoderDict::new(&train64k()[..100], Level::Default).unwrap();
    let b = ed.to_bytes();
    // Every truncation (strided past the header and dictionary), and one extra byte.
    for k in (0..b.len()).filter(|&k| k < FIXED + 200 || k % 97 == 0 || k + 16 > b.len()) {
        assert!(
            EncoderDict::from_bytes(&b[..k]).is_err(),
            "truncated to {k}"
        );
    }
    let mut x = b.clone();
    x.push(0);
    assert!(EncoderDict::from_bytes(&x).is_err(), "trailing byte");
    let mut x = b.clone();
    x.push(0);
    reseal(&mut x);
    assert!(
        EncoderDict::from_bytes(&x).is_err(),
        "trailing byte, resealed"
    );
    // Byte changes (checksum not recomputed).
    for i in (0..b.len()).filter(|&i| i < FIXED + 200 || i % 61 == 0 || i + 16 > b.len()) {
        let mut x = b.clone();
        x[i] ^= 0x41;
        assert!(EncoderDict::from_bytes(&x).is_err(), "byte {i} changed");
    }
}

#[test]
fn fixed_part_with_a_valid_checksum_is_checked() {
    let ed = EncoderDict::new(&train64k()[..100], Level::Default).unwrap();
    let b = ed.to_bytes();
    for (at, v, what) in [
        (0usize, b'X', "magic"),
        (4, 0, "version 0"),
        (4, 2, "version 2"),
        (5, 1, "level"),
        (6, 13, "index bits"),
        (7, 1, "reserved byte"),
    ] {
        let mut x = b.clone();
        x[at] = v;
        reseal(&mut x);
        assert!(EncoderDict::from_bytes(&x).is_err(), "{what}");
    }
    // dict_len that does not match the blob length, or above MAX_DICT_SIZE.
    for n in [99u32, 101, 0, 65_535, 65_536, u32::MAX] {
        let mut x = b.clone();
        x[8..12].copy_from_slice(&n.to_le_bytes());
        reseal(&mut x);
        assert!(EncoderDict::from_bytes(&x).is_err(), "dict_len {n}");
    }
    // A longer dictionary field with the blob grown to match: dict_len above the maximum.
    let mut x = b[..FIXED].to_vec();
    x[8..12].copy_from_slice(&65_536u32.to_le_bytes());
    x.extend(std::iter::repeat_n(7u8, 65_536));
    x.extend_from_slice(&b[FIXED + 100..]);
    reseal(&mut x);
    assert_eq!(EncoderDict::from_bytes(&x).err(), Some(Error::DictTooLarge));
}

/// Slots that do not describe a dictionary position of their own bucket, with a valid checksum.
#[test]
fn hostile_index_with_a_valid_checksum_is_an_error() {
    for n in [100usize, 65_535] {
        let ed = EncoderDict::new(&train64k()[..n], Level::Default).unwrap();
        let b = ed.to_bytes();
        let full: Vec<usize> = (0..SLOTS)
            .filter(|&i| get_slot(&b, i) != u32::MAX)
            .collect();
        let empty: Vec<usize> = (0..SLOTS)
            .filter(|&i| get_slot(&b, i) == u32::MAX)
            .collect();
        assert!(!full.is_empty() && !empty.is_empty());
        let mut cases: Vec<(String, usize, u32)> = Vec::new();
        let i = full[full.len() / 2];
        let s = get_slot(&b, i);
        let (tag, pos) = (s & 0xFFFF_0000, s & 0xFFFF);
        // Position past the last hashed position (n - 6), at the end, at 0xFFFE.
        for p in [(n - 5) as u32, (n - 1) as u32, n as u32, 0xFFFE] {
            if p <= 0xFFFE {
                cases.push((format!("pos {p} past n - 6"), i, tag | p));
            }
        }
        // Wrong tag (same position).
        cases.push(("tag + 1".into(), i, tag.wrapping_add(1 << 16) | pos));
        // A valid slot of another bucket.
        let j = full[0];
        if j != i {
            cases.push(("slot of another bucket".into(), i, get_slot(&b, j)));
        }
        // An empty bucket given another bucket's slot.
        cases.push((
            "empty bucket filled".into(),
            empty[0],
            get_slot(&b, full[0]),
        ));
        // Tag 0xFFFF with a position below 0xFFFF (not the empty marker).
        cases.push(("tag ffff".into(), i, 0xFFFF_0000 | pos));
        for (what, at, v) in cases {
            let mut x = b.clone();
            set_slot(&mut x, at, v);
            reseal(&mut x);
            assert!(
                EncoderDict::from_bytes(&x).is_err(),
                "dict {n}: {what} (slot {at} = {v:#010x}) loaded"
            );
        }
    }
    // Dictionaries shorter than 6 bytes have no hashed position: any non-empty slot is an error.
    for n in [0usize, 1, 5] {
        let ed = EncoderDict::new(&train64k()[..n], Level::Default).unwrap();
        let mut x = ed.to_bytes();
        set_slot(&mut x, 0, 0);
        reseal(&mut x);
        assert!(EncoderDict::from_bytes(&x).is_err(), "dict {n}: slot 0 = 0");
    }
}

/// Random slot rewrites, resealed: an error, unless every rewritten slot is valid, and then the
/// encoder stays correct.
#[test]
fn random_hostile_indexes_are_errors_or_harmless() {
    let t = train64k();
    let a = EncoderDict::new(&t, Level::Default).unwrap().to_bytes();
    let s = training_samples(TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let r = simdlz::train_encoder_dictionary(&refs, 65_535, Level::Default)
        .unwrap()
        .to_bytes();
    for seed in seeds(200) {
        let mut rng = Rng::new(seed ^ 0xB10B);
        let mut x = a.clone();
        let k = rng.range(1, 64);
        for _ in 0..k {
            let i = rng.below(SLOTS as u64) as usize;
            let v = match rng.below(4) {
                0 => rng.next_u64() as u32,
                1 => u32::MAX,
                // The other build's slot for the same bucket: valid.
                2 => get_slot(&r, i),
                _ => get_slot(&a, rng.below(SLOTS as u64) as usize),
            };
            set_slot(&mut x, i, v);
        }
        reseal(&mut x);
        let ctx = format!("seed {seed}; replay with SIMDLZ_SEED={seed}");
        if let Ok(ed) = EncoderDict::from_bytes(&x) {
            if seed % 8 == 0 {
                harmless(&ed, &ctx);
            }
        }
    }
    // Some mutants are all-valid (empty slots, the other build's slots): they must load.
    let mut x = a.clone();
    for i in 0..SLOTS {
        if i % 3 == 0 {
            set_slot(&mut x, i, u32::MAX);
        } else if i % 3 == 1 {
            set_slot(&mut x, i, get_slot(&r, i));
        }
    }
    reseal(&mut x);
    let ed = EncoderDict::from_bytes(&x).expect("valid slots from both builds load");
    harmless(&ed, "mixed valid index");
}
