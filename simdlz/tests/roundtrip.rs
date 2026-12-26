//! Round trip: `decode(encode(x)) == x` through every encode and decode entry, with and
//! without a dictionary (freq3 index, replay index, tiny dictionaries), at every size to 300 and at
//! the size edges (1,024, 2,048, 4,096, 16,384, 65,536 and neighbours: the encoder's tables change
//! size above 1,024 and 4,096, and with a dictionary at 16,384; offsets have 12 bits up to 4,096),
//! over incompressible, repetitive and mixed data; plus a seeded random sweep (`SIMDLZ_SEEDS`, default 60; `SIMDLZ_SEED` replays one).

mod common;

use common::api::{assert_all_ok, encode_all, isas, seeds, Decoders};
use common::format::{literal_ops, model_decode, ops_of, parse, split_parts, Block, PART};
use common::golden::train64k;
use common::inputs::{gen, training_samples, Rng, KINDS, TRAIN_SEED};
use simdlz::{Compressor, Dict, DictDecompressor, EncoderDict, Error, Isa, MAX_BLOCK_SIZE};

const SIZES: [usize; 16] = [
    1, 2, 5, 33, 1023, 1024, 1025, 2047, 2048, 2049, 4095, 4096, 4097, 16_384, 65_535, 65_536,
];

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

/// The sizes around the parts of a long block, and the longest. One byte more is an error on both sides.
#[test]
fn every_kind_around_the_parts() {
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        for kind in KINDS {
            let all = gen(kind, 8, MAX_BLOCK_SIZE + 1);
            for n in [
                PART - 1,
                PART,
                PART + 1,
                2 * PART,
                MAX_BLOCK_SIZE - 1,
                MAX_BLOCK_SIZE,
            ] {
                let ctx = format!("{kind}-{n} ({isa:?})");
                round_trip(&mut c, &mut d, &all[..n], &[], None, &ctx);
            }
            let e = Err(Error::InputTooLarge);
            assert_eq!(c.compress_block_append(&all, None, &mut Vec::new()), e);
            let r = d.run(&all, &[], all.len(), false, kind);
            assert!(r.iter().all(|(_, r)| *r == Err(Error::InputTooLarge)));
        }
    }
}

/// A piece of the first part that comes again in the second, 65,535 bytes later, which is as far as an
/// offset goes, or 65,536. The first is found, over the start of the part; the second cannot be.
#[test]
fn a_match_as_far_back_as_there_is() {
    // The window of the second part starts at a quarter of the first one. Only the first position of
    // that window is so far from its last one. For the search to stop at both of them, a match ends 3
    // bytes before each.
    const WINDOW: usize = PART / 4;
    for (distance, found) in [(65_535, true), (65_536, false)] {
        // Long matches, so that few entries of the table are written and none of these is lost.
        let mut src = gen("random", 31, 1000).repeat(96);
        let to = WINDOW + distance;
        assert!(to > PART);
        let mut put = |at: usize, seed: u64, n: usize| {
            src[at..at + n].copy_from_slice(&gen("random", seed, n));
        };
        for (at, first, seed) in [(WINDOW, WINDOW - 1000, 1), (to, PART - 100, 2)] {
            put(first, seed, 50);
            put(at - 53, seed, 50);
            put(at - 3, seed + 2, 3);
            put(at, 5, 40);
        }
        for isa in isas() {
            let ctx = format!("{distance} ({isa:?})");
            let mut c = Compressor::with_isa(isa).unwrap();
            let block = encode_all(&mut c, &src, None, &ctx);
            let r = Decoders::new(isa).run(&block, &[], src.len(), false, &ctx);
            assert_all_ok(&r, &src, &ctx);
            let (second, n) = split_parts(&block, src.len()).unwrap()[1];
            let Ok(Block::Coded(p)) = parse(second, n) else {
                panic!("{ctx}: raw");
            };
            assert_eq!(p.offs.contains(&65_535), found, "{ctx}: {:?}", p.offs);
        }
    }
}

