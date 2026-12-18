//! Which path a slice decode takes (`decompress_block_into` on both contexts). Only speed tells
//! the paths apart from outside, so these tests read the hidden probe
//! `__internal::{decompress_block_into_traced, dict_decompress_block_into_traced}`, which runs
//! the public entry's code and also returns the path it took:
//! - no dictionary, `dst.len() >= decompressed_buffer_len(n)`: `PaddedDirect`;
//! - no dictionary, `n <= dst.len() < decompressed_buffer_len(n)`: `Exact`;
//! - a non-empty dictionary, any `dst.len() >= n`: `DictCopy`;
//! - a `DictDecompressor` bound to an empty dictionary takes the `Decompressor` paths.
//!
//! Every call also checks the decoded bytes and that the probe agrees with the public entry.
//! Built only with the hidden API:
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test decode_path

#![cfg(simdlz_internal)]

mod common;

use common::api::{encode_all, isas};
use common::format::plan;
use common::inputs::{gen, Rng};
use common::vectors::{dict_bytes, random_program};
use simdlz::__internal::{
    decompress_block_into_traced, dict_decompress_block_into_traced, DecodePath,
};
use simdlz::{
    decompressed_buffer_len, Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Isa,
};

/// Valid sequence blocks with their dictionary and decoded bytes: encoder output (text, runs) at
/// several sizes, and hand-built blocks with u8 and u16 offsets. `with_dict`: blocks against a
/// 100-byte dictionary instead of none.
fn blocks(with_dict: bool) -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let dict = if with_dict {
        dict_bytes("small")
    } else {
        vec![]
    };
    let ed = EncoderDict::new(&dict).unwrap();
    let mut c = Compressor::new();
    let mut v = Vec::new();
    for kind in ["text", "runs"] {
        for n in [1usize, 31, 300, 4096, 65_536] {
            let src = gen(kind, 7, n);
            let b = encode_all(&mut c, &src, with_dict.then_some(&ed), "blocks()");
            v.push((b, dict.clone(), src));
        }
    }
    let mut r = Rng::new(0xDEC0_DE9A);
    for (n, off8) in [
        (40usize, Some(true)),
        (1000, Some(true)),
        (5000, Some(false)),
    ] {
        let (ops, tail) = random_program(&mut r, dict.len(), n);
        let ops: Vec<_> = if off8 == Some(true) {
            ops.into_iter().filter(|o| o.off <= 256).collect()
        } else {
            ops
        };
        // Filtering keeps the program valid: an op's offset only depends on what precedes it,
        // and dropping ops shortens the output, so recheck reach and drop any that no longer fit.
        let mut kept = Vec::new();
        let mut d = 0usize;
        for o in ops {
            if o.off <= d + o.lits.len() + dict.len() {
                d += o.lits.len() + o.ml;
                kept.push(o);
            }
        }
        let (p, e) = plan(&dict, &kept, &tail, off8, false);
        v.push((p.assemble(), dict.clone(), e));
    }
    v
}

/// The `dst` lengths of a block of `n` bytes that take each no-dictionary path.
fn padded_caps(n: usize) -> Vec<usize> {
    let p = decompressed_buffer_len(n);
    vec![p, p + 1, p + 4096]
}
fn exact_caps(n: usize) -> Vec<usize> {
    let p = decompressed_buffer_len(n);
    let mut v = vec![n, n + 1, p - 2, p - 1];
    v.retain(|&c| c >= n && c < p);
    v.sort();
    v.dedup();
    v
}

/// Runs the public entry, then the probe, on fresh `dst`s of `cap` bytes; checks both decode
/// `e`; returns the probe's path.
fn traced(
    ctx: &str,
    cap: usize,
    e: &[u8],
    public: impl FnOnce(&mut [u8]) -> Result<usize, simdlz::Error>,
    probe: impl FnOnce(&mut [u8]) -> Result<(usize, DecodePath), simdlz::Error>,
) -> DecodePath {
    let n = e.len();
    let mut a = vec![0x5Au8; cap];
    assert_eq!(public(&mut a), Ok(n), "{ctx}: public entry");
    assert!(a[..n] == *e, "{ctx}: public entry bytes differ");
    let mut b = vec![0x5Au8; cap];
    let (k, path) = probe(&mut b).unwrap_or_else(|err| panic!("{ctx}: probe: {err:?}"));
    assert_eq!(k, n, "{ctx}: probe returned Ok({k}), not raw_len {n}");
    assert!(b[..n] == *e, "{ctx}: probe bytes differ");
    path
}

fn dec_path(dec: &mut Decompressor, b: &[u8], e: &[u8], cap: usize, ctx: &str) -> DecodePath {
    let n = e.len();
    let r = {
        let mut a = vec![0x5Au8; cap];
        dec.decompress_block_into(b, n, &mut a).map(|k| (k, a))
    };
    traced(
        ctx,
        cap,
        e,
        |o| {
            let (k, a) = r?;
            o.copy_from_slice(&a);
            Ok(k)
        },
        |o| decompress_block_into_traced(dec, b, n, o),
    )
}

