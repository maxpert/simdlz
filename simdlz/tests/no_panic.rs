//! G1 (DESIGN.md §3): no public call panics, for any arguments and any input bytes.
//!
//! - Arguments: empty and oversize inputs, oversize dictionaries, small destinations, bad
//!   `TrainParams`, unavailable ISAs, huge lengths (no allocation from an untrusted length).
//! - Bytes: random and hostile blocks into every decode entry on every ISA, compared with the
//!   FORMAT.md §1 model (`Ok` exactly when the model accepts, with its bytes), and mutants of
//!   valid blocks (hand-built, encoder blocks, random programs), and every truncation of some.
//! - Frames (feature `frame`): valid, mutated and random ones into the streaming decoder, in random
//!   pieces, compared with the FORMAT.md §2 model.
//! - Read bounds: every block is decoded from between sentinel bytes, twice with two different
//!   sentinels; no result and no `dst` (on `Ok` or `Err`) may differ between the two
//!   (`common::api::SentinelDecoders`).
//!
//! Seeds: `SIMDLZ_SEEDS` (default 1,500 per test), `SIMDLZ_SEED` replays one; every failure
//! prints its seed.

mod common;

use std::panic::{catch_unwind, AssertUnwindSafe};

use common::api::{assert_matches_model, isas, mutate, seeds, SentinelDecoders, ALL_ISAS};
use common::format::{join_parts, model_decode, parse, split_parts, Block, PART};
use common::hostile;
use common::inputs::{gen, Rng, KINDS};
use common::vectors::{self, dict_bytes, random_block};
use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa, TrainParams,
    MAX_BLOCK_SIZE, MAX_BLOCK_SIZE_WITH_DICT, MAX_DICT_SIZE,
};

fn no_panic<T>(ctx: &str, f: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            panic!("{ctx}: PANIC (G1): {msg}")
        }
    }
}

// ------------------------------------------------------------------ arguments

#[test]
fn compress_arguments() {
    let big = vec![7u8; MAX_BLOCK_SIZE + 1];
    let ed = EncoderDict::new(b"some dictionary bytes").unwrap();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        for dict in [None, Some(&ed)] {
            let mut dst = vec![0u8; simdlz::max_compressed_len(MAX_BLOCK_SIZE + 1)];
            assert_eq!(
                c.compress_block_into(&[], dict, &mut dst),
                Err(Error::EmptyInput)
            );
            assert_eq!(
                c.compress_block_into(&big, dict, &mut dst),
                Err(Error::InputTooLarge)
            );
            let mut out = vec![1u8, 2, 3];
            assert_eq!(
                c.compress_block_append(&[], dict, &mut out),
                Err(Error::EmptyInput)
            );
            assert_eq!(
                c.compress_block_append(&big, dict, &mut out),
                Err(Error::InputTooLarge)
            );
            assert_eq!(out, vec![1u8, 2, 3], "append changed out on error");
            assert_eq!(
                c.compress_block_into(b"hello", dict, &mut []),
                Err(Error::OutputTooSmall)
            );
            assert_eq!(
                c.compress_block_into(&gen("random", 1, 100), dict, &mut [0u8; 50]),
                Err(Error::OutputTooSmall)
            );
        }
        // With a dictionary, also one of no bytes, a block is shorter.
        let empty = EncoderDict::new(&[]).unwrap();
        for dict in [&ed, &empty] {
            let (mut dst, mut out) = (vec![0; PART + 100], Vec::new());
            for (n, ok) in [(MAX_BLOCK_SIZE_WITH_DICT, true), (PART + 1, false)] {
                let into = c.compress_block_into(&big[..n], Some(dict), &mut dst);
                let append = c.compress_block_append(&big[..n], Some(dict), &mut out);
                assert_eq!((into, into.is_ok()), (append, ok));
                assert!(ok || into == Err(Error::InputTooLarge));
            }
        }
        assert_eq!(c.reserve(MAX_BLOCK_SIZE + 1), Err(Error::InputTooLarge));
        assert!(c.reserve(usize::MAX).is_err());
        assert_eq!(c.reserve(MAX_BLOCK_SIZE), Ok(()));
    }
    assert_eq!(simdlz::block::compress(&[]), Err(Error::EmptyInput));
    assert_eq!(simdlz::block::compress(&big), Err(Error::InputTooLarge));
    assert_eq!(
        simdlz::block::compress_into(&[], &mut [0u8; 64]),
        Err(Error::EmptyInput)
    );
    assert_eq!(
        simdlz::block::compress_into(&big, &mut vec![0u8; MAX_BLOCK_SIZE + 100]),
        Err(Error::InputTooLarge)
    );
    assert_eq!(
        simdlz::block::compress_into(b"x", &mut []),
        Err(Error::OutputTooSmall)
    );
    // max_compressed_len never panics (const fn on any usize).
    for n in [
        0usize,
        1,
        MAX_BLOCK_SIZE,
        MAX_BLOCK_SIZE + 1,
        usize::MAX / 2,
        usize::MAX,
    ] {
        no_panic(&format!("max_compressed_len({n})"), || {
            simdlz::max_compressed_len(n)
        });
        no_panic(&format!("compressed_buffer_len({n})"), || {
            simdlz::compressed_buffer_len(n)
        });
        no_panic(&format!("decompressed_buffer_len({n})"), || {
            simdlz::decompressed_buffer_len(n)
        });
    }
}

