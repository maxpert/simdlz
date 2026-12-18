//! A long literal run at the end of the literal section, decoded on the padded paths
//! (`decompress_block_append`, and `decompress_block_into` with a `dst` of
//! `decompressed_buffer_len(raw_len)` bytes), which copy literals in whole 32-byte chunks.
//!
//! A literal run of `ll` bytes may copy `roundup32(ll)` bytes: up to 31 past the run. FORMAT
//! §1.4 guarantees at least 32 bytes after the raw literal section (tokens, offsets, extras and
//! the zero pad), and no more when those total under 32. So when the run ends the literal
//! section (`l_ptr + ll == l_end`) and nothing but the 32-byte minimum follows it, `src` ends at
//! `l_ptr + ll + 32`: one chunk more than `roundup32(ll)` (a chunk count of `ceil(ll / 32) + 1`)
//! reads `roundup32(ll) - ll` bytes past the end of `src`, for every `ll` that is not a multiple
//! of 32. Those bytes land at `dst[pos + ll + 32 ..]`, past the end of the block when the run
//! is followed by one minimum match (5 bytes, whose wild copy writes `dst[.. pos + ll + 32]`)
//! and at most a few short sequences, and below `n + ZPAD` (`roundup32(ll) + 32 <= ll + 63 <
//! ll + 5 + 192`), so they stay in the padded `dst`.
//!
//! The sentinel harness (`common/api.rs`) places each block before two different sentinel runs
//! and requires every result and every `dst` (all of it) to be the same: a read past the end of
//! `src` shows up as sentinel bytes in the pad of the padded `into` entries. The canaries
//! around every `dst` check that nothing is written past it, and every result must be the
//! block.
//!
//! Not observable here, and why:
//! - `ll` a multiple of 32: one more chunk ends exactly at the end of `src` (`l_ptr + ll + 32`)
//!   and writes below `n + ZPAD`; every byte it writes inside the block is rewritten later.
//! - `decompress_block_append`: the extra bytes land in the `Vec`'s spare capacity, which the
//!   harness does not read; only the `into` entries' pads show them.
//! - RLE literals: they are decoded into the context's scratch, not read from `src`.

mod common;

use common::api::{assert_all_ok, isas, SentinelDecoders};
use common::format::{op, plan, Op};
use common::inputs::gen;

/// Decoded with every entry on every ISA, between canaries and before the two sentinels.
fn check(ds: &mut [SentinelDecoders], ops: &[Op], tail: &[u8], ctx: &str) {
    let (parts, expected) = plan(&[], ops, tail, None, false);
    // The shape this file needs: nothing but the 32-byte minimum after the literal section.
    assert!(
        parts.toks.len() + parts.offs.len() + parts.ext.len() <= 32,
        "{ctx}: test shape: more than 32 bytes after the literal section"
    );
    let block = parts.assemble();
    for d in ds.iter_mut() {
        let ctx = format!("{ctx} ({:?})", d.isa);
        let r = d.run(&block, &[], expected.len(), false, &ctx);
        assert_all_ok(&r, &expected, &ctx);
    }
}

/// `total` sequences; sequence `k` carries the long literal run of `ll` bytes and a minimum
/// match at `off`. The `k` before it have 2 literal bytes and a 5-byte match at offset 2, the
/// ones after it no literals and a 5-byte match at `off`, so the run ends the sequences'
/// literals. `tail` trailing literal bytes end the block.
fn ops_for(ll: usize, total: usize, k: usize, off: usize) -> Vec<Op> {
    let long = gen("random", ll as u64, ll);
    let mut ops = Vec::with_capacity(total);
    for i in 0..total {
        if i < k {
            ops.push(op(&[0x41 + i as u8, 0xFF], 2, 5));
        } else if i == k {
            ops.push(op(&long, off, 5));
        } else {
            ops.push(op(&[], off, 5));
        }
    }
    ops
}

/// Every literal run length 65..=400 (across the 32-byte chunk edges) as the last literal run
/// of the block, followed by a minimum match and at most three more minimum matches, in the 1x
/// loop (fewer than 4 sequences, or the sequences after a batch) and in every position of a 4x
/// batch; with no trailing literals and with 3.
#[test]
fn long_literal_run_ending_the_literals_reads_only_src() {
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for ll in 65..=400usize {
        for total in 1..=8usize {
            // At most three sequences after the long one: more matches would cover the bytes a
            // further chunk lands on.
            for k in total.saturating_sub(4)..total {
                for off in [7usize, 64] {
                    for tail in [&[][..], &[0xFF, 0x00, 0xFF][..]] {
                        let ops = ops_for(ll, total, k, off);
                        let ctx = format!(
                            "literal run {ll} at sequence {k} of {total}, match offset {off}, \
                             {} trailing literals",
                            tail.len()
                        );
                        check(&mut ds, &ops, tail, &ctx);
                    }
                }
            }
        }
    }
}
