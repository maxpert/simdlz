//! Buffer-size API (precedent: ZXC 1.1.0 `zxc_decompress_block_bound` / `_safe`, LZ4 and
//! lz4_flex compress bounds).
//!
//! - `decompressed_buffer_len(raw_len)`: the `dst` capacity at which the slice decode entries
//!   run straight in `dst` at full speed. `const fn`, `>= raw_len`, monotonic, saturating.
//! - `compressed_buffer_len(src_len)`: the `dst` capacity at which `compress_block_into` encodes
//!   straight into `dst`. `const fn`, `>= max_compressed_len(src_len)`, monotonic, saturating.
//!   `max_compressed_len` is the true bound `n` (exact_len.rs).
//! - `Decompressor::decompress_block_into`, `DictDecompressor::decompress_block_into` and
//!   `block::decompress_into` take `(src, raw_len, dst)`, accept any `dst.len() >= raw_len`,
//!   return `Ok(raw_len)` with the block in `dst[..raw_len]`, leave `dst[raw_len..]` unspecified,
//!   never write outside `dst`, and fail with `OutputTooSmall` when `dst.len() < raw_len`.
//!
//! The speed of the two paths is a benchmark matter, not checked here. The canary, sentinel
//! and mutant checks at all three capacities run through the shared harness (`common/api.rs`)
//! in exact_len.rs, no_panic.rs, golden.rs, isa_diff.rs and roundtrip.rs.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 200), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{dec_into_cap, encode_all, into_checked, isas, seeds};
use common::format::{model_decode, NARROW_MAX, PART};
use common::inputs::{gen, Rng, KINDS};
use common::vectors::{self, dict_bytes, random_block, Expect};
use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa, MAX_BLOCK_SIZE,
};

// ------------------------------------------------------------------ the size functions

/// Compiles only if both are `const fn`; evaluated at run time so a stub fails the test, not
/// the build.
const fn dbl_in_const_context(n: usize) -> usize {
    simdlz::decompressed_buffer_len(n)
}
const fn cbl_in_const_context(n: usize) -> usize {
    simdlz::compressed_buffer_len(n)
}

#[test]
fn size_functions_are_const_fn() {
    assert!(dbl_in_const_context(4096) >= 4096);
    assert!(cbl_in_const_context(4096) >= simdlz::max_compressed_len(4096));
}

/// The sizes the bound checks sweep: every size to `MAX_BLOCK_SIZE + 64`, then large values and
/// the top of `usize`.
fn sweep() -> Vec<usize> {
    let mut v: Vec<usize> = (0..=MAX_BLOCK_SIZE + 64).collect();
    for k in [
        1usize << 21,
        usize::MAX / 1024,
        usize::MAX / 2,
        usize::MAX - 4096,
        usize::MAX - 1024,
        usize::MAX - 256,
        usize::MAX - 200,
        usize::MAX - 129,
        usize::MAX - 128,
        usize::MAX - 64,
        usize::MAX - 9,
        usize::MAX - 8,
        usize::MAX - 1,
        usize::MAX,
    ] {
        v.push(k);
    }
    v
}

#[test]
fn decompressed_buffer_len_covers_raw_len_is_monotonic_and_saturates() {
    let mut last = 0usize;
    let mut prev_n = 0usize;
    for n in sweep() {
        let m = simdlz::decompressed_buffer_len(n);
        assert!(m >= n, "decompressed_buffer_len({n}) = {m} < raw_len");
        assert!(
            m >= last,
            "decompressed_buffer_len not monotonic: f({prev_n}) = {last} > f({n}) = {m}"
        );
        last = m;
        prev_n = n;
    }
    assert_eq!(
        simdlz::decompressed_buffer_len(usize::MAX),
        usize::MAX,
        "saturates at usize::MAX"
    );
}

