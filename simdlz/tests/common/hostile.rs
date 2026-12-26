//! Hand-assembled blocks for the read-bound tests: ops that ask for more literals or offsets than
//! the block has, after some that look harmless. A decoder that misses a check there reads past
//! the end of `src`, or in front of it. Built field by field, with no validity checks.

use super::format::{Parts, FIRST_LITERAL_TOKEN, NARROW_MAX};
use super::inputs::Rng;

/// A random block of the overrun shape: few literals, some offsets of 0..=80, and up to 200 ops,
/// half of them long ones without a match. Returns the block and a `raw_len` that allows its
/// length.
pub fn overrun(r: &mut Rng) -> (Vec<u8>, usize) {
    let n = match r.below(8) {
        0 => 65_536,
        1 => r.range(64, 300),
        _ => r.range(300, 8192),
    };
    let narrow = n <= NARROW_MAX && r.below(2) == 0;
    let mut bytes = |lo: usize, hi: usize| -> Vec<u8> {
        let k = r.range(lo, hi);
        (0..k).map(|_| r.byte()).collect()
    };
    let lits = match n % 3 {
        0 => vec![],
        1 => bytes(1, 16),
        _ => bytes(16, 120),
    };
    let toks: Vec<u8> = bytes(1, 200)
        .into_iter()
        .map(|t| if t & 1 == 0 { 235 + t / 2 % 2 } else { t })
        .collect();
    let few = toks.iter().filter(|&&t| t < FIRST_LITERAL_TOKEN).count();
    let offs = (0..r.range(0, few)).map(|_| r.range(0, 80) as u16);
    let p = Parts {
        narrow,
        n_ops: toks.len() as u16,
        lits,
        offs: offs.collect(),
        toks,
        spare: 0,
    };
    let b = p.assemble();
    let n = n.max(b.len() + 1);
    (b, n)
}

/// `n_ops` ops of 48 literals in a block that has `n_lit`.
pub fn long_literals(n_ops: usize, n_lit: usize) -> Vec<u8> {
    let p = Parts {
        narrow: false,
        n_ops: n_ops as u16,
        lits: vec![0x42; n_lit],
        offs: vec![],
        toks: vec![236; n_ops],
        spare: 0,
    };
    p.assemble()
}
