//! `MultiDictDecompressor::decompress_block_append` decodes into spare capacity, with the dictionary
//! in another place and nothing before the output that it could use. The result is that of a
//! `DictDecompressor`, no byte that was not written gets into it, and a failed call leaves the `Vec` as
//! it was.
//!
//! With `--cfg simdlz_internal` the block, the dictionary and the output each lie right next to
//! unmapped memory, on one side and then on the other, with every amount of working room:
//!
//! ```sh
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test multi_dict_append
//! ```
//!
//! Seeds: `SIMDLZ_SEEDS` (default 400), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{isas, mutate};
use common::format::{fits, lits, model_decode, one, plan, seq, MErr, Op};
use common::inputs::{random, Rng};
use simdlz::{
    decompressed_buffer_len, Compressor, Dict, DictDecompressor, EncoderDict, Error,
    MultiDictDecompressor,
};

const DICT_LENS: [usize; 9] = [0, 1, 31, 32, 33, 64, 4096, 65_534, 65_535];

/// A `Vec` that holds `before`, with exactly the spare capacity that a block of `n` bytes needs, full
/// of `fill`.
fn vector(before: &[u8], n: usize, fill: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(before.len() + decompressed_buffer_len(n));
    v.resize(v.capacity(), fill);
    v.clear();
    v.extend_from_slice(before);
    v
}

/// Appends to vectors with different contents, and compares with `want`.
fn check(
    m: &mut MultiDictDecompressor,
    block: &[u8],
    n: usize,
    dict: &Dict,
    want: Result<&[u8], Error>,
    ctx: &str,
) {
    for (before, fill) in [(0, 0), (0, 0xFF), (7, 0xA5), (100, 0x5A)] {
        let before = random(1, before);
        let mut out = vector(&before, n.min(70_000), fill);
        let (at, room) = (out.as_ptr(), out.capacity());
        let got = m.decompress_block_append(block, n, dict, &mut out);
        assert_eq!(got, want.map(|_| ()), "{ctx}");
        assert_eq!((out.as_ptr(), out.capacity()), (at, room), "{ctx}: moved");
        let (a, b) = out.split_at(before.len());
        assert!(a == before, "{ctx}: contents before");
        assert!(b == want.unwrap_or(&[]), "{ctx}: other bytes");
    }
}

/// `count` ops. Most matches start near the end of the dictionary, and most ops are short, so that
/// many of them come before the output has 32 bytes.
fn ops_near_the_seam(r: &mut Rng, dn: usize, count: usize) -> Vec<Op> {
    let mut done = 0;
    let mut ops = Vec::new();
    for _ in 0..count {
        let l = random(done as u64, r.range(0, 3));
        let ml = [5, 6, 8, 16, 17, 31, 32, 33, 64][r.below(9) as usize];
        let most = (done + l.len() + dn).min(65_535);
        let off = match r.below(8) {
            0 => r.range(1, most.max(1)),
            1 => most,
            _ => done + l.len() + r.range(0, 40),
        };
        // A match that starts in the dictionary ends there.
        let before = off.saturating_sub(done + l.len());
        if (ml.min(32)..=most).contains(&off) && (before == 0 || before >= ml) {
            done += l.len() + ml;
            ops.extend(one(&l, off, ml));
        } else {
            done += 16;
            ops.push(lits(&random(done as u64, 16)));
        }
    }
    ops
}

/// A block of such ops, and what it decompresses to.
fn block_near_the_seam(r: &mut Rng, dict: &[u8]) -> (Vec<u8>, Vec<u8>) {
    loop {
        let count = r.range(1, 24);
        let ops = ops_near_the_seam(r, dict.len(), count);
        let tail = [0, 1, 31, 32, 48, 300][r.below(6) as usize];
        let (p, out) = plan(dict, &ops, &random(4, tail), false);
        let block = p.assemble();
        // A block that is not smaller than what it stands for is not valid.
        if fits(&block, out.len()) {
            return (block, out);
        }
    }
}

/// The same block, damaged. An offset or a token is changed, or bytes anywhere.
fn damaged(r: &mut Rng, block: &[u8]) -> Vec<u8> {
    let mut b = mutate(r, block);
    if r.below(3) == 0 {
        b = mutate(r, &b);
    }
    b
}