#[test]
fn compressed_buffer_len_covers_max_compressed_len_is_monotonic_and_saturates() {
    let mut last = 0usize;
    let mut prev_n = 0usize;
    for n in sweep() {
        let m = simdlz::compressed_buffer_len(n);
        let bound = simdlz::max_compressed_len(n);
        assert!(
            m >= bound,
            "compressed_buffer_len({n}) = {m} < max_compressed_len({n}) = {bound}"
        );
        assert!(
            m >= last,
            "compressed_buffer_len not monotonic: f({prev_n}) = {last} > f({n}) = {m}"
        );
        last = m;
        prev_n = n;
    }
    for n in [usize::MAX, usize::MAX - 1, usize::MAX - 8] {
        assert_eq!(
            simdlz::compressed_buffer_len(n),
            usize::MAX,
            "saturates at {n}"
        );
    }
}

// ------------------------------------------------------------------ decode capacities

/// Valid blocks with their dictionary and decoded bytes: D1 plus encoded inputs at the sizes
/// around the decoder's copy widths, with and without a dictionary.
fn valid() -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let mut v = Vec::new();
    for x in vectors::d1() {
        let Expect::Ok(e) = x.expect else {
            unreachable!()
        };
        v.push((x.block, dict_bytes(x.dict), e));
    }
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
    let mut c = Compressor::new();
    for kind in KINDS {
        for n in [1usize, 5, 16, 31, 32, 33, 64, 4096, 65_536, 70_000] {
            let src = gen(kind, 77, n);
            v.push((
                encode_all(&mut c, &src, None, "valid()"),
                vec![],
                src.clone(),
            ));
            if n > PART {
                continue;
            }
            v.push((
                encode_all(&mut c, &src, Some(&ed), "valid()"),
                ed.as_bytes().to_vec(),
                src,
            ));
        }
    }
    v
}

/// Every capacity the slice entries are tried with for a block of `n` bytes: exact, a few
/// bytes over, the midpoint and the edges of the fast-path threshold, and far larger than any
/// block.
fn capacities(n: usize) -> Vec<usize> {
    let p = simdlz::decompressed_buffer_len(n);
    let mut v = vec![
        n,
        n + 1,
        n + 7,
        n + (p - n) / 2,
        p.saturating_sub(1).max(n),
        p,
        p + 1,
        p + 4096,
        2 * MAX_BLOCK_SIZE + 1000,
    ];
    v.sort();
    v.dedup();
    v
}

/// `dst` at byte offsets 0..8 past a 64-byte-aligned line (the fast path must not assume an
/// aligned `dst`), between canaries: the decoded `dst[..raw_len]` or the error.
fn at_offset(
    raw_len: usize,
    cap: usize,
    offset: usize,
    ctx: &str,
    f: impl FnOnce(&mut [u8]) -> Result<usize, Error>,
) -> Result<Vec<u8>, Error> {
    const CANARY: usize = 128;
    let mut buf = vec![0xA5u8; cap + 2 * CANARY + 64];
    let base = buf.as_ptr() as usize;
    let lead = (64 - (base + CANARY) % 64) % 64 + CANARY + offset;
    buf[lead..lead + cap].fill(0x5A);
    let r = f(&mut buf[lead..lead + cap]);
    let lo = buf[..lead].iter().position(|&b| b != 0xA5);
    let hi = buf[lead + cap..].iter().position(|&b| b != 0xA5);
    assert!(
        lo.is_none() && hi.is_none(),
        "{ctx}: write outside dst: below at {lo:?}, above at {hi:?}; result {r:?}"
    );
    match r {
        Ok(k) => {
            assert_eq!(k, raw_len, "{ctx}: returned Ok({k}), not raw_len {raw_len}");
            Ok(buf[lead..lead + raw_len].to_vec())
        }
        Err(e) => Err(e),
    }
}

