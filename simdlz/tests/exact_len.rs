//! G3 (DESIGN.md §3): exact-length decode. `&mut [u8]` entries never write outside `dst`
//! (canary bytes on both sides, on success, on error and on mutants); `append` never touches
//! bytes below `out.len()`, grows `out.len()` by exactly `raw_len` on success and by nothing on
//! error; `ref` lends exactly `raw_len` bytes. The encode entries get the same canaries.
//!
//! Read bounds: every decode entry reads only `src` (and the dictionary).
//! The sentinel harness places each block at the start of a buffer followed by sentinel bytes,
//! twice with two different sentinels, and requires every result and every `dst` (on `Ok` and
//! on `Err`) to be the same: a decoder that reads past the end of `src` copies sentinel bytes
//! into `dst`. Two known over-read blocks are pinned with a 0xEE sentinel and a count of 0xEE bytes.
//!
//! `max_compressed_len` is the true bound `raw_len + 2`, and a `dst` of exactly that size
//! always works.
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
use common::format::{model_decode, plan, MErr};
use common::hostile::{self, batch_then_long_literal, repro_a, repro_a_rle, repro_b};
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
                if m == 0 || m > MAX_BLOCK_SIZE + 1 {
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
/// result or `dst` depends on the bytes after `src` (sentinel harness).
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

/// Random blocks of the overrun shape (literal lengths past `n_lit` inside a batch, then long
/// literal copies): no result or `dst` depends on the bytes after `src`, on every entry and ISA.
#[test]
fn overrun_blocks_never_read_past_src() {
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

// ------------------------------------------------------------------ over-read repros

const EE: u8 = 0xEE;

/// Decodes `block` (followed by 8 KiB or more of 0xEE in the same buffer) with every entry on
/// every ISA and checks: `Err(Corrupt)` (the class FORMAT §1.6 names for a literal copy past
/// `n_lit`), and not one 0xEE byte in any `dst`. `prefill` first decodes, on the same contexts,
/// a valid block of 65,536 RLE literal bytes of 0xEE, so the RLE literal scratch holds 0xEE past
/// whatever the hostile block writes: an over-read of the scratch shows up in `dst` too.
fn assert_no_sentinel(name: &str, block: &[u8], raw_len: usize, prefill: bool) {
    assert!(
        !block.contains(&EE),
        "{name}: test construction: the block must not contain the sentinel byte"
    );
    assert_eq!(
        model_decode(block, &[], raw_len).err(),
        Some(MErr::Corrupt),
        "{name}: test construction: the FORMAT model must reject the block as corrupt"
    );
    let buf = placed(block, EE);
    let src = &buf[..block.len()];
    let (pre, pre_out) = plan(&[], &[], &vec![EE; MAX_BLOCK_SIZE], None, true);
    let pre = pre.assemble();
    let small = Dict::new(&dict_bytes("small")).unwrap();
    // The bytes of a slice entry's dst scanned for 0xEE: all of it (padding included: unspecified
    // bytes still may not come from past the end of src), except that after `prefill` the RLE
    // scratch legitimately holds stale 0xEE, which the padding may show; then dst[..raw_len].
    let scanned = |d: Vec<u8>| if prefill { d[..raw_len].to_vec() } else { d };
    let mut failures = Vec::new();
    let mut check = |what: String, r: Result<(), Error>, dst: Option<Vec<u8>>| {
        let ee = dst
            .as_ref()
            .map_or(0, |d| d.iter().filter(|&&b| b == EE).count());
        if ee != 0 {
            failures.push(format!(
                "{what}: {ee} sentinel bytes (0x{EE:02X}) in dst, result {r:?} (read past the \
                 end of src or of the RLE literals)"
            ));
        } else if r != Err(Error::Corrupt) {
            failures.push(format!("{what}: {r:?}, expected Err(Corrupt)"));
        }
    };
    for isa in isas() {
        let mut dec = Decompressor::with_isa(isa).unwrap();
        let mut dd = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
        let mut dds = DictDecompressor::with_isa(&small, isa).unwrap();
        if prefill {
            let mut tmp = vec![0u8; MAX_BLOCK_SIZE];
            let m = MAX_BLOCK_SIZE;
            assert_eq!(dec.decompress_block_into(&pre, m, &mut tmp), Ok(m));
            assert_eq!(dd.decompress_block_into(&pre, m, &mut tmp), Ok(m));
            assert_eq!(dds.decompress_block_into(&pre, m, &mut tmp), Ok(m));
            assert!(tmp == pre_out);
        }
        let ctx = |e: &str| format!("{name} {isa:?} {e}");
        for size in DST_SIZES {
            let (r, d) = dec_into_sized(
                raw_len,
                size,
                &ctx("Decompressor::decompress_block_into"),
                |d| dec.decompress_block_into(src, raw_len, d),
            );
            check(
                ctx(&format!("Decompressor::decompress_block_into {size:?}")),
                r,
                Some(scanned(d)),
            );
            let (r, d) =
                dec_into_sized(raw_len, size, &ctx("DictDecompressor(empty)::into"), |d| {
                    dd.decompress_block_into(src, raw_len, d)
                });
            check(
                ctx(&format!("DictDecompressor(empty)::into {size:?}")),
                r,
                Some(scanned(d)),
            );
            let (r, d) =
                dec_into_sized(raw_len, size, &ctx("DictDecompressor(small)::into"), |d| {
                    dds.decompress_block_into(src, raw_len, d)
                });
            check(
                ctx(&format!("DictDecompressor(small)::into {size:?}")),
                r,
                Some(scanned(d)),
            );
        }
        let r = append_checked(raw_len, &ctx("append"), |o| {
            dec.decompress_block_append(src, raw_len, o)
        });
        check(
            ctx("Decompressor::decompress_block_append"),
            r.clone().map(|_| ()),
            r.ok(),
        );
        let r = dd.decompress_block_ref(src, raw_len).map(|s| s.to_vec());
        check(
            ctx("DictDecompressor(empty)::ref"),
            r.clone().map(|_| ()),
            r.ok(),
        );
        let r = dds.decompress_block_ref(src, raw_len).map(|s| s.to_vec());
        check(
            ctx("DictDecompressor(small)::ref"),
            r.clone().map(|_| ()),
            r.ok(),
        );
    }
    for size in DST_SIZES {
        let (r, d) = dec_into_sized(
            raw_len,
            size,
            &format!("{name} block::decompress_into"),
            |d| simdlz::block::decompress_into(src, raw_len, d),
        );
        check(
            format!("{name} block::decompress_into {size:?}"),
            r,
            Some(scanned(d)),
        );
    }
    let r = simdlz::block::decompress(src, raw_len);
    check(
        format!("{name} block::decompress"),
        r.clone().map(|_| ()),
        r.ok(),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Block A: without the literal bound the decode still fails with `Corrupt`, but leaves bytes
/// from past `src` in `dst`.
#[test]
fn r1_repro_a_exact_slice_reads_past_src() {
    let (b, n) = repro_a();
    assert_no_sentinel("repro A", &b, n, false);
}

/// Repro B: a 60,000-byte literal copy from past the block (SIGSEGV when `src` ends a mapping;
/// here the block is followed by 72 KiB of sentinel bytes, so it shows as sentinel bytes).
#[test]
fn r1_repro_b_sixty_thousand_byte_over_read() {
    let (b, n) = repro_b();
    assert_no_sentinel("repro B", &b, n, false);
}

/// Sequences move the literal cursor past `n_lit`, then one asks for a long literal copy, near
/// the end of the output or not: it would come from past the end of `src` unless the literal total
/// is checked first, however many sequences the decoder takes at once.
#[test]
fn r1_batch_past_n_lit_then_long_literal() {
    for (lead, ll, n) in [
        (4usize, 3000usize, 4096usize),
        (4, 4000, 4096),
        (4, 60_000, 65_536),
        (4, 40, 300),
        (64, 3000, 4096),
        (256, 60_000, 65_536),
    ] {
        let b = batch_then_long_literal(lead, ll, false);
        let name = format!("{lead} sequences then ll {ll} (raw_len {n})");
        assert_no_sentinel(&name, &b, n, false);
    }
}

/// RLE-literal variants: the literals live in the context's RLE scratch (`n_lit` + 32 readable
/// bytes); an over-read of it would copy the 0xEE left there by a previous block.
#[test]
fn r1_rle_literal_variants() {
    for (ll, n) in [(3000usize, 4096usize), (4000, 4096), (60_000, 65_536)] {
        let b = batch_then_long_literal(4, ll, true);
        assert_no_sentinel(
            &format!("RLE batch then ll {ll} (raw_len {n})"),
            &b,
            n,
            true,
        );
    }
    for (extra, n) in [(3985usize, 4096usize), (59_985, 65_536), (200, 1000)] {
        let b = repro_a_rle(extra);
        assert_no_sentinel(
            &format!("RLE repro A, extra {extra} (raw_len {n})"),
            &b,
            n,
            true,
        );
    }
    // And the raw repros after an RLE block on the same contexts.
    let (b, n) = repro_a();
    assert_no_sentinel("repro A after an RLE block", &b, n, true);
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

#[test]
fn max_compressed_len_covers_every_block() {
    let mut last = 0;
    for n in 1..=MAX_BLOCK_SIZE {
        let m = simdlz::max_compressed_len(n);
        assert!(m >= n + 2, "max_compressed_len({n}) = {m} < raw_len + 2");
        assert!(m >= last, "max_compressed_len is not monotonic at {n}");
        last = m;
    }
}

// ------------------------------------------------------------------ max_compressed_len

/// `max_compressed_len` is usable in constants (it stays a `const fn`).
const MCL_4096: usize = simdlz::max_compressed_len(4096);

/// `max_compressed_len(n)` is the true bound `n + 2` (a raw block), saturating, monotonic.
#[test]
fn max_compressed_len_is_the_true_bound() {
    assert_eq!(MCL_4096, 4096 + 2, "max_compressed_len(4096) in a const");
    let mut wrong = Vec::new();
    for n in 0..=MAX_BLOCK_SIZE + 16 {
        let m = simdlz::max_compressed_len(n);
        if m != n + 2 {
            wrong.push((n, m));
        }
    }
    assert!(
        wrong.is_empty(),
        "max_compressed_len(n) must be n + 2 (the encoder's working room is not part of the \
         public bound); {} sizes differ, first (n, value): {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(4)]
    );
    for n in [usize::MAX, usize::MAX - 1, usize::MAX - 2] {
        assert_eq!(
            simdlz::max_compressed_len(n),
            usize::MAX,
            "saturates at {n}"
        );
    }
    assert_eq!(simdlz::max_compressed_len(usize::MAX - 3), usize::MAX - 1);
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
/// writes nothing outside `dst` and gives the bytes of a roomy `dst`. Incompressible, RLE-heavy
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
                    assert!(k <= n + 2, "{ctx}: block of {k} bytes");
                    let mut big = Vec::new();
                    c.compress_block_append(&src, dict, &mut big).unwrap();
                    assert!(got[..k] == big[..], "{ctx}: bytes differ from a roomy dst");
                }
            }
        }
    }
}
