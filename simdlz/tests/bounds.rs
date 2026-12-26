//! No access outside the caller's buffers. The blocks and inputs end or start at unmapped memory
//! ([`common::guarded`]), so a check that is missing in the encoder or the decoder ends the test with a
//! signal (SIGSEGV or SIGBUS). The buffers in exactly sized heap allocations are for AddressSanitizer
//! and Miri, which also watch the crate's own buffers. For Miri there are fewer cases, and the scalar
//! code on ARM:
//!
//! cargo +nightly miri test -p simdlz --test bounds
//! RUSTFLAGS="-C target-feature=+avx2,+bmi1,+bmi2,+lzcnt,+popcnt" cargo +nightly miri test \
//!     -p simdlz --test bounds --target x86_64-unknown-linux-gnu
//!
//! Seeds: `SIMDLZ_SEEDS` (default 300), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{isas, mutate, seeds};
use common::format::{
    lits, model_decode, one, op, plan, rep, split_parts, MErr, Parts, NARROW_MAX, PART,
};
use common::guarded::{Edge, Guarded, EDGES};
use common::hostile::overrun;
use common::inputs::{gen, random, Rng};
use common::vectors::random_block;
use simdlz::{
    compressed_buffer_len, decompressed_buffer_len, max_compressed_len, Compressor, Decompressor,
    Dict, DictDecompressor, EncoderDict, Error, Isa, MultiDictDecompressor,
};

/// What this CPU can run; under Miri the scalar code on ARM, and the others elsewhere.
fn levels() -> Vec<Isa> {
    let mut v = isas();
    if cfg!(miri) {
        v.retain(|&i| (i == Isa::Scalar) == cfg!(target_arch = "aarch64"));
    }
    v
}

/// Every context that decodes with one dictionary, on every instruction set.
struct All(
    Vec<(Isa, Decompressor, DictDecompressor, MultiDictDecompressor)>,
    Dict,
);

impl All {
    fn new(dict: &[u8]) -> All {
        let d = Dict::new(dict).unwrap();
        let on = |isa| {
            let plain = Decompressor::with_isa(isa).unwrap();
            let bound = DictDecompressor::with_isa(&d, isa).unwrap();
            let multi = MultiDictDecompressor::with_isa(isa).unwrap();
            (isa, plain, bound, multi)
        };
        All(levels().into_iter().map(on).collect(), d.clone())
    }

    /// Decodes `block` at every edge, without a dictionary also into destinations that end at one.
    fn check(&mut self, block: &[u8], n: usize, want: Result<&[u8], Error>, ctx: &str) {
        for &edge in EDGES {
            let b = Guarded::new(block, edge);
            for (isa, plain, dd, multi) in &mut self.0 {
                let ctx = format!("{ctx}, {isa:?}, {edge:?}");
                if n <= PART {
                    assert_eq!(dd.decompress_block_ref(&b, n), want, "{ctx}");
                    let got = multi.decompress_block_ref(&b, n, &self.1);
                    assert_eq!(got, want, "{ctx}, multi");
                }
                if !self.1.as_bytes().is_empty() {
                    continue;
                }
                for cap in [n, decompressed_buffer_len(n)] {
                    let mut dst = Guarded::new(&vec![0; cap], edge);
                    let r = plain.decompress_block_into(&b, n, &mut dst);
                    assert_eq!(r.map(|k| &dst[..k]), want, "{ctx}, {cap} bytes");
                }
            }
        }
    }
}

/// Every op takes an offset of 16 bits, and there are fewer than that: the decoder must stop at the
/// header, whether it takes four ops at a time or one, or is near the end of the block. All bytes
/// that it could take for an offset give one that is valid, so nothing else stops it.
#[test]
fn more_wide_offsets_than_the_block_has() {
    let ops = if cfg!(miri) {
        vec![5, 60, 200]
    } else {
        [
            5, 6, 7, 8, 9, 10, 11, 12, 13, 47, 48, 60, 189, 190, 200, 300,
        ]
        .to_vec()
    };
    // With the longest dictionary, the decoder does not compare the offsets with what is in reach.
    for len in [20_000, 65_535] {
        let mut all = All::new(&random(1, len));
        for &n_ops in &ops {
            for n_lit in 0..(2 * n_ops).min(if cfg!(miri) { 2 } else { 40 }) {
                let p = Parts {
                    narrow: false,
                    n_ops: n_ops as u16,
                    lits: vec![0x20; n_lit],
                    offs: vec![],
                    // A new offset and a match of 5 bytes.
                    toks: vec![0; n_ops],
                    spare: 0,
                };
                let ctx = format!("{n_ops} ops, {n_lit} literals, dictionary of {len}");
                let n = 5 * n_ops + n_lit;
                all.check(&p.assemble(), n, Err(Error::Corrupt), &ctx);
            }
        }
    }
}

