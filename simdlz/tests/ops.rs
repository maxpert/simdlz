//! The ops of a coded block (FORMAT.md §1.4 to §1.6), one by one: every token, every offset and
//! match length, every place an op can have in a block. Each block is decoded through every entry
//! on every instruction set, and must give the bytes of [`common::format::execute`], which copies
//! byte by byte, or the error that FORMAT.md names.
//!
//! A decoder may take several ops at a time, and the last ones, near the end of the block or of
//! the destination, one by one. So the op in question is tried at the first and at later places,
//! with little and with much behind it.
//!
//! With the internal functions, the same blocks run on every kernel set:
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test ops
//!
//! Seeds: `SIMDLZ_SEEDS` (default 600), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{assert_all_ok, isas, mutate, seeds, Decoders, SentinelDecoders};
use common::format::{
    execute, fits, literal_ops, lits, model_decode, op, plan, rep, shapes, Op, NARROW_MAX,
};
use common::inputs::{random, Rng};
use common::vectors::{dict_bytes, random_block};
use simdlz::{Decompressor, Dict, DictDecompressor, Error};

/// How a block is stored and decoded: its name, dictionary and offset width.
const MODES: [(&str, &str, bool); 3] = [
    ("narrow", "none", true),
    ("wide", "none", false),
    ("dictionary", "small", false),
];

/// Every decoder there is, for one dictionary at a time.
struct All {
    isas: Vec<Decoders>,
}

impl All {
    fn new() -> All {
        All {
            isas: isas().into_iter().map(Decoders::new).collect(),
        }
    }

    /// Every entry gives `want`.
    fn check(&mut self, b: &[u8], dict: &[u8], n: usize, want: Result<&[u8], Error>, ctx: &str) {
        for d in &mut self.isas {
            let r = d.run(b, dict, n, false, ctx);
            match want {
                Ok(e) => assert_all_ok(&r, e, &format!("{ctx} ({:?})", d.isa)),
                Err(e) => {
                    for (entry, x) in &r {
                        let got = x.as_ref().map(|v| v.len()).map_err(|e| *e);
                        assert_eq!(got, Err(e), "{ctx} ({:?}) {entry:?}", d.isa);
                    }
                }
            }
        }
        #[cfg(simdlz_internal)]
        for k in simdlz::__internal::kernel_sets() {
            let d = Dict::new(dict).unwrap();
            let mut dd = simdlz::__internal::dict_decompressor(&d, k).unwrap();
            assert_eq!(dd.decompress_block_ref(b, n), want, "{ctx} {k:?}");
            if dict.is_empty() {
                let mut d = simdlz::__internal::decompressor(k).unwrap();
                for cap in [n, simdlz::decompressed_buffer_len(n)] {
                    let mut out = vec![0u8; cap];
                    let r = d.decompress_block_into(b, n, &mut out);
                    assert_eq!(r.map(|k| &out[..k]), want, "{ctx} {k:?}, dst {cap}");
                }
            }
        }
    }
}

/// 64 literals and the match that makes 32 the last offset.
fn lead() -> Vec<Op> {
    let mut v = literal_ops(&random(1, 64));
    v.push(op(b"", 32, 32));
    v
}

#[test]
fn every_token_in_every_place() {
    let mut all = All::new();
    let filler = op(b"k", 21, 10);
    for (mode, dname, narrow) in MODES {
        let dict = dict_bytes(dname);
        for (t, s) in shapes().into_iter().enumerate() {
            let new = random(t as u64, s.ll);
            for before in [0usize, 1, 2, 3, 6] {
                for (after, tail) in [(0usize, 0usize), (1, 0), (5, 300)] {
                    let mut ops = lead();
                    ops.extend(vec![filler.clone(); before]);
                    let mut last = if before == 0 { 32 } else { 21 };
                    // A match must not be longer than the offset it repeats.
                    if s.rep && s.ml.min(32) > last {
                        last = 32;
                        ops.push(op(b"", last, 5));
                    }
                    ops.push(match (s.ml, s.rep) {
                        (0, _) => lits(&new),
                        (ml, true) => Op {
                            rep: true,
                            ..op(&new, last, ml)
                        },
                        (ml, false) => op(&new, 32 + t % 32, ml),
                    });
                    ops.extend(vec![filler.clone(); after]);
                    let (p, e) = plan(&dict, &ops, &random(2, tail), narrow);
                    let long = (s.step > 0) as usize;
                    assert_eq!(p.toks[p.toks.len() - 1 - long - after] as usize, t);
                    let ctx = format!("token {t} behind {before}, before {after} ops, {mode}");
                    let b = p.assemble();
                    assert!(fits(&b, e.len()), "{ctx}: test shape");
                    all.check(&b, &dict, e.len(), Ok(&e), &ctx);
                }
            }
        }
    }
}

