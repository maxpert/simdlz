//! DESIGN.md §6 alignment rule at the largest block size, with blocks FORMAT.md §1.1 accepts.
//!
//! Added by the S1 implementer next to the frozen `alignment.rs`, whose 65,536-byte case builds
//! an all-literal sequence block of 65,588 bytes: longer than the 65,544 bytes a decoder must
//! accept (FORMAT §1.1; D2 vector `block-65588-bytes` expects `InputTooLarge` for that shape).
//! Here the 65,536-byte blocks are raw blocks and encoder output.

mod common;

use common::format::{op, plan, raw_block};
use common::inputs::gen;
use simdlz::{Compressor, Dict, DictDecompressor, EncoderDict, Level};

fn phase(p: *const u8) -> usize {
    p as usize % 64
}

#[test]
fn block_start_is_32_mod_64_at_65536_bytes() {
    for isa in common::api::isas() {
        for dl in [0usize, 1, 33, 63, 64, 65, 4095, 65_534, 65_535] {
            let dict = gen("text", dl as u64, dl);
            let d = Dict::new(&dict).unwrap();
            let ed = EncoderDict::new(&dict, Level::Default).unwrap();
            let mut dd = DictDecompressor::with_isa(&d, isa).unwrap();
            let mut c = Compressor::with_isa(isa).unwrap();
            for n in [65_536usize, 65_535, 1] {
                let data = gen("json", n as u64, n);
                let mut enc = Vec::new();
                c.compress_block_append(&data, Some(&ed), &mut enc).unwrap();
                for block in [raw_block(&data), enc] {
                    let s = dd
                        .decompress_block_ref(&block, n)
                        .unwrap_or_else(|e| panic!("dict {dl}, {n} B ({isa:?}): {e:?}"));
                    assert_eq!(s, &data[..]);
                    assert_eq!(phase(s.as_ptr()), 32, "dict {dl}, raw_len {n} ({isa:?})");
                }
            }
        }
    }
}

#[test]
fn placement_after_rebind_and_growth_at_65536_bytes() {
    let mut dd = DictDecompressor::new(&Dict::new(&gen("text", 1, 10)).unwrap());
    dd.reserve(4096).unwrap();
    for (i, dl) in [10usize, 65_535, 0, 333, 64, 63, 65_535, 1]
        .into_iter()
        .enumerate()
    {
        let dict = gen("text", 100 + i as u64, dl);
        dd.rebind(&Dict::new(&dict).unwrap());
        for n in [1usize, 4096, 65_536, 17] {
            let (block, raw) = if dl > 0 && n < 65_536 {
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
                .decompress_block_ref(&block, raw)
                .unwrap_or_else(|e| panic!("step {i} dict {dl} raw_len {n}: {e:?}"));
            assert_eq!(phase(s.as_ptr()), 32, "step {i} dict {dl} raw_len {n}");
        }
    }
}