/// Every slice entry on every ISA, with and without a dictionary, at every capacity of
/// [`capacities`]: `Ok(raw_len)`, the same bytes as the exact `dst`, nothing written outside
/// `dst`.
#[test]
fn every_capacity_decodes_the_same_bytes() {
    let cases = valid();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            let n = e.len();
            let d = Dict::new(dict).unwrap();
            dd.rebind(&d);
            let mut wd = Decompressor::with_isa(isa).unwrap().with_dict(&d);
            for cap in capacities(n) {
                let ctx = format!(
                    "case {k} ({isa:?}, {n} B, dict {} B), dst {cap}",
                    dict.len()
                );
                if n <= PART {
                    let (r, out) = dec_into_cap(n, cap, &format!("{ctx} bound"), |o| {
                        dd.decompress_block_into(b, n, o)
                    });
                    assert_eq!(r, Ok(()), "{ctx} DictDecompressor");
                    assert!(out[..n] == e[..], "{ctx} DictDecompressor: bytes differ");
                    let (r, out) = dec_into_cap(n, cap, &format!("{ctx} with_dict"), |o| {
                        wd.decompress_block_into(b, n, o)
                    });
                    assert_eq!(r, Ok(()), "{ctx} with_dict");
                    assert!(out[..n] == e[..], "{ctx} with_dict: bytes differ");
                }
                if dict.is_empty() {
                    let (r, out) = dec_into_cap(n, cap, &format!("{ctx} Decompressor"), |o| {
                        dec.decompress_block_into(b, n, o)
                    });
                    assert_eq!(r, Ok(()), "{ctx} Decompressor");
                    assert!(out[..n] == e[..], "{ctx} Decompressor: bytes differ");
                    if isa == Isa::Scalar {
                        let (r, out) =
                            dec_into_cap(n, cap, &format!("{ctx} block::decompress_into"), |o| {
                                simdlz::block::decompress_into(b, n, o)
                            });
                        assert_eq!(r, Ok(()), "{ctx} block::decompress_into");
                        assert!(
                            out[..n] == e[..],
                            "{ctx} block::decompress_into: bytes differ"
                        );
                    }
                }
            }
        }
    }
}

/// The exact and padded capacities at `dst` offsets 0..8 from a cache line: same bytes,
/// nothing written outside `dst`.
#[test]
fn unaligned_dst_decodes_the_same_bytes() {
    let cases = valid();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            let n = e.len();
            if n > PART {
                // Not with a dictionary. The other tests have them.
                continue;
            }
            dd.rebind(&Dict::new(dict).unwrap());
            for cap in [n, simdlz::decompressed_buffer_len(n)] {
                for off in 0..8 {
                    let ctx = format!(
                        "case {k} ({isa:?}, {n} B, dict {} B), dst {cap} at offset {off}",
                        dict.len()
                    );
                    let r = at_offset(n, cap, off, &format!("{ctx} DictDecompressor"), |o| {
                        dd.decompress_block_into(b, n, o)
                    });
                    assert_eq!(r.as_deref(), Ok(&e[..]), "{ctx} DictDecompressor");
                    if dict.is_empty() {
                        let r = at_offset(n, cap, off, &format!("{ctx} Decompressor"), |o| {
                            dec.decompress_block_into(b, n, o)
                        });
                        assert_eq!(r.as_deref(), Ok(&e[..]), "{ctx} Decompressor");
                    }
                }
            }
        }
    }
}

/// `dst.len() < raw_len`: `Err(OutputTooSmall)` on every slice entry, at every short length,
/// with nothing written outside `dst`.
#[test]
fn dst_shorter_than_raw_len_is_output_too_small() {
    let src = gen("json", 5, 4096);
    let plain = simdlz::block::compress(&src).unwrap();
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
    let mut with = Vec::new();
    Compressor::new()
        .compress_block_append(&src, Some(&ed), &mut with)
        .unwrap();
    let d = Dict::new(ed.as_bytes()).unwrap();
    let n = src.len();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&d, isa).unwrap();
        let mut de = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for m in [0usize, 1, 8, 31, 32, n / 2, n - 32, n - 1] {
            let ctx = format!("{isa:?} raw_len {n}, dst {m}");
            let r = into_checked(m, &format!("{ctx} Decompressor"), |o| {
                dec.decompress_block_into(&plain, n, o).map(|_| ())
            });
            assert_eq!(r.err(), Some(Error::OutputTooSmall), "{ctx} Decompressor");
            let r = into_checked(m, &format!("{ctx} DictDecompressor(empty)"), |o| {
                de.decompress_block_into(&plain, n, o).map(|_| ())
            });
            assert_eq!(
                r.err(),
                Some(Error::OutputTooSmall),
                "{ctx} DictDecompressor(empty)"
            );
            let r = into_checked(m, &format!("{ctx} DictDecompressor"), |o| {
                dd.decompress_block_into(&with, n, o).map(|_| ())
            });
            assert_eq!(
                r.err(),
                Some(Error::OutputTooSmall),
                "{ctx} DictDecompressor"
            );
            if isa == Isa::Scalar {
                let r = into_checked(m, &format!("{ctx} block::decompress_into"), |o| {
                    simdlz::block::decompress_into(&plain, n, o).map(|_| ())
                });
                assert_eq!(
                    r.err(),
                    Some(Error::OutputTooSmall),
                    "{ctx} block::decompress_into"
                );
            }
        }
        // The contexts still decode after the rejected calls.
        let mut out = vec![0u8; n];
        assert_eq!(dec.decompress_block_into(&plain, n, &mut out), Ok(n));
        assert!(out == src);
        assert_eq!(dd.decompress_block_into(&with, n, &mut out), Ok(n));
        assert!(out == src);
    }
}

