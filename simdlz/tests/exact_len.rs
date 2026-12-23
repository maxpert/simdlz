//! G3 (DESIGN.md §3): exact-length decode. `&mut [u8]` entries never write outside `dst`
//! (canary bytes on both sides, on success, on error and on mutants); `append` never touches
//! bytes below `out.len()`, grows `out.len()` by exactly `raw_len` on success and by nothing on
//! error; `ref` lends exactly `raw_len` bytes. The encode entries get the same canaries.
//!
//! Read bounds: every decode entry reads only `src` (and the dictionary).
//! The sentinel harness places each block between sentinel bytes, twice with two different
//! sentinels, and requires every result and every `dst` (on `Ok` and on `Err`) to be the same: a
//! decoder that reads outside `src` copies sentinel bytes into `dst`. Blocks that ask for many
//! more literals than they have are pinned with a 0xEE sentinel and a count of 0xEE bytes.
//!
//! `max_compressed_len` is the true bound `raw_len`, and a `dst` of exactly that size always
//! works.
//!
//! Buffer-size API: the slice decode entries take `raw_len` and any `dst.len() >= raw_len`
//! (exact, between, and `decompressed_buffer_len(raw_len)`); every check above runs on all three
//! capacities (the harness in `common/api.rs`). `buffer_len.rs` has the size functions.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 600), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{
    append_checked, dec_into_sized, encode_all, into_checked, isas, mutate, placed, seeds,
    SentinelDecoders, DST_SIZES,
};
use common::format::model_decode;
use common::hostile;
use common::inputs::{gen, Rng, KINDS};
use common::vectors::{self, dict_bytes, Expect};
use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, MAX_BLOCK_SIZE,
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
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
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

/// The slice entries decode exactly `raw_len` bytes: the right `raw_len` with any `dst` of at
/// least `raw_len` bytes (exact, between, `decompressed_buffer_len`) gives `Ok(raw_len)` and the
/// bytes in `dst[..raw_len]`; a `raw_len` one more or one less (or 64 off) is an error, at every
/// capacity; canaries outside `dst` intact throughout.
#[test]
fn into_entries_decode_exactly_raw_len() {
    let cases = valid();
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        for (k, (b, dict, e)) in cases.iter().enumerate() {
            let n = e.len();
            dd.rebind(&Dict::new(dict).unwrap());
            let ctx = format!("case {k} ({isa:?}, {n} B)");
            for m in [n, n + 1, n.saturating_sub(1), n + 64, n.saturating_sub(64)] {
                // As many bytes as the block has: then it is a valid raw block.
                if m == 0 || m > MAX_BLOCK_SIZE + 1 || (m != n && m == b.len()) {
                    continue;
                }
                for size in DST_SIZES {
                    let r = dec_into_sized(
                        m,
                        size,
                        &format!("{ctx} DictDecompressor raw_len {m}"),
                        |d| dd.decompress_block_into(b, m, d),
                    );
                    let r = r.0.map(|()| r.1[..m].to_vec());
                    if m == n {
                        assert_eq!(r.as_deref(), Ok(&e[..]), "{ctx} {size:?}");
                    } else {
                        assert!(
                            r.is_err(),
                            "{ctx}: decoded with raw_len {m} into a {size:?} dst, block has {n}"
                        );
                    }
                    if dict.is_empty() {
                        let r = dec_into_sized(
                            m,
                            size,
                            &format!("{ctx} Decompressor raw_len {m}"),
                            |d| dec.decompress_block_into(b, m, d),
                        );
                        let r = r.0.map(|()| r.1[..m].to_vec());
                        assert_eq!(r.is_ok(), m == n, "{ctx} Decompressor raw_len {m} {size:?}");
                        if m == n {
                            assert_eq!(r.as_deref(), Ok(&e[..]), "{ctx} Decompressor {size:?}");
                        }
                        let r = dec_into_sized(
                            m,
                            size,
                            &format!("{ctx} block::decompress_into raw_len {m}"),
                            |d| simdlz::block::decompress_into(b, m, d),
                        );
                        assert_eq!(
                            r.0.is_ok(),
                            m == n,
                            "{ctx} block::decompress_into raw_len {m} {size:?}"
                        );
                    }
                }
            }
        }
    }
}

