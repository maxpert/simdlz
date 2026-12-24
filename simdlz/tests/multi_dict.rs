//! `MultiDictDecompressor` gives the same bytes and the same errors as a `DictDecompressor` with the
//! same dictionary, for valid, damaged and cut blocks, on every instruction set, with another
//! dictionary for each block. `bounds.rs` has more on the memory it reads.
//!
//! With `--cfg simdlz_internal` the block, the dictionary and the output each lie right next to
//! unmapped memory, on one side and then on the other, with every amount of working room:
//!
//! ```sh
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test multi_dict
//! ```
//!
//! Seeds: `SIMDLZ_SEEDS` (default 400), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{isas, mutate, seeds};
use common::format::{lits, model_decode, op, parse, plan, shapes, Block};
use common::inputs::{gen, random, Rng};
use simdlz::{
    decompressed_buffer_len, Compressor, Dict, DictDecompressor, EncoderDict, Error,
    MultiDictDecompressor, MAX_BLOCK_SIZE,
};

const DICT_LENS: [usize; 9] = [0, 1, 31, 32, 33, 64, 4096, 65_534, 65_535];

/// Text, and the first `dn` bytes of it as a dictionary.
struct Source {
    text: Vec<u8>,
    dn: usize,
    bound: Dict,
    encoder: EncoderDict,
}

impl Source {
    fn new(dn: usize) -> Source {
        let text = gen("json", 40 + dn as u64, dn + 80_000);
        let (bound, encoder) = (Dict::new(&text[..dn]), EncoderDict::new(&text[..dn]));
        Source {
            bound: bound.unwrap(),
            encoder: encoder.unwrap(),
            text,
            dn,
        }
    }

    /// `n` bytes like the dictionary. In some places they are the last bytes of the dictionary and
    /// then the first ones of the value, so that a match runs from one into the other.
    fn value(&self, r: &mut Rng, n: usize) -> Vec<u8> {
        let from = self.dn + r.below((80_000 - n) as u64) as usize;
        let mut v = self.text[from..from + n].to_vec();
        for _ in 0..r.below(6) {
            let mut piece = self.text[self.dn - r.range(0, self.dn.min(48))..self.dn].to_vec();
            piece.extend_from_slice(&v[..r.range(0, n.min(60))]);
            let at = r.below(n as u64) as usize;
            let k = piece.len().min(n - at);
            v[at..at + k].copy_from_slice(&piece[..k]);
        }
        v
    }

    fn block(&self, c: &mut Compressor, v: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        c.compress_block_append(v, Some(&self.encoder), &mut b)
            .unwrap();
        b
    }
}

/// How many matches of a valid block run from the dictionary into the output.
fn crossing(block: &[u8], n: usize) -> usize {
    let Ok(Block::Coded(p)) = parse(block, n) else {
        return 0;
    };
    let (shapes, mut offs) = (shapes(), p.offs.iter());
    let (mut done, mut last, mut found) = (0, 0, 0);
    for t in p.toks {
        let s = shapes[t as usize];
        done += s.ll;
        if s.takes_offset() {
            last = *offs.next().unwrap() as usize;
        }
        found += (s.ml > 0 && last > done && last - done < s.ml) as usize;
        done += s.ml;
    }
    found
}

/// Sets one of the first offsets to one near the start or the end of the dictionary.
fn move_an_offset(r: &mut Rng, block: &mut [u8], dn: usize, n: usize) {
    let n_ops = u16::from_le_bytes([block[0], block[1]]) as usize;
    let at = n_ops + 2 * r.range(1, 40);
    if n_ops >= 0x8000 || block.len() < at + 2 {
        return;
    }
    let to = match r.below(3) {
        0 => dn + r.range(0, 80),
        1 => r.range(0, 80),
        _ => r.range(0, n + 64),
    };
    let i = block.len() - at;
    block[i..i + 2].copy_from_slice(&(to as u16).to_le_bytes());
}

/// `block`, damaged, cut or as it is, and a length that may be wrong.
fn damaged(r: &mut Rng, block: &[u8], dn: usize, n: usize) -> (Vec<u8>, usize) {
    let mut b = block.to_vec();
    match r.below(8) {
        0..=2 => b = mutate(r, &b),
        3 | 4 => move_an_offset(r, &mut b, dn, n),
        5 => b.truncate(r.range(0, block.len())),
        6 => return (b, (n + r.range(0, 8)).saturating_sub(4)),
        _ => {
            b = mutate(r, &b);
            b = mutate(r, &b);
        }
    }
    (b, n)
}