/// Narrow blocks with more ops than offsets, which is usual. The decoder unpacks an offset for every
/// op, so it comes to the start of the block, at every distance from it.
#[test]
fn fewer_narrow_offsets_than_ops() {
    let mut all = All::new(&[]);
    let (n_offs, step, max_repeats) = if cfg!(miri) { (1, 10, 20) } else { (3, 1, 70) };
    // With 7 literals, 15 bytes are left where 16 are read at once.
    let n_lits: Vec<usize> = if cfg!(miri) {
        vec![5, 7, 9]
    } else {
        (1..=16).collect()
    };
    for n_lit in n_lits {
        for n_off in 1..=n_offs {
            for repeats in (0..=max_repeats).step_by(step) {
                let mut ops = vec![lits(&random(1, 16)), lits(&random(2, n_lit))];
                ops.extend(vec![op(b"", 16, 16); n_off]);
                ops.extend(vec![rep(16, 7); repeats]);
                let (p, out) = plan(&[], &ops, &[], true);
                let ctx = format!("{n_lit} literals, {n_off} offsets, {repeats} repeats");
                all.check(&p.assemble(), out.len(), Ok(&out), &ctx);
            }
        }
    }
}

/// Matches that start at every distance from the end of the dictionary, or at its first byte. Some end
/// with it. A [`MultiDictDecompressor`] reads the dictionary where it is, in an allocation
/// of exactly its length.
#[test]
fn matches_at_both_ends_of_the_dictionary() {
    let few = cfg!(miri);
    for len in [1, 31, 32, 33, 64, 4096, 65_534, 65_535] {
        let dictionary = random(7, len);
        let mut all = All::new(&dictionary);
        let mut starts: Vec<usize> = if few {
            vec![1, 16, 31, 32, 33, 34]
        } else {
            (1..=70).collect()
        };
        starts.push(len);
        starts.retain(|&s| s <= len && 51 + s <= 65_535);
        for before in starts {
            for m in [5, 17, 32, 33, 64, 100, before] {
                if m > before || m < 5 || before > 288 && m == before {
                    continue;
                }
                for tail in if few {
                    vec![0, 200]
                } else {
                    vec![0, 20, 50, 200]
                } {
                    let mut ops = vec![lits(&random(1, 48))];
                    ops.extend(one(b"abc", 51 + before, m));
                    ops.extend([op(b"", 32, 32), op(b"", 33, 32)]);
                    let (p, out) = plan(&dictionary, &ops, &random(2, tail), false);
                    let ctx = format!("dictionary of {len}, {before} before its end, {m}, {tail}");
                    all.check(&p.assemble(), out.len(), Ok(&out), &ctx);
                }
            }
        }
    }
}

/// Valid blocks, damaged ones, and ones that ask for more than there is.
#[test]
fn random_blocks() {
    let dictionary = random(1, 700);
    let mut contexts = [All::new(&[]), All::new(&dictionary)];
    for seed in seeds(if cfg!(miri) { 4 } else { 300 }) {
        let mut r = Rng::new(seed ^ 0xB0D5);
        let with = r.below(2) as usize;
        let dict = &[&[][..], &dictionary][with];
        let (block, n) = if !cfg!(miri) && r.below(3) == 0 {
            overrun(&mut r)
        } else {
            let n = r.range(40, if cfg!(miri) { 400 } else { 9000 });
            let narrow = with == 0 && n <= NARROW_MAX && r.below(4) != 0;
            let (b, _) = random_block(&mut r, dict, n, narrow);
            let damage = r.below(3) != 0;
            (if damage { mutate(&mut r, &b) } else { b }, n)
        };
        let ctx = format!("seed {seed}; replay with SIMDLZ_SEED={seed}");
        // The model may name another error where a block breaks more than one rule.
        let model = model_decode(&block, dict, n);
        // These contexts give the same bytes for a match over the end of the dictionary, too.
        let crossing = model == Err(MErr::Crossing);
        let mut d = DictDecompressor::new(&Dict::new(dict).unwrap());
        let first = d.decompress_block_ref(&block, n).map(<[u8]>::to_vec);
        assert!(
            crossing || first.as_ref().ok() == model.as_ref().ok(),
            "{ctx}"
        );
        let want = first.as_ref().map(|v| &v[..]).map_err(|e| *e);
        contexts[with].check(&block, n, want, &ctx);
    }
}