#[test]
fn decompress_arguments() {
    let block = simdlz::block::compress(b"hello hello hello hello").unwrap();
    let empty = Dict::new(&[]).unwrap();
    for isa in isas() {
        let mut d = Decompressor::with_isa(isa).unwrap();
        assert_eq!(
            d.decompress_block_into(&block, 0, &mut []),
            Err(Error::EmptyInput)
        );
        assert_eq!(
            d.decompress_block_into(&block, 0, &mut [0u8; 64]),
            Err(Error::EmptyInput)
        );
        assert_eq!(
            d.decompress_block_into(
                &block,
                MAX_BLOCK_SIZE + 1,
                &mut vec![0u8; MAX_BLOCK_SIZE + 1]
            ),
            Err(Error::InputTooLarge)
        );
        // A huge raw_len with a small dst: an error, no panic (which of the two is not
        // specified).
        let r = d.decompress_block_into(&block, usize::MAX, &mut [0u8; 64]);
        assert!(
            matches!(r, Err(Error::InputTooLarge | Error::OutputTooSmall)),
            "raw_len usize::MAX: {r:?}"
        );
        // dst shorter than raw_len: OutputTooSmall.
        assert_eq!(
            d.decompress_block_into(&block, 23, &mut [0u8; 22]),
            Err(Error::OutputTooSmall)
        );
        let mut out = Vec::new();
        assert_eq!(
            d.decompress_block_append(&block, 0, &mut out),
            Err(Error::EmptyInput)
        );
        assert_eq!(
            d.decompress_block_append(&block, MAX_BLOCK_SIZE + 1, &mut out),
            Err(Error::InputTooLarge)
        );
        // A huge raw_len must be rejected before any allocation is sized from it.
        assert_eq!(
            d.decompress_block_append(&block, usize::MAX, &mut out),
            Err(Error::InputTooLarge)
        );
        assert!(out.is_empty());
        assert_eq!(d.reserve(MAX_BLOCK_SIZE + 1), Err(Error::InputTooLarge));
        assert!(d.reserve(usize::MAX).is_err());
        assert_eq!(
            d.decompress_block_into(&[], 23, &mut [0u8; 23]),
            Err(Error::BadHeader)
        );
        let mut dd = DictDecompressor::with_isa(&empty, isa).unwrap();
        assert_eq!(
            dd.decompress_block_ref(&block, 0).err(),
            Some(Error::EmptyInput)
        );
        assert_eq!(
            dd.decompress_block_ref(&block, MAX_BLOCK_SIZE + 1).err(),
            Some(Error::InputTooLarge)
        );
        assert_eq!(
            dd.decompress_block_ref(&block, usize::MAX).err(),
            Some(Error::InputTooLarge)
        );
        assert_eq!(
            dd.decompress_block_into(&block, 0, &mut []),
            Err(Error::EmptyInput)
        );
        assert_eq!(
            dd.decompress_block_into(
                &block,
                MAX_BLOCK_SIZE + 1,
                &mut vec![0u8; MAX_BLOCK_SIZE + 1]
            ),
            Err(Error::InputTooLarge)
        );
        assert_eq!(
            dd.decompress_block_into(&block, 23, &mut [0u8; 22]),
            Err(Error::OutputTooSmall)
        );
        assert!(dd.reserve(usize::MAX).is_err());
        assert_eq!(dd.reserve(PART), Ok(()));
        assert_eq!(dd.reserve(PART + 1), Err(Error::InputTooLarge));
        let too_long = dd.decompress_block_ref(&block, PART + 1);
        assert_eq!(too_long.err(), Some(Error::InputTooLarge));
    }
    assert_eq!(simdlz::block::decompress(&block, 0), Err(Error::EmptyInput));
    assert_eq!(
        simdlz::block::decompress(&block, usize::MAX),
        Err(Error::InputTooLarge)
    );
    assert_eq!(
        simdlz::block::decompress_into(&block, 0, &mut []),
        Err(Error::EmptyInput)
    );
    assert_eq!(
        simdlz::block::decompress_into(&block, 23, &mut [0u8; 22]),
        Err(Error::OutputTooSmall)
    );
}

