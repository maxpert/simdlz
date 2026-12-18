//! Hand-assembled sequence blocks for the read-bound tests (review round 2, R1): blocks whose
//! literal lengths run past `n_lit` inside a 4x batch and then ask for a long literal copy, the
//! shape that made the exact-slice decoder read past the end of `src`. Built field by field,
//! with no validity checks, so any combination of counts can be expressed.

use super::format::{put_varint, rle_encode, seal};
use super::inputs::Rng;

/// The fields of a sequence block (FORMAT.md §1.4), written as given.
#[derive(Clone, Debug)]
pub struct SeqFields {
    pub n_seq: u32,
    pub n_lit: u32,
    /// 0 = raw literals, 1 = RLE literals (then `lit_sec` is the RLE section).
    pub lit_enc: u8,
    /// 1 = u8 offsets, 0 = u16 offsets.
    pub ow: u8,
    pub lit_sec: Vec<u8>,
    pub toks: Vec<u8>,
    pub offs: Vec<u8>,
    pub ext: Vec<u8>,
    /// Zero bytes after the extras.
    pub pad: usize,
}

impl SeqFields {
    pub fn payload(&self) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&self.n_seq.to_le_bytes());
        p.extend_from_slice(&self.n_lit.to_le_bytes());
        p.extend_from_slice(&[self.lit_enc, 0, 0, self.ow]);
        if self.lit_enc == 1 {
            p.extend_from_slice(&(self.lit_sec.len() as u32).to_le_bytes());
        }
        p.extend_from_slice(&self.lit_sec);
        p.extend_from_slice(&self.toks);
        p.extend_from_slice(&self.offs);
        p.extend_from_slice(&self.ext);
        p.resize(p.len() + self.pad, 0);
        p
    }

    /// The block: a sealed type-1 header with `comp_len` = the payload length.
    pub fn block(&self) -> Vec<u8> {
        let p = self.payload();
        let mut b = vec![1u8, 0, 0];
        b.extend_from_slice(&(p.len() as u32).to_le_bytes());
        b.push(0);
        seal(&mut b);
        b.extend_from_slice(&p);
        b
    }

    /// Sets `pad` so the payload is exactly `len` bytes (no-op if it is already longer).
    pub fn pad_to(mut self, len: usize) -> SeqFields {
        self.pad = 0;
        let have = self.payload().len();
        self.pad = len.saturating_sub(have);
        self
    }
}

/// The reviewer's repro A: `raw_len` 4096, 4 sequences, `n_lit` 0, raw literals, u8 offsets,
/// tokens `E0 F0 00 00` (ll 14, then ll 15 + 3985 = 4000), offsets 0, extras `91 3E`, payload of
/// 100 bytes. Sequence 0 copies 14 literals past `n_lit` inside the batch; sequence 1's literal
/// reserve then fails with the literal cursor past the end of the literals.
pub fn repro_a() -> (Vec<u8>, usize) {
    let f = SeqFields {
        n_seq: 4,
        n_lit: 0,
        lit_enc: 0,
        ow: 1,
        lit_sec: vec![],
        toks: vec![0xE0, 0xF0, 0x00, 0x00],
        offs: vec![0; 4],
        ext: vec![0x91, 0x3E],
        pad: 0,
    }
    .pad_to(100);
    let b = f.block();
    assert_eq!(b.len(), 108);
    (b, 4096)
}

/// The reviewer's repro B: as A with extras `D1 52 07` (ll = 15 + 59,985 = 60,000) and
/// `raw_len` 65,536: a 60,000-byte literal copy from past the literal section.
pub fn repro_b() -> (Vec<u8>, usize) {
    let f = SeqFields {
        n_seq: 4,
        n_lit: 0,
        lit_enc: 0,
        ow: 1,
        lit_sec: vec![],
        toks: vec![0xE0, 0xF0, 0x00, 0x00],
        offs: vec![0; 4],
        ext: vec![0xD1, 0x52, 0x07],
        pad: 0,
    }
    .pad_to(100);
    (f.block(), 65_536)
}

