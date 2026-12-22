//! Round trip: `decode(encode(x)) == x` through every encode and decode entry, with and
//! without a dictionary (freq3 index, replay index, tiny dictionaries), at the size edges
//! (1, 2, 31, 32, 33, 1,024, 4,096, 65,536 and neighbours: the encoder's tables change size above
//! 1,024 and 4,096; above 16,384 a dictionary is searched through a copy of its index), over
//! incompressible, RLE-like and mixed data; plus a seeded random sweep (`SIMDLZ_SEEDS`, default 60; `SIMDLZ_SEED` replays one).

mod common;

use common::api::{assert_all_ok, encode_all, isas, seeds, Decoders};
use common::format::{model_decode, parse, Block, Width, RAW};
use common::golden::train64k;
use common::inputs::{gen, training_samples, Rng, KINDS, TRAIN_SEED};
use simdlz::{Compressor, Dict, DictDecompressor, EncoderDict, Isa, MAX_BLOCK_SIZE};

const SIZES: [usize; 14] = [
    1, 2, 5, 31, 32, 33, 64, 1024, 1025, 4095, 4096, 4097, 65_535, 65_536,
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

/// Block sizes around 16,384 bytes, above which a block with a dictionary is searched through one
/// table that starts as a copy of the index, and around the 16-bit wrap of its positions.
const LARGE_SIZES: [usize; 5] = [16_384, 16_385, 32_768, 65_535, 65_536];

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
        for len in [1usize, 8, 1000, 32_768, 65_535] {
            v.push((format!("{kind}-{len}"), gen(kind, 0xD1C, len)));
        }
    }
    v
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
            // 32 bytes of the last 32 KiB of the dictionary at a time, each only once.
            let from = len - len.min(32_000);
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
            assert!(
                b.len() < n + 2 - planted * 32 * 6 / 10,
                "{ctx}, {planted} pieces: {}",
                b.len()
            );
            // The first match has the largest distance: the length of the dictionary.
            let src: Vec<u8> = dict.iter().copied().cycle().take(n).collect();
            let b = encode_all(&mut c, &src, Some(&ed), &ctx);
            let Ok(Block::Seq(p)) = parse(&b, n) else {
                panic!("{ctx}: raw block");
            };
            assert_eq!(p.max_offset(), len, "{ctx}");
        }
    }
}

/// G4 around the working copy of the index: whatever a context compressed before (large and small
/// blocks, other dictionaries, no dictionary), it writes the same bytes as a fresh one.
#[test]
fn large_blocks_do_not_depend_on_earlier_ones() {
    let a = gen("json", 1, 65_535);
    let b = gen("json", 2, 20_000);
    let (ea, eb) = (EncoderDict::new(&a).unwrap(), EncoderDict::new(&b).unwrap());
    let steps: [(usize, Option<&EncoderDict>); 10] = [
        (65_536, Some(&ea)),
        (65_536, Some(&eb)),
        (4096, Some(&eb)),
        (40_000, Some(&ea)),
        (16_384, Some(&ea)),
        (16_385, Some(&eb)),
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

/// The large-block loop on a few short dictionaries, small enough to run under Miri.
#[test]
fn large_block_small_dictionaries() {
    let n = 16_385;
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
/// slot that distance is 0, which must not be taken for a match of the position with itself, nor for
/// one past the end of the dictionary (that one only shows in a build with overflow checks). Eight
/// random bytes after each piece keep the pieces apart.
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

/// Six bytes whose hash in the dictionary's index has the tag 0xFFFF, that of an empty slot. The
/// hash is a multiplication by an odd number, so it can be inverted.
fn empty_slot_tag(r: &mut Rng) -> [u8; 6] {
    const P: u64 = 0x9E37_79B1_85EB_CA87;
    // Newton's method: each step doubles the number of correct low bits, 3 at the start.
    let mut inverse = P;
    for _ in 0..5 {
        inverse = inverse.wrapping_mul(2u64.wrapping_sub(P.wrapping_mul(inverse)));
    }
    assert_eq!(P.wrapping_mul(inverse), 1);
    // The hash: 14 bits of slot number, 16 of tag, 18 of anything, and 16 zeros, because the six
    // bytes are the high ones of the factor.
    let random = (0..4).fold(0, |v, _| v << 8 | r.byte() as u64);
    let hash = (random >> 18) << 50 | 0xFFFF << 34 | (random & 0x3_FFFF) << 16;
    let bytes = hash.wrapping_mul(inverse).to_le_bytes();
    assert_eq!(bytes[..2], [0, 0]);
    *bytes.last_chunk().unwrap()
}

/// Strings that find empty slots of the index and match their tag. The position in such a slot is
/// one before the first byte of the dictionary, which must not be read. Without that check in the
/// encoder, this test fails only in a build with overflow checks: in others the encoder reads the
/// byte before the dictionary, but finds no match there, and the block is still correct.
#[test]
fn large_block_empty_slot_tag() {
    for len in [1usize, 1000] {
        let dict = gen("random", 0xD1C, len);
        for n in [16_385usize, 65_536] {
            let mut r = Rng::new(n as u64);
            let mut src: Vec<u8> = (0..n.div_ceil(6))
                .flat_map(|_| empty_slot_tag(&mut r))
                .collect();
            src.truncate(n);
            check_large_block(&src, &dict, &format!("{n} B, dictionary of {len} B"));
        }
    }
}

/// Incompressible data falls back to a raw block of exactly raw_len + 2 bytes.
#[test]
fn incompressible_is_raw_and_bounded() {
    let mut c = Compressor::new();
    for &n in &SIZES {
        let src = gen("random", 9, n);
        let b = encode_all(&mut c, &src, None, &format!("random-{n}"));
        assert_eq!(b.len(), n + 2, "random-{n}: expected a raw block");
        assert_eq!(b[0], RAW, "random-{n}: tag");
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

/// 64 random bytes, zeros, and the 64 bytes again: the zeros match at distance 1 and the repeat
/// at one distance only, right behind a match, where an encoder has not begun to skip. The
/// offsets are u8 if both fit, 12-bit up to 4,096 and u16 above. (That the width is the narrowest for the
/// block's offsets is checked on every block of `encode_all`; this shows that each is used.)
#[test]
fn offset_width_follows_the_match_distance() {
    for (mode, ed) in &both_modes() {
        let mut c = Compressor::new();
        for (dist, want) in [
            (100usize, Width::U8),
            (256, Width::U8),
            (257, Width::B12),
            (4096, Width::B12),
            (4097, Width::U16),
            (32_768, Width::U16),
        ] {
            let mark = gen("random", dist as u64, 64);
            let src = [&mark[..], &vec![0; dist - 64], &mark].concat();
            let ctx = format!("distance {dist}, {mode}");
            let b = encode_all(&mut c, &src, ed.as_ref(), &ctx);
            let Ok(Block::Seq(p)) = parse(&b, src.len()) else {
                panic!("{ctx}: the repeat was not found (raw block)");
            };
            assert_eq!((p.max_offset(), p.width), (dist, want), "{ctx}");
        }
    }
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
