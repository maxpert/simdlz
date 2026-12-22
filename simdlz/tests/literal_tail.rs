//! Long literal runs whose bytes end close to the end of `src`, decoded on the padded paths
//! (`decompress_block_append`, and `decompress_block_into` with a `dst` of
//! `decompressed_buffer_len(raw_len)` bytes), which copy literals in whole chunks.
//!
//! Nothing in the format separates the literal section from the end of the block but the extras
//! and the groups, which take as little as 2 bytes. A chunked copy of the last literals may
//! therefore not run past them: it would read past the end of `src`.
//!
//! The sentinel harness (`common/api.rs`) places each block before two different sentinel runs
//! and requires every result and every `dst` (all of it) to be the same: a read past the end of
//! `src` shows up as sentinel bytes in the pad of the padded `into` entries. The canaries
//! around every `dst` check that nothing is written past it, and every result must be the block.
//!
//! Not observable here: over-reads whose bytes are overwritten later or land in the spare
//! capacity of a `Vec` (`decompress_block_append`), and RLE literals, which are decoded into the
//! context's scratch.

mod common;

use common::api::{assert_all_ok, isas, SentinelDecoders};
use common::format::{fits, op, plan};
use common::inputs::gen;

/// Every run length 1..=300 (across the edges of 16, 32 and 64-byte chunks) as the literals of
/// the last sequence, and as the literals after it, behind 0 to 4 short sequences (so the run
/// comes in every position of a group).
#[test]
fn literal_run_near_the_end_reads_only_src() {
    let mut ds: Vec<SentinelDecoders> = isas().into_iter().map(SentinelDecoders::new).collect();
    for len in 1..=300usize {
        let run = gen("random", len as u64, len);
        for lead in 0..=4usize {
            let short = vec![op(&[0x41, 0xFF], 2, 19); lead];
            let mut cases = Vec::new();
            for off in [1, len.min(7), len] {
                let mut ops = short.clone();
                ops.push(op(&run, off, 19));
                cases.push((ops, &[][..]));
            }
            if lead > 0 {
                cases.push((short, &run[..]));
            }
            for (k, (ops, tail)) in cases.iter().enumerate() {
                let ctx = format!("run of {len} literals behind {lead} sequences, shape {k}");
                let (p, expected) = plan(&[], ops, tail, None, false);
                let block = p.assemble();
                assert!(fits(&block, expected.len()), "{ctx}: test shape");
                for d in ds.iter_mut() {
                    let ctx = format!("{ctx} ({:?})", d.isa);
                    let r = d.run(&block, &[], expected.len(), false, &ctx);
                    assert_all_ok(&r, &expected, &ctx);
                }
            }
        }
    }
}
