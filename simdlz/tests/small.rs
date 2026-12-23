//! Small round trips and wrong ops, on every instruction set. This file is made for Miri, which finds
//! reads of memory that was never written; `decompress_block_append` decodes into such memory. Under
//! Miri it runs fewer cases, and the scalar code on ARM:
//!
//! cargo +nightly miri test -p simdlz --test small
//! RUSTFLAGS="-C target-feature=+avx2,+bmi1,+bmi2,+lzcnt,+popcnt" cargo +nightly miri test \
//!     -p simdlz --test small --target x86_64-unknown-linux-gnu

mod common;

use common::api::{isas, merr};
use common::format::{lits, model_decode, op, plan, token, Parts, Shape};
use common::inputs::Rng;
use simdlz::{Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa};

/// What this CPU can run; under Miri the scalar code on ARM, and the others elsewhere.
fn levels() -> Vec<Isa> {
    let mut v = isas();
    if cfg!(miri) {
        v.retain(|&i| (i == Isa::Scalar) == cfg!(target_arch = "aarch64"));
    }
    v
}

/// Text that repeats itself at many distances, short ones included.
fn text(r: &mut Rng, n: usize) -> Vec<u8> {
    let mut v = Vec::new();
    while v.len() < n {
        let m = r.range(1, 40);
        if v.len() < 8 || r.below(3) == 0 {
            v.extend((0..m).map(|_| b'a' + r.below(26) as u8));
        } else {
            let off = if r.below(2) == 0 {
                r.range(1, v.len().min(40))
            } else {
                r.range(1, v.len())
            };
            for _ in 0..m {
                v.push(v[v.len() - off]);
            }
        }
    }
    v.truncate(n);
    v
}

/// Decodes `block` in every way, into memory that nothing has written, where the API allows that.
fn decode(isa: Isa, block: &[u8], dict: &[u8], n: usize) -> Result<Vec<u8>, Error> {
    let mut results = Vec::new();
    let mut d = DictDecompressor::with_isa(&Dict::new(dict).unwrap(), isa).unwrap();
    results.push(d.decompress_block_ref(block, n).map(<[u8]>::to_vec));
    if dict.is_empty() {
        let mut d = Decompressor::with_isa(isa).unwrap();
        // The first one is allocated by the call; the second has room that was never written.
        for mut out in [b"abc".to_vec(), Vec::with_capacity(n + 300)] {
            let before = out.clone();
            let r = d.decompress_block_append(block, n, &mut out);
            assert!(out.starts_with(&before));
            assert!(r.is_ok() || out == before);
            results.push(r.map(|()| out.split_off(before.len())));
        }
        for room in [0, 1, 300] {
            let mut out = vec![0xA5; n + room];
            let r = d.decompress_block_into(block, n, &mut out);
            results.push(r.map(|_| out[..n].to_vec()));
        }
    }
    let first = results.swap_remove(0);
    for r in results {
        assert_eq!(r, first, "{isa:?}: the entries differ");
    }
    first
}

#[test]
fn round_trips() {
    let sizes: &[usize] = if cfg!(miri) {
        &[1, 40, 300, 1100]
    } else {
        &[
            1, 2, 5, 16, 40, 63, 64, 65, 191, 192, 193, 300, 1024, 1100, 4096, 4097, 9000,
        ]
    };
    let mut r = Rng::new(7);
    let dict = text(&mut r, 700);
    let prepared = EncoderDict::new(&dict).unwrap();
    for isa in levels() {
        let mut c = Compressor::with_isa(isa).unwrap();
        for &n in sizes {
            // The second half of some inputs is from the dictionary.
            let mut data = text(&mut r, n);
            if n >= 300 {
                data[n / 2..n / 2 + 100].copy_from_slice(&dict[200..300]);
            }
            for with in [None, Some(&prepared)] {
                let mut block = Vec::new();
                c.compress_block_append(&data, with, &mut block).unwrap();
                let d = if with.is_some() { &dict[..] } else { &[] };
                assert_eq!(
                    model_decode(&block, d, n).as_ref(),
                    Ok(&data),
                    "{isa:?} {n}"
                );
                assert_eq!(decode(isa, &block, d, n).as_ref(), Ok(&data), "{isa:?} {n}");
            }
        }
    }
}

/// A repeated offset without one before it, and offsets less than the match or than anything that
/// was written: at the first match and at later ones, with few and with many ops behind it.
#[test]
fn wrong_ops() {
    let dictionary = [b'd'; 64];
    let modes = [(&[][..], true), (&[][..], false), (&dictionary[..], false)];
    let all = [(0, 9), (6, 40), (40, 0), (0, 40), (1, 40), (6, 0), (40, 3)];
    let places = if cfg!(miri) { &all[..3] } else { &all[..] };
    for isa in levels() {
        for (dict, narrow) in modes {
            for &(before, behind) in places {
                // 16 literals; ops of 9 bytes; the one to break, a match of 6 bytes.
                let mut ops = vec![lits(&[b'l'; 16])];
                ops.extend(vec![op(b"xyz", 6, 6); before]);
                ops.push(op(b"", 7, 6));
                ops.extend(vec![op(b"xyz", 6, 6); behind]);
                let (good, out) = plan(dict, &ops, &[b't'; 9], narrow);
                let decode = |p: &Parts| {
                    let block = p.assemble();
                    let model = model_decode(&block, dict, out.len()).map_err(merr);
                    let got = decode(isa, &block, dict, out.len());
                    assert_eq!(got, model, "{isa:?} {narrow} {before} {behind}: the model");
                    got
                };
                let ctx = format!("{isa:?} narrow {narrow}, {before} ops before, {behind} behind");
                assert_eq!(decode(&good).as_ref(), Ok(&out), "{ctx}");

                let reach = 16 + 9 * before + dict.len();
                for offset in [0, 1, 5, reach + 1, 4095] {
                    let mut p = good.clone();
                    p.offs[before] = offset as u16;
                    assert!(decode(&p).is_err(), "{ctx}, offset {offset}");
                }
                let mut p = good.clone();
                p.offs[before] = reach as u16;
                assert!(decode(&p).is_ok(), "{ctx}, offset {reach}");
                if before == 0 {
                    // The same match, with the last offset.
                    let mut p = good.clone();
                    p.offs.remove(0);
                    p.toks[1] = token(Shape {
                        ll: 0,
                        ml: 6,
                        rep: true,
                    })
                    .unwrap();
                    assert!(decode(&p).is_err(), "{ctx}, no last offset");
                }
            }
        }
    }
}
