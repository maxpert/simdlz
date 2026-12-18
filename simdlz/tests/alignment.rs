//! DESIGN.md §6 "Alignment requirement (S1, binding)": a decoder's `[dict | block | slack]`
//! buffer places the block start at 32 mod 64, whatever the dictionary length, so a 32-byte
//! copy that straddles the dictionary/block boundary never crosses a cache line.
//!
//! Observable through the public API: `DictDecompressor::decompress_block_ref` lends the block
//! in place, so its pointer is the block start. (`decompress_block_into` and `Decompressor` keep
//! their buffer private; their placement is left to the implementer and review.)

mod common;

use common::format::{op, plan, raw_block};
use common::inputs::gen;
use simdlz::{Dict, DictDecompressor};

fn phase(p: *const u8) -> usize {
    p as usize % 64
}

#[test]
fn ref_block_start_is_32_mod_64_for_every_dictionary_length() {
    for isa in common::api::isas() {
        for dl in [
            0usize, 1, 5, 31, 32, 33, 63, 64, 65, 1000, 4095, 65_534, 65_535,
        ] {
            let dict = gen("text", dl as u64, dl);
            let d = Dict::new(&dict).unwrap();
            let mut dd = DictDecompressor::with_isa(&d, isa).unwrap();
            for n in [1usize, 100, 4096, 65_536] {
                let data = gen("json", n as u64, n);
                // All literals while the block fits; at 65,536 an all-literal sequence block
                // is 65,588 bytes, over the 65,544-byte limit (FORMAT §1.1), so the last 64
                // bytes become one offset-1 match: 65,524 bytes.
                let (seq, seq_out) = if n < 65_536 {
                    plan(&[], &[], &data, Some(true), false)
                } else {
                    plan(&[], &[op(&data[..n - 64], 1, 64)], &[], Some(true), false)
                };
                let seq = seq.assemble();
                assert!(
                    seq.len() <= 65_544,
                    "test bug: {n} B block is {} B",
                    seq.len()
                );
                for (block, want) in [(raw_block(&data), &data), (seq, &seq_out)] {
                    let s = dd
                        .decompress_block_ref(&block, n)
                        .unwrap_or_else(|e| panic!("dict {dl}, {n} B ({isa:?}): {e:?}"));
                    assert_eq!(s, &want[..]);
                    assert_eq!(
                        phase(s.as_ptr()),
                        32,
                        "dict {dl}, raw_len {n} ({isa:?}): block start at {} mod 64",
                        phase(s.as_ptr())
                    );
                }
            }
        }
    }
}

#[test]
fn placement_holds_after_rebind_reserve_and_growth() {
    let mut dd = DictDecompressor::new(&Dict::new(&gen("text", 1, 10)).unwrap());
    dd.reserve(4096).unwrap();
    for (i, dl) in [10usize, 65_535, 0, 333, 64, 63, 65_535, 1]
        .into_iter()
        .enumerate()
    {
        let dict = gen("text", 100 + i as u64, dl);
        dd.rebind(&Dict::new(&dict).unwrap());
        for n in [1usize, 4096, 65_536, 17] {
            // A match into the dictionary when there is one. At 65,536 the random tail would
            // make a 65,583-byte block, over the 65,544-byte limit (FORMAT §1.1), so its last
            // 64 bytes become one offset-1 match: 65,519 bytes.
            let block = if dl > 0 && n < 65_536 {
                let (p, _) = plan(
                    &dict,
                    &[op(b"ab", 2 + dl, 5)],
                    &gen("random", 5, n.saturating_sub(7)),
                    None,
                    false,
                );
                (p.assemble(), n.max(7))
            } else if dl > 0 {
                let (p, _) = plan(
                    &dict,
                    &[
                        op(b"ab", 2 + dl, 5),
                        op(&gen("random", 5, n - 7 - 64), 1, 64),
                    ],
                    &[],
                    None,
                    false,
                );
                (p.assemble(), n)
            } else {
                (raw_block(&gen("random", 5, n)), n)
            };
            assert!(
                block.0.len() <= 65_544,
                "test bug: step {i} dict {dl} raw_len {n}: block is {} B",
                block.0.len()
            );
            let s = dd
                .decompress_block_ref(&block.0, block.1)
                .unwrap_or_else(|e| panic!("step {i} dict {dl} raw_len {n}: {e:?}"));
            assert_eq!(
                phase(s.as_ptr()),
                32,
                "step {i} dict {dl} raw_len {n}: block start at {} mod 64",
                phase(s.as_ptr())
            );
        }
    }
}
