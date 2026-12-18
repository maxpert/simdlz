//! Round trip: `decode(encode(x)) == x` through every encode and decode entry, with and
//! without a dictionary (freq3 index, replay index, tiny dictionaries), at the size edges
//! (1, 2, 31, 32, 33, 4,096, 65,536 and neighbours), over incompressible, RLE-like and mixed
//! data; plus a seeded random sweep (`SIMDLZ_SEEDS`, default 60; `SIMDLZ_SEED` replays one).

mod common;

use common::api::{assert_all_ok, encode_all, isas, seeds, Decoders};
use common::golden::train64k;
use common::inputs::{gen, training_samples, Rng, KINDS, TRAIN_SEED};
use simdlz::{Compressor, Dict, DictDecompressor, EncoderDict, MAX_BLOCK_SIZE};

const SIZES: [usize; 11] = [1, 2, 5, 31, 32, 33, 64, 4095, 4096, 65_535, 65_536];

/// (name, dictionary bytes, encoder dictionary) for every dictionary case.
fn dict_cases() -> Vec<(&'static str, Vec<u8>, Option<EncoderDict>)> {
    let s = training_samples(TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let t = train64k();
    let mut v: Vec<(&'static str, Vec<u8>, Option<EncoderDict>)> = vec![("none", vec![], None)];
    let replay = simdlz::train_encoder_dictionary(&refs, 65_535).expect("replay dictionary");
    v.push(("replay-64k", replay.as_bytes().to_vec(), Some(replay)));
    v.push(("freq3-64k", t.clone(), Some(EncoderDict::new(&t).unwrap())));
    for (name, bytes) in [
        ("empty", vec![]),
        ("one-ff", vec![0xFF]),
        ("five", b"abcde".to_vec()),
        ("text-1000", gen("text", 77, 1000)),
        ("ff-65535", vec![0xFF; 65_535]),
    ] {
        let ed = EncoderDict::new(&bytes).unwrap();
        v.push((name, bytes, Some(ed)));
    }
    v
}

fn round_trip(
    c: &mut Compressor,
    d: &mut Decoders,
    src: &[u8],
    dict: &[u8],
    ed: Option<&EncoderDict>,
    ctx: &str,
) {
    let block = encode_all(c, src, ed, ctx);
    let r = d.run(&block, dict, src.len(), false, ctx);
    assert_all_ok(&r, src, ctx);
}

#[test]
fn every_kind_and_size_edge_no_dictionary() {
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        for kind in KINDS {
            for &n in &SIZES {
                let src = gen(kind, 3, n);
                round_trip(
                    &mut c,
                    &mut d,
                    &src,
                    &[],
                    None,
                    &format!("{kind}-{n} no dict ({isa:?})"),
                );
            }
        }
    }
}

#[test]
fn every_kind_and_size_edge_with_dictionaries() {
    let cases = dict_cases();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        for (name, bytes, ed) in &cases {
            for kind in KINDS {
                for &n in &SIZES {
                    let src = gen(kind, 4, n);
                    round_trip(
                        &mut c,
                        &mut d,
                        &src,
                        bytes,
                        ed.as_ref(),
                        &format!("{kind}-{n} dict {name} ({isa:?})"),
                    );
                }
            }
        }
    }
}

/// Inputs that copy dictionary content: the dictionary must be found and the block must decode.
#[test]
fn inputs_made_of_dictionary_content() {
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let dict = Dict::new(&t).unwrap();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&dict, isa).unwrap();
        for (at, n) in [
            (0usize, 4096usize),
            (65_535 - 4096, 4096),
            (100, 65_000),
            (65_534, 1),
            (0, 65_535),
        ] {
            let src = t[at..at + n].to_vec();
            let b = encode_all(
                &mut c,
                &src,
                Some(&ed),
                &format!("dict slice {at}+{n} ({isa:?})"),
            );
            if n >= 4096 {
                assert!(
                    b.len() < n / 4,
                    "dict slice {at}+{n}: {} bytes; the dictionary was not used",
                    b.len()
                );
            }
            assert_eq!(dd.decompress_block_ref(&b, n).unwrap(), &src[..]);
        }
    }
}

/// Incompressible data falls back to a raw block of exactly raw_len + 8 bytes (FORMAT §1.3).
#[test]
fn incompressible_is_raw_and_bounded() {
    let mut c = Compressor::new();
    for &n in &SIZES {
        let src = gen("random", 9, n);
        let b = encode_all(&mut c, &src, None, &format!("random-{n}"));
        assert_eq!(b.len(), n + 8, "random-{n}: expected a raw block");
        assert_eq!(b[0], 0, "random-{n}: block type");
    }
    assert!(simdlz::max_compressed_len(MAX_BLOCK_SIZE) >= MAX_BLOCK_SIZE + 8);
}