#[test]
fn matches_near_the_end_of_the_dictionary() {
    let mut early = 0;
    for dn in DICT_LENS {
        let dict = random(5, dn);
        let d = Dict::new(&dict).unwrap();
        for isa in isas() {
            let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
            let mut bound = DictDecompressor::with_isa(&d, isa).unwrap();
            // Every distance and length, for a match at each place in the first bytes of the output.
            for before in (5..=70).filter(|&b| b <= dn) {
                for done in [0, 1, 3, 16, 31, 32, 33, 48] {
                    for ml in [5, 16, 17, 31, 32, 33, 64] {
                        if before < ml || before + done > 65_535 {
                            continue;
                        }
                        let first = one(&random(8, done), done + before, ml);
                        for tail in [0, 300] {
                            let next = seq(b"x", done + ml, 5);
                            let ops = [&first[..], &next, &seq(b"", 7, 6)].concat();
                            let (p, out) = plan(&dict, &ops, &random(2, tail), false);
                            let ctx = format!("{isa:?}, {dn}, {before}, {done}, {ml}, {tail}");
                            let b = p.assemble();
                            if fits(&b, out.len()) {
                                check(&mut m, &b, out.len(), &d, Ok(&out), &ctx);
                                early += (before < 32 && done < 32) as usize;
                            }
                        }
                    }
                }
            }
            for seed in 0..100 {
                let mut r = Rng::new(seed);
                let (b, out) = block_near_the_seam(&mut r, &dict);
                let ctx = format!("{isa:?}, {dn}, seed {seed}");
                check(&mut m, &b, out.len(), &d, Ok(&out), &ctx);
                for _ in 0..5 {
                    let b = damaged(&mut r, &b);
                    if model_decode(&b, &dict, out.len()) == Err(MErr::Crossing) {
                        // Any bytes will do.
                        continue;
                    }
                    let want = bound.decompress_block_ref(&b, out.len());
                    check(&mut m, &b, out.len(), &d, want, &ctx);
                }
            }
            assert_eq!(m.memory_bytes(), 0, "no memory of its own");
        }
    }
    assert!(early > 1000, "{early}");
}

/// Blocks from the compressor, with another dictionary each time, to one `Vec`.
#[test]
fn values_with_changing_dictionaries() {
    let texts: Vec<_> = (0..5).map(|i| common::inputs::json(i, 90_000)).collect();
    let lens = [65_535, 0, 300, 20, 40_000];
    let dicts: Vec<_> = (0..5)
        .map(|i| Dict::new(&texts[i][..lens[i]]).unwrap())
        .collect();
    let encoders: Vec<_> = dicts
        .iter()
        .map(|d| EncoderDict::new(d.as_bytes()).unwrap())
        .collect();
    let mut c = Compressor::new();
    for isa in isas() {
        let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
        let (mut out, mut want) = (Vec::new(), Vec::new());
        for i in 0..300 {
            let (k, n) = (i % 5, 1 + i * i % 20_000);
            let v = &texts[k][90_000 - n..];
            let mut b = Vec::new();
            c.compress_block_append(v, Some(&encoders[k]), &mut b)
                .unwrap();
            want.extend_from_slice(v);
            m.decompress_block_append(&b, n, &dicts[k], &mut out)
                .unwrap();
            assert!(out == want, "{isa:?}, value {i}");
        }
    }
}

#[test]
fn argument_errors() {
    let d = Dict::new(b"dictionary").unwrap();
    let mut m = MultiDictDecompressor::new();
    for (block, n, e) in [
        (&[0u8; 9][..], 0, Error::EmptyInput),
        (&[0; 9], 65_537, Error::InputTooLarge),
        (&[0; 9], usize::MAX, Error::InputTooLarge),
    ] {
        check(&mut m, block, n, &d, Err(e), "arguments");
    }
    // A raw block.
    check(&mut m, b"raw block", 9, &d, Ok(b"raw block"), "raw");
}

#[cfg(simdlz_internal)]
mod internal {
    use super::*;
    use common::api::seeds;
    use common::guarded::{Guarded, EDGES};
    use simdlz::__internal::{decompress_into, dict_decompressor, kernel_sets};

    #[test]
    fn nothing_outside_is_read_or_written() {
        for seed in seeds(400) {
            let mut r = Rng::new(seed ^ 0x4E9);
            let dict = random(seed, DICT_LENS[seed as usize % DICT_LENS.len()]);
            let d = Dict::new(&dict).unwrap();
            let (block, out) = block_near_the_seam(&mut r, &dict);
            for case in 0..8 {
                let b = match case {
                    0 => block.clone(),
                    _ => damaged(&mut r, &block),
                };
                let n = out.len();
                // Any bytes will do for a match over the end of the dictionary.
                let any = model_decode(&b, &dict, n) == Err(MErr::Crossing);
                let room = [0, 1, 15, 31, 47, 48, 100, 191, 192][r.below(9) as usize];
                for k in kernel_sets() {
                    let mut bound = dict_decompressor(&d, k).unwrap();
                    let want = bound.decompress_block_ref(&b, n);
                    if case == 0 {
                        assert_eq!(want, Ok(&out[..]));
                    }
                    for &edge in EDGES {
                        let ctx = format!("seed {seed}, case {case}, {k:?}, {edge:?}, {room}");
                        let (b, dict) = (Guarded::new(&b, edge), Guarded::new(&dict, edge));
                        let mut dst = Guarded::new(&vec![0xA5; n + room], edge);
                        let got = decompress_into(k, &dict, &b, n, &mut dst);
                        assert_eq!(got, want.map(|_| ()), "{ctx}");
                        if let Ok(w) = want {
                            assert!(any || dst[..n] == *w, "{ctx}: other bytes");
                        }
                    }
                }
            }
        }
    }
}