#[test]
fn dictionary_arguments() {
    let big = vec![1u8; MAX_DICT_SIZE + 1];
    assert_eq!(Dict::new(&big).err(), Some(Error::DictTooLarge));
    assert_eq!(EncoderDict::new(&big).err(), Some(Error::DictTooLarge));
    assert!(Dict::new(&big[..MAX_DICT_SIZE]).is_ok());
    assert!(EncoderDict::new(&big[..MAX_DICT_SIZE]).is_ok());
    assert!(Dict::new(&[]).is_ok());
    assert!(EncoderDict::new(&[]).is_ok());
    let s = [&b"sample one, sample two"[..], b"another sample"];
    // max_size in 1..=MAX_DICT_SIZE (DESIGN.md §1). Which variant 0 and 65,536 give is not
    // named: InvalidParams or DictTooLarge.
    for m in [0usize, MAX_DICT_SIZE + 1, usize::MAX] {
        let e = simdlz::train_dictionary(&s, m).err();
        assert!(
            matches!(e, Some(Error::InvalidParams) | Some(Error::DictTooLarge)),
            "train_dictionary max_size {m}: {e:?}"
        );
        let e = simdlz::train_encoder_dictionary(&s, m).err();
        assert!(
            matches!(e, Some(Error::InvalidParams) | Some(Error::DictTooLarge)),
            "train_encoder_dictionary max_size {m}: {e:?}"
        );
        let e = TrainParams::new(m).err();
        assert!(
            matches!(e, Some(Error::InvalidParams) | Some(Error::DictTooLarge)),
            "TrainParams::new({m}): {e:?}"
        );
    }
}