/// Mutants of valid blocks into every decode entry on every ISA: canaries intact (G3), and no
/// result or `dst` depends on the bytes around `src` (sentinel harness).
#[test]
fn into_entries_never_write_outside_dst_on_mutants() {
    let cases = valid();
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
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
        for d in ds.iter_mut() {
            let ctx = format!(
                "seed {seed} (case {k}, raw_len {n}, {:?}); replay with SIMDLZ_SEED={seed}",
                d.isa
            );
            d.run(&m, dict, n, false, &ctx);
        }
    }
}

/// Random blocks of the overrun shape (ops that ask for more literals and offsets than there
/// are): no result or `dst` depends on the bytes around `src`, on every entry and ISA.
#[test]
fn overrun_blocks_never_read_outside_src() {
    let dicts = [dict_bytes("none"), dict_bytes("small")];
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for seed in seeds(600) {
        let mut r = Rng::new(seed ^ 0x0BE5);
        let (b, n) = hostile::overrun(&mut r);
        let dict = &dicts[r.below(2) as usize];
        for d in ds.iter_mut() {
            let ctx = format!(
                "seed {seed} (overrun block of {} B, raw_len {n}, dict {} B, {:?}); replay with \
                 SIMDLZ_SEED={seed}",
                b.len(),
                dict.len(),
                d.isa
            );
            d.run(&b, dict, n, false, &ctx);
        }
    }
}

// ------------------------------------------------------------------ over-reads

const EE: u8 = 0xEE;