/// Inputs whose last match has few literals before it and nothing behind it: a copy of 16 literals
/// would read past the end of the input. With a dictionary the encoder reads its own copy of the
/// input, which ends with its allocation if the length is a power of two.
#[test]
fn compress_a_match_at_the_end_of_the_input() {
    let dictionary = random(1, 300);
    let dict = EncoderDict::new(&dictionary).unwrap();
    let lengths: &[usize] = if cfg!(miri) {
        &[64, 100]
    } else {
        &[64, 100, 128, 1024, 1100, 2048, 4096, 5000, 16_384, 65_536]
    };
    for &len in lengths {
        for n_lit in (0..=17).step_by(if cfg!(miri) { 4 } else { 1 }) {
            for m in (5..=14).step_by(if cfg!(miri) { 3 } else { 1 }) {
                // A long match, the literals, and 5 to 14 bytes from the start.
                let mut data = random(2, 20);
                while data.len() < len - n_lit - m {
                    data.push(data[data.len() - 20]);
                }
                data.extend(random(3, n_lit));
                data.extend_from_within(1..1 + m);
                assert_eq!(data.len(), len);
                for with in [None, Some(&dict)] {
                    let before = with.map_or(&[][..], |_| &dictionary);
                    let mut first = None;
                    for &edge in EDGES {
                        let src = Guarded::new(&data, edge);
                        for isa in levels() {
                            let ctx = format!(
                                "{len} B, {n_lit} literals, match of {m}, {isa:?}, {edge:?}, \
                                 dictionary {}",
                                with.is_some()
                            );
                            for cap in [max_compressed_len(len), compressed_buffer_len(len)] {
                                // A new one, so that its buffers have no room to spare.
                                let mut c = Compressor::with_isa(isa).unwrap();
                                let mut dst = Guarded::new(&vec![0; cap], Edge::Heap);
                                if edge != Edge::Heap {
                                    dst = Guarded::new(&vec![0; cap], Edge::Behind);
                                }
                                let k = c.compress_block_into(&src, with, &mut dst).unwrap();
                                let block = first.get_or_insert_with(|| {
                                    let b = dst[..k].to_vec();
                                    assert_eq!(
                                        model_decode(&b, before, len).as_ref(),
                                        Ok(&data),
                                        "{ctx}"
                                    );
                                    b
                                });
                                assert!(block[..] == dst[..k], "{ctx}: another block");
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Blocks of more than one part, whose last part is short or ends with its last match, from an input and
/// into destinations that end where they must: also the ones without room for the block, or for the
/// length of a part.
#[test]
#[cfg_attr(miri, ignore)]
fn long_blocks() {
    let mut all = All::new(&[]);
    for (n, end) in [
        (1, 0),
        (2, 0),
        (15, 0),
        (300, 0),
        (300, 40),
        (5000, 200),
        (PART, 9),
    ] {
        // The first part has matches or is raw.
        for kind in ["json", "random"] {
            let mut data = gen(kind, 3, PART + n - end);
            data.extend_from_within(PART - 70..PART - 70 + end);
            let (mut first, len) = (None, data.len());
            for &edge in EDGES {
                let src = Guarded::new(&data, edge);
                for isa in levels() {
                    let ctx = format!("{kind}, last part of {n}, {isa:?}, {edge:?}");
                    let mut c = Compressor::with_isa(isa).unwrap();
                    for cap in [max_compressed_len(len), compressed_buffer_len(len)] {
                        let mut dst = Guarded::new(&vec![0; cap], Edge::Behind);
                        let k = c.compress_block_into(&src, None, &mut dst).unwrap();
                        let block = first.get_or_insert_with(|| dst[..k].to_vec());
                        assert!(block[..] == dst[..k], "{ctx}: another block");
                    }
                    let block = first.as_ref().unwrap();
                    let k = block.len();
                    let mut dst = Guarded::new(&vec![0; k], Edge::Behind);
                    assert_eq!(c.compress_block_into(&src, None, &mut dst), Ok(k), "{ctx}");
                    assert!(block[..] == dst[..], "{ctx}: another block");
                    let head = split_parts(block, len).unwrap()[0].0.len() + 3;
                    for cap in [0, 2, 3, head - 1, head, head + 2, head + 3, k - 1] {
                        let mut dst = Guarded::new(&vec![0; cap], Edge::Behind);
                        let r = c.compress_block_into(&src, None, &mut dst);
                        assert_eq!(r, Err(Error::OutputTooSmall), "{ctx}, {cap} of {k}");
                    }
                }
            }
            let block = first.unwrap();
            let got = model_decode(&block, &[], len);
            assert!(got.as_ref() == Ok(&data), "{kind}, {n}");
            all.check(&block, len, Ok(&data), &format!("{kind}, last part of {n}"));
        }
    }
}