/// Behind a part without matches, the step of the search starts large, so that data that cannot be
/// compressed takes little time. A part that has matches is still found out, and the parts behind it are
/// as small as ever.
#[test]
fn a_part_with_matches_behind_one_without() {
    let good = gen("json", 9, 2 * PART);
    let alone = simdlz::block::compress(&good).unwrap();
    let alone = split_parts(&alone, 2 * PART).unwrap()[1].0.len();
    let src = [gen("random", 9, PART), good].concat();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let block = encode_all(&mut c, &src, None, "weak");
        assert_all_ok(
            &Decoders::new(isa).run(&block, &[], src.len(), false, "weak"),
            &src,
            "weak",
        );
        let parts = split_parts(&block, src.len()).unwrap();
        let [raw, second, third] = [0, 1, 2].map(|i| parts[i].0.len());
        assert_eq!(raw, PART);
        assert!(second < PART / 2, "{second}");
        assert!(third.abs_diff(alone) < 100, "{third} {alone}");
    }
}

/// Matches of every length up to 700 bytes, and some longer ones, at offsets from 5 on. From 97 bytes on
/// they take a token with a length behind it, and never more tokens than a shorter match.
#[test]
fn long_matches() {
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        let lengths = (33..=700).chain([4000, 60_000, 65_535 - 340]);
        for m in lengths {
            for off in [5, 31, 32, 33, 300] {
                let mut src = gen("random", m as u64, off);
                for _ in 0..m {
                    src.push(src[src.len() - off]);
                }
                src.extend(gen("random", 1, 40));
                let ctx = format!("{m} bytes at {off} ({isa:?})");
                let block = encode_all(&mut c, &src, None, &ctx);
                assert_all_ok(&d.run(&block, &[], src.len(), false, &ctx), &src, &ctx);
                if off < 32 {
                    continue;
                }
                let Ok(Block::Coded(p)) = parse(&block, src.len()) else {
                    panic!("{ctx}: raw");
                };
                let long = ops_of(&p.toks)
                    .iter()
                    .filter(|s| s.unwrap().ml > 32)
                    .count();
                assert_eq!(long > 0, m >= 97, "{ctx}");
                let literals = literal_ops(&src[..off]).len();
                assert!(p.toks.len() <= literals + 6, "{ctx}: {:?}", p.toks);
            }
        }
    }
}

/// Every size from 1 to 300, on every instruction set, with no dictionary, a short one and a long
/// one. There is no block of 0 bytes: the size is an error on both sides.
#[test]
fn every_small_size() {
    let dicts = [vec![], gen("json", 6, 100), train64k()];
    let eds: Vec<EncoderDict> = dicts.iter().map(|d| EncoderDict::new(d).unwrap()).collect();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        for (dict, ed) in dicts.iter().zip(&eds) {
            let ed = (!dict.is_empty()).then_some(ed);
            let none = c.compress_block_append(&[], ed, &mut Vec::new());
            assert_eq!(none, Err(Error::EmptyInput));
            for n in 1..=300 {
                for kind in ["zero", "runs", "json", "random"] {
                    let src = gen(kind, n as u64, n);
                    let ctx = format!("{kind}-{n} dict {} ({isa:?})", dict.len());
                    round_trip(&mut c, &mut d, &src, dict, ed, &ctx);
                }
            }
        }
    }
}

