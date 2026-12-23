//! `decompress_block_append` decodes into spare capacity that nothing has written. No byte of that
//! may get into the result, and a failed call must leave the `Vec` as it was. Under Miri, reading a
//! byte that was not written is an error, so there the spare capacity is left alone. Otherwise it
//! is filled with two different values, and a byte that was not written differs in one of them.
//!
//! cargo +nightly miri test -p simdlz --test uninit

mod common;

use common::api::isas;
use common::format::{lits, op, plan};
use common::inputs;
use simdlz::{Compressor, Decompressor, Isa};

/// What this CPU can run; under Miri the scalar code on ARM, and the others elsewhere.
fn levels() -> Vec<Isa> {
    let mut v = isas();
    if cfg!(miri) {
        v.retain(|&i| (i == Isa::Scalar) == cfg!(target_arch = "aarch64"));
    }
    v
}

const BEFORE: &[u8] = b"before";

/// Vectors that hold [`BEFORE`], with room for `n` more bytes and any that the decoder wants.
fn vectors(n: usize) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    let fills = [None, Some(0), Some(0xFF)];
    for fill in &fills[..if cfg!(miri) { 1 } else { 3 }] {
        let mut out = Vec::with_capacity(BEFORE.len() + n + 400);
        if let Some(x) = *fill {
            out.resize(out.capacity(), x);
            out.clear();
        }
        out.extend_from_slice(BEFORE);
        v.push(out);
    }
    v
}

fn check(d: &mut Decompressor, block: &[u8], want: &[u8], ctx: &str) {
    for mut out in vectors(want.len()) {
        let at = out.as_ptr();
        d.decompress_block_append(block, want.len(), &mut out)
            .unwrap();
        assert_eq!(out.as_ptr(), at, "{ctx}: moved, so not the prepared room");
        assert_eq!(out.split_at(BEFORE.len()), (BEFORE, want), "{ctx}");
        // The wrong length: the same block fails, after it has written most of its output.
        for n in [want.len() - 1, want.len() + 1] {
            let mut out = vectors(n).pop().unwrap();
            if block.len() != n && d.decompress_block_append(block, n, &mut out).is_err() {
                assert_eq!(out, BEFORE, "{ctx}: after an error");
            } else {
                assert!(block.len() == n, "{ctx}: length {n} accepted");
            }
        }
    }
}

/// Matches at offsets below 32, not longer than their offset, that end at every distance from the
/// end of the output that a copy can reach.
#[test]
fn short_offsets_at_every_place_near_the_end() {
    let offsets: &[(usize, usize)] = if cfg!(miri) {
        &[(5, 5), (17, 14), (31, 30)]
    } else {
        &[
            (5, 5),
            (6, 5),
            (7, 6),
            (15, 14),
            (16, 16),
            (17, 14),
            (24, 20),
            (31, 5),
            (31, 30),
        ]
    };
    for isa in levels() {
        let mut d = Decompressor::with_isa(isa).unwrap();
        for narrow in [true, false] {
            for &(offset, m) in offsets {
                for tail in 0..=50 {
                    let mut ops = vec![lits(b"0123456789abcdef")];
                    ops.extend(vec![op(b"", 16, 16); 4]);
                    ops.extend(vec![op(b"", offset, m); 5]);
                    let tail: Vec<u8> = (150..150 + tail).collect();
                    let (parts, want) = plan(&[], &ops, &tail, narrow);
                    let block = parts.assemble();
                    assert!(block.len() < want.len());
                    let ctx = format!("{isa:?} {narrow} {offset} {m} {}", tail.len());
                    check(&mut d, &block, &want, &ctx);
                }
            }
        }
    }
}

#[test]
fn round_trips() {
    let sizes: &[usize] = if cfg!(miri) {
        &[2, 50, 700]
    } else {
        &[2, 3, 50, 191, 192, 193, 700, 4096, 4097, 20_000, 65_536]
    };
    for isa in levels() {
        let mut c = Compressor::with_isa(isa).unwrap();
        let mut d = Decompressor::with_isa(isa).unwrap();
        for &n in sizes {
            // Random bytes give a raw block.
            for (kind, data) in [
                ("runs", inputs::runs(1, n)),
                ("text", inputs::text(2, n)),
                ("random", inputs::random(3, n)),
            ] {
                let mut block = Vec::new();
                c.compress_block_append(&data, None, &mut block).unwrap();
                check(&mut d, &block, &data, &format!("{isa:?} {kind} {n}"));
            }
        }
    }
}