/// A full 4x batch of non-escaped literal lengths (4 x 14 = 56 > `n_lit` 0) that ends with the
/// literal cursor past the literals, then one sequence with literal length `ll` (escaped). The
/// batch itself never fails a reserve: only the end-of-batch literal check stands between the
/// cursor and a long copy in the 1x loop (`ll` + 5 + 32 fits the output) or the exact loop
/// (`ll` near `raw_len`).
pub fn batch_then_long_literal(ll: usize, raw_len: usize, rle: bool) -> (Vec<u8>, usize) {
    let mut ext = Vec::new();
    put_varint(&mut ext, ll - 15);
    let (lit_enc, n_lit, lit_sec) = if rle {
        // RLE literals: 60 literal bytes (n_lit >= 56 keeps the 4x batch running).
        let lits = vec![0x42u8; 60];
        (1u8, 60u32, rle_encode(&lits))
    } else {
        (0u8, 0u32, vec![])
    };
    let f = SeqFields {
        n_seq: 5,
        n_lit,
        lit_enc,
        ow: 1,
        lit_sec,
        toks: vec![0xE0, 0xE0, 0xE0, 0xE0, 0xF0],
        offs: vec![0; 5],
        ext,
        pad: 0,
    }
    .pad_to(100 + if rle { 4 } else { 0 });
    (f.block(), raw_len)
}

/// Repro A with RLE literals: `n_lit` 60 RLE literal bytes, then the batch's literal lengths
/// (14, 14, 14, 14, then an escaped 15 + `extra`) run past them.
pub fn repro_a_rle(extra: usize, raw_len: usize) -> (Vec<u8>, usize) {
    let lits = vec![0x42u8; 60];
    let mut ext = Vec::new();
    put_varint(&mut ext, extra);
    let f = SeqFields {
        n_seq: 8,
        n_lit: 60,
        lit_enc: 1,
        ow: 1,
        lit_sec: rle_encode(&lits),
        toks: vec![0xE0, 0xE0, 0xE0, 0xE0, 0xE0, 0xF0, 0x00, 0x00],
        offs: vec![0; 8],
        ext,
        pad: 0,
    }
    .pad_to(140);
    (f.block(), raw_len)
}

/// A random block of the overrun shape: few literals, literal-length nibbles biased to 14 and
/// 15, long escapes, offsets 1..=32, either literal encoding and offset width, payload long
/// enough that the 4x batch runs. Returns the block and a `raw_len`.
pub fn overrun(r: &mut Rng) -> (Vec<u8>, usize) {
    let n = match r.below(8) {
        0 => 65_536,
        1 => r.range(64, 300),
        _ => r.range(300, 8192),
    };
    let rle = r.below(4) == 0;
    let ow = r.below(2) as u8;
    let n_lit = match r.below(3) {
        0 => 0,
        1 => r.range(1, 16),
        _ => r.range(16, 120),
    };
    let lits: Vec<u8> = (0..n_lit)
        .map(|_| if r.below(2) == 0 { 0x42 } else { r.byte() })
        .collect();
    let n_seq = r.range(4, 12).min(n / 5).max(1);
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
            put_varint(&mut ext, v.min((1 << 21) - 1));
        }
        if ml == 15 {
            put_varint(&mut ext, r.range(0, 300));
        }
    }
    let mut offs = Vec::new();
    for _ in 0..n_seq {
        let o = if r.below(2) == 0 { 0 } else { r.range(0, 31) };
        if ow == 1 {
            offs.push(o as u8);
        } else {
            offs.extend_from_slice(&(o as u16).to_le_bytes());
        }
    }
    let lit_sec = if rle { rle_encode(&lits) } else { lits };
    let after = toks.len() + offs.len() + ext.len();
    let pad = (100usize.saturating_sub(after)).max(32usize.saturating_sub(after)) + r.range(0, 64);
    let f = SeqFields {
        n_seq: n_seq as u32,
        n_lit: n_lit as u32,
        lit_enc: rle as u8,
        ow,
        lit_sec,
        toks,
        offs,
        ext,
        pad,
    };
    (f.block(), n)
}
