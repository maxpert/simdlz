//! G3 (DESIGN.md §3): exact-length decode. `&mut [u8]` entries never write outside `dst`
//! (canary bytes on both sides, on success, on error and on mutants); `append` never touches
//! bytes below `out.len()`, grows `out.len()` by exactly `raw_len` on success and by nothing on
//! error; `ref` lends exactly `raw_len` bytes. The encode entries get the same canaries.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 600), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{append_checked, encode_all, into_checked, isas, mutate, seeds};
use common::inputs::{gen, Rng, KINDS};
use common::vectors::{self, dict_bytes, Expect};
use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Level, MAX_BLOCK_SIZE,
};

/// Valid blocks with their dictionary and decoded bytes (D1 + encoded inputs).
fn valid() -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let mut v = Vec::new();
    for x in vectors::d1() {
        let Expect::Ok(e) = x.expect else {
            unreachable!()
        };
        v.push((x.block, dict_bytes(x.dict), e));
    }
    let ed = EncoderDict::new(&dict_bytes("synth64k"), Level::Default).unwrap();
    let mut c = Compressor::new();
    for kind in KINDS {
        for n in [1usize, 32, 33, 4096, 65_536] {
            let src = gen(kind, 31, n);
            v.push((
                encode_all(&mut c, &src, None, "valid()"),
                vec![],
                src.clone(),
            ));
            v.push((
                encode_all(&mut c, &src, Some(&ed), "valid()"),
                ed.as_bytes().to_vec(),
                src,
            ));
        }
    }
    v
}

#[test]
fn into_entries_write_exactly_dst() {
    let cases = valid();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            let n = e.len();
            dd.rebind(&Dict::new(dict).unwrap());
            let ctx = format!("case {k} ({isa:?}, {n} B)");
            // Exact length: Ok and the bytes; one more or one less: an error; canaries intact.
            for m in [n, n + 1, n.saturating_sub(1), n + 64, n.saturating_sub(64)] {
                if m == 0 || m > MAX_BLOCK_SIZE + 1 {
                    continue;
                }
                let r = into_checked(m, &format!("{ctx} DictDecompressor dst {m}"), |d| {
                    dd.decompress_block_into(b, d)
                });
                if m == n {
                    assert_eq!(r.as_deref(), Ok(&e[..]), "{ctx}");
                } else {
                    assert!(
                        r.is_err(),
                        "{ctx}: decoded into a dst of {m} bytes, block has {n}"
                    );
                }
                if dict.is_empty() {
                    let r = into_checked(m, &format!("{ctx} Decompressor dst {m}"), |d| {
                        dec.decompress_block_into(b, d)
                    });
                    assert_eq!(r.is_ok(), m == n, "{ctx} Decompressor dst {m}");
                    let r =
                        into_checked(m, &format!("{ctx} block::decompress_into dst {m}"), |d| {
                            simdlz::block::decompress_into(b, d)
                        });
                    assert_eq!(r.is_ok(), m == n, "{ctx} block::decompress_into dst {m}");
                }
            }
        }
    }
}

#[test]
fn into_entries_never_write_outside_dst_on_mutants() {
    let cases = valid();
    let mut dec = Decompressor::new();
    let mut dd = DictDecompressor::new(&Dict::new(&[]).unwrap());
    for seed in seeds(600) {
        let mut r = Rng::new(seed ^ 0xCA4A);
        let k = r.below(cases.len() as u64) as usize;
        let (b, dict, e) = &cases[k];
        let m = mutate(&mut r, b);
        let n = if r.below(4) == 0 {
            r.range(1, MAX_BLOCK_SIZE)
        } else {
            e.len()
        };
        let ctx = format!("seed {seed} (case {k}, raw_len {n}); replay with SIMDLZ_SEED={seed}");
        dd.rebind(&Dict::new(dict).unwrap());
        let _ = into_checked(n, &format!("{ctx} DictDecompressor"), |d| {
            dd.decompress_block_into(&m, d)
        });
        let _ = dd
            .decompress_block_ref(&m, n)
            .map(|s| assert_eq!(s.len(), n, "{ctx}: ref length"));
        if dict.is_empty() {
            let _ = into_checked(n, &format!("{ctx} Decompressor"), |d| {
                dec.decompress_block_into(&m, d)
            });
            let _ = append_checked(n, &format!("{ctx} append"), |o| {
                dec.decompress_block_append(&m, n, o)
            });
        }
    }
}