/// G4: the output does not depend on the context's history (sizes up and down, dictionaries
/// on and off) nor on the context.
#[test]
fn context_history_does_not_change_bytes() {
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let mut long = Compressor::new();
    let mut r = Rng::new(42);
    for i in 0..120 {
        let base = [1usize, 65_536, 7, 4096, 33, 60_000, 2][i % 7];
        let n = if base > 1 && r.below(2) == 0 {
            base - 1
        } else {
            base
        };
        let kind = KINDS[r.below(KINDS.len() as u64) as usize];
        let src = gen(kind, i as u64, n);
        let dict = if i % 3 == 0 { Some(&ed) } else { None };
        let a = encode_all(&mut long, &src, dict, &format!("history {i} long-lived"));
        let mut fresh = Compressor::new();
        let b = encode_all(&mut fresh, &src, dict, &format!("history {i} fresh"));
        assert!(
            a == b,
            "history step {i} ({kind}, {n} B): a reused context gives other bytes than a fresh one"
        );
    }
}

/// Seeded random sweep: random kind, size (skewed small), dictionary case and ISA.
#[test]
fn seeded_random_round_trips() {
    let cases = dict_cases();
    let all = isas();
    let mut cs: Vec<Compressor> = all
        .iter()
        .map(|&i| Compressor::with_isa(i).unwrap())
        .collect();
    let mut ds: Vec<Decoders> = all.iter().map(|&i| Decoders::new(i)).collect();
    for seed in seeds(60) {
        let mut r = Rng::new(seed ^ 0xA11CE);
        let n = match r.below(4) {
            0 => r.range(1, 64),
            1 => r.range(1, 4096),
            2 => r.range(4096, MAX_BLOCK_SIZE),
            _ => [1, 31, 32, 33, 4096, 65_536][r.below(6) as usize],
        };
        let kind = KINDS[r.below(KINDS.len() as u64) as usize];
        let src = gen(kind, r.next_u64(), n);
        let k = r.below(cases.len() as u64) as usize;
        let i = r.below(all.len() as u64) as usize;
        let (name, bytes, ed) = &cases[k];
        let ctx = format!(
            "seed {seed}: {kind}-{n} dict {name} ({:?}); replay with SIMDLZ_SEED={seed}",
            all[i]
        );
        round_trip(&mut cs[i], &mut ds[i], &src, bytes, ed.as_ref(), &ctx);
    }
}

/// A decoder bound to the wrong dictionary never panics (and only succeeds with the right bytes
/// when the block does not use the dictionary).
#[test]
fn wrong_dictionary_is_an_error_or_harmless() {
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let src = gen("json", 5, 4096);
    let b = encode_all(&mut Compressor::new(), &src, Some(&ed), "json with dict");
    let mut other = t.clone();
    other.reverse();
    let mut dd = DictDecompressor::new(&Dict::new(&other).unwrap());
    if let Ok(out) = dd.decompress_block_ref(&b, src.len()) {
        assert_eq!(out.len(), src.len());
    }
    let plain = encode_all(&mut Compressor::new(), &src, None, "json without dict");
    assert!(b != plain, "the dictionary did not change the block");
    let mut d = simdlz::Decompressor::new();
    let mut out = vec![0u8; src.len()];
    if d.decompress_block_into(&b, src.len(), &mut out).is_ok() {
        assert!(
            out != src,
            "a block that uses the dictionary decoded to the input without it"
        );
    }
}

/// Literal runs of every length 1..=320 before an in-range match, through every entry: the
/// literal wild copy's chunk edges (32, 64, 96, ...) in every output mode, with the run's
/// escape both in the 4x batches and in the 1x tail.
#[test]
fn literal_run_lengths_around_chunk_edges() {
    let anchor = gen("random", 7, 48);
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        let mut r = Rng::new(0x11C0);
        for len in 1..=320 {
            // [anchor | lits(len) | anchor | lits(len + 1) | anchor | ...]: the anchors match the
            // first one, so each literal run ends at a match.
            let mut src = anchor.clone();
            for k in 0..12 {
                src.extend_from_slice(&gen("random", r.next_u64(), len + k % 3));
                src.extend_from_slice(&anchor);
            }
            round_trip(
                &mut c,
                &mut d,
                &src,
                &[],
                None,
                &format!("literal run {len} ({isa:?})"),
            );
        }
    }
}