#[test]
fn train_params_validate() {
    let p = || TrainParams::new(4096).unwrap();
    // step >= 1; a k-mer of 0 is meaningless; segment >= k-mer (defaults: segment 1024, k-mer 7).
    assert_eq!(p().step(0).err(), Some(Error::InvalidParams));
    assert_eq!(p().kmer(0).err(), Some(Error::InvalidParams));
    assert_eq!(
        p().segment(6).err(),
        Some(Error::InvalidParams),
        "segment below the default k-mer 7"
    );
    assert_eq!(
        p().kmer(1025).err(),
        Some(Error::InvalidParams),
        "k-mer above the default segment 1024"
    );
    assert_eq!(p().segment(0).err(), Some(Error::InvalidParams));
    assert!(p().segment(7).is_ok());
    // Huge values: Err, or Ok and then training neither panics nor allocates without bound.
    let samples: Vec<Vec<u8>> = (0..20).map(|i| gen("json", i, 3000)).collect();
    let refs: Vec<&[u8]> = samples.iter().map(|v| &v[..]).collect();
    for (name, r) in [
        ("segment(MAX)", p().segment(usize::MAX)),
        ("step(MAX)", p().step(usize::MAX)),
        ("kmer(MAX)", p().kmer(usize::MAX)),
        ("segment(huge)", p().segment(usize::MAX / 16)),
        ("step(huge)", p().step(usize::MAX / 16)),
        ("kmer(8)", p().kmer(8)),
        ("kmer(9)", p().kmer(9)),
        ("kmer(64)", p().kmer(64)),
    ] {
        if let Ok(params) = r {
            let out = no_panic(name, || simdlz::train_dictionary_with(&refs, &params));
            if let Ok(d) = out {
                assert!(
                    d.len() <= 4096,
                    "{name}: dictionary of {} bytes > max_size",
                    d.len()
                );
            }
        }
    }
}

#[test]
fn trainer_hostile_samples() {
    let ff = vec![0xFFu8; 70_000];
    let one = [0u8];
    let cases: Vec<(&str, Vec<&[u8]>)> = vec![
        ("no samples", vec![]),
        ("empty samples", vec![&[][..]; 10]),
        ("one byte", vec![&one[..]]),
        ("all ff", vec![&ff[..]]),
        ("many one-byte samples", vec![&one[..]; 5000]),
    ];
    for (name, s) in &cases {
        for m in [1usize, 7, 1024, MAX_DICT_SIZE] {
            let r = no_panic(&format!("train_dictionary {name} {m}"), || {
                simdlz::train_dictionary(s, m)
            });
            if let Ok(d) = r {
                assert!(d.len() <= m, "{name}: {} bytes > max_size {m}", d.len());
            }
            let r = no_panic(&format!("train_encoder_dictionary {name} {m}"), || {
                simdlz::train_encoder_dictionary(s, m)
            });
            if let Ok(ed) = r {
                assert!(ed.as_bytes().len() <= m);
            }
        }
    }
}

#[test]
fn unavailable_isa_is_an_error() {
    let d = Dict::new(b"dict").unwrap();
    for isa in ALL_ISAS {
        if isa.is_available() {
            assert_eq!(Compressor::with_isa(isa).unwrap().isa(), isa);
            assert_eq!(Decompressor::with_isa(isa).unwrap().isa(), isa);
            assert_eq!(DictDecompressor::with_isa(&d, isa).unwrap().isa(), isa);
        } else {
            assert_eq!(
                Compressor::with_isa(isa).err(),
                Some(Error::IsaUnavailable(isa))
            );
            assert_eq!(
                Decompressor::with_isa(isa).err(),
                Some(Error::IsaUnavailable(isa))
            );
            assert_eq!(
                DictDecompressor::with_isa(&d, isa).err(),
                Some(Error::IsaUnavailable(isa))
            );
        }
    }
    assert!(Isa::Scalar.is_available());
}

// ------------------------------------------------------------------ hostile bytes

/// Random byte strings, three in four with a plausible op count, against random `raw_len` (edges
/// included) and dictionaries.
#[test]
fn random_bytes_into_every_decode_entry() {
    let dicts: Vec<Vec<u8>> = ["none", "one", "small", "synth64k"]
        .iter()
        .map(|d| dict_bytes(d))
        .collect();
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for seed in seeds(1500) {
        let mut r = Rng::new(seed ^ 0xB10C);
        let len = match r.below(4) {
            0 => r.range(0, 16),
            1 => r.range(2, 80),
            2 => r.range(2, 600),
            _ => r.range(2, 5000),
        };
        let mut b = vec![0u8; len];
        r.fill(&mut b);
        if r.below(4) != 0 && len >= 3 {
            let n_ops = r.range(0, (len / 2).min(300)) as u16;
            let narrow = (r.below(2) as u16) << 15;
            b[..2].copy_from_slice(&(n_ops | narrow).to_le_bytes());
        }
        let raw_len = match r.below(6) {
            0 => 1,
            1 => r.range(1, 64),
            2 => r.range(1, 4096),
            3 => PART,
            4 => len + 1,
            _ => r.range(1, PART + 5000),
        };
        let dict = &dicts[r.below(dicts.len() as u64) as usize];
        let model = model_decode(&b, dict, raw_len);
        for d in ds.iter_mut() {
            let ctx = format!("seed {seed} ({:?}, {len} B, raw_len {raw_len}, dict {} B); replay with SIMDLZ_SEED={seed}", d.isa, dict.len());
            let res = no_panic(&ctx, || d.run(&b, dict, raw_len, false, &ctx));
            assert_matches_model(&res, &model, &ctx);
        }
    }
}

