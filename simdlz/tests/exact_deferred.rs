//! Valid blocks through the exact-size slice path (`dst.len() == raw_len`), the shape that makes
//! the batch loop defer one sequence near the block end: u8 offsets (all < 200), blocks of 300 to
//! 9,200 bytes (so the loop runs past the first 256 bytes, where no offset is checked), and long
//! literals or matches in the last few hundred bytes, whose batch reserve does not fit the
//! exact output. That deferred sequence must still be decoded: every block must round-trip.
//!
//! Two sources: hand-built blocks (the sequences as generated, `plan`), and the encoder's own
//! output for inputs of the same shape. Every ISA, with and without a dictionary, through
//! `Decompressor`, `DictDecompressor`, `with_dict` and `block::decompress_into`.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 20), `SIMDLZ_SEED` replays one; each seed makes
//! `PER_SEED` blocks per source. With `--cfg simdlz_internal` the same blocks also run on every
//! kernel set (`scalar_w32` included):
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test exact_deferred

mod common;

use common::api::{dec_into_cap, encode_all, isas, seeds};
use common::format::{execute, fits, model_decode, op, plan, Op, Width};
use common::inputs::Rng;
use common::vectors::dict_bytes;
use simdlz::{Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Isa};

/// Blocks per seed per source.
const PER_SEED: u64 = 64;

/// A sequence program of exactly `raw_len` bytes over `dict_len` dictionary bytes: short
/// sequences (literal lengths 0..=14, match lengths 5..=19, sometimes escaped) up to a zone of
/// 170..=700 bytes before the end, then sequences with long literals or long matches (escaped)
/// mixed with short ones, then 0..=20 trailing literals. Every offset is in 1..=199.
///
/// `local`: every match copies only bytes of its own segment (the body is cut into segments of
/// about 150 bytes, the late zone is one segment) and never the dictionary, so the input repeats
/// nothing farther back than 199 bytes and an encoder picks u8 offsets for it. Without `local`
/// matches copy copies, and an encoder finds the same bytes farther back (u16 offsets).
fn late_escape_program(
    r: &mut Rng,
    dict_len: usize,
    raw_len: usize,
    local: bool,
) -> (Vec<Op>, Vec<u8>) {
    let mut ops = Vec::new();
    let mut d = 0usize;
    let trail = r.range(0, 20).min(raw_len);
    let end = raw_len - trail;
    let zone = r.range(170, 700);
    let body_end = end.saturating_sub(zone);
    let lits = |r: &mut Rng, n: usize| -> Vec<u8> { (0..n).map(|_| r.byte()).collect() };
    // Start of the current segment (local) or of the reachable history (not local).
    let mut seg = 0usize;
    let back = if local { 0 } else { dict_len };
    let mut push = |r: &mut Rng, d: &mut usize, seg: usize, ll: usize, ml: usize| {
        let reach = (*d - seg + ll + back).min(199);
        let off = r.range(1, reach);
        ops.push(op(&lits(r, ll), off, ml));
        *d += ll + ml;
    };
    // Body.
    while d + 40 <= body_end {
        if local && d - seg > 150 {
            seg = d;
        }
        let mut ll = if r.below(16) == 0 {
            r.range(15, 40)
        } else {
            r.range(0, 14)
        };
        if d - seg + back == 0 {
            ll = ll.max(1);
        }
        let ml = if r.below(16) == 0 {
            r.range(20, 40)
        } else {
            r.range(5, 19)
        };
        push(r, &mut d, seg, ll, ml);
    }
    // Late zone: long sequences that fill much of what is left.
    if local {
        seg = d;
    }
    loop {
        let rem = end - d;
        if rem < 26 {
            break;
        }
        let (mut ll, ml) = match r.below(3) {
            0 => {
                let ll = r.range(15, rem - 6);
                (ll, r.range(5, (rem - ll).min(24)))
            }
            1 => {
                let ll = r.range(0, 14.min(rem - 20));
                (ll, r.range(20, rem - ll))
            }
            _ => (r.range(0, 14), r.range(5, 19)),
        };
        if d - seg + back == 0 {
            ll = ll.max(1);
        }
        if d + ll + ml > end {
            break;
        }
        push(r, &mut d, seg, ll, ml);
    }
    let tail = lits(r, raw_len - d);
    (ops, tail)
}

/// One block's case: the block, its dictionary, the decoded bytes, a label for messages.
struct Case {
    block: Vec<u8>,
    dict: Vec<u8>,
    raw: Vec<u8>,
    label: String,
}

/// The dictionary of the `with_dict` cases: 100 random bytes (offsets < 200 can reach it).
fn the_dict(with_dict: bool) -> Vec<u8> {
    if with_dict {
        dict_bytes("small")
    } else {
        vec![]
    }
}

/// Hand-built blocks: u8 offsets, raw or RLE literals.
fn hand_built(seed: u64, with_dict: bool) -> Vec<Case> {
    let dict = the_dict(with_dict);
    let mut r = Rng::new(0xE8AC_7000 ^ seed);
    (0..PER_SEED)
        .map(|i| {
            let n = r.range(300, 9_200);
            let rle = r.below(2) == 0;
            // A program that saves less than a header is drawn again.
            let (block, raw) = loop {
                let (ops, tail) = late_escape_program(&mut r, dict.len(), n, false);
                let (p, raw) = plan(&dict, &ops, &tail, Some(Width::U8), rle);
                let b = p.assemble();
                if fits(&b, n) {
                    break (b, raw);
                }
            };
            assert_eq!(raw.len(), n, "seed {seed} case {i}: generator length");
            Case {
                block,
                dict: dict.clone(),
                raw,
                label: format!("seed {seed} hand-built {i} ({n} B, rle {rle})"),
            }
        })
        .collect()
}