/// Ops of 48 literals each in a block that has 0, 1 or 100 literals, up to 65,520 bytes more than
/// it has: an error from every entry on every ISA, and not one of the 0xEE bytes behind the block
/// in any `dst`, padding included.
#[test]
fn missing_literals_are_not_read_from_behind_the_block() {
    let small = Dict::new(&dict_bytes("small")).unwrap();
    let mut failures = Vec::new();
    for (n_ops, n_lit, n) in [
        (4usize, 0usize, 192usize),
        (5, 100, 300),
        (85, 1, 4096),
        (85, 100, 4096),
        (86, 0, 5000),
        (1365, 0, 65_536),
        (1365, 100, 65_536),
    ] {
        let block = hostile::long_literals(n_ops, n_lit);
        assert!(!block.contains(&EE) && model_decode(&block, &[], n).is_err());
        let (buf, at) = placed(&block, EE);
        let src = &buf[at];
        let mut check = |what: String, r: Result<(), Error>, dst: &[u8]| {
            let ee = dst.iter().filter(|&&b| b == EE).count();
            if ee != 0 || r.is_ok() {
                failures.push(format!(
                    "{n_ops} ops, {n_lit} literals, raw_len {n}, {what}: {r:?}, {ee} bytes from \
                     behind the block in dst"
                ));
            }
        };
        for isa in isas() {
            let mut dec = Decompressor::with_isa(isa).unwrap();
            let mut dd = DictDecompressor::with_isa(&small, isa).unwrap();
            for size in DST_SIZES {
                let ctx = format!("Decompressor {isa:?} {size:?}");
                let (r, d) =
                    dec_into_sized(n, size, &ctx, |d| dec.decompress_block_into(src, n, d));
                check(ctx, r, &d);
                let ctx = format!("DictDecompressor {isa:?} {size:?}");
                let (r, d) = dec_into_sized(n, size, &ctx, |d| dd.decompress_block_into(src, n, d));
                check(ctx, r, &d);
            }
            let ctx = format!("append {isa:?}");
            let r = append_checked(n, &ctx, |o| dec.decompress_block_append(src, n, o));
            check(ctx, r.map(|_| ()), &[]);
            let r = dd.decompress_block_ref(src, n).map(|_| ());
            check(format!("ref {isa:?}"), r, &[]);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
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
                        if m >= b.len() {
                            continue;
                        }
                        let r = into_checked(m, &format!("{ctx} dst {m}"), |d| {
                            c.compress_block_into(&src, dict, d).map(|_| ())
                        });
                        assert_eq!(r.err(), Some(Error::OutputTooSmall), "{ctx} dst {m}");
                    }
                    // A dst larger than max_compressed_len (and than compressed_buffer_len): same
                    // bytes.
                    let big = simdlz::compressed_buffer_len(n) + 1000;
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

// ------------------------------------------------------------------ max_compressed_len

/// `max_compressed_len` is usable in constants (it stays a `const fn`).
const MCL_4096: usize = simdlz::max_compressed_len(4096);

/// `max_compressed_len(n)` is the true bound: the `n` bytes of a raw block.
#[test]
fn max_compressed_len_is_the_true_bound() {
    assert_eq!(MCL_4096, 4096, "max_compressed_len(4096) in a const");
    for n in (0..=MAX_BLOCK_SIZE + 16).chain([usize::MAX - 1, usize::MAX]) {
        assert_eq!(simdlz::max_compressed_len(n), n);
    }
}

/// The sizes of the bound sweep: every size to 1,100, then a stride of primes to 65,536, and the
/// edges near the top.
fn r4_sizes() -> Vec<usize> {
    let mut v: Vec<usize> = (1..=1100).collect();
    let mut n = 1100;
    while n < MAX_BLOCK_SIZE {
        n += 997;
        v.push(n.min(MAX_BLOCK_SIZE));
    }
    v.extend((MAX_BLOCK_SIZE - 40)..=MAX_BLOCK_SIZE);
    for k in [2048usize, 4096, 8192, 16_384, 32_768] {
        v.extend([k - 1, k, k + 1]);
    }
    v.sort();
    v.dedup();
    v
}

/// `compress_block_into` with `dst.len() == max_compressed_len(n)` succeeds for every input,
/// writes nothing outside `dst` and gives the bytes of a roomy `dst`. Incompressible, repetitive
/// and mixed inputs, with and without a dictionary, on every ISA.
#[test]
fn compress_into_a_dst_of_max_compressed_len_always_succeeds() {
    let ed = EncoderDict::new(&dict_bytes("synth64k")).unwrap();
    let sizes = r4_sizes();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        for (i, &n) in sizes.iter().enumerate() {
            for kind in ["random", "runs", "mixed", "zero"] {
                // Dense small sizes: one kind per size, rotating; the sparse large ones: all.
                if n <= 1100 && ["random", "runs", "mixed", "zero"][i % 4] != kind {
                    continue;
                }
                let src = gen(kind, n as u64, n);
                for dict in [None, Some(&ed)] {
                    if dict.is_some() && n <= 1100 && i % 8 != 0 {
                        continue;
                    }
                    let m = simdlz::max_compressed_len(n);
                    let ctx = format!("{kind}-{n} dict {} ({isa:?}), dst {m}", dict.is_some());
                    let mut k = 0;
                    let got = into_checked(m, &ctx, |d| {
                        k = c.compress_block_into(&src, dict, d)?;
                        Ok(())
                    })
                    .unwrap_or_else(|e| {
                        panic!("{ctx}: compress_block_into with dst = max_compressed_len: {e:?}")
                    });
                    assert!(k <= n, "{ctx}: block of {k} bytes");
                    let mut big = Vec::new();
                    c.compress_block_append(&src, dict, &mut big).unwrap();
                    assert!(got[..k] == big[..], "{ctx}: bytes differ from a roomy dst");
                }
            }
        }
    }
}