/// The valid blocks the mutants start from: D1, encoder blocks, random programs.
fn bases() -> Vec<(Vec<u8>, Vec<u8>, usize)> {
    let mut v: Vec<(Vec<u8>, Vec<u8>, usize)> = Vec::new(); // block, dict, raw_len
    for x in vectors::d1() {
        if x.raw_len <= 5000 {
            v.push((x.block, dict_bytes(x.dict), x.raw_len));
        }
    }
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
    let mut c = Compressor::new();
    for kind in KINDS {
        for n in [33usize, 100, 1000, 4096, 5000] {
            for dict in [None, Some(&ed)] {
                let mut b = Vec::new();
                c.compress_block_append(&gen(kind, 1, n), dict, &mut b)
                    .unwrap();
                if b.len() < n {
                    v.push((b, dict.map_or(vec![], |d| d.as_bytes().to_vec()), n));
                }
            }
        }
    }
    let mut r = Rng::new(0xBA5E);
    for i in 0..60u64 {
        let dict = dict_bytes(["none", "one", "small", "synth64k", "none"][(i % 5) as usize]);
        let n = [40usize, 300, 4096][(i % 3) as usize];
        let (b, _) = random_block(&mut r, &dict, n, dict.is_empty() && i % 2 == 0);
        v.push((b, dict, n));
    }
    v
}

#[test]
fn mutants_into_every_decode_entry() {
    let bases = bases();
    assert!(bases.len() > 130);
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for seed in seeds(1500) {
        let mut r = Rng::new(seed ^ 0x3017);
        let k = r.below(bases.len() as u64) as usize;
        let (base, dict, n) = &bases[k];
        let mut m = mutate(&mut r, base);
        if r.below(8) == 0 {
            m = mutate(&mut r, &m);
        }
        let raw_len = match r.below(10) {
            0 => n + 1,
            1 => n.saturating_sub(1).max(1),
            _ => *n,
        };
        let model = model_decode(&m, dict, raw_len);
        for d in ds.iter_mut() {
            let ctx = format!(
                "seed {seed} (base {k}, {:?}, raw_len {raw_len}); replay with SIMDLZ_SEED={seed}",
                d.isa
            );
            let res = no_panic(&ctx, || d.run(&m, dict, raw_len, false, &ctx));
            assert_matches_model(&res, &model, &ctx);
        }
    }
}

/// Every truncation of a few small blocks, and every single-byte change (5 values each).
#[test]
fn every_byte_and_every_length_of_small_blocks() {
    let names = [
        "raw-20",
        "example-narrow",
        "example-wide",
        "narrow-behind-dictionary",
        "offsets-4-narrow-true",
        "offsets-5-narrow-false",
        "dict-small-first-byte",
        "literal-ops",
        "prog-none-300-narrow-true",
        "prog-small-300-narrow-false",
    ];
    let mut cases = vectors::d1();
    cases.retain(|x| names.contains(&x.name.as_str()));
    assert_eq!(cases.len(), names.len());
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    let mut check = |m: &[u8], dict: &[u8], n: usize, ctx: &str| {
        let model = model_decode(m, dict, n);
        for d in ds.iter_mut() {
            let ctx = format!("{ctx} ({:?})", d.isa);
            let res = no_panic(&ctx, || d.run(m, dict, n, false, &ctx));
            assert_matches_model(&res, &model, &ctx);
        }
        model.is_ok()
    };
    for x in &cases {
        let (b, n, name) = (&x.block, x.raw_len, &x.name);
        let dict = dict_bytes(x.dict);
        assert!(check(b, &dict, n, name));
        for k in 0..b.len() {
            check(&b[..k], &dict, n, &format!("{name} cut to {k} bytes"));
        }
        for i in 0..b.len() {
            for v in [0u8, 1, 0x80, 0xFF, b[i] ^ 0x10] {
                let mut m = b.clone();
                m[i] = v;
                check(&m, &dict, n, &format!("{name} byte {i} = {v:#04x}"));
            }
        }
    }
}