#[test]
fn same_results_as_the_bound_decompressor() {
    let sources = DICT_LENS.map(Source::new);
    // They are never replaced, so each sees every dictionary.
    let mut multi: Vec<_> = isas()
        .into_iter()
        .map(|i| (i, MultiDictDecompressor::with_isa(i).unwrap()))
        .collect();
    let mut c = Compressor::new();
    let (mut valid, mut damaged_ok, mut crossed) = (0, 0, 0);
    let mut errors = Vec::new();
    for seed in seeds(400) {
        let mut r = Rng::new(seed ^ 0x3D1C);
        let s = &sources[seed as usize % sources.len()];
        let mut bound: Vec<_> = isas()
            .into_iter()
            .map(|i| DictDecompressor::with_isa(&s.bound, i).unwrap())
            .collect();
        let n = match r.below(12) {
            0 => r.range(60_000, 65_536),
            1..=3 => r.range(1, 200),
            4..=8 => r.range(200, 1600),
            _ => r.range(1600, 9000),
        };
        let v = s.value(&mut r, n);
        let block = s.block(&mut c, &v);
        crossed += crossing(&block, n);
        for case in 0..if n > 9000 { 8 } else { 40 } {
            let (b, n) = match case {
                0 => (block.clone(), n),
                _ => damaged(&mut r, &block, s.dn, n),
            };
            let ctx = format!(
                "seed {seed}, case {case}, dictionary of {}; replay with SIMDLZ_SEED={seed}",
                s.dn
            );
            let want = bound[0].decompress_block_ref(&b, n);
            match &want {
                Ok(w) if case == 0 => {
                    assert!(*w == v, "{ctx}: round trip");
                    valid += 1;
                }
                Ok(_) => damaged_ok += 1,
                Err(e) if !errors.contains(e) => errors.push(*e),
                Err(_) => {}
            }
            let want = want.map(<[u8]>::to_vec);
            for (d, (isa, m)) in bound.iter_mut().zip(&mut multi) {
                let ctx = format!("{ctx}, {isa:?}");
                let today = d.decompress_block_ref(&b, n);
                assert!(today == want.as_deref().map_err(|e| *e), "{ctx}: bound");
                let got = m.decompress_block_ref(&b, n, &s.bound);
                assert_eq!(got.map(<[u8]>::len), today.map(<[u8]>::len), "{ctx}");
                assert!(got == today, "{ctx}: other bytes");
            }
        }
    }
    if std::env::var("SIMDLZ_SEED").is_err() && std::env::var("SIMDLZ_SEEDS").is_err() {
        assert_eq!(valid, 400);
        assert!(damaged_ok > 500, "{damaged_ok} damaged blocks were valid");
        assert!(crossed > 100, "{crossed} matches crossed the end");
        for e in [Error::Corrupt, Error::BadOffset, Error::LengthMismatch] {
            assert!(errors.contains(&e), "no block gave {e:?}");
        }
    }
}

/// Blocks whose only match in the dictionary starts `before` bytes before its end and has `m` bytes,
/// and what they decompress to. In the first, that match is the third op, so that the fast loop takes
/// it; the second ends with it, so that it is one of the last ops, which are copied exactly.
fn blocks_at_the_seam(dict: &[u8], before: usize, m: usize) -> [(Vec<u8>, Vec<u8>); 2] {
    let head = [lits(&random(3, 48)), op(b"", 32, 32)];
    let seam = |done: usize| op(b"abc", done + 3 + before, m);
    let more = [op(b"", 40, 32), op(b"", 41, 32), op(b"", 42, 32)];
    let first = [&head[..], &[seam(80)], &more].concat();
    let last = [&head[..], &more, &[seam(176)]].concat();
    [(first, 300), (last, 0)].map(|(ops, tail)| {
        let (p, out) = plan(dict, &ops, &random(4, tail), false);
        (p.assemble(), out)
    })
}

/// Match lengths that a token has together with 3 literals.
const LENGTHS: [usize; 6] = [5, 16, 17, 20, 31, 32];

#[test]
fn matches_at_every_distance_from_the_end_of_the_dictionary() {
    for dn in DICT_LENS {
        let dict = random(5, dn);
        let d = Dict::new(&dict).unwrap();
        for isa in isas() {
            let mut multi = MultiDictDecompressor::with_isa(isa).unwrap();
            for before in 1..=70 {
                for m in LENGTHS {
                    if before > dn || 179 + before > 65_535 {
                        continue;
                    }
                    for (i, (b, out)) in blocks_at_the_seam(&dict, before, m).iter().enumerate() {
                        assert_eq!(
                            multi.decompress_block_ref(b, out.len(), &d),
                            Ok(&out[..]),
                            "{isa:?}, dictionary of {dn}, {before} before its end, {m} B, block {i}"
                        );
                    }
                }
            }
        }
    }
}

