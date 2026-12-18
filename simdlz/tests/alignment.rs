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
                for block in [raw_block(&data), {
                    let (p, _) = plan(&[], &[], &data, Some(true), false);
                    p.assemble()
                }] {
                    let s = dd
                        .decompress_block_ref(&block, n)
                        .unwrap_or_else(|e| panic!("dict {dl}, {n} B ({isa:?}): {e:?}"));
                    assert_eq!(s, &data[..]);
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
            // A match into the dictionary when there is one.
            let block = if dl > 0 {
                let (p, _) = plan(
                    &dict,
                    &[op(b"ab", 2 + dl, 5)],
                    &gen("random", 5, n.saturating_sub(7)),
                    None,
                    false,
                );
                (p.assemble(), n.max(7))
            } else {
                (raw_block(&gen("random", 5, n)), n)
            };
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