/// Blocks of two and three parts, damaged anywhere, or in the length of a part, cut or longer: what the
/// model says, without a dictionary and with one, with which no block is that long.
#[test]
fn damaged_long_blocks() {
    let mut c = Compressor::new();
    let mut bases = Vec::new();
    for (kind, n) in [
        ("json", PART + 1),
        ("mixed", PART + 3000),
        ("text", 2 * PART),
        ("runs", 2 * PART + 9000),
        ("random", PART + 100),
        ("zero", 3 * PART),
    ] {
        let mut b = Vec::new();
        c.compress_block_append(&gen(kind, 12, n), None, &mut b)
            .unwrap();
        bases.push((b, n));
    }
    for v in vectors::d1() {
        if v.name == "parts-reach-back" {
            bases.push((v.block, v.raw_len));
        }
    }
    assert_eq!(bases.len(), 7);
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    let mut errors = std::collections::BTreeSet::new();
    let seeds = seeds(250);
    for &seed in &seeds {
        let mut r = Rng::new(seed ^ 0x9A27);
        let (base, n) = &bases[r.below(bases.len() as u64) as usize];
        let parts = split_parts(base, *n).unwrap();
        let mut b = base.clone();
        // Where the length of one of the parts is.
        let i = r.below(parts.len() as u64) as usize;
        let head: usize = parts[..i].iter().map(|p| p.0.len() + 3).sum();
        let total = parts[i].0.len();
        let raw_len = match r.below(8) {
            0 => n + 1,
            1 => n - 1,
            2 => r.range(PART + 1, 4 * PART),
            _ => *n,
        };
        match r.below(6) {
            0 => b[head + r.below(3) as usize] = r.byte(),
            1 => {
                let to = (total + r.range(0, 8)).saturating_sub(4) as u32;
                b[head..head + 3].copy_from_slice(&to.to_le_bytes()[..3]);
            }
            2 => b.truncate(head + r.range(0, 5.min(total + 3))),
            // Damage in one part, whose length then fits.
            3 | 4 => {
                let mut new: Vec<Vec<u8>> = parts.iter().map(|p| p.0.to_vec()).collect();
                new[i] = mutate(&mut r, &new[i]);
                b = join_parts(&new);
            }
            _ => b = mutate(&mut r, &b),
        }
        let dict = [vec![], dict_bytes("small")][(r.below(8) == 0) as usize].clone();
        let model = model_decode(&b, &dict, raw_len);
        errors.extend(model.as_ref().err().map(|e| format!("{e:?}")));
        for d in ds.iter_mut() {
            let ctx = format!("seed {seed} ({:?}); replay with SIMDLZ_SEED={seed}", d.isa);
            let res = no_panic(&ctx, || d.run(&b, &dict, raw_len, false, &ctx));
            assert_matches_model(&res, &model, &ctx);
        }
    }
    if seeds.len() >= 250 {
        assert!(errors.len() >= 5, "only these errors: {errors:?}");
    }
}