/// Another dictionary on every call. After a longer dictionary, a match that starts before a shorter
/// one is an error, although the bytes of the longer one were there a moment ago.
#[test]
fn another_dictionary_on_every_call() {
    let sources = DICT_LENS.map(Source::new);
    let mut c = Compressor::new();
    let mut r = Rng::new(77);
    let blocks: Vec<_> = sources
        .iter()
        .map(|s| {
            let v = s.value(&mut r, 1500);
            (s.block(&mut c, &v), v)
        })
        .collect();
    for isa in isas() {
        let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
        for (i, long) in sources.iter().enumerate() {
            for (j, s) in sources.iter().enumerate() {
                let (b, v) = &blocks[i];
                let ctx = format!("{isa:?}, {} then {}", long.dn, s.dn);
                let mut dst = vec![0; v.len()];
                assert_eq!(
                    m.decompress_block_into(b, v.len(), &long.bound, &mut dst),
                    Ok(v.len()),
                    "{ctx}"
                );
                assert!(dst == *v, "{ctx}");
                // One byte before the start of the dictionary.
                if s.dn < 65_000 {
                    let ops = [
                        lits(&random(3, 48)),
                        op(b"", 48 + s.dn + 1, 5),
                        op(b"", 32, 32),
                    ];
                    let (p, out) = plan(&vec![0; s.dn + 1], &ops, &[1; 300], false);
                    assert_eq!(
                        m.decompress_block_ref(&p.assemble(), out.len(), &s.bound),
                        Err(Error::BadOffset),
                        "{ctx}"
                    );
                }
                let (b, v) = &blocks[j];
                let got = m.decompress_block_ref(b, v.len(), &s.bound);
                assert!(got == Ok(&v[..]), "{ctx}");
            }
        }
    }
}

/// The checks of the arguments, their order, and what a destination gets, are those of
/// [`DictDecompressor`].
#[test]
fn arguments_and_destinations() {
    let s = Source::new(4096);
    let empty = Dict::new(&[]).unwrap();
    let v = s.value(&mut Rng::new(5), 1000);
    let block = s.block(&mut Compressor::new(), &v);
    for isa in isas() {
        let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
        assert_eq!(m.isa(), isa);
        for dict in [&s.bound, &empty] {
            let mut d = DictDecompressor::with_isa(dict, isa).unwrap();
            for b in [&block[..], &v, &[], &[0], &[0; 70_000]] {
                for n in [0, 1, 999, 1000, 1001, 65_536, 65_537, usize::MAX] {
                    let ctx = format!("{isa:?}, block of {}, raw_len {n}", b.len());
                    let want = d.decompress_block_ref(b, n).map(<[u8]>::to_vec);
                    let got = m.decompress_block_ref(b, n, dict).map(<[u8]>::to_vec);
                    assert!(got == want, "{ctx}: {:?}", got.err());
                    for cap in [0, 999, 1000, 1001, decompressed_buffer_len(1000), 65_536] {
                        let (mut x, mut y) = (vec![7; cap], vec![7; cap]);
                        let want = d.decompress_block_into(b, n, &mut x);
                        let got = m.decompress_block_into(b, n, dict, &mut y);
                        assert_eq!(got, want, "{ctx}, {cap} B");
                        if let Ok(k) = got {
                            assert!(x[..k] == y[..k], "{ctx}, {cap} B");
                            assert!(y[k..].iter().all(|&b| b == 7), "{ctx}, {cap} B");
                        }
                    }
                }
            }
        }
        assert_eq!(
            m.reserve(MAX_BLOCK_SIZE + 1).err(),
            Some(Error::InputTooLarge)
        );
    }
    assert_eq!(MultiDictDecompressor::new().isa(), simdlz::Isa::detect());
    for isa in common::api::ALL_ISAS {
        if !isa.is_available() {
            let r = MultiDictDecompressor::with_isa(isa);
            assert_eq!(r.err(), Some(Error::IsaUnavailable(isa)));
        }
    }
}

