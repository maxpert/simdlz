//! Offset floor in the 4x decode batch (FORMAT.md §1.6: an offset past the bytes behind the match
//! start, dictionary included, is `BadOffset`).
//!
//! The decoder checks each sequence's offset against the output/dictionary floor inside its 4x
//! batch, once per slot. The fixed BadOffset vectors (`common::vectors`) hold at most 2 sequences
//! and never reach a batch, so they cannot catch a check missing from one slot (for example
//! slot 1 on the `DEC_OFF_LOADS` levels). This file builds a block that does reach the batch:
//! 8 sequences of 32 literals and a match of 5 at offset 4 (two full batches), then a 1000-byte
//! literal tail so the batch loop has room. For each slot k in 0..8, sequence k gets a match of 5
//! (the short-match copy) or of 20 (match code 15, the escaped long-match copy) and:
//! - the largest valid offset (exactly its reach): every entry decodes the expected bytes;
//! - one past its reach: every entry returns `BadOffset`, and the FORMAT model agrees.
//!
//! Run for u8 and u16 offsets, with no dictionary and with the 100-byte "small" dictionary, on
//! every ISA this CPU runs and every decode entry (`common::api::Decoders`: canaries around every
//! `dst`, the `append` prefix check), through the sentinel harness (no result or `dst` may depend
//! on bytes past the end of `src`). u8 cases whose reach + 1 exceeds 256 are not encodable and
//! are skipped.

mod common;

use common::api::SentinelDecoders;
use common::api::{assert_all_ok, isas};
use common::format::{model_decode, op, plan, MErr, Op};
use common::vectors::dict_bytes;
use simdlz::Error;

const N_SEQ: usize = 8;
const LL: usize = 32;
const ML: usize = 5;
const OFF: usize = 4;
const TAIL: usize = 1000;

/// The bytes behind the match start of sequence `k` (its reach): the output so far plus the
/// dictionary.
fn reach(k: usize, dict_len: usize) -> usize {
    k * (LL + ML) + LL + dict_len
}

/// The block's ops with sequence `k` at offset `off_k` and match length `ml_k` (the others at
/// `OFF` and `ML`), and the tail.
fn program(k: usize, off_k: usize, ml_k: usize) -> (Vec<Op>, Vec<u8>) {
    let ops = (0..N_SEQ)
        .map(|i| {
            let lits: Vec<u8> = (0..LL as u8)
                .map(|j| j.wrapping_mul(7).wrapping_add(i as u8 * 13))
                .collect();
            if i == k {
                op(&lits, off_k, ml_k)
            } else {
                op(&lits, OFF, ML)
            }
        })
        .collect();
    let tail = (0..TAIL as u32).map(|j| (j * 31 % 251) as u8).collect();
    (ops, tail)
}

#[test]
fn batch_offset_at_reach_ok_one_past_reach_bad_offset() {
    let mut fails = Vec::new();
    let mut cases = 0;
    for dname in ["none", "small"] {
        let dict = dict_bytes(dname);
        for off8 in [true, false] {
            for (k, ml_k) in (0..N_SEQ).flat_map(|k| [(k, ML), (k, 20)]) {
                let r = reach(k, dict.len());
                // One past reach is stored as `r` (stored = offset - 1).
                if off8 && r > 255 {
                    continue;
                }
                cases += 1;
                let ctx = format!("dict={dname} off8={off8} slot={k} ml={ml_k} reach={r}");
                // At reach: valid. plan() runs the program and asserts the offset is in reach.
                let (ops, tail) = program(k, r, ml_k);
                let (mut p, expected) = plan(&dict, &ops, &tail, Some(off8), false);
                assert_eq!(p.ow, off8 as u8, "{ctx}: offset width");
                assert_eq!(p.n_seq as usize, N_SEQ, "{ctx}: n_seq");
                assert_eq!(
                    p.toks[k] & 0x0F == 15,
                    ml_k >= 20,
                    "{ctx}: match-length escape"
                );
                let raw = expected.len();
                let good = p.assemble();
                assert_eq!(
                    model_decode(&good, &dict, raw).as_ref(),
                    Ok(&expected),
                    "{ctx}: model rejects the at-reach block"
                );
                // One past reach.
                if off8 {
                    p.offs[k] = r as u8;
                } else {
                    p.offs[2 * k..2 * k + 2].copy_from_slice(&(r as u16).to_le_bytes());
                }
                let bad = p.assemble();
                assert_eq!(
                    model_decode(&bad, &dict, raw),
                    Err(MErr::BadOffset),
                    "{ctx}: model accepts the one-past-reach block"
                );
                for isa in isas() {
                    let mut d = SentinelDecoders::new(isa);
                    let res = d.run(&good, &dict, raw, !dict.is_empty(), &ctx);
                    assert_all_ok(&res, &expected, &format!("{ctx} {isa:?} at reach"));
                    let res = d.run(&bad, &dict, raw, !dict.is_empty(), &ctx);
                    for (e, x) in &res {
                        if !matches!(x, Err(Error::BadOffset)) {
                            fails.push(format!(
                                "{ctx} {isa:?} {e:?}: {:?}",
                                x.as_ref().map(|v| v.len())
                            ));
                        }
                    }
                }
            }
        }
    }
    // Per match length: none: u8 slots 0..=6 (slot 7 reaches 291), u16 all 8; small: u8 slots
    // 0..=3, u16 all 8.
    assert_eq!(cases, 2 * (7 + 8 + 4 + 8), "case count");
    assert!(
        fails.is_empty(),
        "{} entries did not return BadOffset for an offset one past reach:\n{}",
        fails.len(),
        fails.join("\n")
    );
}