/// Hand-assembled blocks of the overrun shape (ops that ask for more literals and offsets than
/// there are) into every decode entry on every ISA: no panic, the model's verdict, no read outside
/// `src`.
#[test]
fn overrun_blocks_into_every_decode_entry() {
    let dicts = [dict_bytes("none"), dict_bytes("one"), dict_bytes("small")];
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for seed in seeds(1500) {
        let mut r = Rng::new(seed ^ 0x0E4D);
        let (b, n) = hostile::overrun(&mut r);
        let dict = &dicts[r.below(3) as usize];
        let model = model_decode(&b, dict, n);
        for d in ds.iter_mut() {
            let ctx = format!(
                "seed {seed} (overrun, {} B, raw_len {n}, dict {} B, {:?}); replay with \
                 SIMDLZ_SEED={seed}",
                b.len(),
                dict.len(),
                d.isa
            );
            let res = no_panic(&ctx, || d.run(&b, dict, n, false, &ctx));
            assert_matches_model(&res, &model, &ctx);
        }
    }
}

/// Damaged blocks with dictionaries of 101 to 65,534 bytes, most of them with an offset close to the
/// start of the dictionary, on either side of it.
#[test]
fn damaged_blocks_with_long_dictionaries() {
    let bytes = gen("random", 9, 65_534);
    for len in [101usize, 1000, 5000, 40_000, 65_533, 65_534] {
        let dict = &bytes[..len];
        let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
        for seed in seeds(250) {
            let mut r = Rng::new(seed ^ 0xD1C7 ^ (len as u64) << 32);
            let n = [r.range(40, 300), r.range(300, 9000)][r.below(2) as usize];
            let (mut b, _) = random_block(&mut r, dict, n, false);
            if r.below(4) != 0 {
                let Ok(Block::Coded(mut p)) = parse(&b, n) else {
                    panic!("seed {seed}: not a coded block");
                };
                if !p.offs.is_empty() {
                    let i = r.range(0, (p.offs.len() - 1).min(12));
                    p.offs[i] = r.range(len, (len + 2 * n).min(65_535)) as u16;
                }
                b = p.assemble();
            }
            if r.below(4) == 0 {
                b = mutate(&mut r, &b);
            }
            let model = model_decode(&b, dict, n);
            for d in ds.iter_mut() {
                let ctx = format!(
                    "seed {seed} (dictionary of {len} B, {:?}, raw_len {n}); replay with \
                     SIMDLZ_SEED={seed}",
                    d.isa
                );
                let res = no_panic(&ctx, || d.run(&b, dict, n, false, &ctx));
                assert_matches_model(&res, &model, &ctx);
            }
        }
    }
}

/// Encoded-block round trip through hostile-but-valid inputs: never a panic in the encoder.
#[test]
fn encoder_never_panics_on_any_input() {
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
    let mut cs: Vec<Compressor> = isas()
        .into_iter()
        .map(|i| Compressor::with_isa(i).unwrap())
        .collect();
    for seed in seeds(300) {
        let mut r = Rng::new(seed ^ 0xE4C0);
        let n = r.range(1, PART);
        let mut src = vec![0u8; n];
        // Periodic data with random periods 1..=70 and noise: overlap-heavy matches.
        let period = r.range(1, 70);
        let pat: Vec<u8> = (0..period).map(|_| r.byte()).collect();
        for (i, b) in src.iter_mut().enumerate() {
            *b = if r.below(64) == 0 {
                r.byte()
            } else {
                pat[i % period]
            };
        }
        for c in cs.iter_mut() {
            for dict in [None, Some(&ed)] {
                let ctx = format!(
                    "seed {seed} ({:?}, {n} B, period {period}); replay with SIMDLZ_SEED={seed}",
                    c.isa()
                );
                let mut out = Vec::new();
                no_panic(&ctx, || c.compress_block_append(&src, dict, &mut out))
                    .unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
                let back = model_decode(&out, if dict.is_some() { ed.as_bytes() } else { &[] }, n);
                assert_eq!(
                    back.as_deref(),
                    Ok(&src[..]),
                    "{ctx}: the block is not a valid FORMAT.md block of the input"
                );
            }
        }
    }
}