/// The model decoder agrees too, which shares no code with the crate.
#[test]
fn same_results_as_the_model() {
    let mut multi = MultiDictDecompressor::new();
    for dn in DICT_LENS {
        let dict = random(9, dn);
        let d = Dict::new(&dict).unwrap();
        for seed in 0..60 {
            let mut r = Rng::new(seed);
            let n = r.range(100, 3000);
            let (b, out) = common::vectors::random_block(&mut r, &dict, n, false);
            assert_eq!(multi.decompress_block_ref(&b, n, &d), Ok(&out[..]));
            let b = mutate(&mut r, &b);
            let got = multi.decompress_block_ref(&b, n, &d);
            let want = model_decode(&b, &dict, n);
            assert_eq!(got.ok(), want.as_deref().ok(), "{dn}, seed {seed}");
        }
    }
}

#[cfg(simdlz_internal)]
mod internal {
    use super::*;
    use common::guarded::{Guarded, EDGES};
    use simdlz::__internal::{decompress_in_place, dict_decompressor, kernel_sets, KernelSet};

    /// Working room behind the output: around each length at which the decoder changes its ways.
    const ROOM: [usize; 9] = [0, 1, 15, 31, 47, 48, 100, 191, 192];

    /// Decodes with the block, the dictionary and the output at each edge, and compares with a bound
    /// decompressor. The output is exactly `n` bytes, the 32 before it and the working room.
    fn check(k: KernelSet, dict: &[u8], block: &[u8], n: usize, rooms: &[usize], ctx: &str) {
        let mut bound = dict_decompressor(&Dict::new(dict).unwrap(), k).unwrap();
        let want = bound.decompress_block_ref(block, n);
        for &edge in EDGES {
            let (b, d) = (Guarded::new(block, edge), Guarded::new(dict, edge));
            for &room in rooms {
                let ctx = format!(
                    "{ctx}, {k:?}, {edge:?}, {} B dictionary, {room}",
                    dict.len()
                );
                let mut out = Guarded::new(&vec![0xA5; 32 + n + room], edge);
                let r = decompress_in_place(k, &d, &b, n, &mut out);
                assert_eq!(r, want.map(|_| ()), "{ctx}");
                if let Ok(w) = want {
                    assert!(out[32..][..n] == *w, "{ctx}: other bytes");
                }
            }
        }
    }

    #[test]
    fn nothing_outside_is_read_or_written_at_the_seam() {
        for dn in DICT_LENS {
            let dict = random(5, dn);
            for k in kernel_sets() {
                for before in [1, 4, 16, 30, 31, 32, 33, 34, 63, 64, 65] {
                    for m in LENGTHS {
                        if before > dn || 179 + before > 65_535 {
                            continue;
                        }
                        for (b, out) in blocks_at_the_seam(&dict, before, m) {
                            let ctx = format!("{before} before the end, {m} B");
                            check(k, &dict, &b, out.len(), &[0, 48, 192], &ctx);
                        }
                    }
                }
                // Up to the first byte of the dictionary, and the one before that.
                for more in [0, 1] {
                    let off = 48 + dn + more;
                    if off <= 65_535 {
                        let ops = [lits(&random(3, 48)), op(b"", off, 32), op(b"", 32, 32)];
                        let (p, out) = plan(&vec![0; dn + 1], &ops, &[1; 200], false);
                        check(k, &dict, &p.assemble(), out.len(), &ROOM, "first byte");
                    }
                }
            }
        }
    }

    #[test]
    fn nothing_outside_is_read_or_written_for_damaged_blocks() {
        let sources = DICT_LENS.map(Source::new);
        let mut c = Compressor::new();
        for seed in seeds(400) {
            let mut r = Rng::new(seed ^ 0x6A2D);
            let s = &sources[seed as usize % sources.len()];
            let n = r.range(40, 3000);
            let v = s.value(&mut r, n);
            let block = s.block(&mut c, &v);
            for case in 0..8 {
                let (b, n) = match case {
                    0 => (block.clone(), n),
                    _ => damaged(&mut r, &block, s.dn, n),
                };
                let ctx = format!("seed {seed}, case {case}");
                let rooms = [ROOM[r.below(9) as usize], ROOM[r.below(9) as usize]];
                for k in kernel_sets() {
                    check(k, s.bound.as_bytes(), &b, n, &rooms, &ctx);
                }
            }
        }
    }

    #[test]
    fn no_room_for_the_output_is_an_error() {
        for k in kernel_sets() {
            for (n, len) in [(1, 0), (1, 31), (1, 32), (100, 131)] {
                let r = decompress_in_place(k, &[1; 40], &[0; 1], n, &mut vec![0; len]);
                assert_eq!(r, Err(Error::OutputTooSmall), "{n}, {len}");
            }
        }
    }
}