/// A valid block decoded with the wrong `raw_len` is an error at every capacity, including one
/// with room for the real length (a padded `dst` must not let a short `raw_len` through). Only the
/// length of the block itself is another valid one: then the same bytes are a raw block.
#[test]
fn wrong_raw_len_is_an_error_at_every_capacity() {
    let cases = valid();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            let n = e.len();
            dd.rebind(&Dict::new(dict).unwrap());
            for m in [n - 1, n + 1, n.saturating_sub(32), n + 32] {
                if m == 0 || m > MAX_BLOCK_SIZE || m == b.len() {
                    continue;
                }
                for cap in [
                    m,
                    simdlz::decompressed_buffer_len(m),
                    simdlz::decompressed_buffer_len(n) + 64,
                ] {
                    let cap = cap.max(m);
                    let ctx = format!("case {k} ({isa:?}, {n} B), raw_len {m}, dst {cap}");
                    let (r, _) = dec_into_cap(m, cap, &format!("{ctx} DictDecompressor"), |o| {
                        dd.decompress_block_into(b, m, o)
                    });
                    assert!(
                        r.is_err(),
                        "{ctx} DictDecompressor: Ok with the wrong raw_len"
                    );
                    if dict.is_empty() {
                        let (r, _) = dec_into_cap(m, cap, &format!("{ctx} Decompressor"), |o| {
                            dec.decompress_block_into(b, m, o)
                        });
                        assert!(r.is_err(), "{ctx} Decompressor: Ok with the wrong raw_len");
                    }
                }
            }
        }
    }
}