#[test]
fn append_keeps_the_prefix_and_appends_exactly_raw_len() {
    let cases = valid();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            if !dict.is_empty() {
                continue;
            }
            let n = e.len();
            // Prefixes of several lengths and capacities: empty, tight, roomy.
            for (plen, extra_cap) in [(0usize, 0usize), (1, 0), (7, 3), (4096, 0), (100, 1 << 17)] {
                let prefix: Vec<u8> = (0..plen).map(|i| (i * 7 + 3) as u8).collect();
                let mut out = Vec::with_capacity(plen + extra_cap);
                out.extend_from_slice(&prefix);
                dec.decompress_block_append(b, n, &mut out)
                    .unwrap_or_else(|err| panic!("case {k} ({isa:?}) prefix {plen}: {err:?}"));
                assert_eq!(
                    out.len(),
                    plen + n,
                    "case {k}: out.len() must grow by exactly raw_len"
                );
                assert!(
                    out[..plen] == prefix[..],
                    "case {k}: bytes below the old out.len() changed"
                );
                assert!(out[plen..] == e[..], "case {k}: appended bytes");
                // Wrong raw_len: error, out unchanged.
                let before = out.clone();
                assert!(dec.decompress_block_append(b, n + 1, &mut out).is_err());
                assert!(out == before, "case {k}: append changed out on error");
            }
        }
    }
}

#[test]
fn ref_lends_exactly_raw_len_until_the_next_call() {
    let cases = valid();
    for isa in isas() {
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            dd.rebind(&Dict::new(dict).unwrap());
            let s = dd
                .decompress_block_ref(b, e.len())
                .unwrap_or_else(|err| panic!("case {k} ({isa:?}): {err:?}"));
            assert_eq!(s.len(), e.len());
            assert!(s == &e[..]);
            assert!(dd.decompress_block_ref(b, e.len() + 1).is_err());
        }
    }
}

#[test]
fn compress_entries_respect_dst() {
    let ed = EncoderDict::new(&dict_bytes("synth64k"), Level::Default).unwrap();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        for kind in KINDS {
            for n in [1usize, 2, 33, 4096, 65_536] {
                let src = gen(kind, 41, n);
                for dict in [None, Some(&ed)] {
                    let ctx = format!("{kind}-{n} dict {} ({isa:?})", dict.is_some());
                    // encode_all: canaries on every dst, exact dst works, one byte short is
                    // OutputTooSmall, append keeps its prefix.
                    let b = encode_all(&mut c, &src, dict, &ctx);
                    // Any dst shorter than the block: OutputTooSmall, canaries intact.
                    for m in [0usize, 1, 8, b.len() / 2, b.len() - 1] {
                        let r = into_checked(m, &format!("{ctx} dst {m}"), |d| {
                            c.compress_block_into(&src, dict, d).map(|_| ())
                        });
                        assert_eq!(r.err(), Some(Error::OutputTooSmall), "{ctx} dst {m}");
                    }
                    // A dst larger than max_compressed_len: same bytes.
                    let big = simdlz::max_compressed_len(n) + 1000;
                    let mut k = 0;
                    let r = into_checked(big, &format!("{ctx} big dst"), |d| {
                        k = c.compress_block_into(&src, dict, d)?;
                        Ok(())
                    })
                    .unwrap();
                    assert!(r[..k] == b[..], "{ctx}: a larger dst changed the bytes");
                }
            }
        }
    }
}

#[test]
fn max_compressed_len_covers_every_block() {
    let mut last = 0;
    for n in 1..=MAX_BLOCK_SIZE {
        let m = simdlz::max_compressed_len(n);
        assert!(
            m >= n + 8,
            "max_compressed_len({n}) = {m} < raw_len + 8 (FORMAT §1.3)"
        );
        assert!(m >= last, "max_compressed_len is not monotonic at {n}");
        last = m;
    }
}