/// A decompressor with a dictionary takes the blocks that were compressed without one.
#[test]
fn blocks_without_a_dictionary_decode_behind_one() {
    let mut c = Compressor::new();
    for isa in isas() {
        let mut d = Decoders::new(isa);
        for dict in [vec![7], gen("json", 6, 100), train64k()] {
            for kind in KINDS {
                for n in [20usize, 300, 4096, 4097, 65_536] {
                    let src = gen(kind, 5, n);
                    let ctx = format!("{kind}-{n} behind {} B ({isa:?})", dict.len());
                    let b = encode_all(&mut c, &src, None, &ctx);
                    assert_all_ok(&d.run(&b, &dict, n, false, &ctx), &src, &ctx);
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

/// Block sizes for the search with a dictionary: around 16,384 bytes, where its table changes size,
/// around the sizes of the other tables, and around the 16-bit wrap of the positions.
const DICT_BLOCK_SIZES: [usize; 13] = [
    40, 4095, 4096, 4097, 8191, 8192, 8193, 16_383, 16_384, 16_385, 32_768, 65_535, 65_536,
];
/// The ones of these to run with every input and instruction set.
const LARGE_SIZES: [usize; 6] = [4096, 16_383, 16_384, 32_768, 65_535, 65_536];

/// `part` again and again, each time behind 5 to 60 random bytes.
fn in_noise(part: &[u8], seed: u64, n: usize) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(n + part.len() + 60);
    while v.len() < n {
        let noise = r.range(5, 60);
        v.extend((0..noise).map(|_| r.byte()));
        v.extend_from_slice(part);
    }
    v.truncate(n);
    v
}

/// Blocks of `n` bytes that use `dict` in different ways, and some that do not.
fn large_inputs(dict: &[u8], n: usize) -> Vec<(&'static str, Vec<u8>)> {
    let len = dict.len();
    let cycle = |from: usize| dict[from..].iter().copied().cycle().take(n).collect();
    let last = &dict[len - len.min(40)..];
    vec![
        // From the first byte: the match at the start of the block has the largest distance there
        // is. It runs from the dictionary into the block.
        ("whole dictionary", cycle(0)),
        ("second half", cycle(len / 2)),
        ("last bytes", cycle(len - len.min(40))),
        // In reach at every position of the block.
        ("last bytes in noise", in_noise(last, 1, n)),
        // Out of reach later in the block if the dictionary is large.
        ("first bytes in noise", in_noise(&dict[..len.min(40)], 2, n)),
        // The last 8 bytes of a block are not searched, but a match can cover them.
        ("last bytes at the end", {
            let mut v = gen("random", 3, n - last.len());
            v.extend_from_slice(last);
            v
        }),
        ("runs", gen("runs", 4, n)),
        ("zero", gen("zero", 4, n)),
        ("random", gen("random", 5, n)),
        ("json", gen("json", 6, n)),
    ]
}

/// Dictionaries of random bytes and of JSON: in the first, only the planted matches are there.
fn large_dicts() -> Vec<(String, Vec<u8>)> {
    let mut v = Vec::new();
    for kind in ["random", "json"] {
        for len in [1usize, 7, 8, 1000, 65_535] {
            v.push((format!("{kind}-{len}"), gen(kind, 0xD1C, len)));
        }
    }
    v
}

/// Every block size next to every dictionary size: blocks that use the first and the last bytes of
/// the dictionary, on every instruction set, which all write the same bytes.
#[test]
fn block_and_dictionary_size_boundaries() {
    let all = isas();
    let mut cs: Vec<Compressor> = all
        .iter()
        .map(|&i| Compressor::with_isa(i).unwrap())
        .collect();
    for len in [0usize, 1, 5, 6, 7, 8, 9, 65_534, 65_535] {
        let dict = gen("json", 0xD1C, len);
        let ed = EncoderDict::new(&dict).unwrap();
        for n in DICT_BLOCK_SIZES {
            let part = [&dict[..len.min(40)], b"0123456", &dict[len - len.min(40)..]].concat();
            for (input, src) in [
                ("pieces in noise", in_noise(&part, 1, n)),
                (
                    "whole dictionary",
                    dict.iter().chain(&part).copied().cycle().take(n).collect(),
                ),
            ] {
                let ctx = format!("{input}, {n} B, dictionary of {len} B");
                let scalar = encode_all(&mut cs[0], &src, Some(&ed), &ctx);
                for c in &mut cs[1..] {
                    let b = encode_all(c, &src, Some(&ed), &ctx);
                    assert!(b == scalar, "{ctx} ({:?}): differs from scalar", c.isa());
                }
            }
        }
    }
}

/// Large blocks with a dictionary: the model decodes them, so does every entry, and every
/// instruction set writes the same bytes.
#[test]
fn large_blocks_with_dictionaries() {
    let all = isas();
    let mut cs: Vec<Compressor> = all
        .iter()
        .map(|&i| Compressor::with_isa(i).unwrap())
        .collect();
    let mut ds: Vec<Decoders> = all.iter().map(|&i| Decoders::new(i)).collect();
    for (name, dict) in large_dicts() {
        let ed = EncoderDict::new(&dict).unwrap();
        for n in LARGE_SIZES {
            for (input, src) in large_inputs(&dict, n) {
                let ctx = format!("{input}, {n} B, dictionary {name}");
                let scalar = encode_all(&mut cs[0], &src, Some(&ed), &ctx);
                assert!(
                    model_decode(&scalar, &dict, n).as_ref() == Ok(&src),
                    "{ctx}: the model does not decode the block to the input"
                );
                for (c, d) in cs.iter_mut().zip(&mut ds) {
                    let ctx = format!("{ctx} ({:?})", d.isa);
                    let b = encode_all(c, &src, Some(&ed), &ctx);
                    assert!(b == scalar, "{ctx}: bytes differ from scalar (G4)");
                    let r = d.run(&b, &dict, n, false, &ctx);
                    assert_all_ok(&r, &src, &ctx);
                }
            }
        }
    }
}

/// The end of a dictionary is found from every part of a large block, and all of a dictionary
/// from its start.
#[test]
fn large_blocks_use_the_dictionary() {
    let mut c = Compressor::new();
    for len in [1000usize, 32_768, 65_535] {
        let dict = gen("random", 0xD1C, len);
        let ed = EncoderDict::new(&dict).unwrap();
        for n in LARGE_SIZES {
            // Noise of 5 to 60 bytes, then 40 bytes that are in the dictionary and, after the
            // first time, in the block as well.
            let part = &dict[len - 40..];
            let ctx = format!("{n} B, dictionary of {len} B");
            let src = in_noise(part, 1, n);
            let b = encode_all(&mut c, &src, Some(&ed), &ctx);
            assert!(b.len() < n * 6 / 10, "{ctx}, last bytes: {}", b.len());
            // 32 bytes at a time of as much of the end of the dictionary as the block has room for,
            // up to 32 KiB, each only once.
            let from = len - len.min(32_000).min(n / 40 * 40);
            let src: Vec<u8> = dict[from..]
                .as_chunks::<40>()
                .0
                .iter()
                .zip(gen("random", 9, n).chunks(8))
                .flat_map(|(d, noise)| [&d[..32], noise].concat())
                .chain(gen("random", 10, n))
                .take(n)
                .collect();
            let planted = (n / 40).min((len - from) / 40);
            let b = encode_all(&mut c, &src, Some(&ed), &ctx);
            // Too few pieces to save 1/64 of the block, and it is raw.
            assert!(
                b.len() < n - planted * 32 * 6 / 10 || planted * 32 * 6 / 10 < n / 64,
                "{ctx}, {planted} pieces: {}",
                b.len()
            );
            // The first match has the largest distance: the length of the dictionary. The small index
            // has too few slots for the start of a long random one.
            if n < 16_384 {
                continue;
            }
            let src: Vec<u8> = dict.iter().copied().cycle().take(n).collect();
            let b = encode_all(&mut c, &src, Some(&ed), &ctx);
            let Ok(Block::Coded(p)) = parse(&b, n) else {
                panic!("{ctx}: raw block");
            };
            assert_eq!(p.max_offset(), len, "{ctx}");
        }
    }
}

/// G4 around the window and the table: whatever a context compressed before (large and small blocks,
/// other dictionaries, no dictionary), it writes the same bytes as a fresh one.
#[test]
fn large_blocks_do_not_depend_on_earlier_ones() {
    let a = gen("json", 1, 65_535);
    let b = gen("json", 2, 20_000);
    let (ea, eb) = (EncoderDict::new(&a).unwrap(), EncoderDict::new(&b).unwrap());
    let (one, empty) = (
        EncoderDict::new(b"{").unwrap(),
        EncoderDict::new(b"").unwrap(),
    );
    let steps: [(usize, Option<&EncoderDict>); 18] = [
        (100, Some(&eb)),
        (5000, Some(&eb)),
        (5000, Some(&ea)),
        (5000, None),
        (5000, Some(&eb)),
        (16_383, Some(&one)),
        (16_384, Some(&empty)),
        (16_383, Some(&eb)),
        (65_536, Some(&ea)),
        (65_536, Some(&eb)),
        (4096, Some(&eb)),
        (40_000, Some(&ea)),
        (16_384, Some(&ea)),
        (16_383, Some(&eb)),
        (65_536, None),
        (65_535, Some(&ea)),
        (100, None),
        (65_536, Some(&eb)),
    ];
    for isa in isas() {
        let mut long = Compressor::with_isa(isa).unwrap();
        for (i, &(n, ed)) in steps.iter().enumerate() {
            let src = gen("json", 50 + i as u64, n);
            let ctx = format!("step {i}, {n} B ({isa:?})");
            let got = encode_all(&mut long, &src, ed, &ctx);
            let mut fresh = Compressor::with_isa(isa).unwrap();
            let want = encode_all(&mut fresh, &src, ed, &ctx);
            assert!(got == want, "{ctx}: differs from a fresh context (G4)");
        }
    }
}

/// A dictionary that is dropped and replaced by one of the same length, which the allocator is likely
/// to put at the same address: the compressor must notice.
#[test]
fn a_new_dictionary_is_not_taken_for_a_dropped_one() {
    let mut c = Compressor::new();
    for i in 0..20 {
        let bytes = gen("random", i, 3000);
        let src = in_noise(&bytes[1000..1100], i, 2000);
        let ed = EncoderDict::new(&bytes).unwrap();
        let mut b = Vec::new();
        c.compress_block_append(&src, Some(&ed), &mut b).unwrap();
        assert!(model_decode(&b, &bytes, 2000).as_ref() == Ok(&src), "{i}");
        drop(ed);
    }
}

/// Dictionaries give the same blocks when they are loaded from their saved form, with both of their
/// indexes: from samples, where the indexes depend on more than the bytes, and from bytes.
#[test]
fn reloaded_dictionaries_give_the_same_blocks() {
    let mut c = Compressor::new();
    for (name, bytes, ed) in dict_cases() {
        let Some(ed) = ed else { continue };
        let loaded = EncoderDict::from_bytes(&ed.to_bytes()).unwrap();
        for kind in ["json", "text", "mixed"] {
            for n in [100, 4096, 16_383, 16_384, 65_536] {
                let src = gen(kind, 12, n);
                let ctx = format!("{kind}-{n} dict {name}");
                let (mut a, mut b) = (Vec::new(), Vec::new());
                c.compress_block_append(&src, Some(&ed), &mut a).unwrap();
                c.compress_block_append(&src, Some(&loaded), &mut b)
                    .unwrap();
                assert!(a == b, "{ctx}: the loaded dictionary gives another block");
                assert!(model_decode(&a, &bytes, n).as_ref() == Ok(&src), "{ctx}");
            }
        }
    }
}

/// The search with a few short dictionaries on every instruction set, small enough to run under Miri.
#[test]
fn small_blocks_small_dictionaries() {
    let mut cs: Vec<Compressor> = isas()
        .into_iter()
        .map(|i| Compressor::with_isa(i).unwrap())
        .collect();
    for len in [1usize, 7, 8, 300, 9] {
        let dict = gen("random", 0xD1C, len);
        let ed = EncoderDict::new(&dict).unwrap();
        for n in [1usize, 15, 16, 17, 19, 20, 21, 22, 23, 24, 700] {
            let src: Vec<u8> = dict.iter().copied().cycle().take(n).collect();
            let mut scalar = None;
            for c in &mut cs {
                let mut b = Vec::new();
                c.compress_block_append(&src, Some(&ed), &mut b).unwrap();
                assert!(model_decode(&b, &dict, n).as_ref() == Ok(&src), "{len} {n}");
                let first = scalar.get_or_insert_with(|| b.clone());
                assert!(b == *first, "{len} {n}: {:?} differs from scalar", c.isa());
            }
        }
    }
}

/// The large table and the largest window, small enough to run under Miri.
#[test]
fn large_block_small_dictionaries() {
    let n = 16_384;
    let mut c = Compressor::with_isa(Isa::Scalar).unwrap();
    for len in [1usize, 8, 300] {
        let dict = gen("random", 0xD1C, len);
        let ed = EncoderDict::new(&dict).unwrap();
        let last = &dict[len - len.min(40)..];
        let mut end = in_noise(last, 1, n - last.len());
        end.extend_from_slice(last);
        for src in [end, dict.iter().copied().cycle().take(n).collect()] {
            let mut b = Vec::new();
            c.compress_block_append(&src, Some(&ed), &mut b).unwrap();
            assert!(model_decode(&b, &dict, n).as_ref() == Ok(&src), "{len}");
        }
    }
}

/// Compresses `src` with `dict` on every instruction set and checks that the format model and
/// every decoder return it.
fn check_large_block(src: &[u8], dict: &[u8], ctx: &str) {
    let ed = EncoderDict::new(dict).unwrap();
    for isa in isas() {
        let ctx = format!("{ctx} ({isa:?})");
        let mut c = Compressor::with_isa(isa).unwrap();
        let b = encode_all(&mut c, src, Some(&ed), &ctx);
        assert!(
            model_decode(&b, dict, src.len()).as_deref() == Ok(src),
            "{ctx}: the model does not decode the block to the input"
        );
        let r = Decoders::new(isa).run(&b, dict, src.len(), false, &ctx);
        assert_all_ok(&r, src, &ctx);
    }
}

/// Dictionary bytes exactly 65,536 back, one more than an offset can hold. In the 16 bits of a
/// slot that distance is 0, which must not be taken for a match of the position with itself. Eight random
/// bytes after each piece keep the pieces apart.
#[test]
fn large_block_distance_65536() {
    let n = 65_535;
    let dict = gen("random", 0xD1C, n);
    let mut src = gen("random", 77, 65_536);
    // Position p + 1 of the block is n + 1 bytes after position p of the dictionary.
    for p in (0..n - 40).step_by(40) {
        src[p + 1..p + 33].copy_from_slice(&dict[p..p + 32]);
    }
    check_large_block(&src, &dict, "distance 65536");
}

/// The largest offset, 65,535, is used, and only where it is right: pieces of the dictionary at that
/// distance are found all along the block, and the same pieces one byte further on are not.
#[test]
fn largest_offset() {
    let n = 65_535;
    let dict = gen("random", 0xD1C, n);
    let ed = EncoderDict::new(&dict).unwrap();
    for (shift, found) in [(0usize, true), (1, false)] {
        let mut src = gen("random", 78, 65_536);
        for p in (0..n - 40).step_by(40) {
            src[p + shift..p + shift + 32].copy_from_slice(&dict[p..p + 32]);
        }
        let ctx = format!("distance {}", n + shift);
        let b = encode_all(&mut Compressor::new(), &src, Some(&ed), &ctx);
        match parse(&b, src.len()) {
            Ok(Block::Coded(p)) => {
                assert!(found && b.len() < src.len() * 6 / 10, "{ctx}: {}", b.len());
                assert_eq!(p.max_offset(), n, "{ctx}");
            }
            _ => assert!(!found, "{ctx}: raw block"),
        }
        check_large_block(&src, &dict, &ctx);
    }
}

/// A block is stored raw unless that costs more than 1/64: random bytes, the first of which come
/// twice, one more in each step. The first block that is not raw saves just over 1/64: a step
/// removes a literal, and at most one token with it. Every other one saves as much or is raw.
#[test]
fn raw_unless_it_saves_a_64th() {
    for (mode, ed) in &both_modes() {
        let mut c = Compressor::new();
        for n in [640usize, 703, 4096, 65_536] {
            let ctx = format!("{n} B, {mode}");
            let noise = gen("random", 21, n);
            let saved: Vec<usize> = (5..n / 64 + n / 40 + 60)
                .map(|m| {
                    let src = [&noise[..m], &noise[..n - m]].concat();
                    let mut b = Vec::new();
                    c.compress_block_append(&src, ed.as_ref(), &mut b).unwrap();
                    assert!(b.len() < n || b == src, "{ctx}, {m}: not a raw block");
                    n - b.len()
                })
                .collect();
            assert_eq!(saved[0], 0, "{ctx}: not raw");
            let first = saved.iter().copied().find(|&k| k > 0).expect("compressed");
            let limit = n / 64;
            assert!((limit + 1..=limit + 2).contains(&first), "{ctx}: {first}");
            assert!(saved.iter().all(|&k| k == 0 || k > limit), "{ctx}");
        }
    }
}

/// Incompressible data is stored as it is.
#[test]
fn incompressible_is_raw() {
    let mut c = Compressor::new();
    for &n in &SIZES {
        let src = gen("random", 9, n);
        let b = encode_all(&mut c, &src, None, &format!("random-{n}"));
        assert!(b == src, "random-{n}: expected a raw block");
    }
}

/// The two encoder modes: without a dictionary, and with one that has nothing in common with
/// the input.
fn both_modes() -> [(&'static str, Option<EncoderDict>); 2] {
    let d = gen("random", 0xD1C7, 1000);
    [
        ("no dict", None),
        ("dict", Some(EncoderDict::new(&d).unwrap())),
    ]
}

/// Matches start at distance 1: a repeating pattern of any short period compresses.
#[test]
fn short_periods_compress() {
    for (mode, ed) in &both_modes() {
        let mut c = Compressor::new();
        for period in 1..=31usize {
            for n in [1024usize, 4096] {
                let src: Vec<u8> = gen("random", period as u64, period)
                    .into_iter()
                    .cycle()
                    .take(n)
                    .collect();
                let ctx = format!("period {period}, {n} B, {mode}");
                let b = encode_all(&mut c, &src, ed.as_ref(), &ctx);
                assert!(b.len() < n / 8, "{ctx}: {} bytes", b.len());
            }
        }
    }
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
            2 => r.range(4096, PART),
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

/// Literal runs of every length 1..=320 before an in-range match, through every entry: every
/// split of a run into ops of 48, 32 and up to 16 literals.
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

/// A block whose last match starts less than 16 bytes before its end: there the literals before the
/// match cannot be copied in steps of 16 bytes, which would read past the end of the input. The
/// output is the same either way; without `--release`, the encoder checks where the steps stop.
#[test]
fn literals_before_a_match_near_the_end() {
    let dict = gen("random", 8, 100);
    let ed = EncoderDict::new(&dict).unwrap();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decoders::new(isa);
        for ll in 16..=48 {
            // Shorter ones save nothing.
            for ml in 10..=15 {
                let lits = gen("random", ll as u64, ll);
                for (from, dict, ed) in [(&lits, &[][..], None), (&dict, &dict[..], Some(&ed))] {
                    let src = [&lits[..], &from[..ml]].concat();
                    let ctx = format!(
                        "{ll} literals, match of {ml}, dict {} ({isa:?})",
                        dict.len()
                    );
                    let block = encode_all(&mut c, &src, ed, &ctx);
                    let Ok(Block::Coded(p)) = parse(&block, src.len()) else {
                        panic!("{ctx}: raw block");
                    };
                    assert_eq!((p.offs.len(), p.lits.len()), (1, ll), "{ctx}");
                    let r = d.run(&block, dict, src.len(), false, &ctx);
                    assert_all_ok(&r, &src, &ctx);
                }
            }
        }
    }
}