/// Differential against the FORMAT model: random valid programs and their mutants, a random
/// `raw_len` and a random capacity in `raw_len..=decompressed_buffer_len(raw_len) + 64`, on
/// every ISA, with and without a dictionary: `Ok` exactly when the model accepts, with its bytes,
/// and nothing written outside `dst`. The same contexts serve every seed (history must not
/// matter).
#[test]
fn random_capacities_match_the_model() {
    let dicts = [
        dict_bytes("none"),
        dict_bytes("small"),
        dict_bytes("synth64k"),
    ];
    let mut ctxs: Vec<(Isa, Decompressor, DictDecompressor, usize)> = isas()
        .into_iter()
        .map(|i| {
            (
                i,
                Decompressor::with_isa(i).unwrap(),
                DictDecompressor::with_isa(&Dict::new(&dicts[0]).unwrap(), i).unwrap(),
                0,
            )
        })
        .collect();
    for seed in seeds(200) {
        let mut r = Rng::new(seed ^ 0xB0F1);
        let di = r.below(3) as usize;
        let dict = &dicts[di];
        let n = match r.below(4) {
            0 => r.range(32, 100),
            1 => r.range(32, 4096),
            2 => PART,
            _ => r.range(32, PART),
        };
        let narrow = dict.is_empty() && n <= NARROW_MAX && r.below(4) != 0;
        let (mut b, _) = random_block(&mut r, dict, n, narrow);
        if r.below(3) == 0 {
            b = common::api::mutate(&mut r, &b);
        }
        let raw_len = if r.below(5) == 0 { r.range(1, PART) } else { n };
        let model = model_decode(&b, dict, raw_len);
        let pad = simdlz::decompressed_buffer_len(raw_len);
        let cap = match r.below(4) {
            0 => raw_len,
            1 => pad,
            2 => pad.saturating_sub(1).max(raw_len),
            _ => r.range(raw_len, pad + 64),
        };
        for (isa, dec, dd, bound) in ctxs.iter_mut() {
            if *bound != di {
                dd.rebind(&Dict::new(dict).unwrap());
                *bound = di;
            }
            let ctx = format!(
                "seed {seed} ({isa:?}, block {} B, raw_len {raw_len}, dst {cap}, dict {} B); \
                 replay with SIMDLZ_SEED={seed}",
                b.len(),
                dict.len()
            );
            let (got, out) = dec_into_cap(raw_len, cap, &format!("{ctx} DictDecompressor"), |o| {
                dd.decompress_block_into(&b, raw_len, o)
            });
            check(
                &ctx,
                "DictDecompressor",
                got.map(|()| out[..raw_len].to_vec()),
                &model,
            );
            if dict.is_empty() {
                let (got, out) = dec_into_cap(raw_len, cap, &format!("{ctx} Decompressor"), |o| {
                    dec.decompress_block_into(&b, raw_len, o)
                });
                check(
                    &ctx,
                    "Decompressor",
                    got.map(|()| out[..raw_len].to_vec()),
                    &model,
                );
            }
        }
    }

    fn check(
        ctx: &str,
        entry: &str,
        got: Result<Vec<u8>, Error>,
        model: &Result<Vec<u8>, common::format::MErr>,
    ) {
        match (&got, model) {
            (Ok(a), Ok(m)) => assert!(a == m, "{ctx} {entry}: Ok but bytes differ from the model"),
            (_, Err(common::format::MErr::Crossing)) => {}
            (Err(_), Err(_)) => {}
            (Ok(_), Err(m)) => panic!("{ctx} {entry}: accepted a block the model rejects ({m:?})"),
            (Err(e), Ok(_)) => panic!("{ctx} {entry}: rejected a valid block with {e:?}"),
        }
    }
}

// ------------------------------------------------------------------ encode capacities

/// `compress_block_into` gives the same block at every capacity from the block's own length up:
/// exact block length, `max_compressed_len`, one short of `compressed_buffer_len`,
/// `compressed_buffer_len` and beyond; with and without a dictionary, on every ISA.
#[test]
fn compress_into_every_capacity_gives_the_same_block() {
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        for kind in KINDS {
            for n in [1usize, 5, 33, 4096, 65_536, 65_537, 200_000] {
                let src = gen(kind, 13, n);
                for dict in [None, Some(&ed)] {
                    if n > PART && dict.is_some() {
                        continue;
                    }
                    let mut want = Vec::new();
                    c.compress_block_append(&src, dict, &mut want).unwrap();
                    let direct = simdlz::compressed_buffer_len(n);
                    let mut caps = vec![
                        want.len(),
                        simdlz::max_compressed_len(n),
                        direct.saturating_sub(1),
                        direct,
                        direct + 1,
                        direct + 4096,
                    ];
                    caps.retain(|&m| m >= want.len());
                    for cap in caps {
                        let ctx =
                            format!("{kind}-{n} dict {} ({isa:?}), dst {cap}", dict.is_some());
                        let mut k = 0;
                        let got = into_checked(cap, &ctx, |d| {
                            k = c.compress_block_into(&src, dict, d)?;
                            Ok(())
                        })
                        .unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
                        assert_eq!(k, want.len(), "{ctx}: block length");
                        assert!(got[..k] == want[..], "{ctx}: bytes differ");
                    }
                    if dict.is_none() && isa == Isa::Scalar {
                        let ctx = format!("{kind}-{n} block::compress_into, dst {direct}");
                        let mut k = 0;
                        let got = into_checked(direct, &ctx, |d| {
                            k = simdlz::block::compress_into(&src, d)?;
                            Ok(())
                        })
                        .unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
                        assert!(got[..k] == want[..], "{ctx}: bytes differ");
                    }
                }
            }
        }
    }
}