/// Frames with random damage, in random pieces: the content and the error of the reference reader,
/// and before an error only the start of that content. The first bytes are often a good header, and the
/// damage often has checks that fit.
#[cfg(feature = "frame")]
#[test]
fn damaged_frames_into_the_streaming_decoder() {
    use common::frame::{self as model, Header, Record, MORE, TRAILER};
    use common::stream::{decode_in_pieces, Cuts};
    use simdlz::frame::Decoder;
    let dict = gen("text", 5, 700);
    let shared = Dict::new(&dict).unwrap();
    let mut d = Decoder::new();
    let mut errors = std::collections::BTreeSet::new();
    let seeds = seeds(1500);
    for &seed in &seeds {
        let mut r = Rng::new(seed ^ 0x57E4);
        let ctx = format!("replay with SIMDLZ_SEED={seed}");
        let bs = 256usize << r.below(3);
        let mut h = Header::new(bs, r.below(4) > 0);
        let used: &[u8] = if r.below(3) == 0 { &dict } else { &[] };
        if !used.is_empty() {
            h = h.dict(used);
        }
        let (mut rs, mut size) = (Vec::new(), 0);
        for _ in 0..r.below(4) {
            let short = r.below(3) == 0;
            let n = if short { r.range(64, bs) } else { bs };
            let b = random_block(&mut r, used, n, used.is_empty()).0;
            rs.push(if short {
                Record::short(b, n)
            } else {
                Record::full(b)
            });
            size += n as u64;
        }
        rs.push(Record::end());
        if r.below(2) == 0 {
            h = h.size(size);
        }
        if r.below(4) == 0 {
            h = h.flag(TRAILER);
        }
        // Damage with checks that fit.
        let i = r.below(rs.len() as u64) as usize;
        match r.below(12) {
            0 => h.flags ^= 1 << r.below(8),
            1 => h.block_log2 = r.below(20) as u8,
            2 => h.content_size ^= 1 << r.below(64),
            3 => rs[i].word ^= 1 << r.below(24),
            4 => rs[i].raw_len = Some(r.range(1, 65_536)),
            5 => rs[i].block = mutate(&mut r, &rs[i].block),
            _ => {}
        }
        let mut f = model::write(&h, &rs);
        if h.flags & TRAILER != 0 {
            while r.below(3) == 0 {
                f.extend(model::trailer(&h, MORE | r.byte() as u32, b"more"));
            }
            f.extend(model::trailer(&h, r.byte() as u32, &gen("random", 1, 9)));
        }
        match r.below(6) {
            0 | 1 => f = mutate(&mut r, &f),
            2 => {
                // Random bytes behind the magic, or at once.
                let keep = r.range(0, 8);
                r.fill(&mut f[keep..]);
            }
            _ => {}
        }
        let given = r.below(8) > 0;
        let max = [u64::MAX, 1 << 20, 600][r.below(3) as usize];
        let want = model::read_frame(&f, 0, given.then_some(&dict[..]), max);
        d.reset();
        d.set_max_content(max);
        if given {
            d.set_dict(&shared).unwrap();
        } else {
            d = Decoder::new();
            d.set_max_content(max);
        }
        let mut input = Cuts::Random(Rng::new(seed), [3, 100, 2000][r.below(3) as usize]);
        let mut output = Cuts::Random(Rng::new(!seed), [3, 300, 3000][r.below(3) as usize]);
        let (content, got) = no_panic(&ctx, || {
            decode_in_pieces(&mut d, &f, &mut input, &mut output)
        });
        match (got, want) {
            (Ok(end), Ok(m)) => {
                assert_eq!(end, m.end, "{ctx}");
                assert!(content == m.content, "{ctx}");
            }
            (Err(e), Err(m)) => {
                assert_eq!(format!("{e:?}"), m.class(), "{ctx}");
                errors.insert(m.class());
            }
            (got, want) => panic!("{got:?}, the reference reader {:?}: {ctx}", want.err()),
        }
    }
    if seeds.len() >= 1000 {
        assert!(errors.len() >= 10, "only these errors: {errors:?}");
    }
}