/// Offsets 1 to 40 and match lengths 1 to 32, for a match with an offset of its own and for one
/// that repeats the offset: valid if the match is not longer than the offset. No token has a new
/// offset and a match under 5 bytes, so an offset under 5 is never valid.
#[test]
fn every_offset_with_every_match_length() {
    let mut all = All::new();
    let (mut good, mut bad) = (0, 0);
    for (mode, dname, narrow) in MODES {
        let dict = dict_bytes(dname);
        for off in 1..=40usize {
            for ml in 1..=32usize {
                for repeated in [false, true] {
                    if !repeated && ml < 5 {
                        continue;
                    }
                    for after in [0usize, 5] {
                        let mut ops = lead();
                        let at = ops.len();
                        ops.push(op(b"", 40, if repeated { 5 } else { ml }));
                        if repeated {
                            ops.push(rep(40, ml));
                        }
                        ops.extend(vec![op(b"xyz", 45, 20); after]);
                        // Planned at offset 40, which is always valid.
                        let (mut p, mut e) = plan(&dict, &ops, b"tail", narrow);
                        p.offs[1] = off as u16;
                        let valid = off >= ml && off >= 5;
                        if valid {
                            for o in &mut ops[at..=at + repeated as usize] {
                                o.off = off;
                            }
                            e = execute(&dict, &ops, b"tail");
                        }
                        let ctx = format!(
                            "{ml} bytes at offset {off}, repeated {repeated}, {after} ops \
                             behind, {mode}"
                        );
                        let want = if valid {
                            Ok(&e[..])
                        } else {
                            Err(Error::Corrupt)
                        };
                        all.check(&p.assemble(), &dict, e.len(), want, &ctx);
                        good += valid as usize;
                        bad += !valid as usize;
                    }
                }
            }
        }
    }
    assert!(good > 5000 && bad > 4000, "{good} valid, {bad} invalid");
}

/// The match of each of 8 ops at the largest offset there is, which reaches the first byte of the
/// dictionary or the block, and one past it.
#[test]
fn offsets_up_to_the_first_byte_in_every_place() {
    let mut all = All::new();
    for (mode, dname, narrow) in MODES {
        let dict = dict_bytes(dname);
        for tail in [0usize, 1000] {
            for k in 0..8usize {
                let mut ops: Vec<Op> = (0..8u8).map(|i| op(&[i; 12], 12, 10)).collect();
                let reach = 22 * k + 12 + dict.len();
                ops[k].off = reach;
                let (mut p, e) = plan(&dict, &ops, &random(3, tail), narrow);
                let ctx = format!("offset {reach} of op {k}, {tail} literals behind, {mode}");
                all.check(&p.assemble(), &dict, e.len(), Ok(&e), &ctx);
                p.offs[k] += 1;
                let ctx = format!("one more than {ctx}");
                let want = Err(Error::BadOffset);
                all.check(&p.assemble(), &dict, e.len(), want, &ctx);
            }
        }
    }
}

