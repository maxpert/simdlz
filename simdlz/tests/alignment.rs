//! DESIGN.md §6 "Alignment": a decoder's `[dict | block | slack]`
//! buffer places the block start at 32 mod 64, whatever the dictionary length, so a 32-byte
//! copy that straddles the dictionary/block boundary never crosses a cache line. So does the buffer
//! of a `MultiDictDecompressor`, which has only the last bytes of the dictionary before the block.
//!
//! Observable through the public API: `decompress_block_ref` of both lends the block in place, so its pointer is the block start. (`decompress_block_into` and `Decompressor` keep
//! their buffer private, so their placement is not tested here.)

mod common;

use common::format::{literal_ops, op, plan, rep};
use common::inputs::gen;
use simdlz::{Dict, DictDecompressor, MultiDictDecompressor};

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
            let mut md = MultiDictDecompressor::with_isa(isa).unwrap();
            for n in [1usize, 200, 4096, 65_536] {
                let data = gen("json", n as u64, n);
                let mut blocks = vec![(data.clone(), data.clone())];
                // Literals, three matches, literals.
                if n > 100 {
                    let mut ops = literal_ops(&data[..32]);
                    ops.extend([op(b"", 32, 32), rep(32, 32), rep(32, 32)]);
                    let (p, out) = plan(&[], &ops, &data[..n - 128], false);
                    blocks.push((p.assemble(), out));
                }
                for (block, want) in blocks {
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
                    let s = md.decompress_block_ref(&block, n, &d).unwrap();
                    assert_eq!(s, &want[..]);
                    assert_eq!(phase(s.as_ptr()), 32, "{dl}, {n} ({isa:?})");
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
            // A match reaching the dictionary's first byte (or as far as an offset goes) when
            // there is one, then literals.
            let block = if dl >= 8 {
                let n = n.max(12);
                let tail = gen("random", 5, n - 12);
                let off = (2 + dl).min(65_535);
                let (p, _) = plan(&dict, &[op(b"ab", off, 10)], &tail, false);
                (p.assemble(), n)
            } else {
                (gen("random", 5, n), n)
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