/// Encoder output for inputs of the same shape, with matches local to ~150-byte segments (so
/// the encoder emits u8 offsets).
fn encoded(seed: u64, with_dict: bool) -> Vec<Case> {
    let dict = the_dict(with_dict);
    let ed = EncoderDict::new(&dict).unwrap();
    let mut c = Compressor::new();
    let mut r = Rng::new(0xE8AC_7E1C ^ seed);
    (0..PER_SEED)
        .map(|i| {
            let n = r.range(200, 9_200);
            let (ops, tail) = late_escape_program(&mut r, dict.len(), n, true);
            let raw = execute(&dict, &ops, &tail);
            let label = format!("seed {seed} encoded {i} ({n} B)");
            let block = encode_all(&mut c, &raw, with_dict.then_some(&ed), &label);
            Case {
                block,
                dict: dict.clone(),
                raw,
                label,
            }
        })
        .collect()
}

fn cases(seed: u64, with_dict: bool) -> Vec<Case> {
    let mut v = hand_built(seed, with_dict);
    v.extend(encoded(seed, with_dict));
    v
}

/// `f` into a `dst` of exactly `raw_len` bytes between canaries must give the block.
fn exact_ok(c: &Case, who: &str, f: impl FnOnce(&mut [u8]) -> Result<usize, simdlz::Error>) {
    let n = c.raw.len();
    let ctx = format!("{} {who} exact dst", c.label);
    let (r, out) = dec_into_cap(n, n, &ctx, f);
    assert_eq!(
        r,
        Ok(()),
        "{ctx}: valid block failed (replay with SIMDLZ_SEED set to the seed above)"
    );
    assert!(out[..n] == c.raw[..], "{ctx}: decoded bytes differ");
}

/// The model agrees the generated blocks are valid (guards the generator, not the crate).
#[test]
fn generated_blocks_are_valid_per_the_model() {
    for seed in seeds(20) {
        for with_dict in [false, true] {
            for c in cases(seed, with_dict) {
                assert_eq!(
                    model_decode(&c.block, &c.dict, c.raw.len()).as_deref(),
                    Ok(&c.raw[..]),
                    "{}: model rejects or differs",
                    c.label
                );
            }
        }
    }
}

/// No dictionary: `Decompressor`, `DictDecompressor` and `with_dict` on an empty dictionary,
/// `block::decompress_into`; every ISA; `dst.len() == raw_len`.
#[test]
fn exact_dst_without_dictionary_round_trips_late_escapes() {
    let empty = Dict::new(&[]).unwrap();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&empty, isa).unwrap();
        let mut wd = Decompressor::with_isa(isa).unwrap().with_dict(&empty);
        for seed in seeds(20) {
            for c in cases(seed, false) {
                let n = c.raw.len();
                let who = format!("{isa:?} Decompressor");
                exact_ok(&c, &who, |o| dec.decompress_block_into(&c.block, n, o));
                let who = format!("{isa:?} DictDecompressor(empty)");
                exact_ok(&c, &who, |o| dd.decompress_block_into(&c.block, n, o));
                let who = format!("{isa:?} with_dict(empty)");
                exact_ok(&c, &who, |o| wd.decompress_block_into(&c.block, n, o));
                if isa == Isa::Scalar {
                    exact_ok(&c, "block::decompress_into", |o| {
                        simdlz::block::decompress_into(&c.block, n, o)
                    });
                }
            }
        }
    }
}

/// With a 100-byte dictionary: `DictDecompressor` and `with_dict`; every ISA;
/// `dst.len() == raw_len`.
#[test]
fn exact_dst_with_dictionary_round_trips_late_escapes() {
    let dict = Dict::new(&the_dict(true)).unwrap();
    for isa in isas() {
        let mut dd = DictDecompressor::with_isa(&dict, isa).unwrap();
        let mut wd = Decompressor::with_isa(isa).unwrap().with_dict(&dict);
        for seed in seeds(20) {
            for c in cases(seed, true) {
                let n = c.raw.len();
                let who = format!("{isa:?} DictDecompressor");
                exact_ok(&c, &who, |o| dd.decompress_block_into(&c.block, n, o));
                let who = format!("{isa:?} with_dict");
                exact_ok(&c, &who, |o| wd.decompress_block_into(&c.block, n, o));
            }
        }
    }
}

#[cfg(simdlz_internal)]
mod internal {
    use super::*;
    use simdlz::__internal::{self as int};

    /// The same blocks on every kernel set (`scalar_w32` included).
    #[test]
    fn exact_dst_round_trips_late_escapes_on_every_kernel_set() {
        let dict = Dict::new(&the_dict(true)).unwrap();
        for k in int::kernel_sets() {
            let mut dec = int::decompressor(k).unwrap();
            let mut dd = int::dict_decompressor(&dict, k).unwrap();
            for seed in seeds(20) {
                for c in cases(seed, false) {
                    let n = c.raw.len();
                    let who = format!("{k:?} Decompressor");
                    exact_ok(&c, &who, |o| dec.decompress_block_into(&c.block, n, o));
                }
                for c in cases(seed, true) {
                    let n = c.raw.len();
                    let who = format!("{k:?} DictDecompressor");
                    exact_ok(&c, &who, |o| dd.decompress_block_into(&c.block, n, o));
                }
            }
        }
    }
}