fn dict_path(dd: &mut DictDecompressor, b: &[u8], e: &[u8], cap: usize, ctx: &str) -> DecodePath {
    let n = e.len();
    let r = {
        let mut a = vec![0x5Au8; cap];
        dd.decompress_block_into(b, n, &mut a).map(|k| (k, a))
    };
    traced(
        ctx,
        cap,
        e,
        |o| {
            let (k, a) = r?;
            o.copy_from_slice(&a);
            Ok(k)
        },
        |o| dict_decompress_block_into_traced(dd, b, n, o),
    )
}

fn ctxs() -> Vec<(Isa, Decompressor)> {
    isas()
        .into_iter()
        .map(|i| (i, Decompressor::with_isa(i).unwrap()))
        .collect()
}

#[test]
fn padded_dst_takes_the_padded_direct_path() {
    for (isa, mut dec) in ctxs() {
        for (k, (b, _, e)) in blocks(false).iter().enumerate() {
            for cap in padded_caps(e.len()) {
                let ctx = format!("{isa:?} block {k} ({} B), dst {cap}", e.len());
                assert_eq!(
                    dec_path(&mut dec, b, e, cap, &ctx),
                    DecodePath::PaddedDirect,
                    "{ctx}: dst >= decompressed_buffer_len(n) must decode straight into dst"
                );
            }
        }
    }
}

#[test]
fn dst_short_of_padded_takes_the_exact_path() {
    for (isa, mut dec) in ctxs() {
        for (k, (b, _, e)) in blocks(false).iter().enumerate() {
            for cap in exact_caps(e.len()) {
                let ctx = format!("{isa:?} block {k} ({} B), dst {cap}", e.len());
                assert_eq!(
                    dec_path(&mut dec, b, e, cap, &ctx),
                    DecodePath::Exact,
                    "{ctx}: n <= dst < decompressed_buffer_len(n) must take the exact path"
                );
            }
        }
    }
}

#[test]
fn a_dictionary_takes_the_dict_copy_path() {
    for isa in isas() {
        for (k, (b, dict, e)) in blocks(true).iter().enumerate() {
            let d = Dict::new(dict).unwrap();
            let n = e.len();
            let mut caps = exact_caps(n);
            caps.extend(padded_caps(n));
            let mut dd = DictDecompressor::with_isa(&d, isa).unwrap();
            let mut wd = Decompressor::with_isa(isa).unwrap().with_dict(&d);
            // Rebound from empty to the dictionary.
            let mut rb = DictDecompressor::with_isa(&Dict::new(&[]).unwrap(), isa).unwrap();
            rb.rebind(&d);
            for cap in caps {
                for (name, x) in [
                    ("DictDecompressor", &mut dd),
                    ("with_dict", &mut wd),
                    ("rebind(empty -> dict)", &mut rb),
                ] {
                    let ctx = format!("{isa:?} {name} block {k} ({n} B), dst {cap}");
                    assert_eq!(
                        dict_path(x, b, e, cap, &ctx),
                        DecodePath::DictCopy,
                        "{ctx}: a non-empty dictionary must decode behind it, then copy"
                    );
                }
            }
        }
    }
}

#[test]
fn an_empty_dictionary_takes_the_decompressor_paths() {
    let empty = Dict::new(&[]).unwrap();
    let other = Dict::new(&dict_bytes("small")).unwrap();
    for (isa, mut dec) in ctxs() {
        let mut dd = DictDecompressor::with_isa(&empty, isa).unwrap();
        let mut wd = Decompressor::with_isa(isa).unwrap().with_dict(&empty);
        // Rebound from a dictionary back to empty.
        let mut rb = DictDecompressor::with_isa(&other, isa).unwrap();
        rb.rebind(&empty);
        for (k, (b, _, e)) in blocks(false).iter().enumerate() {
            let n = e.len();
            let mut caps = exact_caps(n);
            caps.extend(padded_caps(n));
            for cap in caps {
                let base = format!("{isa:?} block {k} ({n} B), dst {cap}");
                let want = dec_path(&mut dec, b, e, cap, &format!("{base} Decompressor"));
                let expect = if cap >= decompressed_buffer_len(n) {
                    DecodePath::PaddedDirect
                } else {
                    DecodePath::Exact
                };
                assert_eq!(want, expect, "{base} Decompressor");
                for (name, x) in [
                    ("DictDecompressor(empty)", &mut dd),
                    ("with_dict(empty)", &mut wd),
                    ("rebind(dict -> empty)", &mut rb),
                ] {
                    let ctx = format!("{base} {name}");
                    assert_eq!(
                        dict_path(x, b, e, cap, &ctx),
                        want,
                        "{ctx}: an empty dictionary must take the Decompressor path"
                    );
                }
            }
        }
    }
}
