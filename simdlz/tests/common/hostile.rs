//! Hand-assembled sequence blocks for the read-bound tests: blocks whose literal lengths run past
//! `n_lit` after sequences that look harmless, and then ask for a long literal copy. A decoder
//! that misses a check there reads past the end of `src`. Built field by field, with no validity
//! checks, so any combination of counts can be expressed.

use super::format::{put_varint, rle_encode, Parts, Width};
use super::inputs::Rng;

/// Over-read block A: `raw_len` 4096, 4 sequences, `n_lit` 0, raw literals, u8 offsets,
/// tokens `E0 F0 00 00` (ll 14, then ll 15 + 3985 = 4000), offsets 1, extras `91 3E`. Sequence 0
/// takes 14 literals the block does not have; sequence 1 then takes 4,000 from behind them.
pub fn repro_a() -> (Vec<u8>, usize) {
    (over_read(3985), 4096)
}

/// Over-read block B: as A with extras `D1 52 07` (ll = 15 + 59,985 = 60,000) and
/// `raw_len` 65,536: a 60,000-byte literal copy from past the literal section.
pub fn repro_b() -> (Vec<u8>, usize) {
    (over_read(59_985), 65_536)
}

fn over_read(extra: usize) -> Vec<u8> {
    let mut ext = Vec::new();
    put_varint(&mut ext, extra);
    let toks = vec![0xE0, 0xF0, 0x00, 0x00];
    Parts::new(Width::U8, false, 0, vec![], ext, toks, vec![0; 4]).assemble()
}

/// `lead` sequences of literal length 14 that use up more literals than there are (`n_lit` 0, or
/// 60 RLE literal bytes), then one with literal length `ll` (escaped). A decoder that checks the
/// literal total only once per batch must do it before the long copy, whatever its batch size:
/// `lead` is 4 or more.
pub fn batch_then_long_literal(lead: usize, ll: usize, rle: bool) -> Vec<u8> {
    let mut ext = Vec::new();
    put_varint(&mut ext, ll - 15);
    let (n_lit, lit_sec) = if rle {
        (60, rle_encode(&[0x42; 60]))
    } else {
        (0, vec![])
    };
    let mut toks = vec![0xE0; lead];
    toks.push(0xF0);
    let offs = vec![0; lead + 1];
    Parts::new(Width::U8, rle, n_lit, lit_sec, ext, toks, offs).assemble()
}

/// Block A with RLE literals: `n_lit` 60 RLE literal bytes, then literal lengths (14 five times,
/// then an escaped 15 + `extra`) that run past them.
pub fn repro_a_rle(extra: usize) -> Vec<u8> {
    let mut ext = Vec::new();
    put_varint(&mut ext, extra);
    let toks = vec![0xE0, 0xE0, 0xE0, 0xE0, 0xE0, 0xF0, 0x00, 0x00];
    let lit_sec = rle_encode(&[0x42; 60]);
    Parts::new(Width::U8, true, 60, lit_sec, ext, toks, vec![0; 8]).assemble()
}

/// A random block of the overrun shape: few literals, literal-length nibbles biased to 14 and
/// 15, long escapes, offsets 1..=32, either literal encoding and any offset width. Returns the
/// block and a `raw_len` that allows its length.
pub fn overrun(r: &mut Rng) -> (Vec<u8>, usize) {
    let n = match r.below(8) {
        0 => 65_536,
        1 => r.range(64, 300),
        _ => r.range(300, 8192),
    };
    let rle = r.below(4) == 0;
    let width = [Width::U8, Width::U16, Width::B12][r.below(3) as usize];
    let n_lit = match r.below(3) {
        0 => 0,
        1 => r.range(1, 16),
        _ => r.range(16, 120),
    };
    let lits: Vec<u8> = (0..n_lit)
        .map(|_| if r.below(2) == 0 { 0x42 } else { r.byte() })
        .collect();
    let n_seq = r.range(4, 80).min(n / 5);
    let mut toks = Vec::new();
    let mut ext = Vec::new();
    for _ in 0..n_seq {
        let ll = match r.below(8) {
            0..=3 => 14,
            4 | 5 => 15,
            _ => r.range(1, 13),
        };
        let ml = if r.below(6) == 0 { 15 } else { r.range(0, 14) };
        toks.push(((ll << 4) | ml) as u8);
        if ll == 15 {
            let v = match r.below(4) {
                0 => r.range(0, 200),
                1 => r.range(0, n),
                _ => r.range(n / 2, n),
            };
            put_varint(&mut ext, v);
        }
        if ml == 15 {
            put_varint(&mut ext, r.range(0, 300));
        }
    }
    let offs = (0..n_seq)
        .map(|_| {
            if r.below(2) == 0 {
                0
            } else {
                r.range(0, 31) as u16
            }
        })
        .collect();
    let lit_sec = if rle { rle_encode(&lits) } else { lits };
    let b = Parts::new(width, rle, n_lit, lit_sec, ext, toks, offs).assemble();
    let n = n.max(b.len() - 2);
    (b, n)
}
