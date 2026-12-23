//! Short matches at short distances, behind a dictionary.
//!
//! The decoder copies a match of 5 to 19 bytes with one 32-byte copy if it is not longer than its
//! offset, and builds a pattern if it overlaps itself. These tests decode hand-built blocks with
//! every match length and every offset on both sides of that choice, at each offset width, on every
//! instruction set, and compare them with [`common::format::execute`], which copies byte by byte.
//!
//! The decoder takes four sequences at a time and then the rest one by one. A block of 4 k + r
//! sequences covers both loops, but only if the decoder can read 64 bytes past the literals; it copies
//! exactly otherwise. There is always that room behind run-length encoded literals, so the small blocks
//! here have those. Behind others there are only the extras and the groups of the block.
//!
//! With the internal functions, the control flow of AVX2 runs on every CPU too:
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test short_matches

mod common;

use common::format::{op, plan, Op, WIDTHS};
use common::inputs::Rng;
use simdlz::{Dict, DictDecompressor};

const DICT_LEN: usize = 64;

/// The dictionary and a decompressor for each instruction set.
struct Bench {
    dict: Vec<u8>,
    decoders: Vec<(String, DictDecompressor)>,
    rng: Rng,
}

impl Bench {
    fn new() -> Bench {
        let mut rng = Rng::new(0x5407_3A7C);
        let mut dict = vec![0; DICT_LEN];
        rng.fill(&mut dict);
        let d = Dict::new(&dict).unwrap();
        #[cfg(simdlz_internal)]
        let decoders = simdlz::__internal::kernel_sets()
            .into_iter()
            .map(|k| {
                let dd = simdlz::__internal::dict_decompressor(&d, k).unwrap();
                (format!("{k:?}"), dd)
            })
            .collect();
        #[cfg(not(simdlz_internal))]
        let decoders = common::api::isas()
            .into_iter()
            .map(|i| (format!("{i:?}"), DictDecompressor::with_isa(&d, i).unwrap()))
            .collect();
        Bench {
            dict,
            decoders,
            rng,
        }
    }

    /// Decodes a block of `n_seq` sequences, each `ll` random literals and a match of `ml` bytes at
    /// `off`. With `tail`, 100 equal literals follow, and the literals are run-length encoded.
    fn check(&mut self, n_seq: usize, ll: usize, off: usize, ml: usize, tail: bool) {
        // A length above has extras and takes another path.
        assert!(ll < 15 && ml < 20);
        let mut random = |n: usize| {
            let mut v = vec![0; n];
            self.rng.fill(&mut v);
            v
        };
        let ops: Vec<Op> = (0..n_seq).map(|_| op(&random(ll), off, ml)).collect();
        let end = vec![0xA5; if tail { 100 } else { 0 }];
        for width in WIDTHS {
            let (parts, expected) = plan(&self.dict, &ops, &end, Some(width), tail);
            let block = parts.assemble();
            for (name, d) in &mut self.decoders {
                let got = d.decompress_block_ref(&block, expected.len());
                assert!(
                    got == Ok(&expected[..]),
                    "{name} {width:?}: {n_seq} sequences of {ll} literals and {ml} bytes at {off}"
                );
            }
        }
    }
}

/// Every offset and match length; under Miri, which is slow, the ones around the edges.
fn matches() -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    for off in 1..=40 {
        for ml in 5..=19 {
            let edge = [1, 40].contains(&off) || (ml - 1..=ml + 1).contains(&off);
            if !cfg!(miri) || (edge && [5, 12, 19].contains(&ml)) {
                v.push((off, ml));
            }
        }
    }
    v
}

/// Five sequences are a batch and one more; three are all decoded one by one.
#[test]
fn every_short_match_in_both_loops() {
    let mut b = Bench::new();
    for (off, ml) in matches() {
        // Without literals, a match is directly behind the one before it.
        for ll in [0, 3, 14] {
            for n_seq in [5, 3] {
                b.check(n_seq, ll, off, ml, true);
            }
        }
    }
}

/// The last match ends where the block does. The groups of this many sequences are enough bytes
/// behind the literals for the batch loop to go on to the end. With 48 it copies the last match, with
/// 49 the other loop does.
#[test]
fn short_matches_at_the_end_of_the_block() {
    let mut b = Bench::new();
    for (off, ml) in matches() {
        for n_seq in [48, 49] {
            b.check(n_seq, 2, off, ml, false);
        }
    }
}

/// The first match starts in the dictionary and ends in the block, at every possible split.
#[test]
fn short_matches_from_the_dictionary_into_the_block() {
    let mut b = Bench::new();
    let mut splits = [0; 2];
    for (off, ml) in matches() {
        for ll in 0..15 {
            // The match starts `off - ll` bytes before the block.
            if ll < off && off < ll + ml {
                splits[(off >= ml) as usize] += 1;
                for n_seq in [5, 3] {
                    b.check(n_seq, ll, off, ml, true);
                }
            }
        }
    }
    // Overlapping matches and others.
    assert!(splits[0] > 0 && splits[1] > 0);
}