/// The same with longer dictionaries, for a match without literals. Only a dictionary of 65,535 bytes
/// has every offset in reach: with one byte less, the largest offset at the first byte of the output
/// is one too many.
#[test]
fn offsets_up_to_the_first_byte_of_long_dictionaries() {
    let mut all = All::new();
    let bytes = random(4, 65_535);
    for len in [101, 999, 1000, 4096, 32_768, 65_000, 65_533, 65_534, 65_535] {
        let dict = &bytes[..len];
        for tail in [0usize, 1000] {
            for k in 0..8usize {
                let mut ops: Vec<Op> = (0..8u8).map(|i| op(&[i; 12], 12, 10)).collect();
                let reach = (22 * k + len).min(65_535);
                ops[k] = op(b"", reach, 10);
                let (mut p, e) = plan(dict, &ops, &random(3, tail), false);
                let ctx = format!("offset {reach} of op {k}, {tail} literals, dictionary of {len}");
                all.check(&p.assemble(), dict, e.len(), Ok(&e), &ctx);
                if 22 * k + len < 65_535 {
                    p.offs[k] += 1;
                    let ctx = format!("one more than {ctx}");
                    let want = Err(Error::BadOffset);
                    all.check(&p.assemble(), dict, e.len(), want, &ctx);
                }
            }
        }
    }
}

/// Literal runs of 1 to 300 bytes behind the last op, or in ops at the end, where the block has as
/// few bytes behind them as it can: a copy in chunks may not read past the end of the block.
#[test]
fn literals_near_the_end_read_only_the_block() {
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for len in 1..=300usize {
        let run = random(len as u64, len);
        for n_match in [1usize, 4, 6] {
            let start: Vec<Op> = (0..n_match).map(|_| op(b"abcdefgh", 8, 8)).collect();
            let with_ops = [&start[..], &literal_ops(&run)].concat();
            for (ops, tail) in [(&start, &run[..]), (&with_ops, &[][..])] {
                for narrow in [false, true] {
                    let ctx = format!("{len} literals behind {n_match} matches, narrow {narrow}");
                    let (p, e) = plan(&[], ops, tail, narrow);
                    let b = p.assemble();
                    if !fits(&b, e.len()) {
                        continue;
                    }
                    for d in ds.iter_mut() {
                        let ctx = format!("{ctx} ({:?})", d.isa);
                        assert_all_ok(&d.run(&b, &[], e.len(), false, &ctx), &e, &ctx);
                    }
                }
            }
        }
    }
}

/// What a destination held before makes no difference to the result, for valid and for damaged
/// blocks: no match reads bytes that the block has not written.
#[test]
fn earlier_contents_of_the_destination_do_not_matter() {
    let dicts = [dict_bytes("none"), dict_bytes("small")];
    for isa in isas() {
        let mut d = Decompressor::with_isa(isa).unwrap();
        // Of the same history but for the blocks that are decoded first.
        let mut dd = [0x00u8, 0xFF].map(|fill| {
            let dict = Dict::new(&dicts[1]).unwrap();
            let mut x = DictDecompressor::with_isa(&dict, isa).unwrap();
            x.reserve(9000).unwrap();
            (x, vec![fill; 9000])
        });
        for seed in seeds(600) {
            let mut r = Rng::new(seed ^ 0x0DD5);
            let n = r.range(40, 9000);
            let with_dict = r.below(2) == 0;
            let narrow = !with_dict && n <= NARROW_MAX && r.below(4) != 0;
            let dict = &dicts[with_dict as usize];
            let (mut b, _) = random_block(&mut r, dict, n, narrow);
            if r.below(4) != 0 {
                b = mutate(&mut r, &b);
            }
            let ctx = format!("seed {seed} ({isa:?}, {n} B); replay with SIMDLZ_SEED={seed}");
            let model = model_decode(&b, dict, n);
            for cap in [n, simdlz::decompressed_buffer_len(n)] {
                let got = [0x00u8, 0xFF].map(|fill| {
                    let mut out = vec![fill; cap];
                    let r = d.decompress_block_into(&b, n, &mut out);
                    r.map(|k| out[..k].to_vec())
                });
                if !with_dict {
                    assert!(got[0] == got[1], "{ctx}: dst {cap}");
                    assert_eq!(got[0].as_ref().ok(), model.as_ref().ok(), "{ctx}");
                }
            }
            let got = dd.each_mut().map(|(x, before)| {
                let len = before.len();
                assert!(x.decompress_block_ref(before, len) == Ok(&before[..]));
                x.decompress_block_ref(&b, n).map(|s| s.to_vec())
            });
            if with_dict {
                assert!(got[0] == got[1], "{ctx}: with a dictionary");
                assert_eq!(got[0].as_ref().ok(), model.as_ref().ok(), "{ctx}");
            }
        }
    }
}
